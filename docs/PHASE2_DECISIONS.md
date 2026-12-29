# Phase 2 — owner decisions brief

**Status: PARTLY DECIDED (written 2026-12-15; tradeoffs, owner decisions, corrections and deep analyses added 2026-12-29).** The owner's decisions, the questions still open, and corrections to this brief come first. The deep analyses and the cross-decision conflict check are in [`phase2/`](./phase2/). This brief covers the **DECISION** items in [DESIGN_REVIEW_2026-09_SPEC.md](./DESIGN_REVIEW_2026-09_SPEC.md). Each one changes the block header, genesis, the safety math, or the signing wire format, so none of them can be implemented until you choose. All other items in the review can be done without your input.

Answer each question by ticking a box or writing a value. One line per question is enough. Each recommendation is the reviewer's default; if you accept every default, write "accept all defaults" at the top. Every question has a **Tradeoffs** list: what each option costs and what it buys. Numbers marked "≈" are back-of-envelope estimates from today's parameters, not measurements.

## Owner decisions (2026-12-29)

There are deep analyses for A1, B3, C1, C2 and D1a, plus a conflict check across all the decisions, in [`phase2/`](./phase2/). "CC n" refers to item n of [`phase2/CONFLICT_CHECK.md`](./phase2/CONFLICT_CHECK.md). Rows marked ⚠ are affected by a finding there.

| Question | Decision | Status after the deep analyses |
|---|---|---|
| A1 header `version` + payout | **PENDING** | [Analysis](./phase2/A1_PAYOUT_COMMITMENT.md). The two options are equally post-quantum, and neither has a hard conflict with your other choices. Recommendation: option 1, a tagged `Payout::Account(AccountId)`, so a `Payout::Commitment` variant can be added later through A4. Record "committed payout" as a future item. |
| A2 which blocks earn rewards | **Option 1**: all three types; fees to the transaction-block miner | ⚠ The fee destination contradicts the E spec (E1, E2.4, E.10). Paying 100% of a congestion-scaled fee to the block's includer also lets miners raise everyone's fees at no cost to themselves. **The fee destination must be decided before Packet A** (CC 1). The voter-block credit set must be made deterministic (CC 2). |
| A3 emission | **Option 1**: `RewardPerLevel` constant now, amount at E0 | Choose the amount together with the existential deposit (CC 16). |
| A4 consensus upgrade path | **Option 1**: header version + rules schedule + runtime-API constants + E5 runbook | Activation must be enforced when blocks enter the DAG, so every block type needs a level that can be checked (A1 §6, CC 9). |
| B1 stage-1 rule | **Option A**: the paper's rule | ⚠ **Re-confirm.** It was decided on a premise this brief got wrong (Correction 1). Stage-1 is the normal path, so typical confirmation is ≈48–63 min at devnet pace. |
| B2a ε per level | **1e-6** | Recorded as a devnet and early-testnet value, to be re-decided at E0 (CC 7). |
| B2b independent math review | **Yes**, before mainnet | Scope widened to cover the stage-1 k derivation, the lead cap's ≈40% limit and the low-pinning effect (CC 3, 7). |
| B3a `MAX_STEP` | **10 × expected level interval** | Kept, with clarifications: a new per-network *target level interval* is set next to the difficulty shift. Revisit if mainnet launches without a retarget ([B3 §2](./phase2/B3_TIMESTAMP_BOUNDS.md)). |
| B3b median-time-past | Yes, last 11 leaders (as accepted) | ⚠ **RE-DECIDE.** The accepted lower bound has no effect (Correction 3). The choices are (ii) a median-anchored lead cap with MAX_LEAD = 80 × the target level interval (recommended), or (iv) no median rule at all (B3 §3). |
| B3c future-drift gossip rule | **PENDING** | [Analysis](./phase2/B3_TIMESTAMP_BOUNDS.md) §4. Recommendation: 120 s, on proposer blocks only. Blocks too far ahead are held and re-checked rather than dropped, it is never a validity rule, the value is a fixed default, and nodes get a clock-health warning. D2's safety delays depend on it (CC 4). |
| B4 block-type split | **Option 1**: genesis params; devnet starts at f_t 50% / f_p 1% / f_v 49% | ⚠ **Re-confirm** in light of Correction 1: halving the voter share doubles confirmation latency. Size the per-block limits for the tail of a level, not the mean (CC 8). |
| C1 key rotation | **Leaning option 1**, PENDING | [Analysis](./phase2/C1_KEY_ROTATION.md). Recommendation: option 1 with **delayed** rotation (announce, wait, execute; the current key can cancel), plus one creation-key rule that closes four old-key paths. About 23–35 engineer-days. Three contradictions with C2 need resolving (CC 5). |
| C2 signature coverage | **Leaning option 1**, PENDING | [Analysis](./phase2/C2_SIGNED_MESSAGE_FORMAT.md). Recommendation: option 1 with a separate `network_id`, a format version, vouchers that "bind, don't carry" their context, and typed-only signing APIs. Three contradictions with C1 need resolving (CC 5). |
| D1a keyed storage transform (S-1) | **DEFERRED** | [Analysis](./phase2/D1A_STORAGE_TRANSFORM.md). No conflicts. Its on-chain follow-ups, above all the per-deal salt in `DealParams`, must be decided by E0. See [Deferred items](#deferred-items-notes-for-future-development-plans). |
| D1b who repairs | **Option 1** (client-run) for now; **revisit** in future development plans | See [Deferred items](#deferred-items-notes-for-future-development-plans). |
| D2 one clock | **Option 1**: hybrid (timestamps for user delays, blocks for storage) | ⚠ Safety delays need B3c (or the lead cap) plus a minimum count of confirmed levels (CC 4). Stock FRAME pallets count blocks, and `DAYS` assumes 6 s blocks (CC 12). |
| D3 light clients | **Option 1**: trusted full node through mainnet v1 | Adds wallet requirements: pin the network id, and watch for rotations through more than one node (CC 17). |

## Corrections to this brief (2026-12-29)

The deep analyses found statements in this brief that were wrong or overstated. The original text is left in place below, marked *(corrected; see Corrections)*. Re-check any decision that rested on one of them.

1. **Stage-2 is not the fast path.** B1, B2, B4 and "If you accept all defaults" all said stage-2 carries typical confirmations. It does not. With the real derived margin at m = 100, stage-2 confirms nothing below about 400-deep votes, so it is an eventual safety backstop, not a latency win (`client/prism-ledger/src/confirmation.rs:89-100`, `client/prism-ledger/src/lib.rs:173-177`). Under B1(A), stage-1 is therefore the normal path for every level.

   Stage-1 needs every one of the 100 voter chains to bury a vote k deep. Under B4, each chain grows by about 0.49 blocks per level. Confirming one level therefore takes:
   - ≈125 levels at k = 42, which is ≈48 min at the localhost devnet's ≈23 s per level;
   - ≈164 levels at k ≈ 58, which is ≈63 min.

   B4's cut of the voter share from ≈98% to 49% doubles this on its own. ε's latency cost works through k, not through stage-2 (CC 7).
2. **The value of k.** This brief's 35–45 matches Nakamoto's approximate double-spend formula, which gives k ≈ 42 for ε/m = 1e-8 at β = 0.25. The exact formula (Grunspan and Pérez-Marco, arXiv 1702.02867) needs k ≈ 58 (CC 7).
3. **B3b's median-time-past lower bound has no effect here.** The bridge already ratchets chain time forward: `max(leader_ts, prev + MinimumPeriod)` (`node/src/bridge.rs:412-413`). The median of the last 11 chain timestamps is always below `prev + MinimumPeriod`, so the bound never binds. A median is useful only as the anchor of a lead cap, which is a different rule (CC 3, B3 §3).
4. **`MinimumPeriod` is 3 s.** It is left over from the node template's 6 s slot (`runtime/src/lib.rs:118-119`, `:192`), and it makes chain time run fast whenever leaders are mined faster than one per 3 s. B3 recommends setting it to 1 ms in the same reset (B3 §1.5).
5. **D1a needs no genesis reset.** The transform is client-only, and v1 deals keep working. Packet D's "one breaking change and one genesis reset" framing, and the D1 lines below, overstated this. Any Packet D reset comes from the D-8 and D-9 constants, or from optional `DealParams` fields such as the per-deal salt (D1a §3.8).
6. **Deferring C1 is less final than this brief said.** Rotation can be added after E0 with `set_code` plus a storage migration. The real cost of deferring is a breaking wire change on a live network and ecosystem lock-in (C1 §7).
7. **FIPS 206 has no published draft** as of 2026-12-29; NIST's draft URL returns 404. Read strictly, E rule 9 now means no value-bearing mainnet before about 2028 (C1 §5).
8. **A2's "fees to the transaction-block miner" contradicts the E spec.** E1 keeps fees burning, E2.4 sends 80% to the treasury and burns 20%, and E.10 leaves rewards to an "Implementation F" (CC 1).
9. **The re-wrap attack is cheap for the victim today:** ≈0.04% more fee and about twice the block space. It becomes dangerous only once C1 lands (C2 §2.1).

The items fall into four packets. **The items within a packet must be implemented together**, because each packet is one breaking change and one genesis reset. A reset is free now, but after E0 it won't be. *(Corrected 2026-12-29 for Packet D: S-1 is a client format change, not a reset; see Correction 5.)*

| Packet | Items | Breaks | Blocks |
|---|---|---|---|
| A: header & upgrades | D-3, D-7 | header hash, genesis | E0, any reward/economics work |
| B: consensus rules | D-1, D-2, D-4, D-6 | safety math, genesis params | a ledger that stays live with two or more honest miners |
| C: accounts & signing | D-10, D-11 (+ W-4) | tx signing format, voucher format | any wallet with real users, E0 |
| D: storage & time | S-1, D-8, D-9 | shard format (manifest version), constants | D4/D5 being called done |

---

## Packet A: header and upgrade path

### A1 (D-3). Add `version` and `payout` to `SuperHeader`?
Today the header has no version field and no coinbase. Adding a field later changes every block hash.
- [ ] **Yes (recommended):** `version: u8` plus `payout: AccountId` (32 bytes)
- [ ] Yes, but `payout` as a 32-byte commitment (privacy; the payout is revealed when claimed)
- [ ] No (miners stay unpaid, and the security assumptions in guide §9.5 remain unfunded)

**Tradeoffs:**
- *Yes, plain payout:* +33 bytes on every mined block's header, including every voter block (each block is a few hundred bytes plus its body). Unlocks rewards (A2), and `version` is what makes A4 possible. Cost: every miner's payout address is public and links all of its blocks together.
- *Yes, commitment:* same size, and mining identity stays private until a reward is claimed. Cost: a separate claim/reveal transaction, accounting for unclaimed rewards, and delayed payouts. More code, a second step for miners, and more to test.
- *No:* no work now. Nothing pays for hash power, though β, the beacon-grinding argument (D.6.1) and storage-challenge security all assume honest hash power exists. Adding the field after E0 would mean a breaking change on a live network.

### A2 (D-3). Which mined blocks earn a reward?
- [ ] **Recommended:** all three types, credited by the bridge when a level confirms: the leader proposer, each transaction block ledgered at that level, and each voter block whose vote is on the main voter chain. Fees go to the transaction-block miner instead of being burned.
- [ ] Proposer and transaction blocks only (voter chains stay unpaid, which weakens the voter-chain security argument)
- [ ] Other: ______

**Tradeoffs:**
- *All three:* matches the paper's security model, where every unit of honest hash power is paid. Cost: the bridge credits up to 1 leader + the ledgered transaction blocks + up to m (100) voters per level, so more runtime writes and weight per confirmed level. "On the main voter chain" has to be settled at confirmation time, and you also need a split ratio between the three types. Paying fees to miners instead of burning them removes today's deflationary fee burn.
- *Proposer + transaction only:* fewer writes and a simpler bridge. Block type comes from the PoW hash (sortition), so miners can't skip voting. But about half of all blocks would be unpaid (≈98% today, ≈49% under B4), so the honest hash power securing the voter chains is less funded than the paper's argument assumes.
- *Fees vs. burn* (either option): paying fees to the transaction-block miner gives miners a reason to include transactions. Burning (today) avoids miners favouring their own fee-paying spam, but leaves inclusion with no incentive at all.

### A3 (D-3). Emission schedule
- Subsidy per level: ______ (or "decide at E0").
- **Recommended:** leave the amount open until E0, but implement crediting with a `RewardPerLevel` runtime constant now, so the mechanism exists.

**Tradeoffs:**
- *Constant now, amount at E0 (recommended):* the crediting path gets built and live-tested on devnet without committing to an economic policy. Changing the constant later only needs a runtime upgrade (`set_code`), not a genesis reset. Cost: until a number is chosen, nobody can quantify the attack-cost side of β.
- *Pick a number now:* economic modelling and β analysis can start earlier. Cost: it commits to a monetary policy before there is any data on mining costs or the level rate.

### A4 (D-7). Upgrade path for consensus rules that live in the node binary
- [ ] **Recommended:** header `version` from A1, plus a chain-spec "Prism rules schedule" (level → rules version), plus reading runtime constants such as `SLOT_DURATION` through a runtime API instead of compiling them in, plus a hard-fork runbook in E5.
- [ ] Defer: accept that consensus changes require a coordinated restart and a genesis reset until mainnet.

**Tradeoffs:**
- *Recommended:* consensus rules can change at a scheduled level without a genesis reset, and a runtime change to `MinimumPeriod` won't halt nodes running older binaries (today `bridge.rs` compiles in `SLOT_DURATION / 2`). Cost: real work. `validate_block` must check `version` against the schedule, the node calls into the runtime for constants (tighter node↔runtime coupling), and every past rule version stays in the binary so old history can still be replayed and validated.
- *Defer:* no work now, which is fine while only devnets exist. Cost: every consensus fix until then is a coordinated restart plus a genesis reset. After E0 that isn't acceptable, and retrofitting needs the header `version` anyway (A1).

---

## Packet B: consensus rules

### B1 (D-1). Stage-1 confirmation rule
Today, all m voter chains must vote for the *same* proposer. Two honest miners who see different proposers first split the votes, and the ledger halts. This is most likely the old B-9 "two miners never confirm".
- [ ] **(A) The paper's rule (recommended).** Every chain has *a* k-deep vote on the level, and the leader is the most-voted proposer. k becomes a per-chain depth for ε/m, about 35–45 at β = 0.25 instead of 6. This rule has a published proof (Prism §4.1, Alg. 2). Stage-2 remains the fast path, so typical latency comes from stage-2, not from k. *(Corrected 2026-12-29: stage-1 is the normal path; see Corrections 1 and 2.)*
- [ ] **(B) Middle rule.** Confirm P when its k-deep votes exceed every rival vote plus the chains without a k-deep vote. This keeps confirmation faster than (A), but it has no proof yet and needs an independent math review before it can ship.

Note: on 2026-12-28 the batch's live run kept two miners confirming 113 levels in a row, but that ran on one machine, where proposers propagate in milliseconds and forks are rare. On a real network with real latency, the review estimates ≈80% of honest forks land in the band that halts today.

**Tradeoffs:**
- *(A) Paper's rule:* removes the halt and has a published safety proof. Cost: stage-1 needs each chain about 35–45 deep instead of 6, so the slow path takes ≈6–7× as many voter blocks per chain. Stage-2 still handles typical confirmations, so this mostly hits worst-case latency. *(Corrected 2026-12-29: it hits typical latency; see Correction 1.)* `k_prune` must be ≥ k_deep, so pruning nodes keep ≈6–7× more voter history (memory and disk), and the devnet scripts' `K_PRUNE=6` default has to rise. Ties between equally voted proposers need a deterministic tie-break, such as the lowest hash.
- *(B) Middle rule:* stage-1 stays faster than (A). Cost: no proof. It can't ship until an independent math review signs off, which costs time and money, and a flaw found later would be a consensus safety bug.

### B2 (D-2). Stage-2's ε budget
The fix itself is mechanical: a fixed geometric k-grid of about 10 values, rate-limited re-evaluation, and ε split across grid × checks. You choose one number:
- Target per-level failure probability: **1e-6 (recommended, the current nominal value)** / 1e-9 / ______
- An independent math review of `lower_bound_from_depths` and the `r′ = k/(2f̄_v)` substitution: [ ] yes, before mainnet (recommended) [ ] no

**Tradeoffs:**
- *1e-6:* keeps today's stage-2 speed. *(Corrected 2026-12-29: ε's real latency cost works through stage-1's k; see Correction 1.)* ε bounds the chance that an adversary holding β of the hash power reverts a level stage-2 confirmed. Cost: at one level every ≈20 s (≈1.5M levels a year), a 1e-6 per-level bound allows about 1–2 expected reverts a year against a β-adversary. That's acceptable for a devnet or early testnet and thin for a value-bearing mainnet.
- *1e-9:* about one revert per ≈700 years at the same rate. Cost: required margins grow roughly with log(1/ε), so stage-2 needs ≈1.5× deeper votes, and the fast path slows by about that much. The value can be tightened later, before mainnet, without changing the mechanism.
- *Math review yes:* the reviewers already suspect the `r′` substitution. A wrong bound means the advertised safety number is fiction. Cost: an external reviewer's time and fee, plus lead time before mainnet. It doesn't block devnet work.
- *Math review no:* saves that time and money. You carry the risk of unverified safety math into mainnet.

### B3 (D-4). Leader-timestamp bounds
Today one leader can move chain time forward by years, permanently.
- `MAX_STEP` per level: **10 × the expected level interval (recommended)** / ______
- Median-time-past lower bound over the last 11 leaders: [ ] yes (recommended) [ ] no
- Reject gossip whose timestamp is more than **120 s** ahead of local time (recommended) / ______

**Tradeoffs:**
- *MAX_STEP = 10× interval:* a malicious leader can push time forward by at most 10 intervals per level it leads, instead of years. Cost: after a real stall (an outage or a hash-rate drop), chain time catches up with wall-clock time only 10 intervals per level. A smaller value tightens the attack bound and slows catch-up. A larger value loosens the bound.
- *Median-time-past (11):* stops a single leader dragging time backwards or pinning it, the way Bitcoin does. *(Corrected 2026-12-29: the bridge's ratchet already does this, so the lower bound never binds; see Correction 3.)* Cost: chain time trails real time slightly (the median of recent leaders), and there's a little more state to track.
- *120 s future-drift gossip rule:* far-future blocks get dropped before they spread. Cost: it depends on each node's local clock, so nodes need NTP, and a node with a bad clock rejects honest blocks. It must stay a relay/gossip rule, never a block-validity rule, or nodes with different clocks would disagree about consensus. Lower values reject more honest blocks from slightly skewed clocks.
- *All three:* this is what makes chain time trustworthy enough for D2's user-facing delays (Vault, Keystone, P-6).

### B4 (D-6). Block-type split
Today `f_v = f_t = f_p = 1/(m+2)`, so only 1 in 102 mined blocks carries transactions (about 0.35 tx/s, with about 19 min to confirmation).
- [ ] **Recommended:** make `f_t`, `f_p` and `f_v` genesis parameters. Start the devnet at f_t = 50%, f_p = 1% and f_v = 49% split across the m chains, then retune on the multi-machine testnet. Remove the "~seconds" and "70k tx/s" claims from the plans now.
- [ ] Keep the equal split for now (D-6 stays open)

**Tradeoffs:**
- *Recommended split:* about 50× the share of transaction blocks (≈1% → 50%), so ≈18 tx/s at today's mining rate and block size, instead of 0.35. Cost: voter blocks fall from ≈98% to 49% of all blocks, so each voter chain grows about half as fast and confirmations take ≈2× longer at the same total mining rate. Combined with B1(A)'s deeper k, the slow path gets much slower. Retuning means easing the overall difficulty, which brings more forks and bandwidth, or accepting the latency. As genesis parameters, the split can be retuned per network without code changes.
- *Keep equal:* no change. Throughput stays at ≈0.35 tx/s and about 19 minutes to confirmation, which rules out the point-of-sale and dApp-catalog use cases. The plans have to drop their throughput claims either way.

---

## Packet C: accounts and signing (one breaking wire change)

### C1 (D-10). Key rotation and scheme migration
Today account = `blake3(fn-dsa 0.2 pk)` forever. There's no way to rotate a leaked key or migrate off fn-dsa 0.2, which is pre-standard; see the FIPS 206 note in memory and the E spec.
- [ ] **Recommended:** registry `account → (scheme_id, pk)`, with `blake3(pk)` used only as the creation rule. `rotate_key(new_scheme, new_pk, proof_by_new_key)` is authorized by the current key, and a per-account scheme tag selects the verifier host function.
- [ ] Defer to post-E0 (not recommended: every account created before then is stuck on fn-dsa 0.2)

**Tradeoffs:**
- *Recommended:* leaked keys can be replaced, and accounts can move to final FIPS 206 Falcon or another post-quantum scheme without moving funds. Cost:
  - one byte of scheme tag per account on top of the ≈897-byte key the registry already stores;
  - scheme dispatch in `CheckFalconSignature`, plus versioned host functions;
  - after a rotation the account no longer equals `blake3(pk)`, so wallets and tools must look up the registry instead of deriving the address from the key, and bootstrap mode (inline pk) only works for accounts that were never rotated;
  - an attacker who steals the current key can rotate the owner out. Rotation alone doesn't add guardians or time delays; those would be extra work.
- *Defer:* less work now. Cost: every account created before the change stays on fn-dsa 0.2 for good. *(Corrected 2026-12-29: overstated; see Correction 6.)* After E0, migrating means new accounts and users moving their funds by hand.

### C2 (D-11). What the signature covers
- [ ] **Recommended:** sign `blake3(DOMAIN ‖ genesis ‖ mode ‖ account ‖ implication)`, use fn-dsa `DomainContext` for off-chain objects, and add genesis and both parties to payment `Voucher`s. Ship this as one change together with C1 and W-4 (an Argonaut-owned payload format with golden vectors).
- [ ] Minimal: only add `mode` and `account` to the signed message

**Tradeoffs:**
- *Recommended:* closes three gaps.
  - The re-wrap attack: today a third party can re-wrap a victim's registry-mode transaction as bootstrap mode. The new transaction hash evades dedup, and the victim pays for ≈897 extra bytes.
  - Cross-network replay: today a voucher signed on a testnet is valid on any network with the same channel id, because vouchers carry no genesis.
  - Domain separation: off-chain objects get their own signing domain instead of `DOMAIN_NONE`.

  Cost: a breaking wire change that every signer must adopt at once (`signer-core`, `signer-wasm`, the `falcon-sign` CLI, the provider daemon's vouchers and the frontend), plus golden test vectors. Bundling it with C1/W-4 keeps that to a single break.
- *Minimal:* fixes the re-wrap attack with less work. Cost: vouchers still replay across networks and there's still no domain separation, so a second breaking change would follow later, possibly after E0.

---

## Packet D: storage, time, light clients

### D1 (S-1). Proof-of-storage distinctness
Today one Sybil operator can hold a single copy and pass every challenge for all n shards, and anyone holding a data shard can read the file.
- Per-deal, per-shard keyed transform after RS encoding (`shard_i ⊕ ChaCha20(K_deal, i)`), with roots over the transformed bytes and a manifest version bump: [ ] yes (recommended; there's no real alternative short of PoRep)
- Who can repair a lost shard (D5)?
  - [ ] **Client-run repair (recommended for now):** only the client holds K_deal. This is simplest, and repair needs the client online.
  - [ ] A delegated repair key: K_deal is escrowed so a repair agent can re-derive shards. Repair runs without the client, but this adds key management.
  - [ ] Both, starting with client-run

**Tradeoffs:**
- *Transform yes:* each provider's shard bytes are distinct, so a Sybil operator really has to store n copies to pass n shards' challenges. Providers also can't read the file without K_deal. ChaCha20's CPU cost is negligible. Cost: **the client must never lose K_deal**, because without it the shards can't be turned back into the file, so it needs a wallet backup story. The manifest version bump invalidates existing devnet deals. *(Corrected 2026-12-29: it doesn't; see Correction 5.)*
- *Client-run repair:* nothing is escrowed, and confidentiality stays with the client. Cost: a lost shard is repaired only while the client is online. A client away for long can see its deal drift to `Lost` (survivors < k), which means permanent data loss, and that's bad for "store and forget" users.
- *Delegated repair key:* repair works while the client is offline. Cost: key escrow and management. The repair agent learns K_deal, so it can read the data, and if it is also a provider it regains the single-copy shortcut.
- *Both, client-run first:* ships the simple path now and adds delegation later. Cost: both get built eventually.

### D2 (D-8). One clock for all plans
- [ ] **Recommended:** user-facing delays (Vault, Keystone, P-6) use bounded chain timestamps, which become trustworthy once B3 lands. Storage epochs stay in block counts, with constants re-derived from the measured block cadence on the testnet.
- [ ] Everything in block counts
- [ ] Everything in timestamps (storage epochs too)

**Tradeoffs:**
- *Recommended hybrid:* users get delays they understand ("7 days" really is about 7 days), and storage epochs stay deterministic and aligned with the proof windows. Cost: two clocks to reason about. Timestamp trust depends on B3 landing first, and the storage constants must be re-derived once the testnet measures the real cadence.
- *All block counts:* one deterministic clock. Cost: block cadence follows hash rate and B1/B4, so a "7-day" delay could really be 3 or 14 days, which matters for security delays like Vault.
- *All timestamps:* the most user-friendly. Cost: storage epoch boundaries would move with leader timestamps (manipulable within the B3 bounds), so challenge and beacon timing becomes partly leader-controlled. It also means reworking storage-proofs' epoch math, which today is `block_number / EpochDuration`.

### D3 (D-9). Light clients and finality proofs
- [ ] **Recommended:** document the trusted full node as the model for Keystone, Anchor and the frontend through mainnet v1. A "Prism confirmation certificate" becomes a research item.
- [ ] Design a confirmation certificate now (research-grade; would delay E)

**Tradeoffs:**
- *Trusted full node for v1:* no research delay, and it's honest about the current model. Cost: Keystone, Anchor and frontend users must trust the RPC node they connect to, which could lie about state or confirmation, and phone or browser wallets can't verify anything independently. A certificate added later may need header or commitment changes; A1's `version` field leaves room for that.
- *Design now:* trust-minimized apps from day one. Cost: research-grade work with an uncertain outcome. It delays E, and may itself need header changes inside this reset window.

---

## If you accept all defaults

- **Liveness and safety:** the two-honest-miner halt goes away (B1), and the stage-2 math becomes honest (B2), pending the review.
- **Speed:** throughput rises ≈50× (B4), but the slow confirmation path gets much slower (B1's deeper k plus B4's slower voter chains). Stage-2 carries typical confirmations, and the real numbers come from the multi-machine testnet. *(Corrected 2026-12-29: stage-1 carries them, ≈48–63 min at devnet pace; see Correction 1.)*
- **Breaking changes:**
  - one genesis reset covers A and C;
  - a breaking wire change for every wallet and signer (C2);
  - a storage manifest version bump (D1). *(Corrected 2026-12-29: a client format change, not a chain break; see Correction 5.)*
- **New obligations:**
  - nodes need NTP (B3);
  - storage clients must back up K_deal and be online to repair (D1);
  - light apps trust their RPC node (D3).
- **Not yet chosen:** emission amount (A3, at E0) and the ε number, which can still be tightened before mainnet (B2).

---

## Open decisions after the deep analyses (2026-12-29)

None of these has been implemented. They are grouped by the packet that needs the answer first. Each item points at the analysis that explains it.

**Before Packet B starts**

1. Re-confirm B1(A) and B4, knowing that typical confirmation is ≈48–63 min at devnet pace (Correction 1). If that is too slow, the levers are a larger voter share (latency ∝ 1/f_v), B1 option B (which needs review), or accepting the latency for now.
2. B3b: the median-anchored lead cap (ii, recommended) or no median rule (iv) (B3 §3.4).
3. B3c: 120 s on proposer blocks with a hold buffer (recommended), another value, or no rule (B3 §4).
4. Retune the storage and payment-channel windows when Packet B lands, not in Packet D. Recommended values: epoch ≥ 2–3× the confirmation lag, SettleGrace ≥ 3× the lag, and a startup check that fails if any window is shorter than the lag. Raise the `K_PRUNE` defaults of 6 (`docker-compose.yml:64`, `scripts/devnet-acceptance.sh:25`) and enforce a multiple of k (CC 6, 7).
5. Pull A4's small runtime-API read forward into Packet B for B3's parameters, and set `MinimumPeriod` to 1 ms (CC 11, B3 §5.4).
6. Apply a minimum confirmed-level floor to every D2 safety delay: C1 rotation, Vault, Keystone and upgrade timelocks (CC 4).

**Before Packet A starts**

7. A1: a plain payout (recommended, as a tagged enum) or a committed payout. If you choose committed, approve creating C2's domain-registry module inside Packet A (CC 15).
8. The fee destination under A2, and the matching E spec rewrite. Recommended: burn the congestion-scaled part of the fee, pay the tip (optionally plus a fixed share) to the transaction-block miner, and credit only the copy of a transaction that executed (CC 1).
9. A deterministic voter-credit rule, and how every block gets a level that can be checked: an explicit field, a revealed proposer parent, or a stateful check (CC 2, 9).
10. A rule for credits below the existential deposit (A1 §5.2, CC 16).

**Before Packet C starts**

11. C1: option 1 with delayed rotation. C2: option 1 with the refinements. Both still need your confirmation.
12. The three C1/C2 contradictions (CC 5):
    - **Domain separation:** a label inside the blake3 prehash (mandatory), with a v2 context host function as an optional extra, or both.
    - **fn-dsa version:** keep 0.2.0 pinned, or upgrade to 0.4.0 first and then pin.
    - **The key `settle` checks after a rotation:** the payer's current key, with providers settling before the rotation executes (recommended), or the key epoch recorded when the channel opened.
13. Whether `spec_version` stays in the signed data (CC 10).
14. Whether the reverse index is charged as a second deposit item (≈0.41 ARG) or folded into one (≈0.21 ARG). Also the sudo and proxy rotation filter, and whether pre-rotation ships before E0 or only its field shape (C1 §10).
15. Reserve a slot for a non-rotating storage secret in keystore v3 (CC 13).

**By E0**

16. D1a's on-chain follow-ups: the per-deal salt in `DealParams`, and a duration cap or a higher minimum price (D1a §3.4).
17. ε and k for real value, whether the difficulty retarget ships, deposit and reward sizing against the existential deposit, and an "E0 freeze list" in the E spec (CC 9, 18).

**Fixes found along the way that need scheduling, not a decision**
- The provider's retrieval meter checks `voucher.cumulative` instead of `min(cumulative, deposit)` (`client/storage-provider/src/protocol.rs:216-226`, `channel_auth.rs:66-70, 87-89`). One minimum-deposit channel can therefore buy unlimited strides until its settle lands (D1a §1.6).
- `argonaut-store decode` ignores the manifest version byte (D1a §3.5).
- The settler treats a voucher that fails `settle` with `BadSignature` as a `NothingPaid` stall. It should verify vouchers locally and quarantine bad ones (C2 §3.4).
- The reward inherent must be impossible to duplicate or smuggle in. This is a Packet A requirement (A1 §5.1).

---

## Deferred items: notes for future development plans

### DEFERRED: D1a (S-1) storage distinctness transform; D1b repair model (recorded 2026-12-29)

Full analysis: [`phase2/D1A_STORAGE_TRANSFORM.md`](./phase2/D1A_STORAGE_TRANSFORM.md). In this note, "milestone D4/D5" means the Implementation D build milestones, not the Phase 2 questions.

**Status.** D1a is deferred. D1b uses client-run repair for now; revisit it together with D1a.

**What is open.**
- One operator can hold a single copy of a file and pass every one of its n shards' challenges. For public files, and for the all-zero data shards of small files, it can hold nothing at all.
- Data shards are plaintext. While the over-deposit gap exists, any party with a registered key can read them for about one channel deposit per provider.
- Anyone can check for free whether a deal stores a known file, and which account owns that deal.
- Identical files dedupe across deals.
- Guide lines 500, 621 and 625 are false until this lands.

**The fix, when revisited.**
- After RS encoding, mask every one of the n shards: `shard_i XOR ChaCha20(K_deal, nonce = i)`.
- Compute the roots over the masked bytes.
- Use manifest v2: transform id, salt and a keyed plaintext commitment, never `K_deal`. Define it additively, or inside argonaut-store, so `primitives/storage` is untouched.
- The transform is client-only. It needs no pallet, runtime, daemon or proof change, and no genesis reset.

**Decide by E0 even though D1a is deferred.** These are on-chain, and cheapest before E0.
- Where the per-deal salt lives. Recommended: a salt field in `DealParams`, optionally with the keyed commitment.
- A deal-duration cap, a higher `MinPricePerShardEpoch` (`pallets/storage-deals/src/parameters.rs:15-17`), or both. Either bounds how long v1 deals can outlive a sunset.
- Optional: a `repair_agent` field, a client allowlist, and a deals-by-client index.

**Fix now, whether or not D1a stays deferred.**
- The provider's retrieval meter should charge against `min(voucher.cumulative, deposit)`.
- `argonaut-store decode` should dispatch on `Manifest.version` and reject unknown versions.

**Interim rules while D1a is deferred.**
- **Testnet warning.** Testnet storage carries a warning: there is no redundancy or confidentiality guarantee (S-1), sensitive data shouldn't be stored, and known files can be linked to the account that stored them.
- **Milestone D5.** Repair is built client-run, with the deal key as a parameter (a no-op for v1). There is no third-party keeper.
- **Milestone labels.** D4 and D5 may be marked "functionally complete (v1 format)", never "complete".
- **Garbage collection.** Any blob garbage collection must count references by (deal, shard), not by root.
- **Optional wrapper.** A client-side encrypt-before-RS wrapper gives confidentiality in the meantime.
- **Press and the storage frontend.** Don't build Press's read path or the storage frontend until the public-content policy is decided.
- **Price data.** Treat testnet storage-price data as provisional.

**Coordination with C1 (key rotation).**
- **Independence.** `K_deal`, or the storage secret it is derived from, must be independent of the Falcon signing key and must survive rotation. Otherwise rotating and retiring the old key makes old deals undecodable, which is permanent data loss.
- **Keystore v3.** Reserve the storage-secret slot in keystore v3 (signer-core and signer-wasm) during Packet C.
- **Rotation flow.** Copy the storage secret into the new keystore, and never delete the old keystore automatically.
- **Leaks.** A leaked keystore that held the storage secret means re-uploading the data (CC 13).

**D1b revisit.**
- **Delegated repair.** Moving to delegated repair needs a choice between escrowing `K_deal` with the agent and a two-key split (a read key applied before RS, a mask key after). The agent should also be barred from providing in the same deal.
- **The delegation grant.** It is a new signed object: it needs a domain-registry entry, a context, golden vectors and a cross-domain test (C2 §5.7).
- **Why client-run stays the default.** It is the only repair model that works unchanged both before and after D1a.

**Triggers to revisit (any one).**
- A public testnet opens storage to outside users.
- The storage token gains value.
- Any storage reward, subsidy or reputation/ranking system is proposed.
- Work starts on client-directed provider selection.
- Press, the storage frontend or any dApp marketing durability is scheduled.
- Milestone D5 implementation begins.
- E0 planning starts.

**Hard deadline.** Official clients create v2 by default before the first value-bearing storage deal. Preferably that happens by E0, so v1 never exists on the production chain and the v1 code can be deleted.

**Prerequisites.**
- A durable salt: an on-chain field, a re-derivable value, or a paid manifest deal.
- A client "my deals" scan or index.
- The storage-secret slot in the wallet keystore.
- A KDF and manifest-v2 spec with golden vectors, alongside W-4.
- If delegation or reader keys are wanted, a post-quantum KEM (ML-KEM) dependency.

**Dependency to remember.** Under B1 + B4, beacon confirmation is delayed by ≈125 levels at k = 42 and ≈164 levels at k ≈ 58. That eats most of the ≈199-block usable proof window, because block number equals level. Retune the storage and channel windows when Packet B lands (CC 6).

**Decision points.**
1. **Key model:** keys derived from a dedicated storage secret plus a per-deal salt (recommended; needs a durable salt), or a random per-deal keyring.
2. **Salt location:** an on-chain `DealParams` field (recommended), a re-derivable counter, or a paid manifest deal.
3. **Key split:** one key, or a two-key split (a read key before RS and a mask key after).
4. **Public-content policy (Press):** a weaker "public deal" label, publisher-served reads, keys for the data shards only, or research into packing.
5. **Content moderation:** accept that content-hash deny-lists can't work after v2, so providers can refuse only by deal or by account, and record the terms-of-service position.
6. **v1 sunset:** refuse v1 creation from some date, keep v1 decoding until the last v1 deal ends, and decide whether to cap duration.
7. **D1b revisit:** client-run only, a delegated repair agent (escrow or two-key, with the agent barred), or both.
8. **Provider selection:** client-directed selection, through an allowlist in `DealParams` and a diversity ranking.
9. **Storage paid from emission:** if this ever happens, the transform is insufficient and PoRep-class sealing is required.

**Docs to correct when it lands.** Guide lines 500, 621 and 625. (This brief is already corrected: Correction 5.)

**Acceptance criteria when it lands.**
- (a) Holding k masked shards cannot produce a valid proof for another shard.
- (b) A provider holding the plaintext cannot produce its masked shard.
- (c) An all-zero plaintext shard yields a non-constant masked root.
- (d) Shard bytes are unreadable without `K_deal`.
- (e) Full recovery works from the storage secret plus chain state, without the manifest.
- (f) Client-run repair reproduces the on-chain root.
- (g) Existing v1 deals still decode.
- (h) Unknown manifest versions are rejected cleanly.

---

## What happens after you answer

1. The packets get implemented in the order **B → A → C → D**. B restores liveness and is needed to trust any further live run. A and C both reset genesis, so they ship in the same reset.
2. Each packet is one feature branch into `dev`, compiled and live-verified on the big machine, following the same procedure as Phase 1.
3. After the four packets, Implementation E0 (production genesis) can start.
