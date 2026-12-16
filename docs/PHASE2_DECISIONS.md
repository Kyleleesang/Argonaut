# Phase 2 — owner decisions brief

**Status: AWAITING OWNER (written 2026-12-15).** This brief covers the **DECISION** items in [DESIGN_REVIEW_2026-09_SPEC.md](./DESIGN_REVIEW_2026-09_SPEC.md). Each one changes the block header, genesis, the safety math, or the signing wire format, so none of them can be implemented until you choose. All other items in the review can be done without your input.

Answer each question by ticking a box or writing a value. One line per question is enough. Each recommendation is the reviewer's default; if you accept every default, write "accept all defaults" at the top.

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

### A2 (D-3). Which mined blocks earn a reward?
- [ ] **Recommended:** all three types, credited by the bridge when a level confirms: the leader proposer, each transaction block ledgered at that level, and each voter block whose vote is on the main voter chain. Fees go to the transaction-block miner instead of being burned.
- [ ] Proposer and transaction blocks only (voter chains stay unpaid, which weakens the voter-chain security argument)
- [ ] Other: ______

### A3 (D-3). Emission schedule
- Subsidy per level: ______ (or "decide at E0").
- **Recommended:** leave the amount open until E0, but implement crediting with a `RewardPerLevel` runtime constant now, so the mechanism exists.

### A4 (D-7). Upgrade path for consensus rules that live in the node binary
- [ ] **Recommended:** header `version` from A1, plus a chain-spec "Prism rules schedule" (level → rules version), plus reading runtime constants such as `SLOT_DURATION` through a runtime API instead of compiling them in, plus a hard-fork runbook in E5.
- [ ] Defer: accept that consensus changes require a coordinated restart and a genesis reset until mainnet.

---

## Packet B: consensus rules

### B1 (D-1). Stage-1 confirmation rule
Today, all m voter chains must vote for the *same* proposer. Two honest miners who see different proposers first split the votes, and the ledger halts. This is most likely the old B-9 "two miners never confirm".
- [ ] **(A) The paper's rule (recommended).** Every chain has *a* k-deep vote on the level, and the leader is the most-voted proposer. k becomes a per-chain depth for ε/m, about 35–45 at β = 0.25 instead of 6. This rule has a published proof (Prism §4.1, Alg. 2). Stage-2 remains the fast path, so typical latency comes from stage-2, not from k.
- [ ] **(B) Middle rule.** Confirm P when its k-deep votes exceed every rival vote plus the chains without a k-deep vote. This keeps confirmation faster than (A), but it has no proof yet and needs an independent math review before it can ship.

### B2 (D-2). Stage-2's ε budget
The fix itself is mechanical: a fixed geometric k-grid of about 10 values, rate-limited re-evaluation, and ε split across grid × checks. You choose one number:
- Target per-level failure probability: **1e-6 (recommended, the current nominal value)** / 1e-9 / ______
- An independent math review of `lower_bound_from_depths` and the `r′ = k/(2f̄_v)` substitution: [ ] yes, before mainnet (recommended) [ ] no

### B3 (D-4). Leader-timestamp bounds
Today one leader can move chain time forward by years, permanently.
- `MAX_STEP` per level: **10 × the expected level interval (recommended)** / ______
- Median-time-past lower bound over the last 11 leaders: [ ] yes (recommended) [ ] no
- Reject gossip whose timestamp is more than **120 s** ahead of local time (recommended) / ______

### B4 (D-6). Block-type split
Today `f_v = f_t = f_p = 1/(m+2)`, so only 1 in 102 mined blocks carries transactions (about 0.35 tx/s, with about 19 min to confirmation).
- [ ] **Recommended:** make `f_t`, `f_p` and `f_v` genesis parameters. Start the devnet at f_t = 50%, f_p = 1% and f_v = 49% split across the m chains, then retune on the multi-machine testnet. Remove the "~seconds" and "70k tx/s" claims from the plans now.
- [ ] Keep the equal split for now (D-6 stays open)

---

## Packet C: accounts and signing (one breaking wire change)

### C1 (D-10). Key rotation and scheme migration
Today account = `blake3(fn-dsa 0.2 pk)` forever. There's no way to rotate a leaked key or migrate off fn-dsa 0.2, which is pre-standard; see the FIPS 206 note in memory and the E spec.
- [ ] **Recommended:** registry `account → (scheme_id, pk)`, with `blake3(pk)` used only as the creation rule. `rotate_key(new_scheme, new_pk, proof_by_new_key)` is authorized by the current key, and a per-account scheme tag selects the verifier host function.
- [ ] Defer to post-E0 (not recommended: every account created before then is stuck on fn-dsa 0.2)

### C2 (D-11). What the signature covers
- [ ] **Recommended:** sign `blake3(DOMAIN ‖ genesis ‖ mode ‖ account ‖ implication)`, use fn-dsa `DomainContext` for off-chain objects, and add genesis and both parties to payment `Voucher`s. Ship this as one change together with C1 and W-4 (an Argonaut-owned payload format with golden vectors).
- [ ] Minimal: only add `mode` and `account` to the signed message

---

## Packet D: storage, time, light clients

### D1 (S-1). Proof-of-storage distinctness
Today one Sybil operator can hold a single copy and pass every challenge for all n shards, and anyone holding a data shard can read the file.
- Per-deal, per-shard keyed transform after RS encoding (`shard_i ⊕ ChaCha20(K_deal, i)`), with roots over the transformed bytes and a manifest version bump: [ ] yes (recommended; there's no real alternative short of PoRep)
- Who can repair a lost shard (D5)?
  - [ ] **Client-run repair (recommended for now):** only the client holds K_deal. This is simplest, and repair needs the client online.
  - [ ] A delegated repair key: K_deal is escrowed so a repair agent can re-derive shards. Repair runs without the client, but this adds key management.
  - [ ] Both, starting with client-run

### D2 (D-8). One clock for all plans
- [ ] **Recommended:** user-facing delays (Vault, Keystone, P-6) use bounded chain timestamps, which become trustworthy once B3 lands. Storage epochs stay in block counts, with constants re-derived from the measured block cadence on the testnet.
- [ ] Everything in block counts
- [ ] Everything in timestamps (storage epochs too)

### D3 (D-9). Light clients and finality proofs
- [ ] **Recommended:** document the trusted full node as the model for Keystone, Anchor and the frontend through mainnet v1. A "Prism confirmation certificate" becomes a research item.
- [ ] Design a confirmation certificate now (research-grade; would delay E)

---

## What happens after you answer

1. The packets get implemented in the order **B → A → C → D**. B restores liveness and is needed to trust any further live run. A and C both reset genesis, so they ship in the same reset.
2. Each packet is one feature branch into `dev`, compiled and live-verified on the big machine, following the same procedure as Phase 1.
3. After the four packets, Implementation E0 (production genesis) can start.
