# Phase 2 cross-decision conflict check
> **Phase 2 deep analysis, written 2026-12-29** against commit `083c0c5` on `integration/batch-2026-12`. Produced by a research pass, an adversarial fact-check against the code and primary sources, and a revision pass. Figures marked ≈ are estimates and say what they are derived from. Decisions themselves are recorded in [`../PHASE2_DECISIONS.md`](../PHASE2_DECISIONS.md).

This check compares the owner's 2026-12-29 choices against the five deep analyses in this folder ([A1](./A1_PAYOUT_COMMITMENT.md), [B3](./B3_TIMESTAMP_BOUNDS.md), [C1](./C1_KEY_ROTATION.md), [C2](./C2_SIGNED_MESSAGE_FORMAT.md), [D1a](./D1A_STORAGE_TRANSFORM.md)), the decision brief, the design review, the E spec and the code.

## Summary

I checked your full set of Phase 2 choices against the four fact-checked analyses, the decision brief, the design review, the E spec and the code at 083c0c5. Everything was read-only. The only computations were throwaway scripts in the scratchpad. I found 6 hard conflicts and 12 soft interactions.

The hard conflicts are:

1. **Fees and the E spec.** A2's "fees to the transaction-block miner" contradicts the E spec's fee plan. Paying 100% of fees to the miner, together with E1's planned congestion pricing, also lets any miner raise everyone's fees for free.
2. **Voter-block rewards are not yet deterministic.** As worded, A2's voter-block reward reads each node's own view of the voter chains. Proposer blocks never reference voter blocks, the stage-2 backstop fires while one chain is silent, and voter-block pruning ignores crediting. Any of these can give two nodes different reward lists, and because the bridge finalizes immediately and never reorgs, that is a permanent split.
3. **B3b does nothing as accepted.** The median-time-past lower bound has no effect in Argonaut. You need to choose again: the median-anchored lead cap, or no median rule at all.
4. **D2's delays depend on B3c.** D2's chain-time safety delays, including C1's rotation cancel window, Vault and Keystone, are only safe if B3c is adopted or the lead cap is approved. Even then, catch-up after an outage compresses them, so a minimum confirmed-level count should apply to every safety delay.
5. **The C1 and C2 write-ups disagree.** They contradict each other on three points:
   - domain tags in the blake3 hash versus a version-2 Falcon host function that takes a context;
   - pinning fn-dsa 0.2.0 versus upgrading to 0.4.0;
   - which key `settle` checks after a rotation.
6. **Confirmation lag versus storage and payment-channel windows.** Once B1 and B4 land, confirmation takes about 125–165 levels. That is already longer than the payment-channel settle grace of 100 blocks, and it eats most of the storage proof window. A tighter ε later would make storage proof deadlines impossible for honest providers. Because Packet B lands long before Packet D, storage runs in between would see honest providers slashed.

The most important soft finding corrects a premise behind B1 and B4. The brief says stage-2 carries typical confirmations. The code says stage-2 is vacuous (confirms nothing) below about 400-deep votes at m = 100 (client/prism-ledger/src/confirmation.rs:89-100). So under B1(A), stage-1 is the normal path.

- **Typical confirmation time.** Each level then takes about 125 levels: the slowest of 100 voter chains, each growing 0.49 blocks per level under B4. That is about 48 minutes at the localhost devnet pace.
- **The k figure itself.** The brief's k of 35–45 matches Nakamoto's approximate formula, which gives k = 42 by my calculation. The exact formula (Grunspan and Pérez-Marco, verified on arXiv) needs k ≈ 58, which means about 164 levels.

The other soft findings:

- At saturation, B4 puts about 9% of levels over the runtime's per-block size and weight caps.
- The difficulty retarget is an unlisted dependency of A3, B2a, B3a, D2 and E0. Its one-epoch activation lag no longer works with the new confirmation lag.
- Voter blocks carry no level, which A4's activation check, any B4 retune and the retarget all need. Decide how every block gets a checkable level in Packet A, while header changes are still free.
- Because the spec version is signed, each runtime upgrade drops about one confirmation lag's worth of transactions already in flight.
- Stock FRAME pallets count blocks, so D2 needs an explicit rule for them. The E2 constants built from `DAYS` come out about 4× too long.
- There are sequencing points in the B → A → C → D order, plus coordination among C1, D1a and D1b, E0 economics, D3 caveats and a list of E spec edits.

What to decide, and when:

- **Before Packet B:**
  - B3b, and B3c;
  - re-deriving the storage and channel windows from the confirmation lag measured in levels;
  - raising the K_PRUNE defaults of 6 (docker-compose.yml:64, scripts/devnet-acceptance.sh:25);
  - treating ε = 1e-6 explicitly as a devnet value;
  - giving the math reviewer the k derivation.
- **Before Packet A:**
  - the fee destination;
  - the deterministic voter-credit rule;
  - how every block gets a checkable level;
  - the payout type.
- **Before Packet C:** the three C1/C2 contradictions and the spec-version question.
- **By E0:** the D1a on-chain follow-ups, ε and k, the retarget, and the deposit and reward sizing.

**External facts.** I verified the Grunspan and Pérez-Marco double-spend formula, P(z) = I_{4pq}(z, ½), and that Nakamoto's figures understate the attacker's chance (arXiv 1702.02867, https://arxiv.org/abs/1702.02867v3). I computed the k values and the slowest-chain latency myself, with a numeric calculation and a Monte Carlo run. That my calculation reproduces the paper's 24 blocks at β = 0.3, ε = 1e-3 is a check on the method, not a source. Two facts are general knowledge I did not re-check: that EIP-1559 burns its base fee for this reason, and whether stable2412's FRAME pallets accept a custom block-number provider. All throughput, weight and latency figures marked ≈ are estimates, derived as stated in each item.

## Does the payout commitment ("private mining") conflict with the other choices?

No. Choosing the 32-byte payout commitment, A1 option 2, does not conflict with any other choice in your message. Nothing you chose has to be dropped or changed to make it work. It does come with one condition, one approval I need from you before Packet A starts, and several costs your other choices make larger.

**The condition: the commitment must bind your account, not a key.** That means `blake3(label || network_id || payout_account || salt)`. Your C1 choice already points that way, because rewards then follow the account through any key rotation. If it bound a public key and needed a claim signed by that key, a rotation between mining and claiming would strand the reward. Use C2's separate network_id rather than the raw genesis hash, so a deliberate future fork can change it.

**The approval: where the label comes from.** The commitment needs a domain label. C2's registry module, which holds every label plus a test that they are unique, would normally arrive in Packet C, but Packet A ships first. Under option 2, Packet A would need to create that small module, or the label convention gets fixed before C2 standardises it. That is a small change to the plan. Under option 1 the question doesn't arise.

**Costs your other choices increase.** None of these is a conflict:

- **A2 and fees.** Because A2 pays fees to the transaction-block miner, fees have to be escrowed as well as the subsidy. Each fee must be attributed to the transaction block whose copy actually executed. If you resolve the fee conflict (item 1) by burning the congestion-scaled part of the fee, the escrow shrinks to tips plus subsidy.
- **A2 and B4 together set the volume.** They make about 100 escrow entries per level and about 5 claims a second. f_p sets entries per level at roughly 1 ÷ f_p.
- **A3.** Each escrow entry must record its amount at credit time, so a later change to RewardPerLevel can't reprice unclaimed rewards.
- **The voter-credit determinism problem (item 2).** It applies to both A1 options, but it is sharper under option 2. Escrow entries are keyed by (level, index), so the order of credits must be canonical on every node.
- **D2 and B3, through expiry.** The claim-expiry window is a user-facing deadline, so under D2 it runs on chain time and depends on B3. Size the expiry sweep for catch-up after an outage: about 10 levels' worth of entries in one block, or keep a cursor.
- **Unsigned claims.** Claims would be unsigned transactions inside ledgered transaction blocks. That has to be squared with review item R-6's precondition that no replayable unsigned path exists from ledger transactions (docs/DESIGN_REVIEW_2026-09_SPEC.md:130). A claim is replay-safe because it deletes its escrow entry, but write that down and test it. The guard against a smuggled second reward inherent (A1 analysis §5.1) applies under both options.
- **B1 and payout timing.** B1's safety numbers assume no party exceeds β = 25% of hash power. Hidden payouts remove the public signal that shows one entity approaching that line. With stage-1 as the normal path (item 7), getting paid also takes about two confirmation lags, one to confirm and one for the claim. That is roughly 1.5–2 hours at devnet pace, against about 50–60 minutes for a plain payout.
- **B3c.** Node operators can't name a miner that keeps producing bad timestamps until it claims.
- **D3.** A wallet that asks someone else's node which commitments are its own reveals them to that node.
- **E0.** Packet A grows (escrow pallet, fee attribution, wallet scanning, salt custody) and sits in front of E0.

**Post-quantum.** Both options are equally post-quantum, so that question doesn't separate them. My recommendation is unchanged: choose option 1, as a tagged `Payout::Account(AccountId)` so a commitment variant can be added later through A4. Record the committed payout as a future item.

## Items

### 1. Hard conflict: A2 (fees go to the transaction-block miner); IMPLEMENTATION_E_SPEC E1 / E2.4 / E.10 fee and reward plan

Under your A2 choice, every transaction fee goes to the miner of the transaction block that carried it. The committed E spec says something different in three places. E1 keeps fees burning and says not to build a custom fee splitter before a treasury exists (docs/IMPLEMENTATION_E_SPEC.md:209-211). E2.4 sends 80% to the treasury and burns 20% (:250-252). E.10 says block rewards are decided later, in an 'Implementation F', and not in E at all (:391-394). Packet A lands before E0, so the E spec is wrong the moment it ships.

There is also an economic problem with the combination. E1 plans congestion pricing (TargetedFeeAdjustment, :206): a multiplier that raises everyone's fee when blocks are full. If 100% of the fee goes to the transaction-block miner, a miner can fill its own transaction blocks with its own transactions and pay the fees to itself. That pushes up block fullness, and so the fee everyone else pays, at no cost to the miner. It also adds permanent chain history for free. The standard defence is to burn, or send to a treasury, the part of the fee the multiplier scales. That is why Ethereum burns its base fee (general knowledge, not re-verified here).

There is a secondary effect. Once fees go to whoever includes a transaction, miners have a reason to ignore the 8-queue split (client/prism-miner/src/lib.rs:42-46) and copy the highest-fee pending transactions into their own blocks. The ledger deduplicates within a level (client/prism-ledger/src/lib.rs:278-286), so nothing executes twice. But the copies take up transaction-block space and cut into the unique throughput behind B4's ≈18 tx/s estimate.

**What to do.** Before Packet A starts, decide where fees go and rewrite the E spec to match. My suggestion is to burn the part of the fee the congestion multiplier scales (base, length and weight). Pay the transaction-block miner the tip, plus a fixed share if you want a stronger reason to include transactions. At E2.4 the burned part can be redirected to the treasury.

Credit a fee only to the transaction block whose copy actually executed, meaning the first copy in ledger order. Update E1's 'fees keep burning', E2.4's 80/20 rule, and E.0 rule 2 and E.10 ('rewards are Implementation F'). Before quoting B4 throughput, measure duplication on the multi-machine testnet with miners that chase fees. If you choose A1 option 2, this decision also sets how much has to be escrowed.

### 2. Hard conflict: A2 (reward each voter block on the main voter chain); B1 option A (stage-1 rule, stage-2 kept as backstop); k_prune / pruning

The bridge depends on every honest node building a byte-identical Substrate block for each confirmed level. A peer's block is adopted only if its hash matches, and each node finalizes its own block immediately, with no way to reorg (node/src/bridge.rs:446-463). A2's reward inherent becomes part of that block. (An inherent is data the block builder inserts itself, rather than a user transaction.) So the list of blocks it pays must be identical everywhere.

For the leader and the transaction blocks this is easy, because both follow from the confirmed leader and its references. For voter blocks it is not. Proposer blocks reference only transaction blocks and other proposers, never voter blocks (primitives/prism/src/lib.rs:216-228). So 'which voter blocks are on the main voter chain' can only be read from each node's own view of 100 voter chains. Two cases break it.

(a) The stage-2 backstop. The ledger tries stage-2 first (client/prism-ledger/src/lib.rs:197-200). At m = 100, stage-2 only fires once votes are about 400 deep (confirmation.rs:89-100). In practice that happens when one voter chain has been silent or censored for hours. At that moment the silent chain's newest blocks are shallow and can differ between nodes. A node that confirms a moment earlier or later sees a different set, credits a different list, gets a different block hash, and the split is permanent.

(b) Pruning. Voter blocks are pruned purely by depth behind their chain tip, whether or not the level they voted for has been credited yet (client/prism-chain/src/lib.rs:1084-1118, run at node/src/bridge.rs:340-344). Startup only enforces k_prune ≥ k_deep (node/src/chain_spec.rs:205-210). Under B1(A), a level confirms when its slowest chain's vote is k deep. By then the fastest chains' vote-casting blocks are far deeper. With k_prune near k, a pruning node has already deleted their headers and payouts. It must then either halt (rule R-5) or diverge from archive nodes.

B1(A) itself helps. When stage-1 fires, every chain's vote is k deep, so those vote-casting blocks are as stable as the leader.

**What to do.** In Packet A, define the voter credit set using only data that is stable on every node, and test it. One rule that works is to credit voter blocks only at levels confirmed with every chain's vote k deep. At such a level, on each chain, credit every main-chain voter block not yet credited, up to and including the block that cast that level's vote. This also picks up the blocks of any level that was confirmed through stage-2.

Persist each voter block's payout and vote range in an index that pruning doesn't delete until the block is credited. Alternatively, raise the k_prune floor well above k and enforce it. Decide what a voter block with an empty vote list earns. Fix a canonical order of credits: leader, then transaction blocks in ledger order, then voter blocks by chain index.

The alternative design is to add voter-block references to proposer content in the same Packet A reset. That costs ≈1.6 KB per proposer at ≈49 voter blocks per level × 32 B. Either way, add a determinism test: two nodes with different arrival orders and one silent voter chain must build identical blocks.

### 3. Hard conflict: B3b (median-time-past lower bound over the last 11 leaders)

The rule you accepted has no effect in Argonaut. The brief says median-time-past (the middle of the last 11 timestamps) 'stops a single leader dragging time backwards or pinning it' (docs/PHASE2_DECISIONS.md:91). The bridge already does that, more strongly. Chain time is `max(leader_ts, prev + MinimumPeriod)` (node/src/bridge.rs:412-413), so it can never go backwards, and a lying leader can hold it still only for its own level.

A median of the last 11 chain timestamps is always below `prev + MinimumPeriod`, so as a lower bound it never binds. You would pay for the code and stored state and get nothing.

The median is useful in the other direction, as the anchor of a lead cap. In that rule, chain time may never run more than MAX_LEAD ahead of the median of the last 11 leaders' stored, capped claims. The C1 analysis's ≈2.5–3× compression figure assumed the literal rule, which leaves no real-time anchor except B3c.

**What to do.** Re-decide B3b before Packet B. Option (ii), which I recommend, is the median-anchored lead cap with MAX_LEAD = 80 × the target level interval. That is ≈30 min at devnet pace, and it must always be at least 6 × MAX_STEP. Take the median over the stored, capped claims, never over chain time. Accept knowingly that it holds only up to about a third of leaders, and that it lets low-stamping attackers slow the clock by several minutes.

Option (iv) is no median at all, which leaves B3c as the only real-time anchor. Whichever you pick, add the lead cap's ≈40% limit and the slowing effect to the B2b math review's list.

### 4. Hard conflict: D2 (user-facing delays in bounded chain time); B3c (undecided); B3b; C1 (delayed rotation)

Under D2, every user-facing safety delay runs on chain time: C1's rotation cancel window, Vault's 48-hour large_delay, Keystone's 7-day ROTATE_DELAY and the upgrade timelocks. Chain time is tied to real time only by B3c, or partly by the lead cap from B3b option (ii).

With MAX_STEP alone, a thief who also leads about 25% of levels makes chain time run ≈2.6× fast with no limit (B3 analysis §2.5). A '7-day' cancel window would then pass in ≈2.7 real days, and C1's analysis reaches the same ≈2.5–3× figure. With the lead cap but no B3c, the error is bounded: ≈30–55 min at 25%, ≈2 h at 33%, and unbounded at about 40% and above. With B3c working, the error is about 2 minutes.

One effect remains whatever you choose for B3. After a long outage, chain time catches up at up to 10× real speed (MAX_STEP ÷ level interval). A 48-hour delay announced at the start of that catch-up passes in ≈4.8 real hours (B3 §2.4). So as things stand, D2 together with an undecided B3c makes the theft-defence delays unsafe.

**What to do.** Decide B3c before Packet B closes, and before any C1 work. Adopt it at 120 s as recommended: proposer blocks only, held rather than dropped, never a validity rule, with a clock-health warning. Adopt the lead cap as the backstop.

Then take C1's idea of a minimum confirmed-level count and apply it to every D2 safety delay: C1 rotation, Vault, Keystone and upgrade timelocks. A delay should count as elapsed only once both the chain-time duration and about 50% of the expected number of levels have passed. Express that floor relative to B3's per-network target level interval, so it follows retunes. Never derive it from `DAYS`, which assumes 6-second blocks (runtime/src/lib.rs:118-122).

Amend D2's wording to say safety delays use both measures. Add the 'catching up' signal that dApps check before starting a safety delay (B3 §5.2). If you decline B3c, the level floor becomes mandatory.

### 5. Hard conflict: C1 (key rotation); C2 (signed-message format); W-4

The C1 and C2 analyses give opposite recommendations on three design points inside Packet C. Both can't be built.

(1) Domain separation. C1 §4.4 recommends putting domain tags inside the blake3 digest and leaving the version-1 verify host function as it is. That function hard-codes the empty fn-dsa context (primitives/falcon/src/lib.rs:155-165). C2 §3.2 and §7 recommend per-type fn-dsa contexts through a new #[version(2)] host function. A host function is native code in the node binary, and it must be frozen forever after E0. Your C2 wording, 'use fn-dsa DomainContext for off-chain objects', implies the version-2 route, because vouchers are verified on-chain in `settle`.

(2) The fn-dsa version. C1 says pin all five fn-dsa crates exactly at 0.2.0 and build releases with --locked. C2 leans towards upgrading to 0.4.0 before generating golden vectors. 0.4.0 changed how the signed message is hashed, so 0.2.0 signatures won't verify, and its signing-key encoding grew from 1,281 to 1,345 bytes, which changes the keystore format. Whichever version is in place at E0 becomes 'scheme 0' in history forever. Under E rule 9 (docs/IMPLEMENTATION_E_SPEC.md:61-71), real value then waits for final FIPS 206, which C1 estimates at ≈2028.

(3) Vouchers after a rotation. C1 §3.5 recommends that `settle` verify against the payer's current key, with delayed rotation and providers settling before the rotation executes. C2 §5.1 leans towards recording the payer's key epoch when the channel opens and verifying against that key. That keeps a leaked key usable on channels opened before the rotation until they expire. It also needs the old key bytes to stay in chain state, and today they don't.

The two analyses agree on the bootstrap rule: C1's creation-key helper already includes C2's permanent key epoch.

**What to do.** Before Packet C starts, pick one answer on each point.

For (1), make the label inside the blake3 digest mandatory, since it is scheme-independent. Add the version-2 context host function only if you want separation that the signer itself enforces, for hardware signers and to stop blind signing. Before E0 it is free, so 'both' is a reasonable choice.

For (2), decide the version first, then pin exactly that version everywhere. Only upgrade to 0.4.0 if it builds for no_std and wasm, which I didn't verify. Generate the golden vectors last.

For (3), I recommend C1's current-key rule, given delayed rotation. Add a settler rule: settle before the rotation's execution time, minus at least one confirmation lag, which is about an hour under B1 and B4.

Also use C2's separate network_id, not the raw genesis hash, in rotation proofs and in any payout commitment.

### 6. Hard conflict: B1 option A (k ≈ 35–45 or more); B4 (49% voter share over 100 chains); B2a (ε = 1e-6, may tighten at E0); D2 (storage epochs stay in block counts); existing storage and payment-channel constants

A Substrate block number advances only when its level confirms, so any transaction executes about one confirmation lag after it is submitted. Here the lag is the number of levels created while confirmation catches up.

Under B1 and B4, each voter chain grows by about 0.49 blocks per level (0.0049 ÷ 0.01). Stage-1 needs every one of the 100 chains to bury its vote k deep. My Monte Carlo of the slowest of 100 chains gives:
- ≈125 levels at k = 42 (Nakamoto's formula for ε/m = 1e-8);
- ≈164 levels at k = 58 (the exact formula);
- ≈217 levels at k = 81 (exact, for ε = 1e-9).
In levels, this lag hardly changes with hash rate.

Two existing windows don't fit.

(a) The storage proof window. The provider daemon reads the beacon that is stored at the epoch boundary (client/storage-provider/src/responder.rs:132; pallets/storage-proofs/src/lib.rs:186-204). A proof is accepted only during epoch e or e+1 (lib.rs:229-233), so it must execute within ≈199 blocks of the boundary. The margin left is ≈74 levels at k = 42 and ≈35 at k = 58, which is only about 2 standard deviations of the slowest-chain spread. That means some honest providers would miss proofs and be slashed. At k = 81 the margin is negative, so meeting the deadline is impossible.

(b) The payment-channel settle grace, SETTLE_GRACE_BLOCKS = 100 (pallets/payment-channels/src/parameters.rs:8; lib.rs:249-266). This is now shorter than the lag. A payer can time `finalize_close` to land exactly at `close_at`, while the payee's settle, sent in reaction to the close event, lands ≈125 or more blocks later. The grace no longer protects the payee. The activation window (ACTIVATION_TIMEOUT_EPOCHS = 2) is also tighter, though still positive.

Packet B lands long before Packet D, where D2's re-derivation is planned. Any storage live run in between would show honest providers missing proofs.

**What to do.** Retune these windows when Packet B lands, not in Packet D. Size them as multiples of the confirmation lag in levels. That lag can be computed from genesis parameters, roughly (k+1)·m·f_p/f_v plus a slowest-chain term, rather than measured.

For example, set the epoch length to at least 2–3 × the lag and SettleGrace to at least 3 × the lag. Have the settler settle before expiry, which S-6's periodic settle already intends. Add a genesis or startup check that fails if any reaction window is shorter than the lag. Recompute all of these whenever k, ε or the split changes, at E0 especially.

D2's 're-derive from measured cadence' still applies, but only to what these windows mean in wall-clock terms.

### 7. Soft interaction: B1 option A; B2a (ε = 1e-6); B2b (math review); B4

You accepted B1 and B4 on the brief's premise that 'Stage-2 remains the fast path, so typical latency comes from stage-2, not from k' (docs/PHASE2_DECISIONS.md:63, 101, 175). The code says otherwise. At m = 100, stage-2's margin is vacuous below about 400-deep votes, so it is 'not faster than stage-1 in the common case' (client/prism-ledger/src/confirmation.rs:89-100; lib.rs:173-177). Under B1(A), stage-1 is the normal path for every level.

At the devnet's ≈23 s per level (one localhost run, not representative), a level takes ≈125 levels to confirm, ≈48 min, at k = 42. At k = 58 it takes ≈164 levels, ≈63 min. Wall-clock latency scales as (k+1)·m ÷ (f_v × total block rate) and does not depend on f_p. So B4's cut of the voter share from ≈98% to 49% alone doubles it.

The brief's k of 35–45 matches Nakamoto's approximate formula: my calculation gives k = 42 for ε/m = 1e-8 at β = 0.25, and it reproduces the paper's 24 blocks at β = 0.3, ε = 1e-3. The exact double-spend formula of Grunspan and Pérez-Marco, P(z) = I_{4pq}(z, 1/2) (verified on arXiv), needs k ≈ 58. Tightening ε to 1e-9 needs k ≈ 58 by Nakamoto's formula and ≈81 by the exact one.

So B2a's real latency cost works through k, not through stage-2. Each ε failure is also a permanent split, because the bridge never reorgs (confirmation.rs: 'permanent-split probability'). At ≈1.5 million levels a year, 1e-6 per level allows ≈1.5 expected splits a year against a 25% attacker. The code itself advises ε of 1e-9 or tighter for real value.

The knock-on effects:
- The ε budget has to be split between stage-1 and stage-2.
- k_prune must be at least k, and the code comment suggests 10× k (client/prism-chain/src/lib.rs:1046-1049). docker-compose.yml:64 and scripts/devnet-acceptance.sh:25 still default to 6 and will be rejected at startup.
- C1's devnet rotation delay of 2 hours was sized against a 27–35 minute slow path, so it is only about 2× the real lag.
- block_timestamp() trails the wall clock by about an hour, not 'minutes'.
- Every out-of-order nonce retry (R-6 scenario a) now costs a full lag.

**What to do.** Re-confirm B1 and B4 with the corrected numbers. If about an hour is too slow, the levers are a larger voter share (latency ∝ 1/f_v), B1's option B (which needs review), or accepting the latency for now. Correct the brief's statements about stage-2.

Record ε = 1e-6 as a devnet and early-testnet value to be re-decided at E0. Budget its split between stage-1 and stage-2. Ask the B2b reviewer to cover the stage-1 k derivation as well, Nakamoto versus exact, not only `lower_bound_from_depths`.

In Packet B, raise the K_PRUNE defaults and make the startup check enforce a sensible multiple of k. Rescale C1's devnet delay to at least 4× the measured slowest-chain lag. Update the P-6 wording in the dApp catalog.

### 8. Soft interaction: B4 (f_t = 50%); A2 (fees to the transaction-block miner); runtime block limits (E1)

One Substrate block is built per confirmed level, so all of a level's transaction blocks share one block's limits. Under B4 a level carries on average f_t/f_p ≈ 50 transaction blocks, roughly geometrically distributed, of up to 32 KiB each (primitives/prism/src/lib.rs:436). Nothing caps a proposer's tx_refs (:220).

The normal dispatch class allows 75% of 5 MiB ≈ 3.75 MiB and 75% of 2 s of weight (runtime/src/lib.rs:124-147). That is about 120 full transaction blocks, or ≈5,000–5,500 registry transfers. The transfer count assumes ≈270 µs of weight each, my estimate from the stock weights; E1's real weights may be higher. Either way the cap is ≈2.4× the mean.

At saturation, about e^-2.4 ≈ 9% of levels would exceed it. The overflow transactions fail to push and are skipped identically on every node (node/src/bridge.rs:439-440), so there is no fork. But they go back into mining and execute about one more confirmation lag later, roughly an extra hour. Under A2 they earn the miner no fee. E1's congestion multiplier, which targets 25% fullness, will also jitter with this per-level variance.

**What to do.** In Packet B, alongside B4, size the per-block length and weight caps for the tail of a level, not the mean. About 5–6× the mean is reasonable, since a level spans ≈23 s of Prism time. Alternatively, cap tx_refs per proposer. Re-check against E1's benchmarked weights, and tune the fee multiplier's target with per-level variance in mind.

### 9. Soft interaction: A4 (header version, rules schedule); A1 (header layout); A3 (RewardPerLevel); B3a (MAX_STEP = 10×); B4 (retune on testnet); B2a; E0

The difficulty retarget is not one of your decisions. It stays switched off, and its spec is PROPOSED, not implemented (docs/PRISM_RETARGET_SPEC.md:3-8). Several of your choices still lean on it.

- **B3a.** The B3 analysis endorses 10× only if a retarget ships before E0.
- **A3.** Emission per level on fixed difficulty means yearly issuance follows hash rate.
- **B2a.** Expected splits per year at a fixed per-level ε grow with levels per year.
- **D2 and E0.** D2's block-count storage constants, and E0's vesting if it is block-based, change wall-clock speed with hash rate.

The retarget spec's own design also no longer fits. It makes epoch e+2's difficulty a function of epoch e's leaders, 'computable the moment level (e+1)·E − 1 confirms', with E = 20 levels (:31-40). Under B1 and B4, a proposer at level (e+2)·E is mined while only about level (e+2)·E − 125 is confirmed. Nodes would have to validate blocks whose difficulty they can't yet compute. The activation lag must exceed the confirmation lag in levels.

There is a second gap. Voter blocks carry no level (primitives/prism/src/lib.rs:203-228), so nobody can say which epoch's difficulty applies to them. That is the same gap that makes A4's activation check work only at DAG acceptance (A1 analysis §6). Any B4 split change after E0 hits it too, because sortition validity would depend on the rules version.

**What to do.** In Packet A, while header changes are still free, decide how every block gets a level that can be checked. The options are:
- an explicit level or epoch field in the header;
- having voter blocks reveal their proposer parent, ≈+260 B each;
- a stateful check at DAG insertion.
One mechanism then serves A4 activation, B4 retunes and the retarget.

Decide before E0 whether the retarget ships. If it doesn't, document what fixed difficulty means for issuance, vesting, the meaning of MAX_STEP and the storage constants. Amend the retarget spec so its activation lag is at least the confirmation lag in levels plus a margin, with longer epochs as B3 §5.3 suggests. Make it use B3's chain time, not raw timestamps. Keep A3's emission per level, never per unit of chain time.

### 10. Soft interaction: C2 (keep spec_version inside the signed data); A4 (constants read via a runtime API, changed by runtime upgrade); B1 and B4 confirmation lag; E2 (set_code by referendum)

Every signature already covers the runtime's spec_version, through CheckSpecVersion (runtime/src/lib.rs:372), and C2 recommends keeping it. In ordinary Substrate, a runtime upgrade invalidates roughly one block's worth of in-flight transactions.

Here, transactions mined into Prism transaction blocks execute only when their level confirms, about an hour later under B1 and B4. A transaction signed for the old spec_version that executes after the upgrade fails its signature check and is skipped. So every `set_code` drops about one confirmation lag's worth of traffic, ≈50–65k transactions at B4's ≈18 tx/s if the network is saturated. Users find out only when the lag ends.

Under A4, changing a runtime constant is a runtime upgrade. E1's fee retunes and E2's referenda are runtime upgrades too. So this happens on every upgrade.

**What to do.** Decide in Packet C, as part of C2.

One option is to keep spec_version in the signed data. Then always schedule upgrades with an enactment level announced in advance, have wallets re-sign and resubmit automatically, and document the drop in the E5 runbook.

The other is to sign transaction_version only, which E5's release policy bumps only for format-breaking changes. That trades away some protection against a call changing meaning under an upgrade.

### 11. Soft interaction: Implementation order B → A → C → D; genesis resets until E0

Nothing in the order is blocked, but six points need handling.

(1) B3 runtime values. B3's MinimumPeriod (1 ms), target level interval, MAX_STEP and MAX_LEAD should be runtime values read through a runtime API. That is A4's mechanism, and Packet B ships before Packet A. If instead they go into chain-spec properties, together with B4's f_t/f_p/f_v, each new key must go into consensus_params_hash. That hash covers only m, shift, target interval, k, β and ε today (client/prism-network/src/lib.rs:28-47), and its label would need bumping. Each key must also go into the E spec's 'every preset has every key' test (:157-161). The bridge's compiled copy of MinimumPeriod (node/src/bridge.rs:38-46) must not be duplicated again.

(2) A1 option 2 needs C2's domain registry module in Packet A.

(3) The storage and channel windows need retuning when Packet B lands (item 6).

(4) Packet C must reserve D1a's storage-secret slot in keystore v3.

(5) C2's fn-dsa version must be settled before Packet C's golden vectors.

(6) The 'one packet, one reset' framing in the brief (docs/PHASE2_DECISIONS.md:7, 14, 147, 179) is off for Packet D. With D1a deferred, its reset comes only from D-8's constants and any DealParams fields you add.

Every reset before E0 is free, so multiple resets are fine.

**What to do.** In Packet B, build the small runtime-API read for B3's parameters, pulling that piece of A4 forward. Or, if they go in chain-spec properties, extend consensus_params_hash and the every-preset test. Write the timestamp clamp as a pure function with explicit parameters so A4 can wrap it later.

In Packet C, reserve the keystore slot and fix the fn-dsa version first. Correct the brief's Packet D lines. Approve the domain-registry move only if you pick A1 option 2.

### 12. Soft interaction: D2 (user-facing delays in chain time); E0 (pallet-vesting); E2 (governance constants); E3 (proxy, multisig, recovery)

D2 says user-facing delays use bounded chain timestamps. The stock FRAME pallets the E spec plans count blocks. E0 adds pallet-vesting. E2 uses scheduler, referenda, conviction-voting, collective and treasury, with a spend period of `7 * DAYS` (docs/IMPLEMENTATION_E_SPEC.md:241-243). E3 adds proxy and multisig, and optionally recovery.

`DAYS` comes from the template's 6-second MILLISECS_PER_BLOCK (runtime/src/lib.rs:118-122), so `7 * DAYS` = 100,800 blocks. That is ≈26.8 days at ≈23 s per level. A referendum's enactment delay is a security delay: it is the window to react to a malicious upgrade. Multi-year vesting in blocks would also speed up and slow down with hash rate while difficulty is fixed.

I did not verify which stable2412 pallets accept a custom block-number provider. Supplying one derived from chain time would be the clean way to apply D2 to them.

**What to do.** Extend D2 with an explicit rule for stock FRAME pallets. Either give them a chain-time-derived block-number provider where the pallet supports it, or set their block counts from the target level interval through constants that a runtime upgrade can retune. Security-relevant periods such as enactment, confirmation and proxy announcement should also get the level floor from item 4.

Replace every `DAYS`-based constant in the E spec, and decide whether E0 vesting schedules are timestamp- or block-based.

### 13. Soft interaction: C1 (key rotation, keystore v3); D1a (deferred keyed transform, K_deal); D1b (client-run repair)

When D1a lands, each deal's key K_deal must survive key rotation. If it were derived from the Falcon signing key, rotating that key and retiring the old keystore would make every older deal's shards impossible to decode, which is permanent data loss. Deriving it from signatures doesn't work anyway, because fn-dsa signing is randomized (wallet/signer-core/src/lib.rs:95).

Client-run repair (D1b) needs the client's K_deal, so the same rule is what keeps repair possible after a rotation. Packet C ships before Packet D. If keystore v3 has no slot for a storage secret that never rotates, D1a will force a keystore v4 and a second backup ceremony for every user.

There is also a limit. Rotating because a keystore leaked saves funds and control of deals, but not the stored data, if the storage secret was in that keystore.

**What to do.** In Packet C, reserve a storage-master-secret slot in keystore v3, in both signer-core and signer-wasm. Make C1's rotation flow copy that secret into the new keystore, and never delete the old keystore automatically. Write into the D1a and D1b notes that K_deal, or the storage secret, is independent of the signing key and survives rotation. Document that a leaked storage secret means re-uploading the data.

### 14. Soft interaction: D1a (deferred); D1b (client-run repair); Implementation D milestones D4 and D5; E0

Deferring D1a conflicts with nothing. The transform is client-only and needs no genesis reset. But some of its follow-ups are on-chain and have a deadline.

- **The salt has nowhere to live.** Nobody stores the manifest today, so with the recommended key design a lost manifest would mean lost data. Durable recovery needs a per-deal salt field in DealParams.
- **Long-lived v1 deals.** A duration cap, or a higher minimum price (pallets/storage-deals/src/parameters.rs:15-17), bounds how long old-format v1 deals can outlive a sunset date.

Both are cheapest before E0, ideally inside Packet D's reset. While D1a is deferred:

- **Milestone D5** must be built as client-run repair. The spec's third-party 'keeper' repair breaks once D1a lands.
- **Labels.** D4 and D5 can only be called 'functionally complete (v1 format)'.
- **Two existing bugs deserve fixing now.** The provider serves data against vouchers larger than the deposit (client/storage-provider/src/protocol.rs:216-226; channel_auth.rs:66-70, 87-89). The decoder ignores the manifest version byte (client/argonaut-store/src/lib.rs:88-129).
- **Doc corrections.** The brief's claim that the version bump invalidates devnet deals (docs/PHASE2_DECISIONS.md:147) is wrong, and the guide's lines 500, 621 and 625 are wrong too.

**What to do.** Record the D1a and D1b future-plans note as drafted in the D1a analysis. Decide the DealParams salt field, and any duration cap or minimum price, by E0, preferably in Packet D. Rewrite D5's acceptance criteria for client-run repair. Fix the over-deposit metering bug and add manifest version dispatch now. Put a 'no redundancy or confidentiality guarantee' warning on testnet storage, and treat testnet storage-price data as provisional.

### 15. Soft interaction: A1 option 2 (payout commitment, if chosen); A2; A3; B1; B3 / D2; B4; C1; C2; D3

If you choose the commitment, none of your other choices blocks it, but several make it more expensive.

- **A2.** Fee escrow is needed on top of subsidy escrow.
- **A2 and B4.** Together they give ≈100 escrow entries per level and ≈5 claims a second, and f_p sets entries per level at roughly 1 ÷ f_p.
- **A3.** Each amount must be fixed at credit time.
- **Credit order.** The voter-credit determinism problem (item 2) needs a canonical credit order to key escrow by (level, index).
- **B3 and D2.** Claim expiry is a user-facing deadline, so it runs on chain time. The sweep must be sized for catch-up after an outage.
- **Unsigned claims.** Claims must be squared with R-6's 'no replayable unsigned path from ledger transactions' precondition (docs/DESIGN_REVIEW_2026-09_SPEC.md:130). Deleting the entry on claim makes them replay-safe.
- **B1.** Hidden payouts remove the public signal that a single party is approaching β = 25%. Payout also takes about two confirmation lags.
- **C1.** The commitment must bind the account, not a key.
- **C2.** Its label needs C2's domain registry, but Packet A comes before Packet C.
- **D3.** A wallet that queries someone else's node reveals its commitments to that node.

**What to do.** If you want option 2, approve creating the domain-registry module in Packet A before Packet A starts. Follow the A1 analysis's design rules: bind the account, use a salt of at least 32 bytes derived through a KDF, unsigned claims that pay their fee from escrow, chain-time expiry with a per-block sweep cap, and activation enforced at DAG acceptance. Budget the extra Packet A work ahead of E0.

Otherwise, take option 1 with a tagged `Payout::Account` and record the commitment as a future item.

### 16. Soft interaction: A3 (amount chosen at E0); A2 (reward split); C1 (reverse key index); E0 (ED, deposit function)

E0 fixes the existential deposit at 1 CENT = 0.01 ARG and calls changing it later 'disruptive' (docs/IMPLEMENTATION_E_SPEC.md:126-128). The existential deposit is the minimum balance an account needs to exist.

A2's smallest reward share, about one voter block's slice of the per-level subsidy, can fall below that. pallet_balances will not create an account from a credit below it. This bites fresh or rotated payout accounts, and claims into fresh accounts under A1 option 2.

C1's one-to-one reverse index (key to account) is a second storage item. Under E0's deposit function, that roughly doubles the key deposit from ≈0.21 to ≈0.41 ARG, against E0's planned `FALCON_KEY_DEPOSIT = deposit(1, 917)` (:138). That raises onboarding costs, and the cost of any payout-account rotation scheme, for example ≈150 ARG a year held for daily rotation.

**What to do.** In Packet A, pick a deliberate rule for credits below the existential deposit: accumulate them in a pending map, require payout accounts to exist already, or size the smallest share above the deposit. At E0, choose the reward amount and split together with the existential deposit.

In Packet C, decide whether the reverse index is charged as a second deposit item, ≈0.41 ARG, or folded into one, ≈0.21 ARG. Update E0's deposit table to match.

### 17. Soft interaction: D3 (trusted full node through mainnet v1); C1; C2; A1 option 2; D1a; B1

D3 doesn't conflict with anything, but it adds requirements to other items.

- **C1.** A trusted node could report 'no pending rotation' while a thief's rotation is pending, which defeats the cancel window.
- **C2.** The node supplies the genesis hash, nonce and spec version a wallet signs with. If a wallet takes 'which network am I on' from the node, a hostile node could get the user to sign something valid on mainnet.
- **A1 option 2.** A wallet scanning for its own commitments reveals them to the node, which could also hide credits until they expire.
- **D1a v2.** Recovering a deal from the storage secret plus chain state reads the shard roots from the node. Only the keyed plaintext commitment keeps end-to-end integrity.
- **B1.** The node's block_timestamp() trails the wall clock by about an hour under B1 and B4.

**What to do.** Write these into the D3 documentation and the wallet requirements. Rotation watchers query the user's own node or several independent nodes. Wallets pin each network's id in their profile and refuse to sign on a mismatch. Keep D1a's keyed plaintext commitment somewhere durable. Off-chain verifiers such as Keystone's `verify(…, now)` allow for the confirmation lag.

### 18. Soft interaction: IMPLEMENTATION_E_SPEC E.0 rules and E0–E6, as affected by A1–D3

Beyond the fee conflict (item 1) and the governance time units (item 12), these E spec passages change because of your choices.

- **Rule 2 and E.10** say rewards are not designed in E. A2 and A3 now decide them in Packet A.
- **Rule 3** says all accounts are blake3(pk)-derived (:33-40). Under C1 it should say accounts are created as blake3(pk) and keys can rotate.
- **Rule 9** expects FIPS 206 in late 2026 or early 2027 (:61-71), but no draft exists. Value now waits until about 2028, and whichever fn-dsa version is in place at E0 becomes scheme 0.
- **E0** becomes the freeze point for:
  - the payout tag and field order (A1);
  - the per-block level field (item 9);
  - ε and k (B2a);
  - the target level interval, MAX_STEP and MAX_LEAD (B3);
  - the fn-dsa version and deposit pricing (C1, C2);
  - the DealParams salt (D1a).
- **E1** must benchmark the rotation calls, `settle` with real Falcon verification, per-scheme CheckFalconSignature weights, and the reward inherent, which credits about 100 blocks per level.
- **E3**'s proxy types, including Any, must exclude rotation calls, and sudo_as should be filtered. Weigh pallet-recovery against C1 §3.6.
- **E4**: contract permits need the contract address in their domain, and contracts need the catching-up signal.
- **E5**'s runbook gains several entries:
  - A4 hard forks, where non-upgraded nodes fork permanently rather than stall;
  - a deliberate protocol-name bump at the fork level, without feeding the whole schedule into the hash at startup;
  - node-first host-function rollouts (register_only first, then the runtime);
  - B3c's NTP requirement and the clock-health warning.
- **E6** promises an SDK for the Signed-preamble FalconWithKey path (:366-368), which C2 and W-4 retire.

**What to do.** After you answer, update the E spec in the same commit that records your decisions in the brief, so the E milestones aren't implemented against superseded rules. Add an 'E0 freeze list' section listing the items above.
