# B3: leader-timestamp bounds (design review D-4), final analysis

> **Phase 2 deep analysis, written 2026-12-29** against commit `083c0c5` on `integration/batch-2026-12`. Produced by a research pass, an adversarial fact-check against the code and primary sources, and a revision pass. Figures marked ≈ are estimates and say what they are derived from. Decisions themselves are recorded in [`../PHASE2_DECISIONS.md`](../PHASE2_DECISIONS.md); cross-decision conflicts are in [`CONFLICT_CHECK.md`](./CONFLICT_CHECK.md).
>
> **Superseded in part by the conflict check:**
> - §5.1 quotes a ≈19-minute confirmation lag. That is today's equal split. Under B1(A) + B4 the lag is ≈125 levels (≈48 min at devnet pace) at k = 42, or ≈164 levels (≈63 min) at the exact-formula k ≈ 58 (CONFLICT_CHECK item 7).

## The short version

**What is broken.** Chain time in Argonaut is the time on the clock of whichever miner mined each level's confirmed leader block. The bridge nudges it forward by at least 3 s per level. Nothing checks this time against real time and nothing limits how far it can jump. The bridge also never reorganises, so a bad value is permanent. One proposer block stamped "2036" that became a leader would push chain time ten years ahead for good. No pallet reads chain time today, so nothing breaks yet. Vault and Keystone are planned dApps, not deployed code. Once they exist, every timelock pending at the moment of such a jump would expire at once, and every later delay would take about 7.7 times longer than advertised. No attack is needed for this: an honest miner whose clock is set to the wrong year would do the same thing.

**B3a (MAX_STEP).** I keep your choice of 10 × the expected level interval, with three clarifications. First, while difficulty retargeting is switched off, the level interval has no fixed meaning: it follows the network's hash rate and the chosen difficulty. So MAX_STEP has to be set per network, next to that network's difficulty setting. The ≈240 s figure fits only the shift-20 devnet recipe on today's hardware. Under the shipped default difficulty (shift 24), the same machines would need ≈1 hour. Second, it must be a new parameter, because the existing `prismTargetIntervalMs` means something else. Third, 10× trades away some tolerance to hash-rate drops. It is the right value if a difficulty retarget ships before mainnet (E0), or if you accept that a hash-rate drop of more than 10× is an emergency needing a fork anyway. Revisit it if mainnet would launch on fixed difficulty.

**B3b (median-time-past). This needs a new decision from you.** The rule you accepted, a median *lower* bound, has no effect in Argonaut, because the bridge's forward ratchet is already a stronger lower bound. I propose replacing it with a median-anchored **lead cap**: chain time may never run more than `MAX_LEAD` ahead of the median of the last 11 leaders' (capped) claims. This adds one new consensus parameter, MAX_LEAD. I recommend 30 minutes at the devnet cadence, and it must be at least 6 × MAX_STEP. Your alternative is option (iv), no median at all. The lead cap is a backstop for the case where B3c fails. In my model it keeps a 25% attacker within about half an hour to an hour of real time, and a 33% attacker within about 2 hours. It stops working at about 40% of leaders. It also has a side effect: an attacker can use it to slow chain time by several minutes.

**B3c (future-drift rule).** I recommend 120 s, applied to proposer blocks only, as a node-local acceptance and relay policy. It must never be a block-validity rule. Blocks that are too far ahead should be held and re-checked rather than dropped forever, and the peer that sent them should not be penalised. Ship it as a fixed default rather than a per-node tuning knob. B3c is the part that actually ties chain time to real time. While it works, a 25% attacker gets ≈75 s ahead on average and ≈2 minutes at worst, whatever else you choose.

**One extra fix for the same genesis reset.** Lower `MinimumPeriod` from 3,000 ms to 1 ms. The 3,000 ms is left over from the Substrate node template's 6-second block-time constant. It makes chain time run fast whenever leaders are mined faster than one per 3 s.

**Conflicts with your other choices.** None. There are dependencies you should know about, all covered in §5:
- B3 must come before D2, and your B → A → C → D order already does this.
- MAX_STEP and MAX_LEAD are tied to B4's difficulty retune, to the E0 difficulty choice and to the retarget.
- The future retarget must use B3's chain time, not raw header timestamps.
- A1's private-mining option does not conflict at the protocol level, but it delays identifying which miner is producing bad timestamps.

---

## 1. What chain time is for, and what is broken today

A few terms first. A **leader** is the proposer block that Prism confirms for a level. The **bridge** (`node/src/bridge.rs`) turns each confirmed level into one Substrate block. **β** (beta) is the share of mining power an attacker controls. In the simple model used throughout, it is also the chance that any given level's leader belongs to the attacker. A **timelock** is a rule that an action cannot run until some amount of time has passed.

### 1.1 Where a block's timestamp comes from

Chain time is created in three steps.

1. **The miner stamps every attempt.** `try_mine` builds a fresh `SuperHeader` for every nonce it tries, with `timestamp_ms: now_ms()` read from the miner's own system clock (`client/prism-miner/src/lib.rs:128-130`, `:165-171`). `SuperHeader` is the Prism block header. The timestamp is one of its hashed fields (`primitives/prism/src/lib.rs:203-212`), so nobody can change it after the block is mined. The miner, though, can write any value it likes beforehand, at no extra cost.
2. **The ledger passes on the leader's timestamp.** When a level confirms, `build_ledger_delta_for_leader` copies the leader's header timestamp into `ConfirmedLevel.timestamp_ms` (`client/prism-ledger/src/lib.rs:94-109`, `:265-270`). Every node that agrees on the leader agrees on this number bit for bit. That is what keeps block construction deterministic.
3. **The bridge applies a forward ratchet.** `build_and_import_block` computes `ts = max(leader_ts, prev_ts + 3000)` (`node/src/bridge.rs:412-413`). Here `prev_ts` is the parent block's `pallet_timestamp::Now`, read from chain state (`:57-70`). The 3,000 ms is `TIMESTAMP_MINIMUM_PERIOD_MS = SLOT_DURATION / 2` (`:38-46`). It mirrors the runtime's `MinimumPeriod = SLOT_DURATION / 2`, where `SLOT_DURATION = MILLISECS_PER_BLOCK = 6_000` (`runtime/src/lib.rs:118-119`, `:187-194`). The 6 s figure is the Substrate node template's block-time constant. Argonaut never ran Aura; the runtime comment says B0 used `sc-consensus-pow` (`runtime/src/lib.rs:189-191`). I call this step a ratchet because it only turns one way: chain time can never go backwards.

The ratchet exists because `pallet_timestamp::set` asserts that each new timestamp is at least `prev + MinimumPeriod` and panics otherwise. I checked this in the upstream stable2412 source. Leader timestamps are not naturally in order, because the leader of level L+1 can be a proposer mined before the leader of level L (`node/src/bridge.rs:405-411`).

Three protections are missing.

- `validate_block` has no timestamp check of any kind (`primitives/prism/src/lib.rs:440-528`).
- Substrate's `pallet_timestamp` hard-codes a 30 s future limit (`MAX_TIMESTAMP_DRIFT_MILLIS`) in its inherent check. (An *inherent* is data the block author inserts, such as the timestamp, rather than a signed user transaction.) That check only runs when the node calls the runtime's `check_inherents` function. Argonaut exposes the function (`runtime/src/lib.rs:437-439`), but no node code calls it, and `PrismBridgeVerifier` only checks the leader digest (`node/src/bridge.rs:160-182`). So the 30 s protection never runs here.
- The Prism paper defines no timestamp rule; it assumes a synchronous, round-based model. I searched the text of `docs/Prism.pdf` and found no timestamp discussion. B3 is therefore Argonaut's own addition, borrowed from Bitcoin.

### 1.2 Who relies on chain time

Today no pallet reads chain time. Storage epochs are `block_number / EpochDuration` (`pallets/storage-proofs/src/lib.rs:380-386`). Payment-channel expiry and the settle grace period are block numbers (`pallets/payment-channels/src/lib.rs:61`, `:70`, `:260`). The difficulty retarget code reads raw block timestamps (`primitives/prism/src/lib.rs:120-196`), but it is switched off: `observe_for_retarget` returns early (`client/prism-chain/src/lib.rs:443-467`), and `retarget_enabled` defaults to false (`primitives/prism/src/lib.rs:98`).

The plans rely on chain time heavily, and your D2 choice makes them depend on it.

- **The dApp catalog's time rule, P-6.** Every user-facing duration is "milliseconds of `pallet_timestamp` time", never blocks (`docs/DAPP_CATALOG_SPEC.md:255-263`).
- **Vault.** It has a rolling 24 h spend limit, a 48 h `large_delay` theft defence ("announce before execute"), a 90-day heartbeat and a 30-day grace period (`:670-695`).
- **Keystone.** It has a 7-day `ROTATE_DELAY` (`execute_after: now + ROTATE_DELAY`), which gives monitors time to catch a stolen controller key (`:451-462`). Certificates can be valid for up to 2 years, and several contracts have a 7-day upgrade timelock (`:274-275`).
- **Anchor.** It promises proof-of-existence timestamps with "minute-scale accuracy" (`:361-364`).
- **The future difficulty retarget.** It plans to feed leader timestamps into difficulty (`docs/PRISM_RETARGET_SPEC.md:43-47`). §5.3 explains why that plan needs to change.

### 1.3 Why a bad timestamp is permanent

The bridge imports every block it builds as finalized and "always best", and it never reorgs (`node/src/bridge.rs:1-16`, `:461-465`). Once a bad value is in `pallet_timestamp::Now`, the ratchet stops every later block from going below it. Only a hard fork or a genesis reset can undo it.

### 1.4 Worked example: the 10-year jump

Assume the devnet pace of ≈23 s per level and today's date, 2026-12-29.

1. A miner mines a proposer block stamped 2036-12-29. Nobody checks the stamp, so honest nodes relay the block and honest voters vote for it like any other proposer. Say it becomes the leader of level 5,000. A 25% attacker leads about one level in four, and a single win is enough.
2. The bridge computes `max(2036-12-29, prev + 3 s)`, which is 2036-12-29. Chain time jumps ten years.
3. Every later honest leader stamps about 2026, which is below `prev`, so each block gets `prev + 3 s`. Chain time now moves 3 s per level while real time moves ≈23 s, so the gap closes by ≈20 s per level. Closing ≈3.16 × 10⁸ s takes ≈15.8 million levels, about 11.5 years.

Once Vault and Keystone exist, this breaks things in both directions. Every timelock pending at the jump expires at once. A thief who holds a Vault multisig quorum could execute a queued large spend immediately, and a stolen Keystone controller key could finish a rotation without the 7-day public window.

Whether heirs could claim a living owner's Vault at once depends on an implementation detail of Vault. The spec has an explicit state machine: Active, then Lapsed (which is announced), then Claimable once the grace period passes. A watcher alerts on Lapsed, and any heartbeat during Lapsed restores Active (`docs/DAPP_CATALOG_SPEC.md:690-692`, `:1011-1012`, `:1026`). If grace is measured from the Lapsed transition, the jump would only lapse the vault. The 30-day grace would then run at 3 s per level, ≈230 real days, and the owner's next heartbeat would undo the lapse. Heirs could claim immediately only if Claimable were computed lazily from the last heartbeat. Vault should be specified the first way.

Every delay announced after the jump stretches about 7.7× (23 ÷ 3). A 48-hour delay would take ≈15 real days, and a 7-day timelock ≈54 days.

### 1.5 The second bug: the ratchet runs fast when levels are quick

Even with only honest miners, each level adds at least 3 s. If leaders are *mined* faster than one per 3 s, chain time pulls ahead of real time. At one level per second chain time runs at 3× real speed: after one real day the chain shows three days, and a "48 h" delay passes in 16 real hours. At ≈23 s per level this never triggers.

This corrects the design review's wording, "when levels confirm faster than one per 3 s". What matters is how often leaders are mined, not how often levels confirm, because the inputs are mining timestamps. After a confirmation stall, a backlog of levels whose leaders were mined 23 s apart confirms in a burst with timestamps still 23 s apart, and the ratchet does not fire. The fix is to set `MinimumPeriod` to 1 ms, whose only remaining job is to keep timestamps strictly increasing. Nothing else in the code reads `MinimumPeriod` or `SLOT_DURATION`; I grepped. The design review's citation `bridge.rs:239-240` is stale; the clamp is now at `node/src/bridge.rs:412-413`.

---

## 2. B3a: MAX_STEP

### 2.1 What it is

MAX_STEP is the furthest chain time may move forward in one level. The clamp becomes

`T_L = clamp(leader_ts, T_{L-1} + MinimumPeriod, T_{L-1} + MAX_STEP)`

where `T_L` is the timestamp of the Substrate block for level L. It is a pure function of the leader's header and the parent block's state. No local clock is involved, so every honest node computes the same value, which is what makes it safe as a consensus rule.

### 2.2 Worked example

Take an expected interval of 23 s, so MAX_STEP = 230 s. The previous block's chain time is 12:00:00 and real time is about 12:00:23.

1. The attacker's leader claims 2036. The clamp gives 12:03:50, so chain time is ≈207 s ahead of real time instead of ten years.
2. The next honest leader stamps about 12:00:46. That is below `T`, so the ratchet gives 12:03:53.
3. Each level, real time gains 23 s while chain time adds 3 s, so the 207 s lead shrinks by ≈20 s per level and is gone after ≈10 levels, about 4 minutes.
4. The damage is limited to this: a pending timelock could fire up to ≈3.5 minutes early, once.

### 2.3 What "expected level interval" means, and how to measure it

A new level appears whenever a proposer block extends the proposer tree, so the level interval is roughly one divided by the network's proposer-block rate. *Sortition* is the hash-based draw that decides a block's type. It makes a hash a proposer with probability `f_p / 2^256` (`primitives/prism/src/lib.rs:275-293`). Today `f_p = difficulty / (m+2)` and `difficulty = 2^256 >> shift`, so

interval ≈ 102 × 2^shift ÷ H, where H is the network's total hash rate.

**The devnet figure.** On 2026-12-28 the shift-20 recipe (`docs/IMPLEMENTATION_AB_FIXPLAN.md:18`; `scripts/devnet-acceptance.sh:17`) confirmed 113 levels in ≈44 minutes, ≈23 s per level. That ran on three localhost nodes, two of them mining (`scripts/devnet-acceptance.sh:4-6`; `docs/PHASE2_DECISIONS.md:66`). By the formula, it implies H ≈ 102 × 1,048,576 ÷ 23 ≈ 4.65 M hashes/s across the two miners. That is an inference, not a measurement. Note also that 23 s is confirmation throughput over one run. In steady state it equals the level-creation rate, but it was not measured directly.

**The shipped default is different.** The default chain spec uses `prismDifficultyShift = 24` (`node/src/chain_spec.rs:81`; `docs/ARCHITECTURE.md:721`), which is 16× harder. On the same machines that gives levels of ≈16 × 23 ≈ 370 s. With MAX_STEP = 240 s, almost every honest interval would be clipped, and chain time would run permanently at ≈240 ÷ 370 ≈ 0.65× real speed. So MAX_STEP must be set together with each chain spec's difficulty shift and expected hash rate.

**How to measure it.** Over a long run (at least ≈1,000 levels), take the timestamp of the last confirmed leader minus the first, divided by the number of levels minus one. Do not use the median gap between consecutive leaders. Level gaps are roughly exponentially distributed, and for that distribution the median gap is only ≈0.69× the mean, so it would understate the interval by about 30%.

**What moves it.** B4 barely changes the level pace at the same difficulty and hash rate. The proposer share goes from 1/102 (≈0.98%) to 1%, so intervals get ≈2% shorter. B4 mainly changes throughput and how fast voter chains grow. The pace does move if you retune difficulty to compensate, as the brief suggests (`docs/PHASE2_DECISIONS.md:101`). It moves again at E0's difficulty choice, and whenever real hash rate changes. B1 changes confirmation latency, not how often levels are created, because each voter block votes on every unvoted level (`client/prism-miner/src/lib.rs:107`). Because retargeting is off (`docs/PRISM_RETARGET_SPEC.md:3-8`), nothing holds the pace near any target on a real network. This is a dependency, not a conflict, but it means MAX_STEP is tied to B4's retune, E0 and the retarget.

**Do not reuse `prismTargetIntervalMs`.** Its default is 1,000 ms (`node/src/chain_spec.rs:26`, `:43-49`, `:82`; `primitives/prism/src/lib.rs:95`). It is the per-block target of the disabled retarget, and it counts all block types, not levels. A MAX_STEP of 10 × 1 s = 10 s would clip about 65% of honest intervals (e^(−10/23)). Chain time would then run permanently at ≤0.43× real speed, and a "48 h" delay would take at least 110 hours.

### 2.4 The menu of bounds

The table assumes an expected interval of 23 s, MinimumPeriod 3 s and a 25% attacker. "Outage" means no proposer blocks are mined for 2 hours. A confirmation stall does not count, because its leader timestamps carry no gap. Catch-up times come from the closed form, gap ÷ (MAX_STEP − interval), and my simulation agrees.

| Bound | Worst push per bad leader | Honest intervals clipped (≈e^(−multiple)) | Hash-rate drop it tolerates | Catch-up after a 2 h outage | With nothing else anchoring it, a 25% attacker makes the clock run… |
|---|---|---|---|---|---|
| none (today) | unlimited | 0 | any | instant | without limit |
| 2× (46 s) | +23 s | ≈13.5% | 2× | ≈313 levels ≈ 2 h | no runaway; the lead stays small |
| 5× (115 s) | +92 s | ≈0.7% | 5× | ≈78 levels ≈ 30 min | ≈1.35× real speed |
| **10× (230 s)** | **+207 s** | **≈0.005% (≈60 a year)** | **10×** | **≈35 levels ≈ 13 min** | **≈2.6× real speed** |
| 30× (690 s) | +11 min | ≈0 | 30× | ≈11 levels ≈ 4 min | ≈7.6× real speed |
| 60× (1,380 s) | +22.5 min | ≈0 | 60× | ≈5 levels ≈ 2 min | ≈15× real speed |
| 10 min absolute | +9.6 min | ≈0 | ≈26× | ≈12 levels ≈ 5 min | ≈6.6× real speed |

The last column is the average chain-time gain per level divided by the real-time gain, (β × MAX_STEP + (1 − β) × MinimumPeriod) ÷ interval. When that ratio is below 1, as it is for 2×, the attacker cannot make the clock run away at all: honest levels pull it back faster than the attacker pushes it.

**Clipping.** When a natural gap between honest levels is longer than MAX_STEP, the excess is lost for that level. It comes back at the next level, because the next honest leader stamps real time, so occasional clips do no harm. Clipping matters only when the *typical* interval exceeds MAX_STEP. That happens after a hash-rate drop larger than the multiple, and from then on chain time runs slow for as long as the drop lasts. For example, after a 20× drop the interval is ≈460 s, so chain time runs at 230 ÷ 460 = 0.5× real speed and a 48-hour delay takes ≈96 hours.

**Catch-up compresses delays.** While chain time catches up after an outage, it runs at up to MAX_STEP ÷ interval times real speed, 10× here. Time really did pass, so delays that were already pending *should* expire. But a delay announced during the catch-up gets compressed. After a 3-day outage, catch-up takes ≈1,250 levels, about 8 hours. A 48-hour Vault delay announced at the start of that window expires after ≈4.8 real hours (48 h ÷ 10), which removes about 90% of the theft-defence window, and it happens exactly when owners may not be watching. §5.2 proposes a "catching up" signal so dApps can refuse to start safety delays during this window.

### 2.5 Why MAX_STEP alone is not enough

MAX_STEP is measured from the chain's own previous time, so it cannot tell "ahead of real time" from "normal". The ratchet is also one-way: an honest leader can never pull an inflated clock back down, only refuse to add to it. Suppose a persistent attacker leads a quarter of the levels and always claims the maximum. It adds 230 s on each of its levels, while honest levels, once the clock is ahead, add only 3 s each. The average is 0.25 × 230 + 0.75 × 3 ≈ 60 s of chain time per 23 s of real time, about 2.6× real speed, indefinitely.

In general, drift has no limit whenever MAX_STEP > (interval − (1 − β) × MinimumPeriod) ÷ β, which at β = 25% is ≈83 s, about 3.6× the interval. In closed form, the expected lead after N levels is N × (β × MAX_STEP + (1 − β) × MinimumPeriod − interval). For 20,000 levels (≈5.3 real days) that is ≈8.5 days ahead, and my simulation gave ≈8.7 days. By then a 48-hour delay would pass in about 18–19 real hours. Something has to anchor the clock to real time. B3c does it through local clocks, and the lead cap in §3 is a deterministic backstop.

### 2.6 Is 10× the right multiple once B3c and the lead cap exist?

The fact-checker raised a fair point. While B3c works, no leader can claim more than ≈120 s past honest nodes' clocks, whatever MAX_STEP is. My simulation gives the same ≈75 s average lead under every deterministic rule. MAX_STEP's attack bound therefore matters only as a fallback when B3c fails. Its other effect, tolerance to hash-rate drops, matters all the time while retargeting is off. That argues for a looser value.

My simulations show that a looser MAX_STEP has its own costs, though.

- **It weakens the lead cap.** With MAX_STEP at 30× (690 s) and MAX_LEAD at 75 min (the minimum is 6 × 690 s ≈ 69 min), a 25% attacker with B3c failed got ≈80 minutes ahead on average and ≈2.5–3 hours at worst. A 33% attacker drifted without limit, ≈1–2 days ahead after ≈5 days. At 10×, the lead cap held up to about 40%. The reason is that each level in which the attacker holds a majority of the median window lets the anchor rise by up to MAX_STEP.
- **It compresses catch-up harder.** After a 3-day outage, catch-up at 30× takes ≈2.5 hours instead of ≈8, but a 48-hour delay announced at its start shrinks to ≈1.6 hours instead of ≈4.8.

There is also a practical point. A hash-rate drop of more than 10× on a fixed-difficulty Prism chain is an emergency in its own right: levels would arrive minutes apart and confirmations would take hours. Fixing it needs a difficulty change through A4's rules schedule, and the same release can retune MAX_STEP. My recommendation is to keep 10× and decide it alongside the retarget. If the retarget ships before E0, it holds the pace near target and 10× is clearly right. If mainnet launches on fixed difficulty, look at this again with real testnet hash-rate data.

### 2.7 How to store it

On a fixed-difficulty chain, storing MAX_STEP as milliseconds is in effect an absolute bound, which is what the table shows does not scale. So declare one per-network number, the **target level interval**, and derive the others from it: MAX_STEP = 10 × target level interval, and MAX_LEAD = 80 × target level interval (≈30 min at 23 s, which keeps it above 6 × MAX_STEP). Today this behaves the same as storing milliseconds. When the retarget ships, it can steer toward the same target level interval, so the bounds follow it automatically, and there is one number to set at E0. Each preset must set this value next to its `prismDifficultyShift`.

On where the values live, A4 already says to read runtime constants through a runtime API (a function the node calls into the on-chain runtime). Because the values differ per network, the cleanest form is a value set in each preset's genesis configuration, held in runtime storage and read by the bridge through a runtime API. Genesis storage is part of the genesis block's state root, so nodes that disagree on these values get different genesis hashes and cannot join the same network. That closes design-review item D-5 for these parameters without extra work. A runtime upgrade (`set_code`, the call that replaces the runtime code) or a governance call could retune them later.

If you put them in chain-spec `properties` instead, two extra steps are required. `prism_params_from_properties` silently falls back to compiled defaults, field by field, when a key is missing (`docs/IMPLEMENTATION_E_SPEC.md:157-161`), so the keys must go into the planned "every preset has every key" test. They must also be added to `consensus_params_hash` (`client/prism-network/src/lib.rs:29-48`).

---

## 3. B3b: median-time-past

### 3.1 What it is, with a worked example

Median-time-past (MTP) is the middle value of the last N timestamps after sorting them; with N = 11 it is the 6th value. A median ignores outliers: to move it far, you must control more than half the window.

Suppose the last 11 leaders stamped, in seconds, 0, 23, 46, 69, 92, 115, 138, 161, 184, 207 and 230. The median is 115. If an attacker's next leader claims ten years from now, the window becomes 23 … 230 plus the huge value, and the median is 138. It moved 23 s, exactly as if the leader had been honest. If the attacker claims 0 instead, the median stays at 115, so it pauses for one level and then resumes. A minority of liars can shift the median by only a position or two in the sorted list.

With honest leaders, the median trails the newest timestamp by about (N − 1) ÷ 2 intervals, ≈5 × 23 s ≈ 115 s here. In Bitcoin, with 10-minute blocks, the lag is about an hour.

### 3.2 How Bitcoin uses it (verified)

Bitcoin uses the median in two separate ways. As a validity rule, a block whose timestamp is at or below the MTP of the previous 11 blocks is rejected as `"time-too-old"`. I checked this in Bitcoin Core's source: `validation.cpp` compares `block.GetBlockTime() <= pindexPrev->GetMedianTimePast()`, and `chain.h` sets `nMedianTimeSpan = 11`.

As the clock for time-locks, BIP 113 checks time-locks against the MTP rather than against the including block's own timestamp. BIP 113 explains that block timestamps gave miners "a perverse incentive … to lie about the time of their blocks", and it notes that time-based locks therefore take "approximately an hour longer to confirm". It was deployed as a *soft fork*, meaning a rule tightening that old nodes still accept, together with BIP 68 and BIP 112. Bitcoin's only upper bound is based on the local clock: a block more than 2 hours ahead of the node's clock is rejected (§4).

### 3.3 The rule you accepted has no effect in Argonaut

The brief says MTP "stops a single leader dragging time backwards or pinning it". In Argonaut the forward ratchet already does that. Chain time can never go backwards, and a leader that claims an old time only holds the clock still for its own level; the next honest leader restores it.

Adding "and also at least the median of the last 11 chain timestamps" changes nothing, because that median is the 6th-most-recent block time, which is always below `prev + MinimumPeriod`, so the extra bound never binds. A median over *raw* leader timestamps can bind when the clock is behind, which would speed up catch-up. But if that median has no upper cap, any 6 of 11 colluding leaders could jump the clock arbitrarily far, so I do not recommend it.

So the B3b rule as written would cost code and state and do nothing. The median is still valuable in the forward direction, as below. Because that is a different rule, with a new parameter, it needs your approval rather than being treated as a clarification of what you accepted.

### 3.4 The options

**(i) Keep the literal lower bound.** It is cheap, and it has no effect in the bridge. Its only use would be cleaning the retarget's input, and §5.3 argues the retarget should use B3's output instead. I do not recommend spending consensus code on it.

**(ii) Use the median as the anchor of a lead cap (my proposal, needs your approval).** The rule is:

```
s_L = min(leader_ts_L, T_{L-1} + MAX_STEP)        // cap this leader's claim; store s_L
M   = median(s_{L-11} … s_{L-1})                  // previous 11 stored claims
T_L = max(T_{L-1} + MinimumPeriod, min(s_L, M + MAX_LEAD))
```

In words, it uses the current leader's timestamp as today's bridge does, but never lets chain time get more than MAX_LEAD ahead of what most recent leaders said. In honest operation `M + MAX_LEAD` never binds, and the rule behaves exactly like today's bridge plus MAX_STEP.

The median must be taken over the stored claims `s`, not over chain time `T`. A median over `T` does nothing at all. The median of T is T_{L−6}, and under attack T_{L−1} − T_{L−6} is only about 5 levels × ≈60 s ≈ 5 minutes, far below 30 minutes, so the cap never binds. In simulation that variant drifted ≈8.7 days ahead after ≈5 days, the same as having no cap. (My earlier draft gave "≈17 hours" for this variant. I cannot reproduce that, and it was wrong.)

MAX_LEAD has to be at least about 6 × MAX_STEP (≈23 min at 10×). During catch-up the median trails the newest claim by about 6 levels, each up to MAX_STEP, so a smaller MAX_LEAD slows catch-up. In simulation, a 10-minute MAX_LEAD stretched catch-up after a 2-hour outage from ≈13 to ≈29 minutes, while 30 minutes left it unchanged. The cost of (ii) is one more consensus parameter, an 11-entry window that must be stored (§3.7), and the two weaknesses in §3.5.

**(iii) Use the median as the clock itself, BIP 113 style.** Chain time would simply be the median, which is the most robust choice against individual leaders. It has three drawbacks. First, it backdates. Chain time lags by about 2 minutes (≈−119 s in honest simulation), so a document anchored at 12:00 would be stamped about 11:58, claiming it existed before it really did. That is the wrong direction for Anchor. Second, it catches up slowly: combined with MAX_STEP, the median can advance at most about MAX_STEP ÷ 6 per level, so a 2-hour outage takes ≈3 hours to recover from at 10×. Third, at MAX_STEP of about 6× or less it falls behind real time steadily, even in normal honest operation. Its normal lag of ≈5 intervals is then close to or above MAX_STEP, so honest claims get capped. In simulation it was ≈1 hour behind after ≈5 days at 6×, and ≈22 hours behind at 5×. I do not recommend (iii).

**(iv) No median at all.** This is the simplest option and adds no parameter or stored window. B3c then becomes the only thing holding chain time to real time. If B3c ever fails, a 25% attacker makes chain time run ≈2.6× fast without limit (§2.5). Choosing (iv) is reasonable if you are confident in B3c and in operators' clocks. It also turns NTP from a hygiene requirement into a hard security requirement.

### 3.5 What the lead cap can and cannot do

The table summarises my simulations. The model is described under "About the numbers" at the end. The "worst" figures are sample maxima: they vary from run to run and grow with run length, so read them as ranges.

| Attacker share | B3c working (any rule) | B3c failed, MAX_STEP only | B3c failed, plus lead cap (MAX_LEAD 30 min) |
|---|---|---|---|
| 0% | ≈0 | ≈0 | ≈0 (worst ≈8 s) |
| 25% | ≈75 s ahead on average, ≈2 min worst | runs ≈2.6× fast; ≈8.5 days ahead after ≈5 days | ≈28 min ahead on average, ≈50–55 min worst |
| 33% | ≈85 s average, ≈2 min worst | runs ≈3.4× fast | ≈33–36 min average, ≈2 h worst |
| 40% | ≈95 s average, ≈2 min worst | runs faster still | no limit: ≈10–17 h ahead after ≈5 days, still growing |
| 45% | ≈100 s average, ≈2 min worst | runs faster still | no limit: ≈4 days ahead after ≈5 days |

In plain terms, the lead cap keeps a 25% attacker within about half an hour to an hour, and a 33% attacker within about 2 hours. It stops working at about 40% of leaders, because the attacker then holds a majority of the window often enough to keep ratcheting the anchor upward. Prism's safety model tolerates attackers up to nearly 50%, so above roughly a third of leaders B3c, and therefore NTP, is what actually holds chain time to real time. These are sample results from one simple model, not proven bounds.

"B3c fails" is less exotic than it sounds. Plain NTP is unauthenticated, so an attacker who can spoof time to many honest miners, or operators who simply do not sync their clocks, would let far-future proposers win honest votes. A software bug, or operators turning the check off, would have the same effect.

**The lead cap creates a new way to slow the clock.** Suppose leaders stamp very old times and hold 6 of the 11 window slots. They pin the median low, and the cap then holds chain time to MinimumPeriod per level, honest levels included, until they lose the majority. B3c cannot stop this, because B3c rejects only future stamps. Today's ratchet already has a milder version: a low-stamping leader holds the clock still for its own level, which in my model gave a worst lag of ≈4–6 minutes. The lead cap amplifies it. In my model the worst lag was ≈6.5–7.5 minutes at 25%, ≈12–16 minutes at 33% and ≈27–35 minutes at 45%. The average stays small (≈−11 s at 25%).

I tried the obvious fix, flooring each stored claim at the previous median. It removes the amplification but badly weakens the push protection: at 25% the worst lead rose to ≈2.3–2.5 hours, and at 33% drift had no limit. The anchor cannot tell "honest claims are far below chain time because chain time was pushed up" from "attacker claims are far below chain time to pin it". Both look like low claims. My recommendation is to accept the slowing effect knowingly. A slow clock is the safe direction for security delays such as Vault's theft defence and Keystone's rotation window, which get longer, not shorter. It is the wrong direction for Anchor (§5.2), and it should be on the list for the independent math review (B2b) and for adversarial testnet runs.

### 3.6 Window size: 5, 11 or 21

"Captured" below means the attacker holds a majority of one window, in the same independence model.

| Window | Lag of the median | Share of levels with a captured window, β = 25% | β = 33% | β = 40% | Minimum MAX_LEAD at MAX_STEP 230 s |
|---|---|---|---|---|---|
| 5 | ≈46 s | ≈10% | ≈20% | ≈32% | ≈11.5 min |
| **11** | **≈115 s** | **≈3.4%** | **≈12%** | **≈25%** | **≈23 min** |
| 21 | ≈230 s | ≈0.6% | ≈5% | ≈17% | ≈42 min |

Read these as fractions of levels, not as the chance that something rare happens. At ≈3,750 levels a day (one per 23 s), 3.4% means roughly 130 levels a day spent with the window captured at β = 25%, and about 440 a day at 33%. These levels come in clusters, and they are routine, not rare. A captured window lets the anchor rise by at most MAX_STEP per captured level, because the stored claims are capped. A bigger window resists capture better but needs a looser lead cap. 11 is a reasonable middle and is Bitcoin's proven choice.

A window counted in levels changes its time span when the pace changes. At 5 s per level, 11 levels is 55 s; at 60 s per level it is 11 minutes. For comparison, Kaspa, at about 10 blocks per second, samples its median window by time: 27 samples 10 s apart, ≈4.5 minutes. Our 11 levels at 23 s is ≈4.2 minutes, which is similar. Revisit the window if testnet cadence turns out very different.

### 3.7 Where the window lives

The 11 stored claims must be deterministic and must survive restarts and pruning. Confirmed leaders' blocks are pruned from the Prism database (`client/prism-chain/src/lib.rs:1118-1151`), so the bridge cannot re-read old leader headers from there. This means no new field in the Prism `SuperHeader`, but it does change something on the Substrate side, in one of two ways.

The first way is a small runtime pallet that keeps the ring buffer of claims. `pallet_timestamp`'s inherent carries only `now`, so the raw leader claim has to reach the runtime through a new or extended inherent, with the runtime either doing the clamp itself or exposing the window to the bridge through a runtime API. The second way is to put each stored claim into the Substrate header's `LeaderDigest` (`node/src/bridge.rs:76-80`). A *digest* is a small typed item in a Substrate block header, and Substrate keeps headers. This changes the digest encoding and therefore every derived block hash.

Either way changes derived block hashes, which is fine before E0. I prefer the runtime pallet. It keeps the rule in one place that upgrades with the runtime, which is what A4 wants, and it can also publish the "catching up" signal proposed in §5.2.

---

## 4. B3c: the future-drift rule

### 4.1 What "gossip" means in this code

Prism blocks travel over two protocols (`client/prism-network/src/lib.rs:1-11`). `/prism/blocks/1` is a flood or gossip channel: every block a node accepts is pushed to every connected peer (`client/prism-network/src/wire.rs:395-400`, `:502-510`). `/prism/sync/1` is request and response. Nodes use it to fetch missing parents or referenced blocks (`:409-427`, `:451-466`), and a 30-second resync timer uses it to backfill from peers' *frontiers*, meaning their newest blocks (`:563-614`, `:702`, `:752-756`).

Blocks reference each other in a DAG (a directed acyclic graph: a web of references with no loops). A block that arrives before something it references is an *orphan*; it waits in a side buffer until the missing block arrives. A *seen-cache* is a list of recently processed hashes, used to skip duplicates.

Every route ends in `handle_announcement` (`client/prism-network/src/lib.rs:228-269`): gossip notifications (`wire.rs:726-729`), fetch responses (`:463-465`), backfill (`:682-695`, which inserts without re-gossiping) and self-mined blocks (`:742-745`). That function drops duplicates through the seen-cache and runs `validate_block`. Only if validation succeeds does it add the hash to the seen-cache (`lib.rs:245-255`), insert the block into the DAG and return the block for re-gossip. A validation failure sets `invalid`, and the worker then penalises the sender with `REP_INVALID_BLOCK` (`wire.rs:47`, `:490-493`). B3c is a check added inside this pipeline. That makes it an acceptance and relay policy: it decides whether *this node* accepts and forwards the block *now*.

### 4.2 Why it must never be a block-validity rule

A validity rule must give the same answer on every node at every moment, or nodes disagree about the chain. "Is this block more than 120 s ahead of *my* clock?" depends on the node's clock and on *when* it asks. For example, say node A's clock is correct and node B's is 3 minutes slow, and a proposer P is stamped real time + 90 s. A sees it 90 s ahead and accepts it; B sees it 270 s ahead and rejects it.

If that rejection were permanent and P became the leader, B would be stuck in three ways:
- Every voter block that votes for P depends on P, so on B each one would wait forever as an orphan (`client/prism-chain/src/lib.rs:563-569`, `:675-683`). B's view of those voter chains would freeze.
- B could never build that level's ledger, because a missing block body is a hard stop (`client/prism-ledger/src/lib.rs:211-226`).
- The bridge never reorgs, so B's only way back would be a manual purge and resync.

Validity would also depend on timing: a block "invalid" at 12:00 would be fine at 12:05.

Two projects show the right and wrong way to handle this, both verified. Bitcoin Core gives too-new blocks their own result code, `BLOCK_TIME_FUTURE`, with the comment "block timestamp was > 2 hours in the future (or our clock is bad)", and net processing deliberately does not punish the peer for it. Nervos CKB got it wrong: advisory GHSA-r9rv-9mh8-pxf4 says CKB marked such blocks invalid and banned the peer, at a 15 s tolerance, and version 0.33.1 fixed that.

### 4.3 Dropped forever, or held and re-checked?

Where the check sits in the existing code decides what happens to a too-early block.

1. **Inside `validate_block`.** The block comes back `invalid`, the sender is penalised (the CKB bug), and the deterministic validator now depends on the clock. This is wrong.
2. **After the seen-cache insert.** The hash stays in the 50,000-entry seen-cache (`client/prism-network/src/lib.rs:112-171`), so later deliveries are silently ignored. In effect the block is dropped forever, and the orphan freeze from §4.2 follows. This is also wrong.
3. **Between validation and the seen-cache insert, returning "not invalid".** The existing machinery fetches the block again by itself. The 30 s resync seeds requests from peers' frontiers and from orphans' missing references, filtered by whether the block is in the DAG, not by the seen-cache (`client/prism-network/src/wire.rs:583-601`). A peer that returns the block counts as having delivered it, so it does not land on the per-peer "couldn't serve this" list (`:655-668`). There is a second, more aggressive path, though. Every arriving orphan whose missing references include the deferred proposer P triggers an immediate `GetBlocks` for P from the sending peer (`wire.rs:512-514`, via `start_fetch`). That path is de-duplicated only by the set of fetches already in flight (`:411-416`). So under option 3, a deferred proposer that many voter chains vote on is requested again roughly once per arriving voter block. That is wasted bandwidth, plus up to ≈30 s of extra delay before acceptance.
4. **An explicit hold buffer.** The block is accepted the moment it becomes acceptable.

My recommendation is option 4, with option 3's resync as the automatic fallback. Keep a small buffer of deferred proposer blocks keyed by timestamp: roughly 1,024 entries, accepting blocks up to 1 hour ahead and evicting the furthest-future first. A short timer re-processes each entry once local time reaches its timestamp minus 120 s, and the block is then gossiped normally. Blocks beyond the horizon, or evicted, are dropped without being remembered, so the resync can still bring them back. Two more rules apply to held blocks. The missing-reference fetch path must skip any hash already in the hold buffer, so orphans that vote for a held proposer do not trigger repeated fetches. Deferred blocks are neither relayed (stopping their spread is the point) nor counted against the sender. Finally, pass `now` into `handle_announcement` so tests can control time.

The buffer matters more in a DAG than in Bitcoin's single chain. An attacker can stamp proposers right at the tolerance edge, so honest nodes whose clocks differ slightly split on them. Honest voter blocks then depend on a block that some nodes have deferred. Under B1 (A), stage-1 confirmation needs every one of the 100 voter chains to carry a vote on the level buried k blocks deep, so one stalled chain delays confirmation. With the buffer, the stall lasts only as long as the clock difference, which is milliseconds with NTP. Memory is not a concern: deferral applies only to proposers (≈1% of blocks), and every deferred block needs a full proof of work.

**Apply it to proposer blocks only.** Only leader timestamps reach chain time. Voter and transaction block timestamps feed nothing while the retarget is off, and the retarget spec uses only leader timestamps. Deferring an honest voter block would orphan its whole voter chain on the deferring node, a pure loss. Revisit this if a future retarget ever reads non-leader timestamps.

### 4.4 The alternatives to 120 s

**No rule.** Far-future proposers would spread freely and could win honest votes. Chain time would then be limited only by MAX_STEP and, if you approve it, the lead cap. Without the lead cap, a 25% attacker makes it run ≈2.6× fast indefinitely.

**30 s.** This matches the limit `pallet_timestamp` hard-codes in its inherent check, and it would hold an attacker's lead to about 30 s. It requires every operator to keep their clock well within 30 s. NTP does that easily, but laptops that sleep, virtual machines that get paused, and unsynced machines would sometimes defer honest blocks.

**120 s (recommended).** An attacker can lead real time by about 2 minutes, which is ≈0.07% of a 48-hour delay and consistent with Anchor's "minute-scale" promise. It tolerates honest clocks that are off by up to about 2 minutes. It is close to Kaspa's 132 s tolerance (verified). B3c is about clock error, not cadence, so unlike MAX_STEP it is right to express it in absolute seconds. It does not need retuning when the level pace changes.

**10 minutes.** This is very forgiving of bad clocks. But it is looser than MAX_STEP at the devnet cadence (230 s), so MAX_STEP becomes the effective per-level limit, and the attacker's sustained lead grows to about 10 minutes. That is still fine for multi-day delays, but it makes Anchor timestamps worse.

**Bitcoin's 2 hours.** Two hours is 12 blocks for Bitcoin but ≈313 levels here. A 2-hour lead is 4% of a 48-hour delay and makes Anchor timestamps hours off. Bitcoin's old "network-adjusted time" (a node's clock nudged by the median of its peers' reported clocks) was removed from consensus code. I verified in the Bitcoin Core 27.0 release notes (PR #28956) that it was replaced by the node's own unadjusted clock, because it carried "the implicit security assumption of requiring an honest majority of outbound peers". The warning when a node's clock differs from its peers' by 70 minutes or more was kept. Argonaut should not adopt network-adjusted time. An attacker who surrounds a node with its own peers (an "eclipse attack") could shift that node's clock. Argonaut should copy the warning idea.

### 4.5 Clock requirements, warnings and configuration

NTP (Network Time Protocol) is the standard way computers keep their clocks in sync over the internet. According to the NTP project's own summary by its author, David Mills, and to general references, it usually keeps clocks within tens of milliseconds over the public internet. I checked this only in those secondary-level sources. A 120 s tolerance is therefore a very wide margin for any machine that actually syncs.

For the operator runbook I would require a running time-sync service, set a target offset under 1 s, and raise an alert above 10 s. Where available, operators should prefer authenticated time (Network Time Security, RFC 8915, verified), because plain NTP is unauthenticated. They should watch for machines that sleep, virtual machines that are paused or migrated, and devices without a battery-backed clock. Any of these can come back with the wrong time.

The node should run a clock-health check. Honest blocks always arrive *after* they were mined. If the median of (arrival time − proposer timestamp) over recent proposers is clearly negative, the local clock is slow; if it is very large, the clock may be fast. The node should log a loud warning, as Bitcoin does, including at startup once a few proposers have arrived. It should never use the estimate to adjust time.

It must also never refuse to mine because of this check. Under an attack, chain time can legitimately sit tens of minutes ahead of real time, and a refuse-to-mine rule would then stop honest, correctly clocked miners, turning a timestamp attack into a liveness attack. Do not base the warning on the best block's timestamp either. That is a leader's mining time, which trails the wall clock by the confirmation latency (≈19 minutes under today's split, `docs/PHASE2_DECISIONS.md:96`).

The tolerance should be a fixed shipped default. If operators tuned it individually, nodes with different tolerances would behave like nodes whose clocks are skewed by the difference, which is exactly the edge-of-tolerance split described in §4.3. Keep a command-line override for emergencies only, and document it as such.

Who bears the cost of a bad clock:
- A **slow node** defers honest blocks and briefly lags behind; the hold buffer keeps this short.
- A **fast node** accepts blocks that other nodes defer.
- A **fast miner** has its proposers deferred by everyone else, so it loses leader races and, under A2, rewards. That is a healthy incentive.
- A **slow miner** does no harm, because its timestamps are simply clamped.

### 4.6 With MAX_STEP in place, is B3c still needed?

Yes, because the two bound different things. MAX_STEP is measured from the chain's own previous time. It limits how far each bad leader can push the clock, but repeated pushes add up (§2.5). B3c is the only part of B3 tied to real time. Every bad leader can claim at most ≈120 s past honest nodes' clocks, so a lead cannot build up: in simulation it was ≈75–100 s on average and ≈2 minutes at worst, for any attacker share below one half. B3c also stops far-future proposers before they can become leaders. Honest nodes never take them into their DAG, so honest voters never vote for them, and they lose to honest proposers at the same level.

With the lead cap, B3c is the primary defence and the lead cap is the backstop for attackers up to about a third of leaders. Without the lead cap, B3c is the only defence, and NTP becomes a hard security requirement.

---

## 5. How B3 fits with your other choices

### 5.1 D2 (hybrid clock)

D2 needs chain time to be monotonic, free of large jumps, and not running fast or slow for long. B3 gives this, with these error sizes:

- **Normal operation:** seconds, up to about 2 minutes.
- **B3c failed, minority attacker:** with the lead cap, about half an hour to an hour at 25% and about 2 hours at 33%.
- **Low-pinning attack:** a few minutes behind (§3.5).

Against 24 h, 48 h, 7-day, 30-day, 90-day and 2-year delays, that is about 0.1% normally and a few percent under a minority attack.

Two cases are much worse, and neither is an attack. A delay that starts while chain time is catching up after a long outage can lose most of its length: after a 3-day outage, 48 hours becomes ≈4.8 hours at 10× (§2.4). And if hash rate falls by more than 10× while retargeting is off, chain time runs slow for as long as the drop lasts, at 0.5× real speed after a 20× drop. Delays then take longer than advertised, which is safe for theft defences but means heartbeats, expiries and grace periods all arrive late.

Chain time is the leader's *mining* time, and a block is built when its level *confirms*. So when a contract executes, `block_timestamp()` trails the wall clock by the confirmation latency: ≈19 minutes under today's split (`docs/PHASE2_DECISIONS.md:96`), and B1's deeper stage-1 path lengthens the worst case. Intervals between two chain times are unaffected, but anything comparing chain time with a wallet's clock must allow for the lag. Keystone's off-chain `verify(…, now)` is one example (`docs/DAPP_CATALOG_SPEC.md:466-468`). The catalog's own clock-skew drill already expects drift of "minutes" (`:915-916`).

There is also a D2 follow-up, not a conflict. The E2 governance constants use `7 * DAYS` (`docs/IMPLEMENTATION_E_SPEC.md:242-243`), and `DAYS` is derived from the template's 6-second `MILLISECS_PER_BLOCK` (`runtime/src/lib.rs:118-122`). That is 100,800 blocks: ≈26.8 days at ≈23 s per level, and over a year at shift-24 cadence. As far as I know from general FRAME knowledge, not checked against stable2412, the standard FRAME governance pallets count in blocks. These constants need re-expressing under D2. Storage epochs stay in blocks and do not depend on B3.

### 5.2 Amending the dApp catalog's P-6, and a "catching up" signal

The design review's D-4 fix includes "Amend the dApp catalog's P-6" (`docs/DESIGN_REVIEW_2026-09_SPEC.md:166`). I suggest wording along these lines:

> **P-6 (amended).** Chain time (`block_timestamp()`) is the mining time of the level's confirmed leader, passed through the B3 rules. It never goes backwards. In normal operation it is within about two minutes of real time, and when read during execution it trails the wall clock by the confirmation latency (currently minutes). Under attack or clock failure it can run ahead by up to about MAX_LEAD, or fall a few minutes behind. After a network outage it is behind by up to the outage length, and it catches up at up to MAX_STEP ÷ level interval times real speed. Apps must not rely on accuracy better than a few minutes. Apps that start a safety delay (Vault `large_delay`, Keystone `ROTATE_DELAY`, upgrade timelocks) must refuse to start it, or must lengthen it, while the runtime's catching-up signal is set.

The catching-up signal would be exposed by the runtime pallet from §3.7. It is the median of the last 11 raw (uncapped) leader claims minus chain time T, flagged when it is above a threshold such as 10 minutes. Using the median means a single lying leader cannot trigger it, and while B3c works a minority cannot either. ink! contracts would read it through a chain extension, ink!'s mechanism for calling into the runtime.

Anchor needs its own caveat. In normal operation an Anchor timestamp is honest in the useful direction: the leader was mined after the transaction block it references, so "existed no later than T" is true. But during catch-up after an outage, chain time is behind real time by up to the outage length. A document anchored in the ≈13 minutes after a 2-hour outage could be stamped up to ≈2 hours *earlier* than it really existed. The low-pinning attack in §3.5 backdates by a few minutes in the same way. Anchor's "minute-scale accuracy" promise (`docs/DAPP_CATALOG_SPEC.md:361-364`) should note both cases, and Anchor could record the catching-up flag next to each anchor.

### 5.3 The future retarget must use B3's output

The retarget spec plans to feed difficulty with raw leader timestamps that are clamped only from below, `max(ts, median(previous 11 leader timestamps))` (`docs/PRISM_RETARGET_SPEC.md:43-47`), with no upper cap. Leaders that stamp future times would make each epoch look longer than it was, and so ease difficulty, by up to the spec's ±4× clamp per epoch.

The epochs are also short: 20 levels by default (`:31-34`), ≈7.7 minutes at 23 s. So even a B3c-bounded push of +120 s on an epoch's last leader makes that epoch look ≈26% longer. This is the same family of abuse as Bitcoin's "timewarp" bug. I verified through BIP 54 (Consensus Cleanup) and Bitcoin Optech that a majority attacker can exploit timestamps at difficulty-period boundaries to drive difficulty down. BIP 54 proposes limiting the first block's timestamp relative to the previous period's last block.

B3 should define the single canonical leader-time sequence. I recommend chain time T_L, the same values users see. The retarget should use that sequence and never raw header timestamps. Its epochs should be long enough that a ≈2-minute error at either end is a small fraction; for example, ≥500 levels (≈3 hours at 23 s) keeps it near 1%. That figure is my estimate. This is a note for the retarget work, not a decision you need to make now.

### 5.4 A4 (rules schedule)

B3a and the lead cap are consensus rules for deriving blocks, so changing them changes the derived block hash. After E0, a change such as retuning MAX_STEP once the testnet pace is known needs either an A4 schedule entry or a runtime upgrade.

I recommend that `MinimumPeriod`, the target level interval and the derived MAX_STEP and MAX_LEAD be runtime values read by the bridge through a runtime API at the parent block (§2.7). That is exactly A4's mechanism. The bridge's compile-time copy of `SLOT_DURATION / 2` (`node/src/bridge.rs:38-46`) is the duplication design-review item D-7 names, and B3 should not add a second one. The whole clamp could live in the runtime, so the rule itself upgrades with the runtime.

B3c is local node policy. It needs no schedule entry and can change in any node release, but it should keep the fixed default from §4.5.

B3 needs no new Prism header field. The median window does need either a small runtime pallet and inherent, or an extra field in the Substrate `LeaderDigest` (§3.7). Either changes derived block hashes, which is fine before E0. B ships before A, which is fine because resets are free until E0. Write the clamp as a pure function with explicit parameters so A4 can wrap it later.

### 5.5 A1 (private mining)

There is no protocol conflict. The timestamp is in the header either way, and B3's rules do not care who gets paid. The incentive in §4.5 also survives: a fast-clock miner's proposers are deferred and lose leader rewards whether or not the payout address is hidden.

There is an operational cost, though. With a plain payout address, anyone watching the network can see immediately which address keeps producing edge-of-tolerance or wrong-year timestamps. They can then warn or contact a misconfigured pool, and the clock-health monitoring in §4.5 can name it. With a 32-byte payout commitment, the miner's identity stays hidden until it claims the reward (`docs/PHASE2_DECISIONS.md:23`, `:28`). Identification is then delayed, and impossible if the miner never claims. Weigh this in A1, but it should not decide A1 by itself.

### 5.6 Conflicts

None of your choices conflicts with B3.
- **A2 and A3:** emission must stay per level, not per unit of chain time. Otherwise leaders would gain from pushing the clock forward.
- **B1:** it changes confirmation latency, not pace.
- **B4:** it changes pace by only ≈2% at the same difficulty. Its planned difficulty retune does move the interval, so MAX_STEP has to be re-set with it (§2.3).
- **C1 and C2:** they do not touch timestamps.
- **D3:** light apps trust their node's timestamps along with everything else.

---

## 6. Recommendations and what you need to decide

1. **B3a: keep MAX_STEP at 10 × the expected level interval.** Declare a per-network *target level interval* and derive MAX_STEP from it. Store it as a genesis-configured runtime value read through a runtime API. Set it next to `prismDifficultyShift` in every preset: ≈23 s, so MAX_STEP ≈ 230–240 s, for the shift-20 devnet recipe, and ≈370 s for the default shift-24 spec on the same hardware. Measure the interval as span ÷ count over a long run, and re-measure on the multi-machine testnet and at E0. Look at the multiple again if mainnet will launch without a retarget.

2. **B3b: your decision is needed.** The median lower bound you accepted has no effect here. I propose replacing it with the median-anchored lead cap (option (ii) in §3.4). Take the median over the last 11 stored, capped claims, never over chain time. Set MAX_LEAD = 80 × target level interval (≈30 minutes at the devnet cadence, always at least 6 × MAX_STEP). Accept knowingly that it holds only up to about a third of leaders, and that it lets low-stamping attackers slow the clock by several minutes. The alternative is option (iv), no median, which makes B3c and NTP the only real-time anchor.

3. **B3c: 120 s, applied to proposer blocks only.** Implement it in `handle_announcement`, after `validate_block` and before the seen-cache insert, and never inside `validate_block`. Do not penalise the sending peer. A too-far-ahead block goes into a bounded hold buffer with a 1-hour horizon and is accepted once it comes within tolerance. While it is held, the missing-reference fetch path skips it, and the existing 30 s resync is the fallback. Ship 120 s as a fixed default, with an emergency-only override. Add a clock-health warning that warns but never stops mining, and make NTP a written operator requirement (offset under 1 s, alert above 10 s, authenticated time where available). This can be changed later without a fork.

4. **In the same reset, set `MinimumPeriod` to 1 ms,** decoupled from `SLOT_DURATION`, on both the runtime and bridge sides. Read it through the runtime API instead of duplicating it.

5. **Carry these forward into other documents.** Amend P-6 and add the catching-up signal (§5.2). Specify that Vault measures its grace period from the Lapsed transition (§1.4). Add Anchor's backdating caveat (§5.2). Record in the retarget spec that the retarget must use B3's chain time, with longer epochs (§5.3). Re-express the E2 governance constants under D2 (§5.1). Add the low-pinning effect and the lead cap's ≈40% limit to the math review's list (B2b).

**About the numbers.** The "simulated" figures come from my own small model, not from the codebase or a measurement. The model assumes:
- level arrivals at random, memoryless times averaging one per 23 s (a Poisson process, so gaps are exponentially distributed);
- each leader independently adversarial with probability β;
- attackers who always claim the maximum, or the minimum in the low-pinning case;
- MinimumPeriod 3 s and MAX_STEP 230 s unless stated, and runs of 20,000 levels (≈5.3 days) over several random seeds.

Means are stable across runs; worst cases are sample maxima that vary and grow with run length. Real attackers can do better than independence suggests, for example by withholding blocks, so treat the probabilities and limits as approximate (≈). With MinimumPeriod at 1 ms the results barely change. The low-pinning lags get slightly larger, because the clock then advances by almost nothing during a captured window.

## External facts: verified and not verified

**Verified** (in my research, and independently re-checked by the fact-checker against primary sources):
- **Bitcoin Core source:** `"time-too-old"` against the 11-block MTP, and `"time-too-new"` / `BLOCK_TIME_FUTURE` against `NodeClock::now()` plus 2 hours, with no peer punishment for it.
- **BIP 113:** its motivation, the "approximately an hour" lag, and deployment together with BIP 68 and 112.
- **Bitcoin Core 27.0 (PR #28956):** network-adjusted time removed from consensus, and the ≥70-minute warning kept.
- **CKB advisory GHSA-r9rv-9mh8-pxf4:** invalid-marking and peer banning at a 15 s tolerance, fixed in 0.33.1.
- **Kaspa:** the 132 s tolerance and the 27-sample, 10-second median window. Its future check runs in header-in-isolation validation and is not stored as invalid.
- **pallet_timestamp (stable2412):** its asserts and the hard-coded 30 s `MAX_TIMESTAMP_DRIFT_MILLIS` in `check_inherent`.
- **The Prism paper:** no timestamp rule, and a synchronous round-based model.
- **RFC 8915 (NTS).**
- **Timewarp and BIP 54:** the timewarp bug lets a majority attacker lower difficulty through period-boundary timestamps, and BIP 54 proposes limits on those timestamps. Checked this pass via the BIP text and Bitcoin Optech.

**Not verified:**
- NTP's typical accuracy beyond the NTP project's summary and general references.
- How Kaspa's relay re-processes a deferred block later.
- Bitcoin's test-suite behaviour for future blocks, seen only through PR mirrors.
- The real adversarial leader fraction under Prism.
- The units of FRAME's governance pallets in stable2412.
- BIP 54's activation status.

## Sources

- [Bitcoin Core validation.cpp](https://raw.githubusercontent.com/bitcoin/bitcoin/master/src/validation.cpp), [chain.h](https://raw.githubusercontent.com/bitcoin/bitcoin/master/src/chain.h), [net_processing.cpp](https://raw.githubusercontent.com/bitcoin/bitcoin/master/src/net_processing.cpp), [consensus/validation.h](https://raw.githubusercontent.com/bitcoin/bitcoin/master/src/consensus/validation.h)
- [BIP 113](https://raw.githubusercontent.com/bitcoin/bips/master/bip-0113.mediawiki), [bitcoin.org BIP 113](https://bitcoin.org/bip/113/)
- [BIP 54: Consensus Cleanup](https://bips.dev/54), [Bitcoin Optech: consensus cleanup soft fork](https://bitcoinops.org/en/topics/consensus-cleanup-soft-fork/)
- [Bitcoin Core 27.0 release notes](https://bitcoincore.org/en/releases/27.0), [PR #28956](https://mirror.b10c.me/bitcoin-bitcoin/28956/), [PR #17872](https://mirror.b10c.me/bitcoin-bitcoin/17872/), [PR #22120](https://mirror.b10c.me/bitcoin-bitcoin/22120/)
- [CKB GHSA-r9rv-9mh8-pxf4 (OSV)](https://osv.dev/vulnerability/GHSA-r9rv-9mh8-pxf4), [GitLab advisory](https://advisories.gitlab.com/cargo/ckb/GHSA-r9rv-9mh8-pxf4/)
- [rusty-kaspa constants.rs](https://raw.githubusercontent.com/kaspanet/rusty-kaspa/master/consensus/core/src/config/constants.rs), [pre_ghostdag_validation.rs](https://raw.githubusercontent.com/kaspanet/rusty-kaspa/master/consensus/src/pipeline/header_processor/pre_ghostdag_validation.rs), [header processor.rs](https://raw.githubusercontent.com/kaspanet/rusty-kaspa/master/consensus/src/pipeline/header_processor/processor.rs)
- [pallet_timestamp (stable2412)](https://raw.githubusercontent.com/paritytech/polkadot-sdk/stable2412/substrate/frame/timestamp/src/lib.rs)
- [Network Time Protocol (Wikipedia)](https://en.wikipedia.org/wiki/Network_Time_Protocol), [Mills, NTP executive summary](https://www.eecis.udel.edu/~mills//exec.html), [RFC 8915](https://rfc-editor.org/rfc/rfc8915.html)
- [Bitcoin Wiki: Block timestamp](https://en.bitcoin.it/wiki/Block_timestamp)
