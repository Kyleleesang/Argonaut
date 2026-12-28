//! Integration tests for `CheckFalconSignature` (registry-mode signature checking).
use crate::{
    extensions::CheckFalconSignature, AccountId, Balances, FalconRegistry, RuntimeCall,
    RuntimeGenesisConfig, RuntimeOrigin,
};
use argonaut_primitives_falcon::{blake3_hash, FalconPublic, FalconSignature};
use frame_support::{assert_ok, dispatch::DispatchInfo, traits::Currency, BoundedVec};
use parity_scale_codec::Encode;
use sp_runtime::{
    traits::{AsSystemOriginSigner, TransactionExtension, TxBaseImplication},
    transaction_validity::{InvalidTransaction, TransactionSource, TransactionValidityError},
    BuildStorage,
};

fn new_test_ext() -> sp_io::TestExternalities {
    RuntimeGenesisConfig::default().build_storage().unwrap().into()
}

/// Real Falcon-512 keypair via `fn-dsa` (dev-dependency).
fn keypair(seed: u8) -> (Vec<u8>, Vec<u8>) {
    use fn_dsa::{sign_key_size, vrfy_key_size, KeyPairGenerator, KeyPairGeneratorStandard, FN_DSA_LOGN_512};
    use rand_core::SeedableRng;
    let mut rng = rand_chacha::ChaCha20Rng::from_seed([seed; 32]);
    let mut kg = KeyPairGeneratorStandard::default();
    let mut sign_key = vec![0u8; sign_key_size(FN_DSA_LOGN_512)];
    let mut vrfy_key = vec![0u8; vrfy_key_size(FN_DSA_LOGN_512)];
    kg.keygen(FN_DSA_LOGN_512, &mut rng, &mut sign_key, &mut vrfy_key);
    (sign_key, vrfy_key)
}

fn sign(sign_key: &[u8], seed: u8, msg: &[u8]) -> Vec<u8> {
    use fn_dsa::{signature_size, SigningKey, SigningKeyStandard, DOMAIN_NONE, HASH_ID_RAW};
    use rand_core::SeedableRng;
    let mut rng = rand_chacha::ChaCha20Rng::from_seed([seed; 32]);
    let mut sk = SigningKeyStandard::decode(sign_key).unwrap();
    let mut sig = vec![0u8; signature_size(sk.get_logn())];
    sk.sign(&mut rng, &DOMAIN_NONE, &HASH_ID_RAW, msg, &mut sig);
    sig
}

/// Registers `vrfy_key` under its derived AccountId (funding it first) and returns
/// that AccountId.
fn register(vrfy_key: &[u8], fund_seed: u8) -> AccountId {
    let account = AccountId::from(blake3_hash(vrfy_key));
    Balances::make_free_balance_be(&account, 10_000);
    let pk = FalconPublic(BoundedVec::try_from(vrfy_key.to_vec()).unwrap());
    assert_ok!(FalconRegistry::register_key(RuntimeOrigin::signed(account.clone()), pk));
    let _ = fund_seed;
    account
}

fn remark_call() -> RuntimeCall {
    frame_system::Call::remark { remark: vec![1, 2, 3] }.into()
}

#[test]
fn registry_mode_accepts_valid_signature_and_authorizes_origin() {
    new_test_ext().execute_with(|| {
        let (sign_key, vrfy_key) = keypair(1);
        let account = register(&vrfy_key, 1);

        let call = remark_call();
        let msg_hash = call.using_encoded(blake3_hash);
        let sig_bytes = sign(&sign_key, 2, &msg_hash);
        let sig = FalconSignature(BoundedVec::try_from(sig_bytes).unwrap());

        let ext = CheckFalconSignature::registry_mode(sig, account.clone());
        let info = DispatchInfo::default();
        let origin = RuntimeOrigin::none();

        let (_, _, resulting_origin) = ext
            .validate(origin, &call, &info, 0, (), &TxBaseImplication(&call), TransactionSource::External)
            .expect("valid registry-mode signature must be accepted");

        assert_eq!(resulting_origin.as_system_origin_signer(), Some(&account));
    });
}

#[test]
fn registry_mode_rejects_unregistered_account() {
    new_test_ext().execute_with(|| {
        let (_sign_key, vrfy_key) = keypair(3);
        // Deliberately never registered.
        let account = AccountId::from(blake3_hash(&vrfy_key));

        let call = remark_call();
        let sig = FalconSignature(BoundedVec::try_from(vec![0u8; 666]).unwrap());
        let ext = CheckFalconSignature::registry_mode(sig, account);
        let info = DispatchInfo::default();
        let origin = RuntimeOrigin::none();

        let result = ext.validate(origin, &call, &info, 0, (), &TxBaseImplication(&call), TransactionSource::External);
        assert_eq!(
            result.unwrap_err(),
            TransactionValidityError::Invalid(InvalidTransaction::BadSigner)
        );
    });
}

#[test]
fn registry_mode_rejects_wrong_signature() {
    new_test_ext().execute_with(|| {
        let (_sign_key, vrfy_key) = keypair(4);
        let account = register(&vrfy_key, 4);

        // Sign with a *different* keypair's secret; the registered pk won't match.
        let (other_sign_key, _other_vrfy_key) = keypair(5);
        let call = remark_call();
        let msg_hash = call.using_encoded(blake3_hash);
        let sig_bytes = sign(&other_sign_key, 6, &msg_hash);
        let sig = FalconSignature(BoundedVec::try_from(sig_bytes).unwrap());

        let ext = CheckFalconSignature::registry_mode(sig, account);
        let info = DispatchInfo::default();
        let origin = RuntimeOrigin::none();

        let result = ext.validate(origin, &call, &info, 0, (), &TxBaseImplication(&call), TransactionSource::External);
        assert_eq!(
            result.unwrap_err(),
            TransactionValidityError::Invalid(InvalidTransaction::BadProof)
        );
    });
}

#[test]
fn registry_mode_rejects_already_authorized_origin() {
    new_test_ext().execute_with(|| {
        let (sign_key, vrfy_key) = keypair(7);
        let account = register(&vrfy_key, 7);

        let call = remark_call();
        let msg_hash = call.using_encoded(blake3_hash);
        let sig_bytes = sign(&sign_key, 8, &msg_hash);
        let sig = FalconSignature(BoundedVec::try_from(sig_bytes).unwrap());

        let ext = CheckFalconSignature::registry_mode(sig, account.clone());
        let info = DispatchInfo::default();
        // Origin already signed by someone -- CheckFalconSignature must never run
        // after an authorizing extension/preamble.
        let origin = RuntimeOrigin::signed(account);

        let result = ext.validate(origin, &call, &info, 0, (), &TxBaseImplication(&call), TransactionSource::External);
        assert_eq!(
            result.unwrap_err(),
            TransactionValidityError::Invalid(InvalidTransaction::BadSigner)
        );
    });
}

/// A-4 (§2.3): a bootstrap-mode extrinsic (inline pk) verifies, authorizes the
/// origin, and — with the `AUTO_REGISTER_ON_BOOTSTRAP` config gate on — registers
/// the key in `prepare`, so the first transaction doubles as registration.
#[test]
fn bootstrap_mode_verifies_authorizes_and_auto_registers() {
    new_test_ext().execute_with(|| {
        let (sign_key, vrfy_key) = keypair(20);
        let account = AccountId::from(blake3_hash(&vrfy_key));
        // W-3: auto-registration needs deposit + fee on top of ED. With
        // IdentityFee the base fee alone is ~1e8, so fund from the real fee.
        let fee = pallet_transaction_payment::Pallet::<crate::Runtime>::compute_fee(
            0,
            &DispatchInfo::default(),
            0,
        );
        Balances::make_free_balance_be(
            &account,
            crate::EXISTENTIAL_DEPOSIT + crate::FALCON_KEY_DEPOSIT + fee,
        );
        assert!(FalconRegistry::keys(&account).is_none(), "not registered yet");

        let call = remark_call();
        let msg_hash = call.using_encoded(blake3_hash);
        let sig_bytes = sign(&sign_key, 21, &msg_hash);
        let sig = FalconSignature(BoundedVec::try_from(sig_bytes).unwrap());
        let pk = FalconPublic(BoundedVec::try_from(vrfy_key).unwrap());

        let ext = CheckFalconSignature::bootstrap(sig, pk.clone());
        let info = DispatchInfo::default();

        // validate: authorizes the origin and yields the registration candidate.
        let (_valid, val, resulting_origin) = ext
            .validate(
                RuntimeOrigin::none(),
                &call,
                &info,
                0,
                (),
                &TxBaseImplication(&call),
                TransactionSource::External,
            )
            .expect("valid bootstrap signature must be accepted");
        assert_eq!(resulting_origin.as_system_origin_signer(), Some(&account));
        assert!(val.is_some(), "bootstrap yields a registration candidate");

        // prepare: auto-registers the key (gate on) and reserves the deposit.
        ext.prepare(val, &resulting_origin, &call, &info, 0).expect("prepare must succeed");
        assert_eq!(FalconRegistry::keys(&account), Some(pk));
        assert_eq!(Balances::reserved_balance(&account), crate::FALCON_KEY_DEPOSIT);
    });
}

/// A bootstrap tx signed with the wrong key is rejected at `validate`.
#[test]
fn bootstrap_mode_rejects_wrong_signature() {
    new_test_ext().execute_with(|| {
        let (_sign_key, vrfy_key) = keypair(22);
        let (other_sign_key, _other) = keypair(23);

        let call = remark_call();
        let msg_hash = call.using_encoded(blake3_hash);
        let sig_bytes = sign(&other_sign_key, 24, &msg_hash); // wrong signer
        let sig = FalconSignature(BoundedVec::try_from(sig_bytes).unwrap());
        let pk = FalconPublic(BoundedVec::try_from(vrfy_key).unwrap());

        let ext = CheckFalconSignature::bootstrap(sig, pk);
        let info = DispatchInfo::default();
        let result = ext.validate(
            RuntimeOrigin::none(),
            &call,
            &info,
            0,
            (),
            &TxBaseImplication(&call),
            TransactionSource::External,
        );
        assert_eq!(
            result.unwrap_err(),
            TransactionValidityError::Invalid(InvalidTransaction::BadProof)
        );
    });
}

#[test]
fn disabled_is_a_pure_passthrough() {
    new_test_ext().execute_with(|| {
        let call = remark_call();
        let ext = CheckFalconSignature::disabled();
        let info = DispatchInfo::default();
        let origin = RuntimeOrigin::none();

        let (_, _, resulting_origin) = ext
            .validate(origin, &call, &info, 0, (), &TxBaseImplication(&call), TransactionSource::External)
            .unwrap();
        assert_eq!(resulting_origin.as_system_origin_signer(), None);
    });
}

/// A-4: registry mode's whole point is skipping the inline public key that
/// bootstrap mode must carry in every extrinsic (`ArgonautSignature::FalconWithKey`
/// embeds the full ~897-byte `pk`; `CheckFalconSignature::RegistryMode` carries
/// only a 32-byte `AccountId`, looking `pk` up on-chain instead) -- architecture
/// guide §2.5 point 3 wants this asserted directly on real encoded extrinsics,
/// not just reasoned about. No dispatch/`new_test_ext()` needed: both
/// extrinsics are plain data, so this only exercises `Encode`.
#[test]
fn registry_mode_extrinsic_is_smaller_than_bootstrap_by_roughly_the_omitted_public_key() {
    use crate::{Address, RuntimeCall, Signature, SignedExtra, UncheckedExtrinsic};
    use sp_runtime::{generic::Era, MultiAddress};

    let (sign_key, vrfy_key) = keypair(50);
    let account = AccountId::from(blake3_hash(&vrfy_key));
    let call: RuntimeCall =
        crate::BalancesCall::transfer_keep_alive { dest: account.clone().into(), value: 1_000_000_000_000u128 }
            .into();
    let msg_hash = call.using_encoded(blake3_hash);
    let sig_bytes = sign(&sign_key, 51, &msg_hash);

    let extra: SignedExtra = (
        CheckFalconSignature::disabled(),
        frame_system::CheckNonZeroSender::<crate::Runtime>::new(),
        frame_system::CheckSpecVersion::<crate::Runtime>::new(),
        frame_system::CheckTxVersion::<crate::Runtime>::new(),
        frame_system::CheckGenesis::<crate::Runtime>::new(),
        frame_system::CheckEra::<crate::Runtime>::from(Era::immortal()),
        frame_system::CheckNonce::<crate::Runtime>::from(0),
        frame_system::CheckWeight::<crate::Runtime>::new(),
        pallet_transaction_payment::ChargeTransactionPayment::<crate::Runtime>::from(0),
    );

    // Bootstrap mode: classic `Signed` preamble, full pk inline in the outer signature.
    let bootstrap_sig = Signature::FalconWithKey {
        sig: FalconSignature(BoundedVec::try_from(sig_bytes.clone()).unwrap()),
        pk: FalconPublic(BoundedVec::try_from(vrfy_key.clone()).unwrap()),
    };
    let bootstrap_xt = UncheckedExtrinsic::new_signed(
        call.clone(),
        MultiAddress::<AccountId, ()>::Id(account.clone()) as Address,
        bootstrap_sig,
        extra.clone(),
    );

    // Registry mode: `General` preamble, no inline pk -- just sig + the 32-byte account.
    let mut registry_extra = extra;
    registry_extra.0 = CheckFalconSignature::registry_mode(
        FalconSignature(BoundedVec::try_from(sig_bytes).unwrap()),
        account,
    );
    let registry_xt = UncheckedExtrinsic::new_transaction(call, registry_extra);

    let bootstrap_len = bootstrap_xt.encode().len();
    let registry_len = registry_xt.encode().len();

    assert!(registry_len <= 850, "registry-mode extrinsic is {registry_len} bytes, expected <= 850 (guide §2.5)");
    assert!(
        bootstrap_len > registry_len,
        "bootstrap-mode ({bootstrap_len}B) should be larger than registry-mode ({registry_len}B) -- \
         the whole point of the registry is avoiding an inline public key per tx"
    );
    let saved = bootstrap_len - registry_len;
    assert!(
        (800..1000).contains(&saved),
        "expected roughly the omitted ~897-byte public key's worth of savings, got {saved}B \
         (bootstrap {bootstrap_len}B, registry {registry_len}B)"
    );
}

/// Drive `validate` + `prepare` for a bootstrap tx signed by `seed`'s key, with the
/// account funded to `balance`; returns (account, validate's candidate flag).
fn bootstrap_validate_prepare(seed: u8, balance: u128) -> (AccountId, bool) {
    let (sign_key, vrfy_key) = keypair(seed);
    let account = AccountId::from(blake3_hash(&vrfy_key));
    Balances::make_free_balance_be(&account, balance);
    let call = remark_call();
    let msg_hash = call.using_encoded(blake3_hash);
    let sig = FalconSignature(BoundedVec::try_from(sign(&sign_key, seed + 1, &msg_hash)).unwrap());
    let pk = FalconPublic(BoundedVec::try_from(vrfy_key).unwrap());
    let ext = CheckFalconSignature::bootstrap(sig, pk);
    let info = DispatchInfo::default();
    let (_v, val, origin) = ext
        .validate(RuntimeOrigin::none(), &call, &info, 0, (), &TxBaseImplication(&call), TransactionSource::External)
        .expect("signature is valid");
    let candidate = val.is_some();
    ext.prepare(val, &origin, &call, &info, 0).expect("prepare never fails");
    (account, candidate)
}

/// W-3: an account that cannot cover deposit + fee is not a registration
/// candidate: the tx stays valid and nothing is reserved.
#[test]
fn bootstrap_skips_auto_register_when_deposit_unaffordable() {
    new_test_ext().execute_with(|| {
        // Above ED but below ED + deposit.
        let (account, candidate) = bootstrap_validate_prepare(40, crate::EXISTENTIAL_DEPOSIT + 1);
        assert!(!candidate);
        assert!(FalconRegistry::keys(&account).is_none());
        assert_eq!(Balances::reserved_balance(&account), 0);
    });
}

/// W-3: after `deregister_key`, a later bootstrap tx must not re-register.
#[test]
fn bootstrap_does_not_reregister_after_deregister_key() {
    new_test_ext().execute_with(|| {
        let (_sk, vrfy_key) = keypair(42);
        let account = register(&vrfy_key, 0);
        assert_ok!(FalconRegistry::deregister_key(RuntimeOrigin::signed(account.clone())));
        let (account2, candidate) = bootstrap_validate_prepare(42, 10_000);
        assert_eq!(account, account2);
        assert!(!candidate);
        assert!(FalconRegistry::keys(&account).is_none());
    });
}
