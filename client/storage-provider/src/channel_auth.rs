//! S-6: chain-backed authority for payment channels. The retrieval handler
//! used to trust any `channel_id` and any `sig`. Now every request is checked
//! against the channel's real on-chain state: it exists, it pays *this*
//! provider, it hasn't expired or started closing, the deposit isn't already
//! fully paid out, and the voucher signature verifies under the payer's
//! registered Falcon key.
//!
//! The decision logic ([`check_voucher`]) is pure so it is unit-testable; the
//! chain access sits behind [`ChannelAuthority`] with a short-lived cache so a
//! multi-stride transfer doesn't cost RPC round trips per stride.

use crate::chain::ChainHandle;
use argonaut_primitives_falcon::FalconSignature;
use argonaut_primitives_storage::{voucher_signing_payload, ChannelId, Voucher};
use argonaut_runtime::AccountId;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Everything the check needs about one channel, as of `head_block`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelView {
    pub from: AccountId,
    pub to: AccountId,
    pub deposit: u128,
    pub claimed: u128,
    pub expiry: u64,
    /// `Some` once the payer called `initiate_close`.
    pub close_at: Option<u64>,
    /// Finalized head when the view was fetched.
    pub head_block: u64,
    /// Falcon public key of `from` (registry), if registered.
    pub payer_key: Option<Vec<u8>>,
}

#[async_trait::async_trait]
pub trait ChannelAuthority: Send + Sync {
    /// `None` if the channel doesn't exist (yet) or the chain is unreachable:
    /// either way the provider must not serve against it.
    async fn view(&self, channel_id: ChannelId) -> Option<ChannelView>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoucherVerdict {
    Valid,
    UnknownChannel,
    NotPayee,
    Expired,
    /// The payer called `initiate_close`; the refund is coming.
    Closing,
    /// `claimed >= deposit`: `settle` would pay nothing more, so serving is unpaid.
    DepositExhausted,
    NoPayerKey,
    BadSignature,
}

/// Verify a voucher's Falcon signature with the same host function
/// `pallet_payment_channels::settle` uses.
pub fn falcon_verify_voucher(pk: &[u8], voucher: &Voucher, sig: &FalconSignature) -> bool {
    argonaut_primitives_falcon::falcon_crypto::verify(&sig.0, &voucher_signing_payload(voucher), pk)
}

/// Pure admission check for one voucher. `verify(pk, voucher)` checks the
/// signature (injected so tests need no real keys).
///
/// `settle` pays `min(cumulative, deposit) - claimed`, so a voucher above the
/// deposit is acceptable (it simply pays the remaining deposit); only a fully
/// claimed deposit makes serving unpaid. `settle` keeps working through the
/// close grace period, but new retrieval is still refused from `expiry` on
/// (the payer may `initiate_close` any time after it) and once closing began.
pub fn check_voucher(
    view: Option<&ChannelView>,
    me: &AccountId,
    voucher: &Voucher,
    verify: impl FnOnce(&[u8], &Voucher) -> bool,
) -> VoucherVerdict {
    let Some(view) = view else { return VoucherVerdict::UnknownChannel };
    if &view.to != me {
        return VoucherVerdict::NotPayee;
    }
    if view.head_block >= view.expiry {
        return VoucherVerdict::Expired;
    }
    if view.close_at.is_some() {
        return VoucherVerdict::Closing;
    }
    if view.claimed >= view.deposit {
        return VoucherVerdict::DepositExhausted;
    }
    let Some(pk) = view.payer_key.as_deref() else { return VoucherVerdict::NoPayerKey };
    if !verify(pk, voucher) {
        return VoucherVerdict::BadSignature;
    }
    VoucherVerdict::Valid
}

/// Reads channel state through the shared [`ChainHandle`], caching positive
/// results for `ttl` (negative results are never cached: a channel that
/// "doesn't exist yet" may be mined a block later).
pub struct ChainChannelAuthority {
    chain: Arc<ChainHandle>,
    ttl: Duration,
    cache: Mutex<HashMap<ChannelId, (Instant, ChannelView)>>,
}

impl ChainChannelAuthority {
    pub fn new(chain: Arc<ChainHandle>, ttl: Duration) -> Self {
        Self { chain, ttl, cache: Mutex::new(HashMap::new()) }
    }

    async fn fetch(&self, channel_id: ChannelId) -> anyhow::Result<Option<ChannelView>> {
        let Some(ch) = self.chain.channel(channel_id).await? else { return Ok(None) };
        let head_block = self.chain.finalized_number().await?;
        let payer_key = self.chain.falcon_key(&ch.from).await?.map(|k| k.0.to_vec());
        Ok(Some(ChannelView {
            from: ch.from,
            to: ch.to,
            deposit: ch.deposit,
            claimed: ch.claimed,
            expiry: ch.expiry as u64,
            close_at: ch.close_at.map(|b| b as u64),
            head_block,
            payer_key,
        }))
    }
}

#[async_trait::async_trait]
impl ChannelAuthority for ChainChannelAuthority {
    async fn view(&self, channel_id: ChannelId) -> Option<ChannelView> {
        {
            let cache = self.cache.lock().expect("channel cache lock poisoned");
            if let Some((at, v)) = cache.get(&channel_id) {
                if at.elapsed() < self.ttl {
                    return Some(v.clone());
                }
            }
        }
        match self.fetch(channel_id).await {
            Ok(Some(v)) => {
                self.cache
                    .lock()
                    .expect("channel cache lock poisoned")
                    .insert(channel_id, (Instant::now(), v.clone()));
                Some(v)
            }
            Ok(None) => None,
            Err(e) => {
                log::warn!("channel {channel_id} lookup failed: {e:#}");
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn acct(b: u8) -> AccountId {
        AccountId::from([b; 32])
    }

    fn view() -> ChannelView {
        ChannelView {
            from: acct(1),
            to: acct(2),
            deposit: 1_000,
            claimed: 0,
            expiry: 500,
            close_at: None,
            head_block: 100,
            payer_key: Some(vec![9; 4]),
        }
    }

    fn v(cumulative: u128) -> Voucher {
        Voucher { channel_id: 1, cumulative }
    }

    #[test]
    fn valid_voucher_passes() {
        assert_eq!(check_voucher(Some(&view()), &acct(2), &v(500), |_, _| true), VoucherVerdict::Valid);
        // Exactly the deposit is allowed.
        assert_eq!(check_voucher(Some(&view()), &acct(2), &v(1_000), |_, _| true), VoucherVerdict::Valid);
        // Above the deposit is allowed too: `settle` pays min(cumulative, deposit).
        assert_eq!(check_voucher(Some(&view()), &acct(2), &v(1_001), |_, _| true), VoucherVerdict::Valid);
    }

    #[test]
    fn unknown_channel_is_refused() {
        assert_eq!(check_voucher(None, &acct(2), &v(1), |_, _| true), VoucherVerdict::UnknownChannel);
    }

    #[test]
    fn channel_paying_someone_else_is_refused() {
        assert_eq!(check_voucher(Some(&view()), &acct(3), &v(1), |_, _| true), VoucherVerdict::NotPayee);
    }

    #[test]
    fn expired_channel_is_refused() {
        let mut w = view();
        w.head_block = 500;
        assert_eq!(check_voucher(Some(&w), &acct(2), &v(1), |_, _| true), VoucherVerdict::Expired);
    }

    #[test]
    fn exhausted_deposit_is_refused() {
        let mut w = view();
        w.claimed = 1_000;
        assert_eq!(check_voucher(Some(&w), &acct(2), &v(2_000), |_, _| true), VoucherVerdict::DepositExhausted);
        w.claimed = 999;
        assert_eq!(check_voucher(Some(&w), &acct(2), &v(2_000), |_, _| true), VoucherVerdict::Valid);
    }

    #[test]
    fn closing_channel_is_refused() {
        let mut w = view();
        w.close_at = Some(300);
        assert_eq!(check_voucher(Some(&w), &acct(2), &v(1), |_, _| true), VoucherVerdict::Closing);
    }

    #[test]
    fn missing_payer_key_is_refused() {
        let mut w = view();
        w.payer_key = None;
        assert_eq!(check_voucher(Some(&w), &acct(2), &v(1), |_, _| true), VoucherVerdict::NoPayerKey);
    }

    #[test]
    fn bad_signature_is_refused_and_verifier_sees_key_and_voucher() {
        let verdict = check_voucher(Some(&view()), &acct(2), &v(7), |pk, vv| {
            assert_eq!(pk, &[9u8; 4][..]);
            assert_eq!(vv.cumulative, 7);
            false
        });
        assert_eq!(verdict, VoucherVerdict::BadSignature);
    }

    #[test]
    fn real_falcon_signature_round_trip() {
        use rand_core::OsRng;
        let mut rng = OsRng;
        let kp = argonaut_signer_core::generate_keypair(&mut rng);
        let voucher = v(42);
        let sig = argonaut_chain_client::channels::sign_voucher(&kp.signing_key, &voucher, &mut rng).unwrap();
        assert!(falcon_verify_voucher(&kp.verifying_key, &voucher, &sig));
        assert!(!falcon_verify_voucher(&kp.verifying_key, &v(43), &sig));
    }
}
