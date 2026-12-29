# Phase 2 — owner decisions brief

**Status: AWAITING OWNER (written 2026-12-15; tradeoffs added 2026-12-29).** This brief covers the **DECISION** items in [DESIGN_REVIEW_2026-09_SPEC.md](./DESIGN_REVIEW_2026-09_SPEC.md). Each one changes the block header, genesis, the safety math, or the signing wire format, so none of them can be implemented until you choose. All other items in the review can be done without your input.

Answer each question by ticking a box or writing a value. One line per question is enough. Each recommendation is the reviewer's default; if you accept every default, write "accept all defaults" at the top. Every question has a **Tradeoffs** list: what each option costs and what it buys. Numbers marked "≈" are back-of-envelope estimates from today's parameters, not measurements.

The items fall into four packets. **The items within a packet must be implemented together**, because each packet is one breaking change and one genesis reset. A reset is free now, but after E0 it won't be.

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
- [ ] **(A) The paper's rule (recommended).** Every chain has *a* k-deep vote on the level, and the leader is the most-voted proposer. k becomes a per-chain depth for ε/m, about 35–45 at β = 0.25 instead of 6. This rule has a published proof (Prism §4.1, Alg. 2). Stage-2 remains the fast path, so typical latency comes from stage-2, not from k.
- [ ] **(B) Middle rule.** Confirm P when its k-deep votes exceed every rival vote plus the chains without a k-deep vote. This keeps confirmation faster than (A), but it has no proof yet and needs an independent math review before it can ship.

Note: on 2026-12-28 the batch's live run kept two miners confirming 113 levels in a row, but that ran on one machine, where proposers propagate in milliseconds and forks are rare. On a real network with real latency, the review estimates ≈80% of honest forks land in the band that halts today.

**Tradeoffs:**
- *(A) Paper's rule:* removes the halt and has a published safety proof. Cost: stage-1 needs each chain about 35–45 deep instead of 6, so the slow path takes ≈6–7× as many voter blocks per chain. Stage-2 still handles typical confirmations, so this mostly hits worst-case latency. `k_prune` must be ≥ k_deep, so pruning nodes keep ≈6–7× more voter history (memory and disk), and the devnet scripts' `K_PRUNE=6` default has to rise. Ties between equally voted proposers need a deterministic tie-break, such as the lowest hash.
- *(B) Middle rule:* stage-1 stays faster than (A). Cost: no proof. It can't ship until an independent math review signs off, which costs time and money, and a flaw found later would be a consensus safety bug.

### B2 (D-2). Stage-2's ε budget
The fix itself is mechanical: a fixed geometric k-grid of about 10 values, rate-limited re-evaluation, and ε split across grid × checks. You choose one number:
- Target per-level failure probability: **1e-6 (recommended, the current nominal value)** / 1e-9 / ______
- An independent math review of `lower_bound_from_depths` and the `r′ = k/(2f̄_v)` substitution: [ ] yes, before mainnet (recommended) [ ] no

**Tradeoffs:**
- *1e-6:* keeps today's stage-2 speed. ε bounds the chance that an adversary holding β of the hash power reverts a level stage-2 confirmed. Cost: at one level every ≈20 s (≈1.5M levels a year), a 1e-6 per-level bound allows about 1–2 expected reverts a year against a β-adversary. That's acceptable for a devnet or early testnet and thin for a value-bearing mainnet.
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
- *Median-time-past (11):* stops a single leader dragging time backwards or pinning it, the way Bitcoin does. Cost: chain time trails real time slightly (the median of recent leaders), and there's a little more state to track.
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
- *Defer:* less work now. Cost: every account created before the change stays on fn-dsa 0.2 for good. After E0, migrating means new accounts and users moving their funds by hand.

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
- *Transform yes:* each provider's shard bytes are distinct, so a Sybil operator really has to store n copies to pass n shards' challenges. Providers also can't read the file without K_deal. ChaCha20's CPU cost is negligible. Cost: **the client must never lose K_deal**, because without it the shards can't be turned back into the file, so it needs a wallet backup story. The manifest version bump invalidates existing devnet deals.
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
- **Speed:** throughput rises ≈50× (B4), but the slow confirmation path gets much slower (B1's deeper k plus B4's slower voter chains). Stage-2 carries typical confirmations, and the real numbers come from the multi-machine testnet.
- **Breaking changes:**
  - one genesis reset covers A and C;
  - a breaking wire change for every wallet and signer (C2);
  - a storage manifest version bump (D1).
- **New obligations:**
  - nodes need NTP (B3);
  - storage clients must back up K_deal and be online to repair (D1);
  - light apps trust their RPC node (D3).
- **Not yet chosen:** emission amount (A3, at E0) and the ε number, which can still be tightened before mainnet (B2).

---

## What happens after you answer

1. The packets get implemented in the order **B → A → C → D**. B restores liveness and is needed to trust any further live run. A and C both reset genesis, so they ship in the same reset.
2. Each packet is one feature branch into `dev`, compiled and live-verified on the big machine, following the same procedure as Phase 1.
3. After the four packets, Implementation E0 (production genesis) can start.
