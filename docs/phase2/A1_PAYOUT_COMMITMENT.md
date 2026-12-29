# A1 in depth: a plain payout address or a 32-byte payout commitment ("private mining")

> **Phase 2 deep analysis, written 2026-12-29** against commit `083c0c5` on `integration/batch-2026-12`. Produced by a research pass, an adversarial fact-check against the code and primary sources, and a revision pass. Figures marked ≈ are estimates and say what they are derived from. Decisions themselves are recorded in [`../PHASE2_DECISIONS.md`](../PHASE2_DECISIONS.md); cross-decision conflicts are in [`CONFLICT_CHECK.md`](./CONFLICT_CHECK.md).
>
> **Superseded in part by the conflict check:**
> - The commitment preimage in §2 uses `genesis_hash`. The conflict check recommends C2's separate `network_id` instead, so a deliberate future fork can change it (CONFLICT_CHECK item 5 and the private-mining verdict).
> - Payout timing under B1 + B4 is about two confirmation lags for a committed payout (≈1.5–2 h at devnet pace) versus one for a plain payout (CONFLICT_CHECK item 7).

## The short answer

**Yes, the commitment option is post-quantum.** A 32-byte hash commitment is built from nothing but a hash function. Quantum computers weaken hash functions far less than they weaken the elliptic-curve cryptography most blockchains use. This commitment would use the same blake3 that already secures Argonaut's proof of work, its Merkle trees and its account IDs.

**Post-quantum security does not separate your two options, though.** Option 1, a plain `AccountId` in the header, is just as post-quantum. Neither option adds elliptic-curve or any other classical public-key cryptography. The decision therefore has to rest on whether the privacy is worth what it costs.

**The privacy is real but narrow.** It has two parts.

- **Real-time anonymity.** While a block is fresh, nobody can tell whose block it is. A rival leader cannot single out your transaction blocks to leave out, and an attacker cannot single out your voter blocks to fork away. This is the part that option 1 cannot easily copy.
- **Delayed attribution.** Your mining history stays sealed until you claim. The claim then opens it for good, because it publishes which account each block paid.

It does nothing against an observer who watches which network peer first broadcasts each block. Under option 1 you can get part of the same effect by paying your blocks to rotating fresh accounts, but that has real limits. Rotating on every block becomes impractically expensive once the production deposits apply. Rotating once a day hides who you are but still shows how many blocks you mined that day.

**The costs are concrete, and they grow with your A2 and B4 choices.** At the planning assumptions in §4:

- Every credited block becomes an escrow entry that a separate transaction has to claim. That is about 5 claims per second, and up to ≈158 million outstanding entries a year if claims lapse.
- Rewards nobody claims need an expiry mechanism.
- Fees must be escrowed too, because under your A2 choice they go to the transaction-block miner.
- Every miner gets a second step and a database of secrets that must be backed up.
- All of this lands in Packet A, which sits between you and E0.

**Nothing you've chosen conflicts with it outright.** It interacts softly with A2, A3, B1, B4, C2, D2 and D3, and A4 is what makes it possible to add later. The B1 interaction is the one to weigh. B1's safety numbers assume that no single party controls more than β = 25% of the total hash power. Visible payouts are how a community notices when one entity is approaching that line, and hidden payouts remove that signal. Zcash explicitly kept its shielded mining-reward recipients public partly for this reason (§3).

**My recommendation is option 1, built so the commitment can be added later.**

- **Make the payout field a tagged type,** `Payout::Account(AccountId)`. It costs 1 extra byte, and it lets A4's header version and rules schedule add a `Payout::Commitment` variant at a scheduled level without a genesis reset.
- **Ship optional payout-account rotation** in the miner tooling.
- **Record the commitment as a future item,** as you did for D1a.

**Four findings apply whichever option you pick.** Carry them into Packet A in their own right:

- The reward inherent must be impossible to duplicate or smuggle in (§5.1).
- Rewards smaller than the existential deposit need somewhere to go (§5.2).
- The new header fields should be ordered so that mining costs one hash compression per attempt (§5.3).
- Any future header change must be enforced when blocks enter the DAG, not when they are credited (§6).

The rest of this document explains each of these claims.

---

## 1. What option 2 is, and why "private mining" is a risky name

### What the option is

Today the Prism `SuperHeader` has five fields: `parents_root`, `content_root`, `timestamp_ms`, `nonce` and `difficulty` (`primitives/prism/src/lib.rs:203-212`). None of them says who should be paid. A1 adds a 1-byte `version` and a 32-byte `payout`.

Under option 1, those 32 bytes are an account ID, so anyone reading the block can see who gets the reward. Under option 2, they are a **commitment**: a value computed from the payee's account plus a secret random number called the **salt**. A commitment looks like random noise. Later the miner "opens" it by revealing the account and the salt, and anyone can recompute the hash and check that it matches.

So option 2 is really **payout privacy through a hiding commitment**. The reward's destination is sealed when the block is mined and unsealed when the reward is claimed.

### Why the name is a problem

In the Prism paper, and in blockchain research generally, "private mining" already means something specific and fairly sinister. It describes **an attacker mining blocks in secret and withholding them**, in order to reverse the public chain or out-race it.

The Prism paper uses it this way throughout:

- Its threat model allows adversarial blocks to be ones "they mined private and release in future round" (docs/Prism.pdf p.5).
- Its central latency argument (§4.1.1, p.7) describes an attacker who will "mine a private proposal block A at the same level, and on each of the voter trees fork off and mine a private alternate chain". It calls this "the m-chain analog to Nakamoto's private attack".
- On p.12 it describes the "private Nakamoto attack, where the adversary withholds a proposer block as well as corresponding forked voter blocks".

The best-known research on selfish mining, Eyal and Sirer's "Majority is not Enough" (2014), also defines it as a pool that keeps "its discovered blocks private, thereby intentionally forking the chain".

This repository already uses "private" in the attacker sense too:

- The stage-2 confirmation module describes "a potential still-hidden private (adversary-withheld) block" (`client/prism-ledger/src/confirmation.rs:8-9`).
- It implements the paper's private-block upper bound, eq. (35), as `v_bar_private` (`confirmation.rs:23-24`).
- A test is named `a_unique_leader_is_never_confirmed_while_a_private_proposer_could_still_beat_it` (`client/prism-ledger/src/confirmation/tests.rs:336`).
- The architecture guide describes stage-2 in terms of a "private-block upper bound" (`docs/ARGONAUT_ARCHITECTURE_GUIDE.md:321`).

A reviewer who reads "private mining support" next to `v_bar_private` could reasonably conclude that the chain helps people withhold blocks. The phrase is sometimes used in your sense: a CoinDesk headline described Zcash's Heartwood upgrade as making "mining private". I saw that only as a search-result title and did not read the article.

**Suggested names.** In code and specs, use **"committed payout"** (for example `Payout::Commitment`), because it says exactly what is in the header. In user-facing docs, use **"hidden payout"**, because it says what the miner experiences. The rest of this document uses those two terms.

---

## 2. Is a committed payout post-quantum?

### Why hash functions hold up against quantum computers

Most blockchains sign with **elliptic-curve cryptography**. Its security rests on the **discrete-logarithm problem**: given a public point P = x·G on a curve, where G is a fixed, publicly known point, find the secret number x. **Shor's algorithm**, a quantum algorithm published in 1994, solves that problem efficiently, so a large enough quantum computer would break those signatures outright.

Hash functions have no comparable mathematical structure to exploit. The best general quantum attack on them is **Grover's algorithm**, which only takes the square root of the cost of a brute-force search. That is why hash-based constructions count as post-quantum, and it is the same reasoning behind Argonaut's choice of Falcon and blake3.

### What the commitment would be, exactly

A design that fits the repository's conventions is:

`c = blake3( DOMAIN ‖ genesis_hash ‖ payee_account ‖ salt )`

The parts of the formula are:

- `DOMAIN` is a fixed label such as `b"argonaut/payout-commitment/1"`.
- `payee_account` is the 32-byte `AccountId`.
- `salt` is at least 32 secret bytes.

blake3 is already used for the block hash (`primitives/prism/src/lib.rs:252-256`) and for account IDs (`primitives/falcon/src/lib.rs:136-138`), so the commitment adds no new cryptographic assumption.

The label and the genesis hash do the same job C2 gives them in signatures. They keep this hash from being confused with any other blake3 use. They also stop a commitment made on one network, say a testnet, from meaning anything on another. blake2-256 would work just as well; blake3 simply keeps things uniform.

### Binding and hiding, in plain terms

A commitment has two jobs: binding and hiding.

**Binding** means that once `c` is in a mined header, nobody can later show that it opens to a different account. It is worth separating two versions of this.

- **Theft binding** asks whether a third party could redirect someone else's reward. To do that, they would need an account they control, plus a salt, that together hash to the victim's `c`. That is a **preimage** search: finding an input that produces a given output.
- **Equivocation binding** asks whether the miner itself could prepare a commitment that opens two different ways. That needs two different inputs with the same output, which is a **collision**. Here a collision would hurt nobody. Each reward can be claimed only once, and it pays whichever account is revealed. It would matter only if a pool had promised its hashers that its commitment opens to a particular payout arrangement.

**Hiding** means that looking at `c` tells an observer nothing about which account it pays.

### The quantum numbers for a 256-bit hash

**Preimage (theft).** Generic attacks on a 256-bit output cost ≈2^256 hash evaluations classically and ≈2^128 with Grover. Grover is also known to parallelise badly: spreading it over P machines gains only about √P. That is a standard result I did not re-check.

An attacker willing to steal any one of many outstanding commitments gets a small further discount. At ≈158 million outstanding entries (≈2^27, from §4), multi-target Grover falls to ≈2^((256−27)/2) ≈ 2^114.

No better attack on blake3 than these generic ones is known. But the designers' formal promise is weaker than these numbers. The blake3 IETF draft (draft-aumasson-blake3-00, Security Considerations) says: "BLAKE3 with an output of at least 32 bytes targets a security level of at least 128 bits for all its security goals." That 128-bit floor covers preimage resistance as well. It matches SHA3-256 for collisions, but it sits below SHA3-256's 256-bit preimage claim. 128 bits is still far beyond any foreseeable attacker, classical or quantum, and `AccountId = blake3(pk)` relies on exactly the same assumption today.

**Collision (equivocation).** Classically, the birthday bound is ≈2^128 evaluations.

The best-known quantum algorithm, **Brassard–Høyer–Tapp (BHT)**, needs ≈2^(256/3) ≈ 2^85 queries in theory. It also needs a table of that size held in quantum-accessible memory. Bernstein's 2009 cost analysis ("Cost analysis of hash collisions: Will quantum computers make SHARCS obsolete?") argues that once hardware cost is counted, BHT is no better than classical parallel collision search.

NIST's post-quantum evaluation criteria use "collision search on a 256-bit hash function (e.g. SHA256/SHA3-256)" as the benchmark for **security category 2**. In other words, NIST itself treats the collision resistance of a 256-bit hash as a post-quantum security level.

**Hiding.** For a real attacker, classical or quantum, testing whether a particular account is behind `c` means searching for the salt. That costs ≈2^256 classically and ≈2^128 with Grover, *for each candidate account*.

There is one subtlety. Picture an imaginary attacker with unlimited computing power who evaluates the hash on every possible salt. With a 32-byte salt and a 32-byte output, a random wrong account still has some salt that produces `c` with probability ≈1 − 1/e ≈ 63%. So this attacker could rule out only about 37% of the wrong candidate accounts.

If you ever want hiding that holds even against that idealised attacker, use a 64-byte salt. It costs nothing in the header, because the salt appears only in the claim. It does make every claim 32 bytes larger: ≈80 → ≈112 bytes for a single claim. That is ≈+5 GB a year of chain history if every block is claimed individually (≈158 M claims × 112 B ≈ 17.7 GB a year instead of ≈12.6 GB).

### Why the salt is mandatory, and how to look after it

Without a salt, the commitment would be `c = H(account)`. The set of possible accounts can be listed, because every account that has ever appeared on chain is public. An observer could compute `H(a)` for every known account in seconds and look for a match. Even a brand-new account would become matchable the moment it appeared anywhere on chain.

The salt also has to be genuinely secret and high-entropy. A counter, a timestamp or a block height can be guessed by brute force. The safe approach is to derive each salt from one high-entropy miner secret with a **key-derivation function** (a KDF: a function that turns one secret into many independent-looking ones), for example `salt_i = blake3::derive_key("argonaut payout salt v1", secret ‖ i)`. Drawing each salt from a cryptographically secure random generator also works, as long as every salt is stored. With a KDF, leaking one salt reveals nothing about the others.

Custody of that secret brings two risks that option 1 does not have:

- **Hot-node compromise.** If the master secret sits on the always-online mining node and that node is compromised, the attacker learns how to open every past and future commitment. That is a privacy loss, not theft, because the commitment fixes the destination account.
- **Losing the secret.** If the secret and the salt database are lost before claiming, those rewards are gone permanently.

Under option 1, the mining node needs only the payout `AccountId`, which is public. The key that controls the funds can live in cold storage and never touch the miner.

### Does the claim need a signature?

No, provided the commitment binds the payee account. The claim reveals only `(account, salt)`, and the runtime credits `account` and nobody else. Suppose someone copies those values from the transaction pool and submits the claim first. They have done the miner a favour, because the money still goes to the miner's account.

So a claim can be an **unsigned extrinsic**: a transaction with no signer, admitted to the pool by a `ValidateUnsigned` check, which here would simply recompute the hash. The repository already has this pattern in `pallets/agg-verify/src/lib.rs:119-154`, though that pallet is not wired into the runtime today (`runtime/src/lib.rs:345-359`).

The design to avoid is a commitment that does not bind the destination, such as `c = H(salt)` combined with "whoever reveals the salt names the destination". That is trivially front-runnable: an observer copies the salt and redirects the money.

Binding a public key instead, and requiring a Falcon-signed claim, would also work. But it adds ≈1.6 KB per claim (an ≈897-byte key plus an ≈666-byte signature). It also ties the commitment to a key rather than an account, which interacts badly with C1's key rotation (see §7).

### Which parts of the end-to-end flow are post-quantum

| Step | What it relies on | Post-quantum? |
|---|---|---|
| Commitment in the header | blake3 | Yes. |
| Proof of work and block hash | blake3 | Yes. A quantum miner would get Grover's speed-up on proof of work, but equally under both options. |
| Crediting at confirmation | The bridge, deterministically, with no cryptography | Not applicable. |
| Claim | No signature at all | Yes. |
| Spending the reward afterwards | Falcon-512 through fn-dsa 0.2 | Post-quantum by design but pre-standard. C1 and E-spec rule 9 (`docs/IMPLEMENTATION_E_SPEC.md:61`) address this. |
| Peer-to-peer network | sc-network: Ed25519 peer identities and libp2p's `Noise_XX_25519_ChaChaPoly_SHA256` handshake (X25519), both elliptic-curve | No, but it does not matter here. Blocks are public anyway, and transport encryption never hid which peer sent a block first. |
| Wallet ↔ node RPC over TLS | Classical key exchange, unless the TLS stack negotiates hybrid post-quantum key exchange | Possibly not. Someone recording a miner wallet's encrypted queries today ("is commitment c mine?") could decrypt them once quantum computers exist, and so link the miner to its commitments. Many modern TLS stacks now negotiate hybrid X25519 + ML-KEM by default (general knowledge, not re-verified). Querying your own node over localhost avoids the question entirely. |

**Bottom line:** the commitment itself is as post-quantum as the chain's accounts. Its privacy breaks for non-cryptographic reasons long before the cryptography matters.

---

## 3. Who does anything like this?

I looked for precedents. Each mechanism below handles the mining payout differently.

### Bitcoin: public coinbase

Every Bitcoin block's **coinbase transaction** (the special transaction that pays the miner) pays a visible output. Explorers such as mempool.space attribute blocks to pools by matching both coinbase "tags" (text the pool embeds in the coinbase) and coinbase payout addresses against a community-maintained list (github.com/mempool/mining-pools). Some identification tools check the address first, because tags are unauthenticated and easy to fake. This public attribution is how the Bitcoin community monitors mining centralisation. Bitcoin also makes coinbase outputs unspendable for 100 blocks (`COINBASE_MATURITY`), to protect against chain reorganisations.

Bitcoin's attribution needs no cryptography, but the coinbase funds themselves are controlled by secp256k1 elliptic-curve keys. Hash-type addresses (P2PKH and P2WPKH) commit to the key with a hash, much like Argonaut's `AccountId = blake3(pk)`, and expose the key only when the coins are spent. Taproot (P2TR) outputs put the public key itself in the output, so it is exposed to Shor's algorithm from the moment the block is mined.

Payout privacy is a live and unsolved topic for Bitcoin pools. An August 2026 Delving Bitcoin proposal, "Silent Payments coinbase", would pay pool hashers to one-time addresses. It notes that the Ocean pool currently pays its hashers in the coinbase to static, reused addresses. It is only a proposal, it relies on secp256k1 key agreement (so it is not post-quantum), and its own author says it does not prevent identifying miners by their payout amounts.

### Zcash: shielded coinbase (ZIP 213, Heartwood, July 2020)

This is the best-known "private mining" upgrade, and it does **not** hide the recipient. Some background helps here. A Zcash shielded output is encrypted, and a **viewing key** is a key that can decrypt it without being able to spend it. The **outgoing viewing key** is the one a sender uses to recover what it sent.

ZIP 213 requires that "full note decryption of shielded coinbase outputs MUST succeed using the all-zero outgoing viewing key". That key is public, so anyone can decrypt the coinbase outputs, and the ZIP says plainly that this means "target addresses and values for all Sapling outputs within the coinbase are revealed".

Its stated rationale is worth quoting, because it supports this analysis. Revealing the outputs "would be necessary to correctly enforce shielded Founders' Reward or funding stream outputs, and it is simpler to enforce this on all outputs. Additionally, this maintains the ability for network observers to track miners and mining pools." In other words, Zcash, the best-known privacy chain, deliberately kept mining payouts public partly so that observers can keep watching mining concentration. That is the same monitoring argument this analysis makes under B1.

The ZIP's privacy advice is also directly relevant to your post-quantum question. It says that users "with threat models that rely on keeping their Sapling address private (for example, to maintain post-quantum privacy), and who are also miners or mining pools, should use a coinbase-specific address when creating blocks." Zcash's own answer to post-quantum payout privacy is therefore a dedicated payout address. That is exactly what option 1 with a dedicated or rotated account gives you.

The privacy benefit Zcash does deliver comes later: the reward lands straight in the shielded pool, and spending it later is unlinkable. Transparent (unshielded) coinbase outputs must still be shielded before they can be spent: a transaction spending them may have no transparent outputs. That was true both before and after Heartwood. ZIP 213 narrowed this rule, and the 100-block maturity rule, so that they apply only to transparent coinbase. Heartwood added the option of mining straight into the shielded pool.

Zcash's shielded cryptography (Sapling, Orchard) is elliptic-curve based, so it is not post-quantum. Since NU6.3 "Ironwood" activated on 28 July 2026, at block 3,428,143, shielded coinbase may go to Sapling or to the new Ironwood pool, and must not contain Orchard outputs. Ironwood was introduced after a soundness flaw was found in Orchard. Its notes are designed to be "quantum-recoverable" under ZIP 2005. That means they leave room for a future recovery protocol, which still has to be designed and activated. It is not post-quantum privacy: spending still relies on discrete-log cryptography.

### Monero: coinbase paid to one-time output keys

Every Monero output, coinbase included, is paid to a one-time public key derived from the recipient's address, so observers cannot see which wallet received a block reward. Coinbase amounts are in the clear: miner transactions use the "RCTTypeNull" type, which carries no amount commitments.

Monero's P2Pool pays every miner in a block's sharing window directly in that block's coinbase, at ≈38 bytes per payout according to the Monero project. This is "fresh address per payout" built into the protocol.

It rests on elliptic-curve key agreement, which depends on the discrete-log problem that Shor's algorithm breaks. A Novi Sad paper makes this point about this family of schemes, and a Monero community funding proposal flags the risk of retroactive deanonymisation: a future quantum computer could link past payments. I saw both sources in search results during the original research but did not read them in full. The underlying point is standard.

### Grin (Mimblewimble): coinbase as a commitment

Grin has no on-chain addresses at all. A coinbase output is a **Pedersen commitment** `C = r·G + v·H`. Here G and H are two fixed, public elliptic-curve points, `v` is the publicly known reward and `r` is a secret only the miner knows. Structurally, this is the closest real-world relative of option 2: a hiding commitment in the coinbase, "claimed" by spending it with knowledge of the secret.

Pedersen commitments are perfectly hiding, but they are binding only *computationally*, on a discrete-log assumption, so binding fails against a quantum attacker. Because the coinbase value is public, such an attacker could recover `r` from `C − v·H` and spend unspent coinbase outputs. Grin deployed "switch commitments" as a hedge. A 2026 ePrint preprint (2026/2173) argues that the security theorem stated for Grin's scheme does not hold. I confirmed the preprint exists and what it claims, not whether it is right.

### QRL: the closest post-quantum precedent pays in the clear

The Quantum Resistant Ledger (QRL) is a proof-of-work chain built around post-quantum hash-based signatures (XMSS). It is therefore the closest existing analogue to Argonaut. Its post-mortem of a 2022 exploit describes how miners are paid: "via a coinbase transaction" that "moves quanta from a special source address" to the miner's QRL address. It is "a special transaction in the block which does not require a signature." That is essentially option 1's design on a post-quantum chain.

The same post-mortem carries a warning that applies to A2 and A3 whichever option you choose. On 2 June 2022, a malformed block carried a second coinbase reward of 25 M QRL. Validation had checked the coinbase "under the assumption it was always the first transaction in the block", so extra coinbase transactions were only weakly validated. The fix was a check that a block contains exactly one coinbase. §5.1 explains why Argonaut's reward inherent has the same exposure.

### Abelian: a lead I could not verify

Abelian is a proof-of-work privacy chain built on lattice-based (post-quantum) cryptography, and its outputs use one-time derived addresses. I could not find a primary source describing how it treats coinbase outputs in particular, so I cannot say whether it hides miner payouts.

### Why the idea is rare

I found **no production chain that puts a hash-commitment payout in the header and has the miner claim it later**. I cannot prove that none exists. I see four reasons for the rarity:

1. **Fresh addresses already work.** In UTXO chains, where each coin is a separate output, paying each block to a fresh address already gives unlinkability with no claim step, so a commitment adds little.
2. **Pools want attribution.** Most hash power sits in pools, which are public businesses and benefit from being seen.
3. **Privacy chains use their general privacy layer.** They handle payout privacy that way, and even Zcash chose to make shielded coinbase recipients public.
4. **The costs outlast the benefit.** Escrow, claims and expiry add state, transactions and user friction, for a benefit that ends at claim time.

Every precedent above that offers payout privacy relies on elliptic curves. The one post-quantum proof-of-work chain I could verify, QRL, pays miners in the clear. Option 2 would arguably be the first post-quantum design of its kind, but mostly because nobody else has found it worth building.

---

## 4. What option 2 would mean in this codebase

### What both options share

Whichever option you pick, A2's crediting path is the same, in four steps:

1. **The miner writes the payout into the header it mines** (`client/prism-miner/src/lib.rs:165-171`). Because the payout is part of the hashed header, nobody can swap it without redoing the proof of work.
2. **The ledger reports each confirmed level.** When a level confirms, the ledger hands the bridge a `ConfirmedLevel`. Today that carries only the level number, the leader's hash, a flat list of transactions and the leader's timestamp (`client/prism-ledger/src/lib.rs:94-109`). For A2 it must also carry the payout and block type of every block that earns a reward.
3. **The bridge passes those to the runtime as an inherent,** using the existing `create_inherents` loop (`node/src/bridge.rs:420-422`). An inherent is data the block builder inserts itself, rather than a transaction a user submits.
4. **Every node builds the same block.** A block received from a peer is adopted only if its hash matches the one this node built (`bridge.rs:456-458`). Confirmed blocks are imported as already final (`bridge.rs:463`), so neither option needs Bitcoin's 100-block wait before mined coins can be spent.

Deterministic building stops a peer from forging a whole block. It does not, on its own, stop a malicious transaction-block miner from slipping a reward-shaped call into the transaction list that every node then applies identically. That gap applies to both options; §5.1 covers it.

The only difference between the options is what the runtime does with each credit. Under option 1, it adds the amount to the payout account's balance. Under option 2, it creates an escrow entry that waits for a claim.

### A fresh salt per block, or a reused commitment

The salt never appears in the header; only `c` does. The miner either chooses a new `c` for each mining template or reuses one.

**With a fresh salt per template,** every block's commitment looks unrelated to every other block's, so nobody can count how many blocks a miner produced or estimate its hash power. Two blocks mined from the same template would share a `c`, but the miner refreshes its template on every accepted block, so that is rare. The cost is one escrow entry, and one claimed opening, per block.

**With a reused commitment,** all of that miner's blocks carry the same `c`. Anyone can then count them and see that "whoever is behind c mined 12% of blocks this week", without knowing who that is. Escrow can be summed into one entry per commitment, which needs much less state. But the first claim publishes the link between `c` and the account forever, so the miner must switch to a new commitment after every claim. A reused commitment behaves roughly like a plain address that stays anonymous until its first use.

### What the claim transaction looks like

A natural shape is a batched, unsigned call: `claim(account, [(level, index, salt), …])`. For each entry, the runtime checks that `blake3(DOMAIN ‖ genesis ‖ account ‖ salt)` equals the stored commitment, then pays `account` and deletes the entry.

- **Size.** A single-entry claim is about 80 bytes. In a batch, each entry is ≈38 bytes, plus 32 bytes once for the account.
- **Who can submit it.** Anyone can. A fresh account with no balance can receive a claim without first needing funds for a fee.
- **Front-running.** Copying someone else's claim is harmless, because the commitment fixes the destination (§2).
- **Spam.** A claim that does not match an unclaimed entry fails a cheap hash check in the transaction pool, and a matching claim can be included only once.

**The fee gap.** One real gap remains: an unsigned claim pays no fee, so transaction-block miners have no reason to include it. Two things help. First, the claim can pay a small inclusion fee out of the escrowed amount, which needs custom fee code. Second, under your B4 split, ≈50% of mined blocks are transaction blocks, and the miner chooses their contents. So any miner with meaningful hash power regularly mines its own transaction blocks and can put its own claims in them. Small miners would still depend on the fee mechanism.

**Issuance accounting.** The runtime should mint at credit time into an escrow pallet account, so that total issuance stays correct. It should also record each entry's amount at credit time, so that a later runtime change to `RewardPerLevel` (A3) cannot reprice unclaimed rewards after the fact.

### How fast unclaimed rewards accumulate

These numbers rest on two planning assumptions, and every "≈" figure below is derived from them.

- **≈20 seconds per level.** Your localhost devnet measured ≈23 s. That says little about a real network, and B1 and B4 will change the cadence.
- **≈100 credited blocks per level.** With B4's f_p = 1%, about 100 blocks are mined per proposer level on average: ≈1 proposer, ≈50 transaction blocks and ≈49 voter blocks. A2 pays all three types.

A year is ≈31.56 million seconds. That gives ≈1.58 million levels and ≈158 million credited blocks a year, or ≈5 every second. Under option 2, each of those blocks becomes an escrow entry. If every block is claimed on its own, that is ≈5 claim transactions per second.

**Live state.** This is the data every full node keeps in its current database. Substrate stores state in a **Merkle-Patricia trie**, a tree that lets each block commit to the entire state with one root hash. Each entry costs more than its raw bytes, because its storage key carries hashed prefixes and the trie keeps branch nodes above it. I estimate ≈100–150 bytes for an escrow entry keyed by `(level, index)` that holds `(c, amount)`.

If every miner claims weekly, about 30,240 levels × 100 ≈ 3 million entries are outstanding at any moment, which is ≈0.3–0.45 GB. If claims lapse for a year, it is ≈158 million entries, ≈16–24 GB. Under option 1, reward state is essentially zero, because credits only change a handful of existing balances. This matters because every full node has to keep its live state fast and available, including the nodes that D3 asks light wallets to trust.

**Chain history.** Every claim also becomes permanent history that archive nodes keep forever. At ≈80 bytes per individual claim, 5 claims a second add ≈12.6 GB a year, and batching brings that down to ≈6 GB.

As a share of block space this is modest. Claims take ≈8 KB per level, against a nominal capacity of ≈50 transaction blocks × 32 KB (`primitives/prism/src/lib.rs:436`) ≈ 1.6 MB, so about 0.5%. Each claim also costs runtime work: a read, a delete and a balance write, on top of the insert at credit time. That is roughly 2–3× the storage writes that option 1 needs for the same rewards.

**An alternative: one Merkle root per level.** Instead of storing 100 entries per level, the reward inherent could store one 32-byte root over that level's `(commitment, amount)` leaves, plus a ≈13-byte "already claimed" bitmap. Each claim would then carry a 7-step Merkle proof (log₂ 100 ≈ 7), which is ≈230 bytes in the repository's `MerkleProof` format.

That caps live state at ≈90 bytes per level, at most ≈140 MB a year whatever claimers do. History grows instead, to ≈300 bytes per claim, or ≈47 GB a year if every block is claimed individually. Fees complicate this design. A transaction block's fee total is known only after its transactions execute, which is after the root would already have had to be built.

### Expiry

Without expiry, state is left behind forever by every lost salt, every lost miner database, and every deliberately unopenable commitment (a miner can simply put random bytes in the header). So option 2 needs a claim window.

Keying entries by credit level makes the cleanup cheap. Each block deletes the ≈100 entries of the level that just expired. That is bounded work in `on_initialize`, the hook that runs at the start of every block. Expired funds are either burned or sent to the E2 treasury.

The costs are of two kinds:

- **A missed deadline costs money.** A miner who does not claim in time loses the reward, so wallets need reminders.
- **The window has to be measured in chain time.** A one-year window is a user-facing deadline, so under your D2 choice it should be measured in bounded chain time (B3), not in levels. That creates one catch-up effect. After a stall, B3's MAX_STEP lets chain time advance by up to 10 expected level intervals per level while it catches up with real time (`docs/PHASE2_DECISIONS.md:85-90`). A single block may then pass the expiry time of ≈10 levels at once, which means ≈1,000 deletions instead of ≈100.

That is still bounded, but the sweep's weight should be budgeted for it, or the sweep should keep a cursor and cap its deletions per block. B3's median-time-past rule keeps timestamps roughly in order, so the mapping from chain time to levels stays manageable.

### Privacy ends at claim time, and network origin leaks regardless

A claim publishes `(level, index, account)`, which permanently links that block to that account. If a miner claims a month of blocks into one account, that month's mining history and hash-power share become public at that moment. If it claims each block into a different account, those accounts stay unlinked only until the miner consolidates them, and Argonaut has no shielded pool or mixer to avoid that step. In practice, a committed payout gives you **delayed attribution, not anonymity**.

The commitment also does nothing about the network itself. An observer with many peers can see which peer first broadcasts each block, and sc-network peer identities are long-lived Ed25519 keys. A miner's blocks can also carry fingerprints: its clock skew in `timestamp_ms`, and the sibling hashes in its Merkle proofs, which reveal parts of its template. Real-time anonymity would also need network-level measures, such as Tor or delayed relaying, and none of that is in scope.

### What hidden payouts genuinely buy while a block is fresh

There is one real-time benefit that the original framing of the option leaves out. When payouts are visible, block producers can tell whose block is whose at the moment it matters.

- **Rival transaction blocks can be skipped.** Under A2, every ledgered transaction block earns its miner a reward and fees. A leader proposer that recognises a rival's transaction blocks by their payout address can refuse to reference them. In Prism a later leader can still reference them, so one leader can only delay a rival, but a miner that leads many levels can delay it often.
- **Rival voter blocks can be forked away.** A2 pays only voter blocks on the main voter chain. An attacker spending its own hash power could fork a specific miner's voter blocks off a voter chain, denying that miner those rewards.

Fresh-salt commitments hide whose block is whose at that moment, so a rival cannot pick targets by payout. The network-origin and timing fingerprints described above could still give a well-connected rival a guess.

Option 1 matches this only with per-block rotation, which the next sections show is impractical at production deposits. A fixed payout account, or per-day rotation, leaves a miner's blocks recognisable once its account for the day is known.

This is the strongest argument for option 2. I judge it a second-order risk at launch, because these attacks cost the attacker revenue or hash power and mainly hurt small miners. But it is a real reason someone might want option 2 later, and it belongs in the future-item note.

### Mining pools

Pools work the same way under both options. The pool puts its own payout into the template, hashers cannot redirect it without redoing the proof of work, and hashers are paid off-chain.

For a pool, a hidden payout is close to worthless, because pools are public businesses. The one genuine advantage of a commitment for pools is expressiveness. Thirty-two bytes can commit to anything, including the root of a payout *list*. That would allow a P2Pool-style decentralised pool that pays many miners per block, which a single `AccountId` cannot name. Option 1 can reach the same place later through a contract "splitter" account (after E4) or a later `Payout::Root` variant (§6).

### Fees under your A2 choice

You chose to pay fees to the transaction-block miner. Under option 2, that miner is a commitment, so **fees must be escrowed too**. Each transaction's fee is added to the escrow entry `(level, index)` of the transaction block that carried it, and every transaction-block miner has to claim fees as well as subsidy.

A complication exists under *both* options:

- **No per-block attribution today.** `ConfirmedLevel.txs` is one flattened list, so the runtime does not know which transaction block each extrinsic came from (`client/prism-ledger/src/lib.rs:97-98`).
- **Inherents must come first.** FRAME requires all inherents to come before ordinary extrinsics. That rule is checked whenever a block is executed (`Executive`'s initial checks), which is the path every re-syncing node takes (`bridge.rs:86-92`). So the bridge cannot slip a "fees now go to X" marker between groups of transactions.
- **Position cannot be trusted.** The bridge skips extrinsics that fail to apply (`bridge.rs:439-440`), so attribution cannot be done by position in the list.

The transaction-to-block mapping therefore has to be supplied up front in the reward inherent, keyed by transaction hash. Today fees are burned (`runtime/src/lib.rs:217`, `FungibleAdapter<Balances, ()>`). The design review cites `:198`, which is now `impl pallet_balances::Config`.

### Miner and wallet experience

**Under option 1,** the miner sets a payout account once, and rewards then appear in its balance as levels confirm. A new node flag is needed either way, because `node/src/cli.rs` has no payout option today.

**Under option 2,** the miner has much more to do:

- derive a salt for each template;
- keep a local database that maps commitments to salts;
- scan the ≈100 entries of every confirmed level for its own commitments;
- build batched claims;
- watch the expiry window;
- back up both the salt secret and the database.

A light or phone wallet that did this scanning would have to tell its RPC node which commitments are its own (see D3 in §7).

The original version of this analysis listed one convenience of option 2: a cold or offline account can receive mining rewards without ever signing. That is true, but option 1 has the same property, because credits go straight to the balance. Option 2 simply does not lose it.

### Header size and layout

The header grows by the same amount under both options. Today's header is 112 bytes in **SCALE**, Substrate's compact binary encoding: 32 + 32 + 8 + 8 + 32. Both options make it 145 bytes (+33), or 146 with the 1-byte tag I recommend. At ≈5 blocks a second, that is ≈165 bytes a second of extra gossip, which is negligible. The extra bytes also push the proof-of-work input from two of blake3's 64-byte blocks to three. Where the nonce sits then matters for mining cost; §5.3 explains why.

### The option-1 alternative: rotating payout accounts

Under option 1, `AccountId = blake3(pk)` already *is* a hash commitment to a key. A fresh account reveals nothing, and it cannot be linked to the miner's other accounts until it spends.

The signer can already derive Falcon keypairs deterministically. `generate_keypair` takes any random generator (`wallet/signer-core/src/lib.rs:35-41`), and `dev_keypair` (`:56-60`) shows the pattern of seeding ChaCha20 from 32 bytes. So miner software could pay each block, or each day's blocks, to `account(derive(seed, i))`. There would be no escrow, no claims and no expiry, and rewards would be spendable immediately.

The fact-checker showed this is not as cheap as I first said, because of three production costs:

- **The existential deposit (ED).** This is the minimum balance Substrate requires for an account to exist. At E0 it becomes 1 CENT = 10^10 base units = 0.01 ARG (`docs/IMPLEMENTATION_E_SPEC.md:126-128`); today's 500 base units (`runtime/src/lib.rs:196`) is a dev value. Every fresh account's first credit must reach the ED (§5.2).
- **The key deposit.** Each fresh account's first spend is a bootstrap-mode transaction of ≈1.65 KB (`docs/IMPLEMENTATION_E_SPEC.md:41-44`). With the current setting `AUTO_REGISTER_ON_BOOTSTRAP = true` (`runtime/src/extensions.rs:49-57`), that first spend also registers the key and holds a deposit. At E0 the deposit is `deposit(1, 917)` = 20 CENTS + 917 MILLICENTS ≈ 0.209 ARG (`docs/IMPLEMENTATION_E_SPEC.md:134-138`). It comes back only through one more transaction per account, `deregister_key` (`pallets/falcon-registry/src/lib.rs:133-151`).
- **The sweep fee.** Each of those bootstrap transactions also pays a fee.

**A worked example for a miner with 1% of the hash power.** That miner produces ≈1% × 158 M ≈ 1.58 M blocks a year, about 4,300 a day.

- **Per-block rotation** means ≈1.58 M fresh accounts a year. Each must receive at least 0.01 ARG on its first credit. Sweeping them takes ≈1.58 M × 1.65 KB ≈ 2.6 GB of the miner's own transactions, plus fees. About 1.58 M × 0.209 ≈ 330,000 ARG of key deposits would sit locked until deregistered. That is impractical.
- **Per-day rotation** means 365 accounts, ≈0.6 MB of sweeps and ≈365 × 0.209 ≈ 76 ARG held in deposits, which is cheap. But each day's ≈4,300 blocks all pay one visible account in real time. Anyone can count them and estimate the miner's share for that day (≈1%), and a rival who works out the day's account can target those blocks. It hides *who* the miner is, not *how much* it mined that day.
- **Fresh-salt commitments (option 2)** for the same miner mean ≈1.58 M escrow entries and claims a year. Until the claims, nothing can be counted. If the miner claims into one account, the counts become public at claim time. If it claims into rotating accounts to stay unlinked, it is back to per-block rotation's account costs.

So the precise comparison is this. Compared with per-day rotation, fresh-salt commitments also hide the per-block count until the claim, and hide whose block is whose in real time. Compared with per-block rotation, which is impractical at production deposits, they add only the window between mining and claiming.

One more caveat applies to rotation. Deterministic Falcon key generation depends on fn-dsa consuming randomness the same way across versions, and that is not guaranteed before fn-dsa 1.0. The wallet should therefore store the derived public keys rather than rely on re-derivation alone.

---

## 5. Three requirements for Packet A, whichever option you choose

### 5.1 Exactly one reward inherent, and nothing that can impersonate it

This is the QRL lesson applied to Argonaut. Each node builds its own block with Substrate's block builder and imports it with `StateAction::ApplyChanges` (`node/src/bridge.rs:461-465`). That path does not re-run the block through the runtime. Transaction-block contents are arbitrary bytes chosen by whoever mined the transaction block, and the bridge pushes each one through the runtime's ordinary apply path (`bridge.rs:424-441`). A malicious miner could therefore put a copy of the reward call in a transaction block as an ordinary unsigned extrinsic, and every node would apply it identically.

I checked polkadot-sdk stable2412's source while revising this, and three facts matter:

- **The runtime does not reject a late inherent.** `Executive::apply_extrinsic` does not reject an inherent that arrives after ordinary extrinsics. The "inherents first" check runs only in `execute_block`'s initial checks, which the bridge's own build-and-import path does not run.
- **Unsigned calls pass the generic gate.** The `ValidateUnsigned` code generated by `construct_runtime` returns `Ok(())` at dispatch time for any call that has no validator of its own. Its comment says that "pre-dispatch should not stop inherent extrinsics".
- **The inherent checks never run here.** `PrismBridgeVerifier` (`node/src/bridge.rs:158-181`) never calls the runtime's `check_inherents`, so `ProvideInherent::check_inherent` does not run in this node at all.

So the guard has to live in the reward call itself. The pattern to copy is `pallet_timestamp::set`. It is `DispatchClass::Mandatory`, it asserts "Timestamp must be updated only once in the block", and `on_finalize` asserts that it ran (verified against stable2412).

For the reward pallet, that means five rules:

1. The bridge always emits exactly one reward inherent per block, even an empty one. It is always pushed before any transaction, which `bridge.rs:420-424` already guarantees.
2. The call is `ensure_none` and Mandatory-class.
3. The call fails if a "credited this block" flag is already set.
4. The runtime computes the amounts from `RewardPerLevel` and the block types, rather than trusting amounts supplied in the call.
5. Optionally, `on_finalize` asserts that the flag was set.

A smuggled second copy then fails dispatch. Because a Mandatory call that fails is reported as `InvalidTransaction::BadMandatory`, the block builder rolls it back and leaves it out of the block (verified in `sc-block-builder`'s `push`). The extrinsic can never be included, so it cannot later trip the inherents-first check on nodes that re-sync.

### 5.2 Rewards below the existential deposit

pallet_balances will not create an account from a credit below the ED. Depending on which balances call the pallet uses, such a credit is either silently dropped or fails. With a fixed, long-lived payout account this is a non-issue after the first credit. It bites fresh or rotated accounts under option 1, and claims into fresh accounts under option 2.

Here is an illustration only, since neither the amount nor the split is decided. If `RewardPerLevel` = 1 ARG and voters share 25% across ≈49 voter blocks, each voter block earns ≈0.005 ARG, which is half the E0 ED.

There are three ways to handle this, and the A2/A3 design should pick one deliberately:

- **Accumulate.** The runtime can hold sub-ED credits per payout account in a pending map until they reach the ED. That costs a little state.
- **Require existing accounts.** The runtime can require payout accounts to exist already, sending credits for non-existent accounts to a pending map or to the treasury.
- **Size rewards against the ED.** The smallest reward share can be kept above the ED. The E spec notes that changing the ED after genesis is disruptive (`docs/IMPLEMENTATION_E_SPEC.md:126-128`).

### 5.3 Header field order sets mining cost per attempt

blake3 processes a short input in 64-byte blocks, one after another. A miner that changes only bytes in the last block can cache the result of the earlier blocks and pay one compression per attempt.

Today the 112-byte header puts the nonce at bytes 72–79, inside the second and final block. An optimised miner could therefore cache the first block. The reference miner does not do this yet: it re-hashes the whole header on every attempt (`client/prism-miner/src/lib.rs:165-172`).

If the new fields were simply appended after `difficulty`, the 145–146-byte header would leave the nonce in block 2 and add a block 3. That means two compressions per attempt, roughly double the miner work. Because difficulty is relative, this has no effect on security, but it does double the energy spent per block.

Placing the 32-byte fields first and `timestamp_ms` and `nonce` last avoids this. For example, put `version`, `payout`, `parents_root`, `content_root` and `difficulty` in bytes 0–129, and `timestamp_ms` and `nonce` in bytes 130–145. Both fast-changing fields then sit in the third block, and mining stays at one compression per attempt. The order is fixed at genesis, so it is worth deciding deliberately in A1's implementation. It applies equally to both options.

---

## 6. Reversibility: can you start plain and add committed payouts later?

**Yes, without a genesis reset, if a few things are done now.**

### Make the payout extensible

SCALE encodes an enum as a 1-byte variant index followed by the value. So if you encode the payout as `Payout::Account(AccountId)`, it costs 1 byte. Adding `Commitment(H256)` later as variant 1 leaves every existing header's bytes, and therefore every existing block hash, unchanged. Make the reward inherent's target an enum in the same way, so that a runtime upgrade can learn the new variant.

Putting `version` first in the header is the more general tool, because a later version can change the layout freely. A per-payout tag is still needed if miners should be able to choose plain or committed on each block.

### Activate the new variant through A4

At a scheduled level L, three things happen:

- The node release has learned to decode variant 1 and pass it to the bridge.
- A runtime upgrade (`set_code`) adds the escrow and claim pallet. Like changes to A3's `RewardPerLevel`, this needs no genesis reset.
- The E5 hard-fork runbook coordinates the binary upgrade.

### Activation must be enforced when blocks enter the DAG

The original version of this analysis proposed enforcing the "not before L" rule only when the bridge credits a block. The fact-checker showed that would be unsafe, and I agree.

Between the node release and level L, old and upgraded nodes share the network. Suppose a single miner, malicious or just misconfigured, mines a variant-1 block before L. Old nodes cannot SCALE-decode it, so they drop it. Upgraded nodes would decode it, pass it through `validate_block`, and insert it into the DAG. `validate_block` is stateless and has no level to check against (`primitives/prism/src/lib.rs:440`).

If that block is a voter block, its votes count on one side only. If it is a proposer block, it can become leader on one side only. The two populations then compute different leaders and different ledgers. Because every node finalizes its derived blocks immediately (`bridge.rs:463`), the split before activation is permanent. A crediting-time check would block only the reward, not the block's influence on consensus.

So upgraded nodes must reject variant 1 before L at the moment of DAG acceptance, exactly as old nodes do. Checks at crediting time are only a second line of defence. That requires a level that every block can be checked against, and there are three ways to get one:

1. **A stateful check at DAG insertion.** Proposer and transaction blocks reveal their proposer parent, so their level is known once that parent is in the DAG. Voter blocks would need a rule such as "the highest level voted along this block's voter chain". That is workable but intricate.
2. **An explicit level or epoch field in the header.**
3. **Revealing each voter block's proposer parent.** Every header already commits to all m + 2 parents, proposer parent included, through `parents_root` (`primitives/prism/src/lib.rs:204`: "voter 0..m-1, tx, proposer"). A voter block simply reveals and proves only its voter-chain parent (`:239-240`). Adding the proposer parent's hash plus its ≈230-byte Merkle proof would give every block a level that can be checked without state, at ≈260 extra bytes per voter block.

The same problem applies to A4's version check generally, so it should be solved once, in Packet A.

### Two caveats for the A4 runbook

**Protocol names.** Prism's network protocol names include a hash of the consensus parameters (`client/prism-network/src/lib.rs:29-48`, D-5). If the rules schedule is fed naively into that hash, every hard-fork announcement splits upgraded nodes from the rest when they *restart*, not when level L arrives. A deliberate protocol-name or version bump at L is useful, because it makes the fork visible. Feeding the whole schedule into the hash at startup is not.

**Nodes that don't upgrade fork; they don't fall silent.** Prism finality is local: each node finalizes its own derived chain. Non-upgraded nodes, including any non-upgraded miners, keep confirming their own ledger after L and end up on a permanently finalized fork. Their users can be double-spent against. The E5 runbook must get node operators, exchanges and wallets upgraded before L, and must make the fork detectable.

### The asymmetry is smaller than I first said, but it still favours starting plain

A4 keeps every past rule version in the node binary (`docs/PHASE2_DECISIONS.md:54`). The runtime half is different. Substrate re-executes historical blocks with the runtime code stored on chain at that height, so a later runtime upgrade can drain or expire the escrow and remove the pallet, and old blocks still replay correctly with the old code. What must live in the node binary forever is the node-side half of any payout variant you ever activate: header decoding, Prism validation, and the bridge's rules for building credit inherents.

Starting plain and adding commitments later brings back that same permanent node-side burden from L onward. Starting plain still wins, because you pay that cost only if you ever decide you want commitments. What can never be undone is that blocks mined before L stay publicly attributed.

---

## 7. Interactions with your other choices

**A2 (reward all three block types; fees to the transaction-block miner): a soft interaction, and the biggest cost multiplier.** A2 is what produces ≈100 escrow entries per level; with proposer and transaction blocks only, it would be roughly half that. A2's fee choice means fees need escrow too. Voter-block rewards are probably the smallest shares, which makes them the most likely to fall below the ED in fresh accounts (§5.2). The reward-inherent guard in §5.1 is an A2 requirement under either option.

There is also a separate point that has nothing to do with commitments. A2's "fees to the miner" contradicts the E spec's planned E2.4 routing, which sends 80% to the treasury and burns 20% (`docs/IMPLEMENTATION_E_SPEC.md:250-252`). One of the two documents will need to change.

**A3 (`RewardPerLevel` constant, amount chosen at E0): a soft interaction.** Escrow must store each amount at credit time, so that a later change to the constant cannot reprice unclaimed rewards. A Merkle-root design would need the per-level subsidy recorded. Minting into escrow at credit time keeps total issuance honest. Whatever amount and split are chosen at E0 should be checked against the ED (§5.2).

**A4 (header version, rules schedule, runtime API, runbook): an enabling interaction, not a conflict.** A4 is what lets option 2 be added later rather than now (§6). It also brings the requirements to enforce activation at DAG acceptance, to bump protocol names deliberately, and to handle the permanent fork with non-upgraded nodes.

**B1 (the paper's stage-1 rule, k ≈ 35–45): a soft interaction, and the most decision-relevant one.** Payout latency is the same under both options, because both credit at confirmation; option 2 then adds the claim step on top. The subtler point concerns β, the largest share of total hash power that the security analysis assumes an adversary controls. B1's k ≈ 35–45 and B2's ε = 1e-6 are both computed at β = 0.25.

Plain payouts let the community watch for a visible entity approaching that line, the way Bitcoin observers track pools by payout address, and the way Zcash's ZIP 213 explicitly preserved. Hidden payouts remove that signal. The signal is voluntary and can be spoofed under either option, because a large miner can split its payouts across many accounts. But plain payouts make visibility the default.

**B2 (ε = 1e-6, math review): no interaction.**

**B3 (MAX_STEP, median-time-past, the future-drift limit): a soft interaction through expiry.** A chain-time expiry window inherits B3's catch-up behaviour, so the expiry sweep should be sized for ≈10 levels' worth of entries in a single block (§4).

**B4 (f_t / f_p / f_v as genesis parameters; 50% / 1% / 49%): a soft interaction.** The number of blocks per level is roughly 1 ÷ f_p, so f_p directly sets the number of escrow entries and claims per level; halving f_p to 0.5% would double them. f_t = 50% is also what lets most miners include their own claims in their own transaction blocks.

**C1 (registry account → (scheme_id, pk), with key rotation): no conflict, provided the commitment binds the `AccountId`.** That is the recommended design, and rewards then follow the account through any key rotation. Binding a *public key* instead, with the claim signed by that key, would conflict with rotation, because the old key might no longer control the account. So bind the account, not the key.

**C2 (domain-separated, genesis-bound signing; ships with C1 and W-4): a soft interaction.** An unsigned claim falls outside C2's signing format, but the commitment's preimage should follow C2's conventions: a domain label plus the genesis hash. Its encoding should also get golden test vectors under W-4. These are known-answer examples that every implementation must reproduce.

There is a timing wrinkle. Packet A is implemented before Packet C, so any domain label fixed in A would be fixed before C2 standardises the naming. If a commitment is ever built, decide the convention once. Under option 1, the issue does not arise now.

**D1a (storage transform, deferred) and D1b (client-run repair): no interaction.**

**D2 (hybrid clock): a soft interaction.** A claim-expiry window is a user-facing deadline, so under your rule it should be measured in bounded chain time, which depends on B3, not in levels.

**D3 (trust a full node through mainnet v1): a soft interaction.** A wallet that asks someone else's node which commitments have been credited reveals its commitments to that node. That node could also hide credits until they expire. Miners run full nodes, since the miner is part of the node, so this mainly hurts a future "mine into my phone wallet" experience.

**Summary: no hard conflicts.** The one way to *create* a conflict would be to bind a key instead of an account, which your C1 choice already rules out. The real cost is that option 2 would enlarge Packet A, which shares the A + C genesis reset ahead of E0.

---

## 8. Recommendation

**Choose option 1 (plain payout), structured so that a committed payout can be added later.**

### What to build in Packet A

1. **Extensible header fields.** Add `version: u8` and `payout: Payout` with a single variant, `Payout::Account(AccountId)`, for 146 bytes in total. Order the fields so that `timestamp_ms` and `nonce` sit in the last 64-byte block (§5.3). Make the reward inherent's target an enum too.
2. **A guarded reward inherent.** Emit exactly one reward inherent per block, Mandatory-class, failing on a second call, with amounts computed in the runtime (§5.1). Handle sub-ED credits deliberately (§5.2).
3. **Activation at DAG acceptance.** Design A4's activation check so that it is enforced when blocks enter the DAG and every block type has a checkable level (§6). That serves every future header change, not only payouts.
4. **Miner and wallet tooling.** Give the miner a payout flag, and give the wallet tooling an optional rotation mode with a fresh derived account per day or per payout period. Store the derived public keys rather than relying on re-derivation. Document plainly that per-day rotation hides who the miner is, not how much it mined that day.

### What to record as the future "committed payout" item

Record it next to D1a, with the design rules this analysis arrived at:

- **Bind the account.** The commitment binds the `AccountId`, not a key.
- **Domain separation.** Its preimage is domain-separated and genesis-bound, following C2's conventions, with W-4 golden vectors.
- **Salts.** The salt is at least 32 bytes (64 if hiding must hold even against unbounded attackers), derived from a high-entropy miner secret with a KDF or drawn from a secure random generator. The master secret should be kept off the hot mining node where possible.
- **Claims.** Claims are unsigned, admitted by `ValidateUnsigned`, and pay their inclusion fee from the escrowed amount.
- **Escrow.** Escrow is keyed by `(level, index)`, with fees added to the entry of the transaction block that carried them and amounts fixed at credit time.
- **Expiry.** Expiry is measured in bounded chain time, with a per-block cap on the sweep.
- **Activation.** Activation happens at a scheduled level and is enforced at DAG acceptance.
- **Why it might be wanted.** The note should also record the real-time targeting benefit, because that is the reason someone might want this later.

### Why

**Post-quantum security does not distinguish the options.** Both are exactly as post-quantum as Argonaut's accounts. The commitment's privacy fails for non-cryptographic reasons, such as the claim and network origin, long before blake3 would.

**The privacy gain is narrow.** It covers the window between mining and claiming, plus real-time anonymity against rivals who would target your blocks. It ends at the claim, and it does not hide where a block entered the network. Option 1 with per-day rotation already hides miner identity cheaply. What it cannot hide is daily hash share or real-time block ownership.

**The costs are concrete and grow with your A2 and B4 choices.** They come to ≈158 million escrow entries and ≈5 claims a second, ≈6–13 GB a year of claim history (≈18 GB with 64-byte salts), and up to ≈16–24 GB of live state if claims lapse, plus expiry, fee escrow, wallet scanning and salt custody, all in a larger Packet A ahead of E0.

**The precedents point the same way.** Zcash deliberately made shielded coinbase recipients public so that miners and pools stay trackable. For post-quantum payout privacy, it recommends a dedicated coinbase address. QRL, the closest post-quantum proof-of-work chain, pays miners in the clear.

**Starting plain is cheaper to reverse.** Adding commitments later costs one scheduled hard fork, plus node-side code that you carry only if you decide you want the feature.

**If you still want option 2 from day one,** nothing you have chosen blocks it. Follow the design rules above, and budget for a new pallet, fee attribution and wallet scanning tooling inside Packet A. Either way, the requirements in §5 and the DAG-acceptance rule in §6 apply.

**Conflicts with your other choices:** none. The only way to create one would be binding a key rather than an account, which your C1 choice already rules out.

---

## Appendix: which external facts I verified

**Re-verified while revising this analysis:**

- **ZIP 213 rationale and privacy advice.** I checked the exact rationale ("necessary to correctly enforce shielded Founders' Reward or funding stream outputs … Additionally, this maintains the ability for network observers to track miners and mining pools") and the privacy advice that mentions post-quantum privacy and a coinbase-specific address.
- **ZIP 213 rules.** Heartwood narrowed the empty-transparent-outputs and maturity rules to transparent coinbase. After NU6.3, coinbase may contain Sapling or Ironwood outputs and no Orchard outputs.
- **NU6.3 "Ironwood".** It activated on 28 July 2026 at block 3,428,143, with ZIP 2005 quantum-recoverable notes. This comes from news coverage (The Block, crypto.news, Cryptonomist) and from ZIP 213's own text. Those sources agree that recoverability is not post-quantum security today.
- **blake3's formal security claim.** The IETF draft (draft-aumasson-blake3-00) says it targets "at least 128 bits for all its security goals".
- **QRL's coinbase design and its June 2022 exploit,** from QRL's own post-mortem: an unsigned coinbase to the miner's address, a second 25 M QRL coinbase accepted because validation assumed the coinbase came first, and a fix that checks for exactly one coinbase.
- **polkadot-sdk stable2412 behaviour,** from the source code:
  - `Executive::apply_extrinsic` has no late-inherent rejection, and the inherents-first check sits only in `execute_block`'s initial checks.
  - The generated `ValidateUnsigned::pre_dispatch` falls back to `Ok(())`.
  - `pallet_timestamp::set` is Mandatory-class with the "only once in the block" and `on_finalize` assertions.
  - `BlockBuilder::push` includes an extrinsic only when the runtime returns no validity error.
- **In this repository:** `PrismBridgeVerifier` does not call `check_inherents` (`node/src/bridge.rs:158-181`, and a grep of `node/src` finds no `check_inherents`).

**Verified during the original research, and confirmed by the fact-checker:**

- ZIP 213's all-zero outgoing-viewing-key rule, and its statement that target addresses and values are revealed.
- Heartwood's activation at block 903,000 in July 2020 (from search-result listings).
- The libp2p Noise protocol name `Noise_XX_25519_ChaChaPoly_SHA256`, and Substrate's default Ed25519 node key.
- NIST's category-2 definition.
- The BHT paper (arXiv quant-ph/9705002).
- Bernstein's 2009 paper (title and listing only; I read secondary summaries of its argument).
- Eyal and Sirer's selfish-mining definition.
- Grin's switch-commitment documentation, and the existence and claim of ePrint 2026/2173.
- That Grin has no addresses and its reward amounts are public.
- Monero P2Pool's coinbase payouts (≈38 bytes per payout).
- That mempool.space matches both coinbase tags and payout addresses. My original wording, which said the address came first, was corrected: the address-first ordering comes from a different tool.
- Bitcoin's 100-block `COINBASE_MATURITY`.
- The Delving Bitcoin "Silent Payments coinbase" proposal and its stated limitations.
- The CoinDesk "mining private" headline (seen only as a search-result title).

**Not verified, or only partly verified:**

- That Monero coinbase outputs go to one-time keys, and that coinbase amounts are cleartext ("RCTTypeNull"). This is consistent with general knowledge and secondary sources, but I did not check it against the Zero to Monero text.
- The Novi Sad paper and the Monero community funding proposal on retroactive deanonymisation. I saw both in search results but did not read them in full; the underlying point is standard.
- How Abelian handles coinbase privacy. I found no primary source.
- That Grover search parallelises only as √P. This is a standard result I did not re-check.
- That major TLS stacks negotiate hybrid post-quantum key exchange by default. This is general knowledge, not re-verified.
- Whether the Grin preprint's critique is correct.
- Whether any obscure chain uses header hash-commitment payouts. I found none, which is not proof that none exist.

All the numbers marked ≈ are derived from 20 s per level and ≈100 credited blocks per level, which are planning assumptions, not measurements. The ED and key-deposit figures are the E0 values the E spec commits to (`docs/IMPLEMENTATION_E_SPEC.md:126-138`). The reward-split figures are illustrations only, because the amount and split are still undecided.
