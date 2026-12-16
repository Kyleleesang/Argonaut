//! D2 tests for `pallet-storage-proofs`: the challenge game with REAL bao slices
//! (D.12: no proof mocking) and the beacon snapshot.

use crate::{mock::*, Error, Event, ProofPayload};
use argonaut_primitives_storage::{challenged_chunk, interfaces::ProofContext};
use bao_tree::{
    io::outboard::PreOrderMemOutboard, io::sync::encode_ranges_validated, BlockSize, ChunkNum,
    ChunkRanges,
};
use frame_support::{assert_noop, assert_ok, traits::OnInitialize, BoundedVec};
use sp_core::{ConstU32, H256};

const PROVIDER: u64 = 1;
const CLIENT: u64 = 2;
const REPORTER: u64 = 3;
const DEAL: u64 = 7;
const SHARD: u16 = 0;
const SHARD_SIZE: u64 = 4096;

fn shard_blob() -> Vec<u8> {
    let mut out = Vec::with_capacity(SHARD_SIZE as usize);
    let mut x = 0xDEAD_BEEFu64;
    for _ in 0..SHARD_SIZE {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.push((x & 0xff) as u8);
    }
    out
}

fn bao_root(data: &[u8]) -> [u8; 32] {
    *PreOrderMemOutboard::create(data, BlockSize::ZERO).root.as_bytes()
}

fn bao_slice(data: &[u8], chunk: u64) -> BoundedVec<u8, ConstU32<4096>> {
    let ob = PreOrderMemOutboard::create(data, BlockSize::ZERO);
    let ranges = ChunkRanges::from(ChunkNum(chunk)..ChunkNum(chunk + 1));
    let mut slice = Vec::new();
    encode_ranges_validated(data, &ob, ranges.as_ref(), &mut slice).unwrap();
    BoundedVec::try_from(slice).unwrap()
}

fn beacon(tag: u8) -> [u8; 32] {
    let mut b = [0u8; 32];
    b[0] = tag;
    b[1] = 0xCD;
    b
}

fn ctx(rate_ppm: u32) -> ProofContext<u64, u128> {
    ProofContext {
        provider: PROVIDER,
        client: CLIENT,
        shard_root: bao_root(&shard_blob()),
        shard_size: SHARD_SIZE,
        challenge_rate_ppm: rate_ppm,
        end_epoch: 1_000,
        activated_epoch: 0,
        price_per_shard_epoch: 10,
        escrow_per_shard: 2_000, // price 10 * duration 200
    }
}

fn proof_for(b: &[u8; 32]) -> ProofPayload {
    let chunk = challenged_chunk(b, DEAL, SHARD, SHARD_SIZE);
    ProofPayload::Single(bao_slice(&shard_blob(), chunk))
}

#[test]
fn submit_proof_accepts_valid() {
    new_test_ext().execute_with(|| {
        set_ctx(ctx(1_000_000)); // always selected
        go_to_epoch(1);
        let b = beacon(1);
        crate::Beacons::<Test>::insert(1, b);
        assert_ok!(StorageProofs::submit_proof(
            RuntimeOrigin::signed(PROVIDER),
            DEAL,
            SHARD,
            1,
            proof_for(&b)
        ));
        assert!(crate::ProofRecord::<Test>::get((DEAL, SHARD)).contains(1));
        assert_eq!(proof_hooks(), vec![(DEAL, SHARD)]);
        System::assert_has_event(
            Event::ProofAccepted { deal_id: DEAL, shard_idx: SHARD, epoch: 1 }.into(),
        );
    });
}

#[test]
fn submit_proof_rejects_not_selected() {
    new_test_ext().execute_with(|| {
        set_ctx(ctx(0)); // never selected
        go_to_epoch(1);
        let b = beacon(1);
        crate::Beacons::<Test>::insert(1, b);
        assert_noop!(
            StorageProofs::submit_proof(RuntimeOrigin::signed(PROVIDER), DEAL, SHARD, 1, proof_for(&b)),
            Error::<Test>::NotSelected
        );
    });
}

#[test]
fn submit_proof_rejects_bad_proof() {
    new_test_ext().execute_with(|| {
        set_ctx(ctx(1_000_000));
        go_to_epoch(1);
        let b = beacon(1);
        crate::Beacons::<Test>::insert(1, b);
        // A slice for all-zero data won't verify against the real shard root.
        let chunk = challenged_chunk(&b, DEAL, SHARD, SHARD_SIZE);
        let wrong = ProofPayload::Single(bao_slice(&vec![0u8; SHARD_SIZE as usize], chunk));
        assert_noop!(
            StorageProofs::submit_proof(RuntimeOrigin::signed(PROVIDER), DEAL, SHARD, 1, wrong),
            Error::<Test>::BadProof
        );
    });
}

#[test]
fn submit_proof_rejects_already_proven() {
    new_test_ext().execute_with(|| {
        set_ctx(ctx(1_000_000));
        go_to_epoch(1);
        let b = beacon(1);
        crate::Beacons::<Test>::insert(1, b);
        assert_ok!(StorageProofs::submit_proof(
            RuntimeOrigin::signed(PROVIDER),
            DEAL,
            SHARD,
            1,
            proof_for(&b)
        ));
        assert_noop!(
            StorageProofs::submit_proof(RuntimeOrigin::signed(PROVIDER), DEAL, SHARD, 1, proof_for(&b)),
            Error::<Test>::AlreadyProven
        );
    });
}

#[test]
fn submit_proof_rejects_epoch_out_of_window() {
    new_test_ext().execute_with(|| {
        set_ctx(ctx(1_000_000));
        go_to_epoch(5); // current = 5
        let b = beacon(1);
        crate::Beacons::<Test>::insert(1, b);
        assert_noop!(
            StorageProofs::submit_proof(RuntimeOrigin::signed(PROVIDER), DEAL, SHARD, 1, proof_for(&b)),
            Error::<Test>::EpochOutOfWindow
        );
    });
}

#[test]
fn submit_proof_rejects_aggregated_payload() {
    new_test_ext().execute_with(|| {
        set_ctx(ctx(1_000_000));
        go_to_epoch(1);
        crate::Beacons::<Test>::insert(1, beacon(1));
        assert_noop!(
            StorageProofs::submit_proof(
                RuntimeOrigin::signed(PROVIDER),
                DEAL,
                SHARD,
                1,
                ProofPayload::Aggregated(H256::zero())
            ),
            Error::<Test>::Unsupported
        );
    });
}

#[test]
fn report_missed_slashes_proportionally() {
    new_test_ext().execute_with(|| {
        set_ctx(ctx(1_000_000));
        let e = 2u32;
        crate::Beacons::<Test>::insert(e, beacon(e as u8));
        go_to_epoch(4); // current 4 >= e+2 = 4
        assert_ok!(StorageProofs::report_missed(RuntimeOrigin::signed(REPORTER), DEAL, SHARD, e));

        // total = price 10 + 5% of escrow 2_000 (= 100) = 110; reporter gets 10%
        // of the escrow-proportional part (100) = 10; client gets the other 100.
        assert_eq!(Balances::free_balance(&REPORTER), 10);
        assert_eq!(Balances::free_balance(&CLIENT), 100);
        assert_eq!(StorageProofs::misses_in_window(DEAL, SHARD), 1);
        assert_eq!(slashes().len(), 2);
        System::assert_has_event(
            Event::MissReported { deal_id: DEAL, shard_idx: SHARD, epoch: e }.into(),
        );
    });
}

#[test]
fn report_missed_rejects_self_report() {
    new_test_ext().execute_with(|| {
        set_ctx(ctx(1_000_000));
        crate::Beacons::<Test>::insert(2u32, beacon(2));
        go_to_epoch(4);
        assert_noop!(
            StorageProofs::report_missed(RuntimeOrigin::signed(PROVIDER), DEAL, SHARD, 2),
            Error::<Test>::SelfReport
        );
        assert!(slashes().is_empty());
    });
}

#[test]
fn report_missed_before_deadline_fails() {
    new_test_ext().execute_with(|| {
        set_ctx(ctx(1_000_000));
        let e = 3u32;
        crate::Beacons::<Test>::insert(e, beacon(e as u8));
        go_to_epoch(4); // current 4 < e+2 = 5
        assert_noop!(
            StorageProofs::report_missed(RuntimeOrigin::signed(REPORTER), DEAL, SHARD, e),
            Error::<Test>::TooEarly
        );
    });
}

#[test]
fn report_missed_escalates_after_max_misses() {
    new_test_ext().execute_with(|| {
        set_ctx(ctx(1_000_000));
        for e in 2u32..=4 {
            crate::Beacons::<Test>::insert(e, beacon(e as u8));
        }
        go_to_epoch(6); // reportable epochs: 2,3,4
        assert_ok!(StorageProofs::report_missed(RuntimeOrigin::signed(REPORTER), DEAL, SHARD, 2));
        assert_ok!(StorageProofs::report_missed(RuntimeOrigin::signed(REPORTER), DEAL, SHARD, 3));
        assert_ok!(StorageProofs::report_missed(RuntimeOrigin::signed(REPORTER), DEAL, SHARD, 4));

        let f = faults();
        assert_eq!(f.len(), 1);
        assert_eq!(f[0], (DEAL, SHARD, PROVIDER, 2_000)); // 1 x escrow_per_shard bounty
        System::assert_has_event(
            Event::ShardFaultEscalated { deal_id: DEAL, shard_idx: SHARD }.into(),
        );
        // ctx cleared by the fault callback → further reports see no assignment.
        assert_noop!(
            StorageProofs::report_missed(RuntimeOrigin::signed(REPORTER), DEAL, SHARD, 2),
            Error::<Test>::NotActivated
        );
    });
}

#[test]
fn on_initialize_snapshots_beacon() {
    new_test_ext().execute_with(|| {
        // At block 20 (epoch 2), beacon = block_hash(20 - BeaconDelay(2)) = hash(18).
        frame_system::BlockHash::<Test>::insert(18u64, H256::from([9u8; 32]));
        StorageProofs::on_initialize(20u64);
        assert_eq!(StorageProofs::beacon_of(2), Some([9u8; 32]));
    });
}

#[test]
fn on_deal_closed_prunes_records() {
    use argonaut_primitives_storage::interfaces::ProofPruner;
    new_test_ext().execute_with(|| {
        let mut proofs = crate::EpochBits::default();
        proofs.insert(1);
        crate::ProofRecord::<Test>::insert((DEAL, SHARD), proofs);
        let mut miss = crate::EpochBits::default();
        miss.insert(2);
        crate::MissRecord::<Test>::insert((DEAL, SHARD), miss);
        let mut bits = crate::EpochBits::default();
        bits.insert(2);
        crate::Misses::<Test>::insert((DEAL, SHARD), bits);
        <StorageProofs as ProofPruner>::on_deal_closed(DEAL, 1);
        assert!(!crate::ProofRecord::<Test>::contains_key((DEAL, SHARD)));
        assert!(!crate::MissRecord::<Test>::contains_key((DEAL, SHARD)));
        assert!(!crate::Misses::<Test>::contains_key((DEAL, SHARD)));
    });
}

#[test]
fn passing_proof_does_not_reset_miss_count() {
    new_test_ext().execute_with(|| {
        set_ctx(ctx(1_000_000));
        for e in 2u32..=5 {
            crate::Beacons::<Test>::insert(e, beacon(e as u8));
        }
        go_to_epoch(6);
        assert_ok!(StorageProofs::report_missed(RuntimeOrigin::signed(REPORTER), DEAL, SHARD, 2));
        assert_ok!(StorageProofs::report_missed(RuntimeOrigin::signed(REPORTER), DEAL, SHARD, 3));
        // A pass in between (epoch 5) used to wipe the counter.
        assert_ok!(StorageProofs::submit_proof(
            RuntimeOrigin::signed(PROVIDER),
            DEAL,
            SHARD,
            5,
            proof_for(&beacon(5))
        ));
        assert_eq!(StorageProofs::misses_in_window(DEAL, SHARD), 2);
        assert!(faults().is_empty());
        assert_ok!(StorageProofs::report_missed(RuntimeOrigin::signed(REPORTER), DEAL, SHARD, 4));
        assert_eq!(faults().len(), 1, "third miss inside the window faults the shard");
    });
}

#[test]
fn misses_outside_window_are_not_counted() {
    new_test_ext().execute_with(|| {
        set_ctx(ctx(1_000_000));
        for e in [2u32, 3, 18] {
            crate::Beacons::<Test>::insert(e, beacon(e as u8));
        }
        go_to_epoch(5);
        assert_ok!(StorageProofs::report_missed(RuntimeOrigin::signed(REPORTER), DEAL, SHARD, 2));
        assert_ok!(StorageProofs::report_missed(RuntimeOrigin::signed(REPORTER), DEAL, SHARD, 3));
        go_to_epoch(20); // window 8 => only epochs 13..=20 count
        assert_ok!(StorageProofs::report_missed(RuntimeOrigin::signed(REPORTER), DEAL, SHARD, 18));
        assert_eq!(StorageProofs::misses_in_window(DEAL, SHARD), 1);
        assert!(faults().is_empty());
    });
}

#[test]
fn report_before_activation_epoch_rejected() {
    new_test_ext().execute_with(|| {
        let mut c = ctx(1_000_000);
        c.activated_epoch = 2;
        set_ctx(c);
        crate::Beacons::<Test>::insert(2u32, beacon(2));
        go_to_epoch(4);
        assert_noop!(
            StorageProofs::report_missed(RuntimeOrigin::signed(REPORTER), DEAL, SHARD, 2),
            Error::<Test>::BeforeActivation
        );
        assert!(!StorageProofs::is_reportable(DEAL, SHARD, 2));
    });
}

#[test]
fn floor_applies_when_proportional_slash_is_tiny() {
    new_test_ext().execute_with(|| {
        let mut c = ctx(1_000_000);
        c.price_per_shard_epoch = 0;
        c.escrow_per_shard = 0;
        set_ctx(c);
        crate::Beacons::<Test>::insert(2u32, beacon(2));
        go_to_epoch(4);
        assert_ok!(StorageProofs::report_missed(RuntimeOrigin::signed(REPORTER), DEAL, SHARD, 2));
        assert_eq!(Balances::free_balance(&CLIENT), 1); // MissedProofSlash floor
    });
}

#[test]
fn epoch_bits_ring_behaviour() {
    use crate::EpochBits;
    let mut b = EpochBits::default();
    assert!(b.insert(10));
    assert!(b.insert(8));
    assert!(b.contains(10) && b.contains(8) && !b.contains(9));
    assert_eq!(b.count_since(10, 8), 2);
    assert_eq!(b.count_since(10, 2), 1); // only (8, 10]
    assert_eq!(b.count_since(30, 8), 0); // stale head
    assert!(b.insert(100)); // shifts everything out of the 64-epoch span
    assert!(!b.contains(10));
    assert!(!b.insert(10)); // too old to record
}

#[test]
fn proof_record_stays_one_bounded_entry_over_a_long_deal() {
    new_test_ext().execute_with(|| {
        set_ctx(ctx(1_000_000));
        for e in 1u32..=150 {
            let b = beacon((e % 250) as u8);
            crate::Beacons::<Test>::insert(e, b);
            go_to_epoch(e);
            assert_ok!(StorageProofs::submit_proof(
                RuntimeOrigin::signed(PROVIDER),
                DEAL,
                SHARD,
                e,
                proof_for(&b)
            ));
        }
        // One map entry, no matter how many epochs were proven.
        assert_eq!(crate::ProofRecord::<Test>::iter().count(), 1);
        let bits = crate::ProofRecord::<Test>::get((DEAL, SHARD));
        assert!(bits.contains(150) && bits.contains(100) && !bits.contains(50));
    });
}
