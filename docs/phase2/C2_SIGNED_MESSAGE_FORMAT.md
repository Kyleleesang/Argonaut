# C2: what a signature covers (design-review item D-11, bundled with C1 and W-4)

> **Phase 2 deep analysis, written 2026-12-29** against commit `083c0c5` on `integration/batch-2026-12`. Produced by a research pass, an adversarial fact-check against the code and primary sources, and a revision pass. Figures marked ≈ are estimates and say what they are derived from. Decisions themselves are recorded in [`../PHASE2_DECISIONS.md`](../PHASE2_DECISIONS.md); cross-decision conflicts are in [`CONFLICT_CHECK.md`](./CONFLICT_CHECK.md).
>
> **Superseded in part by the conflict check:**
> - C2 and C1 disagree on three points: v2 context host function vs prehash labels, upgrading to fn-dsa 0.4.0 vs pinning 0.2.0, and recording the payer's key epoch at channel open vs verifying against the current key. Resolve them before Packet C (CONFLICT_CHECK item 5).
> - Signing `spec_version` means each runtime upgrade drops about one confirmation lag of in-flight transactions under B1 + B4 (CONFLICT_CHECK item 10).

## What you are deciding

Every Argonaut signature is a Falcon signature over a 32-byte digest, which is a fixed-size hash of a message. C2 decides what goes into that message.

**Option 1** is the brief's recommendation (`docs/PHASE2_DECISIONS.md:122`). It replaces today's accidental layout with a signed-message format that Argonaut owns and documents:

- Every transaction digest starts with an Argonaut label and names the network (the genesis hash), the signing mode (registry or bootstrap) and the account.
- Payment vouchers also name the network and both parties.
- Each type of signed object gets its own fn-dsa "domain context", a short label that the signature scheme itself mixes in.
- The wallet library offers only typed signing functions ("sign this transfer", "sign this voucher") instead of "sign these bytes".

It ships as one breaking change together with C1 (key rotation) and W-4. W-4 is the wallet-review item that says today's signing format is implicit, untested, and broken for large calls.

**Option 2** is the minimal one (`:123`). It adds only the mode and the account to the transaction message. That fixes the one attack that works against transactions today. It leaves vouchers, domain separation and ownership of the format for a second breaking change later, possibly after E0. E0 is the production-genesis milestone, after which genesis resets stop being free.

## The short version

I recommend option 1, in packet C, together with C1 and W-4. Reading the code changed several details, and you should know them before you commit.

1. **Transactions already commit to the genesis hash, but by accident of ordering.** Eight extensions come after `CheckFalconSignature` in the runtime's list (`runtime/src/lib.rs:371-378`). So the signed bytes already include the spec and transaction versions, the genesis hash, the era's checkpoint block hash, the nonce and the tip. For transactions, adding genesis explicitly is defence in depth, not the closing of an open hole. The real cross-network hole is in payment vouchers, which carry no genesis at all.
2. **Vouchers already have a label inside their hash (`argn/voucher/v1`).** What's missing is a label on transactions, and separation that the signer enforces. Today the wallet library exposes functions that sign any raw digest. A digest you were asked to sign "for a voucher" or "for a login" could really be a transaction.
3. **The mode re-wrap attack is real but cheap for the victim today.** It costs them ≈0.04% more fee on a plain transfer, and their transaction takes about twice the block space. It becomes dangerous with C1, and the rule C1 needs to stop it is subtler than a simple "reject bootstrap if registered" (section 5.1).
4. **C2 is coupled to C1 and to the storage provider daemon in ways you need to decide on.** A key rotation invalidates vouchers that a provider has already served data against. A stale voucher left on disk after a network reset can stop a provider from ever storing the genuine ones.
5. **The fn-dsa library has moved on.** Argonaut locks fn-dsa 0.2.0, and 0.4.0 (July 2026) changed how the signed message is hashed. Packet C should decide whether to upgrade before generating C2's golden test vectors. Otherwise every vector and signature breaks again at the upgrade.
6. **I recommend two additions to option 1.** First, a format version that both the signed bytes and the transaction itself carry, so a later fix doesn't force everyone to switch on the same block. Second, a "bind, don't carry" rule for vouchers: the verifier rebuilds genesis and both parties from chain state, so nothing extra travels over the wire.

Everything that breaks today lives inside this repository. There is no frontend signing yet, no third-party wallet and no hardware wallet, so this is the cheapest moment this change will ever have. Nothing in C2 conflicts with your other choices. There are three interactions you should know about (A1 sequencing, A2 fee attribution and A4's runtime upgrades); section 5 covers them.

---

## 1. What is signed today

### 1.1 A few terms first

- A Substrate transaction carries a **call** (the action, such as "transfer 5 ARG to Bob") plus a list of **transaction extensions**. Extensions are small checks such as "is the nonce right?", "can the sender pay the fee?" and "is this the right chain?".
- Each extension can contribute **explicit data**, which travels inside the transaction (the nonce, the tip, the era).
- It can also contribute **implicit data**, which signer and verifier both know without sending it (the genesis hash, the runtime's spec version, the hash of the block where the transaction's validity window starts).
- The **nonce** is a per-account counter that stops the same transaction from running twice.
- The **era** is that validity window. A *mortal* transaction expires a fixed number of blocks after a checkpoint block. An *immortal* one never expires.
- **SCALE** is Substrate's compact binary encoding. "SCALE-encoded" just means "turned into bytes the standard Substrate way".
- A transaction has a **preamble** that says how it is authorized. In the classic **Signed** preamble, the signature sits outside the extensions and the SDK checks it. In the newer **General** preamble, there is no outer signature, and an extension (here `CheckFalconSignature`) does the checking itself.
- A **host function** is native code compiled into the node binary that the WebAssembly runtime calls by name and version number. Falcon verification is one (`primitives/falcon/src/lib.rs:151-165`). Changing a host function means shipping a new node binary, not just a runtime upgrade.

### 1.2 The transaction message: the "implication"

In polkadot-sdk stable2412, each extension's signature check sees what the SDK calls the **implication**. That is the call, plus the explicit and implicit data of every extension that comes *after* it in the list. It does not include the extension's own data, or that of any extension before it. For a General-preamble transaction, the base of the implication is `TxBaseImplication((extension_version, call))`.

Argonaut's list is `SignedExtra` at `runtime/src/lib.rs:367-379`, and `CheckFalconSignature` comes first (`:370`). The eight after it are:

- `CheckNonZeroSender` (`:371`)
- `CheckSpecVersion` (`:372`)
- `CheckTxVersion` (`:373`)
- `CheckGenesis` (`:374`)
- `CheckEra` (`:375`)
- `CheckNonce` (`:376`)
- `CheckWeight` (`:377`)
- `ChargeTransactionPayment` (`:378`)

So the bytes Argonaut hashes and signs are, in order:

1. the extension-version byte;
2. the call;
3. the explicit data of those eight (era, nonce, tip);
4. their implicit data (spec version, transaction version, genesis hash, era checkpoint hash).

Both modes hash this with blake3 and verify it: registry mode at `runtime/src/extensions.rs:152-153`, bootstrap mode at `:167-168`. The design review's older citation `extensions.rs:124,139` is stale, because the file shifted with the W-3 changes. W-3 was the review item about auto-registration charging the key deposit before the fee.

To make that concrete, here is a registry-mode `transfer_keep_alive` from Alice to Bob. The numbers are ≈ estimates from the field sizes:

- extension version: 1 byte;
- the call: ≈45 bytes (pallet and call index, Bob's 33-byte address, a compact amount);
- the explicit tail: ≈4 bytes (a 2-byte mortal era, a 1-byte nonce, a 1-byte tip);
- the implicit tail: 72 bytes (4 + 4 + 32 + 32).

That's ≈122 bytes, hashed to 32 and signed. The smallest possible General message is ≈78 bytes: a 2-byte call, 3 bytes of explicit data and the 72 implicit bytes.

The client rebuilds this byte string by hand in `client/chain-client/src/extrinsic.rs:65-88`:

- the eight explicit parts at `:65-74`;
- the implicit parts at `:75-84`;
- the version constant at `:86`, with the encoding at `:87`.

It then reassembles the full extension tuple by position at `:99-109`. The same construction appears in `node/examples/submit_transfer_registry.rs:93-119`, whose header comment (`:14-27`) says plainly that the format was worked out from the SDK's tuple internals. That is W-4's complaint: Argonaut's signing format is a side effect of SDK internals, not something Argonaut owns.

**What is not signed:** anything inside `CheckFalconSignature` itself. That means which variant was used, `RegistryMode { sig, account }` or `Bootstrap { sig, pk }` (`extensions.rs:83-94`), and the `account` field. Both modes produce identical signed bytes for the same transaction, and that is the root of the re-wrap attack in 2.1.

**The extension-version byte is not fixed.** It is 0 only because the SDK's `new_transaction` constructor stamps 0, and Argonaut's builder copies that constant (`extrinsic.rs:86`). In stable2412's `unchecked_extrinsic.rs`, the decoder reads whatever byte the transaction carries and never compares it with a constant. The `Checkable` step passes it straight through into the format, and from there it becomes part of the signed implication. So a transaction whose version byte is 7 decodes fine, and its signature simply covers the 7. That's harmless today, but it means "the transaction message starts with 0x00" is a convention, not a rule (see 2.3 and 3.7).

### 1.3 Genesis is covered, but only because of the order of the list

Because `CheckGenesis`, `CheckSpecVersion`, `CheckTxVersion` and `CheckEra` sit after `CheckFalconSignature`, every registry-mode or bootstrap-mode signature already commits to the genesis hash, both version numbers, the nonce, the tip and the era checkpoint. The client confirms it: `extrinsic.rs:79-80` puts `genesis_hash` and `checkpoint_hash` into the implicit tail. So cross-network replay of transactions is already blocked, as long as the genesis hashes differ (see 2.4).

The protection depends on an ordering rule that nothing writes down: an extension only signs over the extensions after it. Reordering the list wouldn't fail silently. The client builders type the tail by hand and assemble the tuple by position, so a reordering would either stop them compiling or, if only the runtime were edited, make every client signature fail to verify. The weaker point is that no test checks *what* is signed. The runtime unit tests bypass the real pipeline (1.8). Whoever repaired the builders after a reordering could drop genesis from the signed bytes, and nothing would flag it.

Putting genesis explicitly into an Argonaut-owned message, and adding mutation tests (3.5), removes that fragility. It also keeps the format stable if a future SDK upgrade changes how the implication is encoded. For transactions the honest framing is "defence in depth". For vouchers, genesis really is missing.

### 1.4 The classic Signed path and W-4's 256-byte trap

The older path still exists: the classic Signed preamble with `ArgonautSignature::FalconWithKey` (`primitives/falcon/src/lib.rs:36`). It is checked in `Verify::verify` (`:106-115`), which computes `blake3(msg)` and verifies the Falcon signature over it.

The catch is what the SDK passes in as `msg`. In stable2412, the SDK replaces any signed payload longer than 256 bytes with its `blake2_256` hash before handing it over. So for a large payload, the runtime checks `blake3(blake2_256(payload))`.

Meanwhile the `falcon-sign` CLI (`node/src/falcon_sign.rs:51`) and `signer-wasm::sign_payload` (`wallet/signer-wasm/src/lib.rs:60-73`) both call `sign_bootstrap`, which signs `blake3(payload)` over the full payload (`wallet/signer-core/src/lib.rs:69-75`, `:124-132`). The classic payload carries ≈77 bytes of fixed overhead: ≈5 bytes of extension data, the two 4-byte versions, the 32-byte genesis hash and the 32-byte checkpoint hash. Any call longer than ≈180 bytes therefore makes these tools produce signatures that the chain rejects. Examples are `register_key` (≈901 bytes of call), `settle` (which carries a ≈666-byte voucher signature) and `create_deal` with many shards. The General path in chain-client doesn't have this bug, because it hashes the full implication with blake3 and never prehashes.

There is a second, smaller problem. The classic payload starts with the call, and the call starts with the pallet index. `System` is pallet 0 (`runtime/src/lib.rs:347`). A General message starts with the extension-version byte, which (1.2) can be anything. So under the same empty context and the same blake3 hash, the two formats can share a first byte. Turning that into an attack would need a contrived call layout, and it would consume the victim's nonce. I don't think it can be exploited in practice. It is still one more concrete reason to retire the classic path and give every format a real label.

For C2 this means two things. First, the new format's specification must say "blake3 over the full message bytes, never the SDK's prehash". Second, `FalconWithKey` is a third message format that shares the same keys and the same empty domain. W-4 already recommends deprecating it. Section 3.8 explains why it should be rejected by policy rather than deleted from the type.

### 1.5 Vouchers and retrieval requests

A payment voucher is the off-chain "I authorize this much cumulative spending on this channel" note that a storage client hands a provider for each stretch of data it receives.

- **Fields:** `Voucher { channel_id: u64, cumulative: u128 }` (`primitives/storage/src/lib.rs:133-136`).
- **Signed digest:** `blake3(DS_VOUCHER ‖ SCALE(voucher))`, where `DS_VOUCHER = b"argn/voucher/v1"` (`:47`, `:140-145`). Here `‖` means "followed by".
- **Signing:** `sign_digest` under the empty context (`client/chain-client/src/channels.rs:109-121`, `wallet/signer-core/src/lib.rs:87-97`).
- **Verification:** the same digest is checked on-chain in `settle` (`pallets/payment-channels/src/lib.rs:207-211`) and off-chain by the provider (`client/storage-provider/src/channel_auth.rs:59-61`).
- **Size of the signed input:** always exactly 39 bytes (15 + 8 + 16).

Two things are missing:

- **No network.** Channel ids come from a global counter that restarts at 0 on every network (`NextChannelId`, `pallets/payment-channels/src/lib.rs:151-152`). A voucher for "channel 5" means nothing more specific than that.
- **No parties.** The payer is bound only implicitly, because the signature must verify under the payer's key. The payee is bound only through the on-chain record for that channel id (`settle` requires `who == channel.to` at `:192`). Nothing in the signed bytes says who the money is for.

A `RetrievalRequest` (`primitives/storage/src/lib.rs:197-207`) carries `channel_id`, `root`, `offset`, `length`, the voucher and the signature. The signature covers only the voucher, not the request, so a voucher works like a bearer token on its channel. That's acceptable because the provider meters per channel, not per data range (`client/storage-provider/src/protocol.rs:216-226`), and the connection is encrypted (5.9). C2 doesn't need to change it.

### 1.6 The empty context and the raw signing functions

fn-dsa takes a **domain context**: a label of up to 255 bytes that is mixed into the signature, so that a signature made under one label can never verify under another. In fn-dsa 0.2.0 (`fn-dsa-comm` source), the hash input for a raw message is:

`nonce ‖ hash of the public key ‖ 0x00 ‖ length of the context (1 byte) ‖ context ‖ message`

So the context is length-prefixed, and the public key is bound into every signature. SHAKE256 is the hash function Falcon uses internally.

Argonaut uses the empty context, `DOMAIN_NONE`, everywhere. The host function hard-codes it (`primitives/falcon/src/lib.rs:157`, `:162`), and signer-core uses it too (`wallet/signer-core/src/lib.rs:95`). Two public functions sign whatever they are handed:

- `signer_core::sign_digest` signs any 32-byte digest;
- `signer-wasm::sign_payload` signs blake3 of any hex blob.

A transaction signature is just a signature over `blake3(bytes)` under that same empty context. So any component that lets another party call either function becomes a transaction-signing **oracle**: a service that signs whatever it is given (2.3).

### 1.7 Which fn-dsa, and why it matters now

Argonaut locks fn-dsa 0.2.0 and its sub-crates (`Cargo.lock:3375-3418`). crates.io lists 0.3.0 (2025-01-26) and 0.4.0 (2026-07-22). In 0.4.0, `fn-dsa-comm` first computes a 64-byte "message representative": SHAKE256 over the public-key hash, a 0x00 flag, the context length, the context and the message. It then hashes the nonce together with that representative. That is a different construction from 0.2.0's single pass, so signatures made with 0.2.0 won't verify under 0.4.0. The README's 2026-07-22 note says the code was adjusted to a new "best guess" at the FN-DSA draft, may change again, and keeps no backward compatibility before 1.0.

C2's design survives this. The context is still length-prefixed and at most 255 bytes in 0.4.0, and the blake3 label inside Argonaut's own message doesn't depend on the signature scheme. What doesn't survive is the golden vectors (3.5). If packet C generates vectors on 0.2.0 and the upgrade comes later, every vector and every signature breaks again, possibly after E0. Before E0 an upgrade costs a genesis reset. After E0 it becomes a C1 scheme migration. I haven't checked whether 0.4.0 also changes key encodings or key generation, which would change addresses, including the deterministic dev accounts.

### 1.8 Nothing tests the real message today

The runtime tests sign `blake3(call)` and pass `TxBaseImplication(&call)` straight to `validate` (`runtime/src/tests.rs:63-72`). That isn't the message the real pipeline builds, which starts with the version byte and includes the eight later extensions.

The existing golden vector (`wallet/signer-core/src/tests.rs:205-229`) pins fn-dsa's key and signature bytes, but no transaction format. A **golden vector** is a fixed input together with its exact expected output, checked into the repository so that any drift fails a test. So today, a change in how the SDK encodes the implication would break every wallet without a single test failing.

W-4 is right that Argonaut needs a round-trip test through `Executive` and golden vectors for the formats. `Executive` is the runtime's top-level block executor, and a test through it runs the same decode, validate and apply path as a real node.

---

## 2. The attacks, concretely

### 2.1 The mode re-wrap

**Who can do it, and how.** Anyone who sees the transaction can do this, which in practice means anyone. Transactions are gossiped through the pool and then sit in Prism transaction blocks permanently. The attacker also needs the victim's public key, which is public: it's in the registry's `Keys` map (`pallets/falcon-registry/src/lib.rs:81`) or in any earlier bootstrap transaction of theirs.

The attack has three steps:

1. Alice, whose key is registered, submits a registry-mode transfer T1 carrying `RegistryMode { sig, account: A }`.
2. Mallory copies T1 byte for byte but replaces that first extension with `Bootstrap { sig, pk: Alice's pk }`, producing T2.
3. T2 verifies. The signed message is identical, because the implication never includes `CheckFalconSignature`'s own data. Bootstrap mode computes the account as `blake3(pk) = A` (`extensions.rs:166`) and checks the same digest (`:167-168`).

**Why every deduplication layer misses it.** Each layer keys on the transaction's bytes or hash, and T2's bytes differ from T1's:

- The Substrate pool identifies transactions by hash.
- Prism miners split the pool into 8 queues by `blake3(tx) % 8` (`client/prism-miner/src/lib.rs:42-46`; the rotation through 8 queues is at `node/src/service.rs:494-498`). With probability 7/8 the copy lands in a different queue, so a different miner can include it at the same time as the original.
- The ledger deduplicates within a level by `blake3(tx bytes)` (`client/prism-ledger/src/lib.rs:275-289`), so both copies survive into the level.

Only the nonce ties them together. Whichever copy comes first in the leader's order executes, and the other fails the nonce check and is skipped with no fee (`node/src/bridge.rs:424-441`). There is never a double spend, but Alice doesn't control which copy runs.

One mitigation comes from my knowledge of the SDK, and I didn't verify it: pool entries with the same (account, nonce) tag replace each other by priority. I did verify the priority formula in stable2412's `pallet-transaction-payment`. Priority is (tip + 1) × the number of such transactions that would fit in a block, counting by weight or by length, whichever is smaller. With Argonaut's 3.75 MiB limit for normal transactions (`runtime/src/lib.rs:145-146`, 5 MiB × 75%), length is the binding limit:

- ≈5,200 for a ≈754-byte registry transfer;
- ≈2,400 for the ≈1,621-byte bootstrap copy.

That's about 2.2×, so a node that sees both copies keeps Alice's. The attack window is the gossip race. Because Prism transaction blocks are permanent once mined, a miner that snapshotted its pool during the race keeps the copy. And a miner can simply put the copy into its own block, with no race at all.

**What it costs Alice.** The copy is longer by the 897-byte key plus its 2-byte length prefix, minus the 32-byte account: ≈867 bytes. Fees today are placeholders, with one fee unit per byte and one per unit of weight (`runtime/src/lib.rs:219-220`), so the length adds ≈867 units. The bootstrap variant also declares 200,000 weight against registry mode's 100,000 (`extensions.rs:121-123`), adding 100,000 more.

The base fee per transaction is the SDK's `ExtrinsicBaseWeight` of 108,157 ns, which is ≈1.08×10⁸ units. A `transfer_keep_alive` adds ≈1.6×10⁸ of its own weight. That's my estimate from the stock `pallet_balances` weights, which this runtime uses (`runtime/src/lib.rs:207`), including one storage read and one write. So the total is ≈2.7×10⁸, and the extra (≈1.01×10⁵) is ≈0.04%. Even for a call with no weight of its own it stays under ≈0.1%. That's trivial, and E1's fee retuning (the weights-and-fees milestone) could change the ratio.

Block space matters more. A registry transfer is ≈750-850 bytes; the runtime test asserts at most 850 (`runtime/src/tests.rs:303`). The bootstrap copy is ≈1,620 bytes. A 32 KiB Prism transaction block (`MAX_TX_BLOCK_BYTES`, `primitives/prism/src/lib.rs:436`) holds ≈43 of the first but only ≈20 of the second.

**The practical harm** is mostly confusion. Alice's wallet watches T1's hash, which may never land, while T2 executes. A wallet that automatically resubmits a "dropped" transaction with a fresh nonce would pay twice.

Your A2 choice pays fees to the transaction-block miner, and that creates a much larger incentive than the re-wrap's ≈0.1%. Any miner gains by copying other people's pending transactions into its own transaction blocks, re-wrapped or byte-identical, hoping its copy is ordered first and collects the whole fee. That exists with or without the re-wrap, and A2's fee-attribution rule has to settle it (5.3).

**After C1 it gets worse, through the same root cause.** Bootstrap mode verifies the inline key without ever consulting the registry. If Alice rotates from a leaked key pk1 to pk2, a thief holding pk1 can still sign fresh bootstrap transactions, because `blake3(pk1)` is still A. Binding the mode into the signature doesn't fix that on its own. C1 needs a rule about which accounts may use bootstrap mode at all. That rule is subtler than "reject bootstrap if the account has a registered key", and section 5.1 explains why.

The reverse re-wrap, bootstrap to registry, works only if the key is already registered. It lowers the fee, so it's harmless.

### 2.2 Cross-network voucher replay

**Scenario A: this already happens on devnet resets.**

1. Provider P's daemon keeps vouchers in `<dir>/<channel_id>.voucher`, keyed only by channel id (`client/storage-provider/src/vouchers.rs:9-10`, `:67-69`). The directory lives under the daemon's data directory (`client/storage-provider/src/main.rs:350`) and survives a genesis reset.
2. Dev keys are deterministic (`wallet/signer-core/src/lib.rs:56-60`), so "alice" is the same account on every devnet.
3. After a reset, Alice registers her key again and opens a channel to P. She has to register: the provider only serves payers with a registered key (the `NoPayerKey` check in `channel_auth.rs:71-95`), and the settler skips payers without one (`client/storage-provider/src/settler.rs:149-152`). If her new channel gets the id of an old file, for example 0 when hers is the first channel anyone opens on the new network, the collision starts.
4. P's settler finds the old file. It checks only `to == me` and that the voucher exceeds what has been claimed (`settler.rs:125-135`), and submits it without verifying it locally. The signature verifies, because the voucher has no genesis. P is paid `min(old cumulative, new deposit)` for data it never served on this network.

There is a second effect, which is worse for the provider. `VoucherStore::record` only stores a voucher strictly higher than the one already held for that channel id (`vouchers.rs:80-89`), and the retrieval handler treats "not stored" as success and keeps serving (`protocol.rs:245-252`). So if the stale voucher's cumulative is higher, it shadows every genuine voucher Alice sends. P serves her, never persists her real vouchers, and settles only the stale one. Today that stale settle succeeds and Alice overpays. After C2 it fails (3.4), and P loses everything it served on that channel.

On a devnet this is harmless, but it is the mechanism in action.

**Scenario B: a testnet voucher used on mainnet.** Mallory runs a provider on both networks, and Alice reuses her key on both, which is natural since addresses are just `blake3(pk)`. On testnet, Mallory collects Alice's vouchers for channel 7, which are worth only testnet tokens. On mainnet, `settle` requires the caller to be `channel.to` (`:192`), so Mallory needs mainnet channel 7 to run from Alice to Mallory.

Channel ids come from a shared counter that anyone can advance by opening channels, so Mallory can steer the id Alice's next channel receives. She can also keep a stock of old vouchers and settle whichever ones match. A hit lets her take up to that channel's whole deposit without serving anything, where the normal protocol would let a non-serving provider take only one pre-paid stride. A stride is the 1 MiB billing unit (`primitives/storage/src/lib.rs:160`). `fetch.rs` sizes each deposit to one shard's worth of strides (`client/argonaut-store/src/fetch.rs:77-78`), which bounds the loss to about one shard's retrieval price per hit. Binding the network closes this.

**Scenario C: an id collision on a single network.** This one is mostly a reliability bug, not theft. The client predicts its channel id by reading `NextChannelId` before its `open` transaction is mined (`fetch.rs:80-81`). The S-6 review item (retrieval and payment-channel hardening) already notes this.

Suppose Alice fetches from providers P and Q at once, both fetches predict id N, and Q's `open` lands first. Channel N then runs from Alice to Q, and Alice sends P vouchers labelled N. Honest P refuses them, because it isn't the payee (`channel_auth.rs:78-80`), so Alice's fetch fails.

Could a dishonest P that is secretly the same operator as Q profit? Hardly, because vouchers are cumulative. `settle` pays `min(cumulative, deposit) − claimed` (`pallets/payment-channels/src/lib.rs:213-218`). Q can only collect the single highest voucher on channel N, never the sum of the P-stream and Q-stream vouchers, and never more than channel N's deposit, which Alice put up for Q anyway. If P really served data, Alice ends up paying the larger of the two streams rather than both, so she underpays. If P served nothing, it holds at most the one pre-paid stride that any provider can take under this protocol. `fetch.rs:102-106` signs each stride's voucher before receiving the data.

So binding `to` into the signed bytes turns this case into a clean signature failure and makes the signed intent explicit, but it doesn't prevent a real theft. The real fix for the collision is to read the id from the `ChannelOpened` event (`pallets/payment-channels/src/lib.rs:166`) or to let the client choose a salt.

### 2.3 Cross-context confusion and blind signing

Today vouchers and transactions can't be confused, but only by accident. A voucher's signed input is always 39 bytes (1.5) and a transaction message is at least ≈78 (1.2), so their pre-images can never be equal. That's a property of today's sizes, not a design. (My earlier draft said the separation came from first bytes. That's wrong, since the transaction's first byte can be anything.)

**The real risk is blind signing.** Section 1.6 showed that `sign_digest` and `signer-wasm::sign_payload` sign whatever they're given, under the same empty context transactions use. Suppose a browser wallet (frontend milestone F2) or a "Meter" SDK lets a web page request a signature over a digest or a raw blob. Meter is the metered-payments dApp, `docs/DAPP_CATALOG_SPEC.md:114`, `:733`. A malicious page can then submit the message bytes of `transfer_keep_alive(attacker, everything)` for the user's account, wrap the returned signature in a registry-mode transaction, and submit it. The frontend spec does require the wallet to decode and display calls before signing (`docs/FRONTEND_DAPP_SPEC.md:265-269`). But that's a user-interface rule, and the cryptographic API doesn't enforce it.

How much this matters depends on the custody tier (`docs/FRONTEND_DAPP_SPEC.md:444-449`). At Tier 0, where keys sit in the dApp page itself (the F2 deliverable), a malicious page already holds the key, so an oracle adds nothing. The risk becomes real once keys leave the page. That happens at Tier 1, a separate wallet origin with popup approvals and the F6 production-hardening requirement before mainnet value, and at Tier 2, a browser extension. The typed-only API must be in place by F6. Because every tier reuses the same signer core (`:442`), doing it in C2 gets it into all tiers for free.

Ethereum lived through exactly this. MetaMask disabled `eth_sign` (raw hash signing) by default in 2023 after phishing kits abused it, and now marks it deprecated. EIP-712, Ethereum's typed-data signing standard, prefixes structured messages with `0x19 0x01` precisely so they can never collide with an encoded transaction.

The fix has three parts:

- typed signing functions (`sign_transaction`, `sign_voucher`, `sign_rotation_proof`), each of which builds its own message;
- no public raw-digest signing function;
- a context that the signer picks according to the type of request.

The fn-dsa context is what makes the last part enforceable inside the signature scheme. A signature made under `argonaut/voucher/v2` cannot verify as an `argonaut/tx/v1` signature, whatever bytes were hashed.

### 2.4 Forks that share a genesis

Genesis binding gives **no protection** across a contentious fork, where the community splits and both sides continue from the same history, because both sides have the same genesis hash. Here is what does and doesn't separate them:

- **Nonces** stop a transaction from running twice on one chain, but not from running once on each side.
- **Mortal eras** help partly. Argonaut's builders use a 2,048-block window: `BlockHashCount` is 2,400, rounded up to a power of two and halved (`extrinsic.rs:57-61`, `runtime/src/lib.rs:129`). A transaction whose checkpoint block comes *after* the split exists on only one side. One whose checkpoint comes *before* it stays valid on both sides for up to 2,048 blocks. At the localhost devnet's ≈23 s per level, with one Substrate block per confirmed level, that would be ≈13 hours. That pace isn't representative, and B1 and B4 will change it.
- **Immortal transactions** are valid on both sides forever. Argonaut's builders never produce them; `Era::immortal` appears only in a test (`runtime/src/tests.rs:274`). A third-party builder could, though. I recommend a rule that wallets and builders never emit immortal transactions, and optionally a runtime rule that rejects them.
- **The spec version** separates the two sides only if one of them upgrades its runtime. Under your A4 choice, consensus-rule changes happen through the node's rules schedule, not through a runtime upgrade, so a fork over consensus rules can leave both sides on the same spec version.
- **Vouchers** have no era and no nonce. A voucher for a channel that existed before the split can be settled on both sides. That's the ordinary fork-split problem, since the payer's deposit exists on both sides. A channel opened after the split might collide by id with a different channel on the other side, and binding both parties covers that case.

**The ETHW precedent belongs here, not under genesis binding.** After Ethereum's September 2022 proof-of-stake merge, the proof-of-work fork (ETHW) still ran a copy of the Omni bridge. BlockSec's write-up describes it. That contract checked the source chain id against a value stored in its own storage when it was deployed, not against the live chain id from the `CHAINID` opcode (EIP-1344). The stored value was identical on both chains. In BlockSec's example, one attacker sent 200 WETH through the Omni bridge on Gnosis chain, replayed the same message on the PoW chain, and received 200 ETHW. The write-up gives no total and no count of replays.

A genesis hash would have been identical on both sides too, so genesis binding wouldn't have helped. The lesson for Argonaut is that `network_id` must be a separate field that one side of a fork can change, and that verifiers must read it from the chain's current state each time rather than caching it.

**What other chains do.** Bitcoin Cash made a new signature-hash flag, `SIGHASH_FORKID` (0x40), mandatory at its 2017 split (UAHF requirement REQ-6-2), together with a new BIP143-style digest. As a result its signatures fail on Bitcoin and vice versa. BCH's own fork id is 0. The 24-bit fork-id field exists so that later forks can choose their own value. Ethereum's EIP-155 puts the chain id into the signed transaction hash. Substrate's own answer is the mortal era plus `CheckGenesis`.

**My recommendation.** Don't build fork machinery now. Give the signed format a `network_id` field, held as a runtime value initialized to the genesis hash. A deliberate future fork can then change it with a runtime upgrade and a format-version bump. That's cheap insurance.

One caveat: a genesis hash is only as unique as the genesis state. Two devnets built from the same binary with the same dev allocations get the **same** genesis hash. The Prism parameters live in the chain spec's `properties`, which are metadata and don't enter genesis storage. That's fine for devnets, but E0 and every public testnet must have genuinely distinct genesis state, for example a network-name or salt value in genesis storage.

---

## 3. Tradeoffs and risks of option 1

### 3.1 The coordinated breaking change: what actually breaks

The break is wide but entirely inside this repository. The frontend under `web/` doesn't sign anything yet. Here is what changes, grouped by layer.

**The runtime and primitives.** `runtime/src/extensions.rs` builds the new message and gains new `CheckFalconSignature` variants. `primitives/falcon` gains a version-2 verify host function that takes a context (3.2), and the classic path is retired by policy (3.8). `primitives/storage::voucher_signing_payload` and the `settle` call in `pallets/payment-channels` adopt the new voucher message. The runtime tests are rewritten to go through `Executive`. `pallets/payment-channels/src/tests.rs:56-58` (voucher signing) and the voucher digest test in `primitives/storage/src/tests.rs:63-71` change as well.

**The wallet.** `wallet/signer-core` loses its public raw-digest signing and gains a transaction builder, typed signing functions and golden vectors. `wallet/signer-wasm` replaces `sign_payload` with typed calls. `node/src/falcon_sign.rs` becomes a structured offline signer (3.3) or is retired.

**The clients.** In `client/chain-client`, `extrinsic.rs` builds the new message and `channels.rs` signs the new voucher. `client/argonaut-store` follows through chain-client. In `client/storage-provider`, `channel_auth.rs`, the voucher store and the settler change (3.4 and 5.8).

Several **sign-mode selection sites** must also change in the same packet, because C1's bootstrap rule depends on them (5.1):

- `client/storage-provider/src/main.rs:262-270`, which picks the mode by whether the account is a registered *provider*, not whether its key is registered;
- `main.rs:326`, which always uses bootstrap mode for `register_provider`;
- `client/storage-provider/src/watchtower.rs:105-115`;
- `client/argonaut-store/src/main.rs:148-168`, which reads the key registry but can race against a pending auto-registration.

The examples in `node/examples/submit_transfer*.rs` change too. The dev-only sr25519 builders in `command_helper.rs` and `benchmarking.rs` change if you keep them.

**CI and documentation.** The CI workflow `.github/workflows/check.yml` builds signer-wasm (`:61-79`) and should also run the new vectors natively and in WebAssembly.

The docs that describe the old signing path need updating:

- `README.md:93`, `:223`;
- `wallet/README.md:12`;
- `docs/ARCHITECTURE.md:276`, `:317`;
- the architecture guide's §2 (`docs/ARGONAUT_ARCHITECTURE_GUIDE.md:72-160`, which describes `FalconWithKey` at `:100`, `:118` and `:147`);
- the E6 tooling plan, which currently promises an SDK covering bootstrap-mode `FalconWithKey` (`docs/IMPLEMENTATION_E_SPEC.md:366-368`).

**What does not change:** addresses stay `blake3(pk)`, and keystore files stay valid. C2 changes only what gets signed. (C1 separately changes how clients find an account after rotation; see 5.1.)

Genesis resets are free until E0, so the "everyone switches at once" moment is simply packet C's reset. The thing to manage is the size of the change, not its timing. I'd split it into commits on one branch:

1. the format spec, domain registry and golden vectors;
2. the signer-core builder;
3. runtime verification plus the `Executive` test;
4. vouchers and the provider daemon;
5. C1 rotation on top.

### 3.2 The host function, and what happens to nodes that don't upgrade

The context is hard-coded as empty inside the version-1 verify host function (`primitives/falcon/src/lib.rs:155-165`). Using a context on-chain therefore needs a version-2 sibling. That includes vouchers, which are verified on-chain in `settle`. So even the brief's phrase "fn-dsa context for off-chain objects" implies this change. The W-6 rule in the same file (`:140-147`) says never to edit version 1 in place, so that old blocks replay identically.

Operationally, a version-2 host function has to be in every node binary *before* any runtime that imports it is enacted. A node without it can't execute the new runtime, so it stops importing blocks and falls out of sync. Before E0 this costs nothing, because the genesis reset means everyone starts a new binary anyway. After E0 it means a coordinated node release first, then the runtime upgrade once enough nodes have it, and that procedure belongs in A4's E5 hard-fork runbook (E5 is the node-operations milestone).

Three things want host-function changes: C1's scheme dispatch, C2's context, and a possible fn-dsa upgrade (1.7). They should land as one versioned set in packet C, so you pay for this once.

### 3.3 Offline, hardware and air-gapped signers

Hardware wallets aren't a constraint yet. The frontend spec records Falcon on secure elements as not currently feasible and names the offline signer as the interim path for high-value operations (`docs/FRONTEND_DAPP_SPEC.md:449`). The E spec plans air-gapped key generation for genesis keys (`docs/IMPLEMENTATION_E_SPEC.md:162-166`).

The real issue is that today's offline tool is a blind signer. `falcon-sign --payload-hex` signs whatever bytes the online machine hands it (`node/src/falcon_sign.rs:34-38`, `:51`). After C2 it should take a structured "unsigned transaction" file containing the call, network id, versions, nonce, era, mode, account and scheme. It should rebuild the message itself and show what it is about to sign, including which network, before signing. That needs a self-describing format: a version byte, the network id in plain form, and mode constants written out as numbers. It's a modest amount of work, and it is what makes an air-gapped key ceremony meaningful rather than ceremonial.

A hardware signer that receives only a digest can't apply a label hidden inside that digest. It can apply a context if the request type selects the context, which is another argument for using the fn-dsa context and not relying only on a label inside the hash. Large calls are fine for small devices: `create_deal` with 64 shards is ≈2.6 KB, and blake3 can hash a message as a stream.

**Pre-signed transactions have a shelf life, and runtime upgrades shorten it.** Every signature already commits to the spec version (`CheckSpecVersion`, `runtime/src/lib.rs:372`). So every runtime upgrade invalidates transactions that are in flight or that were signed offline and not yet submitted. Under A4, constants such as `SLOT_DURATION` are read through a runtime API, so changing them is a runtime upgrade (`set_code`). E1's fee retuning works the same way. Air-gapped workflows therefore need to sign close to submission and avoid upgrade windows. The mortal era already limits them to 2,048 blocks. This is the price of a safety feature: committing to the spec version stops a transaction signed under old call semantics from executing under new ones. I'd keep it and document it, not remove it.

### 3.4 Pre-signed transactions and vouchers in flight at the cutover

Before E0 the risk to transactions is close to zero, because the cutover is a genesis reset that invalidates every old transaction anyway. The hazard is **state left on disk**: the provider's voucher directory from scenario A.

After C2, old-format vouchers fail `settle` with `BadSignature`. The settler doesn't see dispatch results. It sees only that `claimed` never advances, so it treats the failure as a stall. It then retries with exponential backoff up to once an hour, forever, paying a fee each time, and logs that the cause is "likely NothingPaid" (`settler.rs:136-145`), which would be wrong. Worse, as scenario A showed, a stale voucher with a higher cumulative stops the provider from ever storing the genuine vouchers for that channel id. The provider loses the revenue as well as the fees.

The fix belongs in packet C:

- Key the voucher store by (network id, channel id), or keep one folder per genesis.
- Verify each voucher locally against the current format and the payer's key before recording it and again before settling.
- Drop or quarantine any voucher whose signature doesn't verify, instead of retrying it.

After E0, the same kind of change would need a window during which the runtime accepts both formats, and a grace period for unsettled vouchers that providers hold. That is only possible if the transaction tells the verifier which format it uses (3.7).

### 3.5 Golden vectors and the domain registry

For each signed type, golden vectors should pin the structured inputs, the canonical message bytes in hex, the digest, the context string, a signature made with a seeded random generator, and whether it verifies. The signed types are:

- a transaction in registry mode;
- a transaction in bootstrap mode;
- a voucher;
- a rotation proof;
- later, the A1 payout claim and the iroh-id binding, if those become signed objects.

Falcon signatures are randomized, so the digest is the stable thing to pin across library versions. The signature is reproducible only for a fixed generator seed and a fixed fn-dsa version. The frontend spec's planned vector format, `(seed, call_scale, ctx, expected_extrinsic_hex)`, already includes the context and requires native and WebAssembly builds to agree bit for bit (`docs/FRONTEND_DAPP_SPEC.md:277-282`). Decide the fn-dsa version (1.7) before generating these vectors.

Add two kinds of negative test alongside them:

- **Mutation tests** change each bound field (nonce, genesis, mode, account, tip, era, the payee of a voucher) and assert that the digest changes. They catch a future reordering of the extension list or a builder that silently drops a field.
- **Cross-domain tests** check that a voucher signature never verifies as a transaction, and the reverse.

Add the `Executive` round-trip test W-4 asks for as well.

The **domain registry** should be one module holding every label as a constant, covering signatures and hash commitments alike, with a unit test that they are unique. If every label is length-prefixed, as I recommend and as fn-dsa does for its context, no label can be confused with the start of another. Without length prefixes you would also have to test that no label is a prefix of another (`argn/voucher` versus `argn/voucher/v1`).

Two rules are worth writing into the project's conventions. Every new signed object or hash commitment needs a registry entry and a golden vector. And no signed constant should ever be derived from Rust enum order or a SCALE index: the mode values are written as explicit numbers in the spec.

### 3.6 Cost in hashing and bytes

**Hashing.** The new framing adds ≈79 bytes to the hashed message: a 12-byte length-prefixed label, a version byte, the 32-byte network id, a scheme byte, a mode byte and the 32-byte account. That's at most two extra 64-byte blake3 blocks, a fraction of a microsecond natively and perhaps a microsecond in WebAssembly. The fn-dsa context adds 14 bytes (`argonaut/tx/v1`) to its internal SHAKE256 input; the length byte is already hashed today. Against the ≈108 µs base transaction weight and a Falcon verification in the tens of microseconds, the extra hashing is well under 1%. The timing figures are my estimates, not measurements.

**Transaction bytes on the wire: zero**, if the format version rides on the extension's variant index, which travels anyway. Genesis, mode and account are either already present or implicit.

**Voucher bytes on the wire: zero under "bind, don't carry".** The pallet already holds genesis and the channel's `from` and `to` (`Channel`, `pallets/payment-channels/src/lib.rs:64-72`), and the provider holds them in `ChannelView` (`channel_auth.rs:22-34`). Each side rebuilds the full message. If you carried them instead, each retrieval request and each `settle` would grow by 96 bytes. A retrieval request is ≈744 bytes (8 + 32 + 8 + 4, the 24-byte voucher, and the 668-byte length-prefixed signature), so that would be ≈+13%.

### 3.7 Getting the format wrong, and the escape hatch

After E0 the format is effectively permanent. Every wallet, every offline-signed file, the provider daemons and any Meter SDK will depend on it.

If the signed bytes carry no version, a later fix forces a **flag day**: every signer switches on the same block, and anything in flight fails. The alternative is for the verifier to try both formats, which doubles the Falcon verifications for every invalid transaction and gives attackers a cheap way to make nodes do extra work.

**C1's scheme tag doesn't replace a version.** The scheme tag says which algorithm and key to verify with, for example fn-dsa 0.2 today and final FIPS 206 Falcon later. The format version says which bytes were signed. If the two are tied together, a scheme migration forces a format migration and vice versa, so keep them separate.

I recommend three things:

- Put a format version inside the signed message: a version byte, plus the version in the context string.
- Make it visible on the wire by appending new `CheckFalconSignature` variants with explicit SCALE indices. Today `RegistryMode` is 0, `Disabled` is 1 and `Bootstrap` is 2 (`extensions.rs:83-94`), so the new ones would be 3 and 4. The runtime then picks the format without guessing.
- Let a future version 2 arrive with a runtime upgrade, plus a node upgrade if the host function changes, with both versions accepted for a set number of blocks.

The SDK's own extension-version byte is tempting, but the SDK owns it, its meaning is still changing upstream, and today Argonaut accepts any value (1.2). I'd have the runtime reject a non-zero value until Argonaut gives it a meaning. For example, the verifier could check that the first byte of the encoded implication is 0x00. That's a design sketch I haven't prototyped.

There is also a choice about what to wrap. You can wrap the **SDK implication** inside Argonaut's envelope. That automatically covers any extension added later, and the golden vectors catch SDK encoding changes. Or you can list every field yourself, which makes the format independent of the SDK but leaves a new extension's data unsigned until someone remembers to add it. I recommend wrapping, plus the explicit genesis.

### 3.8 Retiring `FalconWithKey` without deleting the type

You can't simply delete the classic variant. The runtime derives its `AccountId` type from the `Signature` type (`runtime/src/lib.rs:55-56`), and signer-core mirrors the enum's SCALE indices by hand (`wallet/signer-core/src/lib.rs:102-108`). `ArgonautSignature` itself has no explicit indices (`primitives/falcon/src/lib.rs:33-67`), so removing a variant would shift the dev-only `Sr25519` variant and break decoding of old blocks.

The safer route is to keep the enum, give it explicit `#[codec(index)]` values, and have the production runtime reject the Signed preamble by policy. For example, the production build could make `CheckFalconSignature` refuse its `Disabled` variant, which is what Signed-preamble transactions carry (`extensions.rs:87-89`, `:140`). That is a sketch for packet C to settle.

---

## 4. Option 2, and doing nothing for now

**Option 2: add only the mode and the account to the transaction message.** This closes the re-wrap. It also closes the account-binding gap the review flags as latent, which C1 needs: after a rotation, the signed bytes must say which account a key is acting for. It is still a breaking change for every transaction signer, though not for voucher signers.

What it leaves open:

- vouchers still replay across networks and resets, including the shadowing problem in the provider's store (2.2);
- the raw-digest signing oracle remains (2.3);
- transaction genesis binding still depends on the order of the extension list (1.3);
- the format is still neither versioned nor owned, and W-4 still needs its own fix.

The voucher fix would then be a second break, touching the pallet, the daemon, the client CLI and any Meter SDK. It might come after E0, when vouchers carry real money. Option 2 saves perhaps a few days now and costs a migration later.

**Doing nothing until later.** Today's exposure really is small: these are devnets, the fee increase is ≈0.04%, and the voucher replays move only devnet tokens. Three things argue against waiting. C1 can't ship safely without account binding, so doing nothing also blocks key rotation. W-4's bug, invalid `falcon-sign` signatures for large calls, stays. And the cost of the change grows with every integration: after E0 it means a live migration with a window accepting both formats, third-party signers to coordinate, and providers holding unsettled vouchers. The best time to change a wire format is before anyone outside the repository depends on it, and that is now.

---

## 5. How C2 interacts with your other choices

### 5.1 C1 (key rotation)

**The bootstrap rule has to be designed carefully.** My earlier draft said C1 should make bootstrap mode reject any account that already has a registered key. That rule fails in both directions.

It is too weak because `deregister_key` deletes the account's `Keys` entry (`pallets/falcon-registry/src/lib.rs:136-153`, removal at `:140`). Suppose Alice rotates to pk2 and later deregisters. Her account then has no entry, `blake3(pk1)` still equals A, and the thief's bootstrap transactions verify again.

It is too strict because today's clients legitimately send bootstrap-mode transactions from accounts whose key is already registered:

- The provider daemon picks the mode by whether the account is a registered provider (`client/storage-provider/src/main.rs:262-270`), and always uses bootstrap for `register_provider` (`:326`).
- `argonaut-store` reads the key registry (`client/argonaut-store/src/main.rs:148-168`), but its own pending auto-registration can land between that read and the transaction's execution.

What works is a **permanent per-account key epoch**: a counter, or a "rotated" marker, that starts at 0 and survives `deregister_key`. The registry already keeps one such marker, `AutoRegisterOptOut`, which survives deregistration (`:94-96`, `:150`), so the pattern exists. Bootstrap mode would be accepted only when the account's epoch is 0 and, if a key is registered, the inline key equals it. The same rule applies to the inline-key branch of `settle` (`pallets/payment-channels/src/lib.rs:196-204`).

Under that rule, a never-rotated, registered account may still use bootstrap mode. So the registry-to-bootstrap re-wrap remains possible, and binding the mode into the signature is still needed. (The strict rule would have closed the re-wrap on its own, but it breaks the clients.) The client mode-selection code listed in 3.1 must change in the same packet.

**Clients must stop deriving the account from the key.** The daemon computes its account as `blake3(keystore public key)` (`client/storage-provider/src/main.rs:259`, `:286`), and other tools do the same. After a rotation that gives the wrong account. The legitimate owner also can't use bootstrap mode any more, since `blake3(pk2)` is a different account. C1 must store the account in the keystore. C2 helps here: because the account is now in the signed message, a client with the wrong account fails cleanly with a bad signature instead of acting on the wrong account.

**Rotation proofs need their own domain.** The new key's proof must be a fresh signature under a dedicated label and context. It should bind the network id, the account, the current key epoch, the new scheme and `blake3(new key)`. Otherwise a signature the new key made for some other purpose could be reused as a proof, or a proof could be replayed from another network. The outer transaction (signed by the current key) and the inner proof (signed by the new key) need different domains, so that neither can stand in for the other.

**Rotation and vouchers is a new problem you need to decide on.** The provider checks each voucher against the payer's current key when it serves, using a cache that is at most 6 seconds old (`client/storage-provider/src/main.rs:351`). `settle` checks again, against whatever key is current when the settler runs (`pallets/payment-channels/src/lib.rs:205`), possibly hours later. A rotation in between invalidates vouchers the provider has already served data against. A payer can use this deliberately: consume the data, rotate, wait for expiry, then reclaim the deposit through `initiate_close` and `finalize_close`. The payer can only close after expiry (`:250-266`, check at `:260`). There are three possible policies:

- **(a)** Record the payer's key epoch when the channel opens, and verify that channel's vouchers against that key. This is simple, and it makes a voucher's validity independent of later key events. The cost is that a leaked old key can keep signing vouchers on channels opened before the rotation until they expire. Those payments can only go to providers Alice chose, and only up to each channel's deposit, so the thief profits only by colluding with one of those providers.
- **(b)** Block rotation while the account is the payer on any open channel. This is simple, but it delays an emergency rotation by up to a channel's lifetime.
- **(c)** Keep superseded keys valid for vouchers on channels opened before the rotation. This is a variant of (a) with more state.

I'd lean towards (a). It protects honest providers, and the exposure from a leaked key is capped and visible. You may also want a payer-side "close now after rotation" path, which today's pallet doesn't offer.

**Bind the scheme id (1 byte)** into every signed message, so that a signature can never be presented as belonging to a different scheme.

### 5.2 A1 (the payout field, including the "private mining" variant)

A **plain payout address** adds no signed object, because the bridge credits rewards and nobody claims them.

A **32-byte payout commitment** ("private mining") puts a hash in the header instead of the address. That is a hash commitment, not a signature. For C2's purposes it has two requirements:

- It must have its own registry label, for example `blake3(len ‖ "argonaut/payout-commit" ‖ version ‖ network_id ‖ payout_account ‖ salt)`.
- It must bind the recipient account. If it committed only to a salt, anyone who saw the reveal in the pool could **front-run** the claim, meaning race their own claim in ahead of yours, and redirect the reward.

If the claim is an ordinary transaction that reveals (account, salt) and can come from any sender, C2 covers it automatically and no new signature type is needed. If the design commits to a *key* instead, so that the recipient is chosen at claim time, the claim becomes a new signed object. It then needs its own domain and must bind the recipient and the level.

There's no conflict between private mining and C2, but there is a **sequencing point you should approve.** Packet A ships before packet C. Either packet A creates the small domain-registry module (constants plus a uniqueness test) and uses it for the commitment label, or A1's claim stays an ordinary transaction. Otherwise packet A builds on today's unlabeled convention and packet C has to change it again. Pulling the registry module forward into packet A is a small change to the plan, so I'm flagging it before any work starts. C2 doesn't change A1's post-quantum answer. That question is about the hash commitment, which the A1 analysis covers.

### 5.3 A2 (who earns fees)

Today fees are burned (`runtime/src/lib.rs:217`). Under A2 they go to the transaction-block miner. A transaction's fee is charged once, by the copy that executes, so A2's crediting code needs an explicit rule for duplicates. For example: credit the transaction block whose copy actually executed; pay nothing for copies that fail the nonce check; and decide what happens when several blocks contain byte-identical copies. The ledger keeps the first copy in the leader's order (`client/prism-ledger/src/lib.rs:275-289`).

The 8-queue split (`client/prism-miner/src/lib.rs:42-46`) is a convention honest miners follow to limit duplication, and nothing forces a miner to follow it. C2 removes the re-wrap variant of this copying, because a re-wrapped copy no longer verifies. Byte-identical copies remain, and they are A2's to handle. This isn't a conflict, but it is a requirement A2 must not miss.

### 5.4 A4 (the upgrade path) and E1 (fee retuning)

Section 3.3 explained that every runtime upgrade invalidates pending and pre-signed transactions, because the spec version is signed. Under A4, Prism rule changes go through the node's rules schedule instead, which is good for signers. Never put the Prism rules version, or the current block number, into the signed message. Each would invalidate in-flight transactions at every change. The flip side, noted in 2.4, is that a fork over consensus rules may leave both sides on the same spec version, which is why `network_id` matters.

### 5.5 B1 and B4 (cadence) and D2 (the hybrid clock)

The replay window is counted in blocks (2,048), so its length in wall-clock time follows whatever cadence B1 and B4 produce. That's fine, because it is a replay window, not a delay a user relies on. Keep timestamps out of the signed format. Under D2, wallets can *display* an approximate expiry time using the bounded chain timestamp, but the rule stays in blocks. There's no conflict.

### 5.6 D3 (lightweight apps trust a full node)

Under D3, the node a wallet connects to supplies the genesis hash, nonce, spec version and checkpoint hash used for signing. If the wallet takes "which network am I on" from that node, a hostile node could get the user to produce a "testnet" signature that is really valid on mainnet. The F2 wallet must pin the expected network id in each network profile and refuse to sign on a mismatch. EIP-712 makes the same rule for its chain id: a wallet "should refuse signing" if it doesn't match the active chain. With pinning, a lying node can still feed a wrong nonce or checkpoint, but that only makes the transaction fail. There's no conflict, and pinning becomes a wallet requirement.

### 5.7 D1b (client-run repair) and D1a (deferred)

With client-run repair, the client signs ordinary transactions, so there is nothing new for C2. If you later revisit D1b in favour of delegated repair, the delegation (a grant binding network, deal, delegate key, scope and expiry) is a new signed object. It needs a registry entry, a context, golden vectors and a cross-domain test. Please note that alongside the D1b follow-up. When the deferred D1a work resumes, any key or commitment it derives (for example a per-deal transform key) should take its label from the same registry.

### 5.8 Payment channels, the provider daemon and the recent `NothingPaid` change

The change in commit 8459e6e (`pallets/payment-channels/src/lib.rs:227-230`) **is not affected**. It runs after signature verification and doesn't depend on the message format. C2 changes only `voucher_signing_payload` and, with C1, how the payer's key is looked up.

The neighbouring settler logic is affected (3.4). After the cutover, or after a payer rotates their key, failing vouchers look exactly like a `NothingPaid` stall: hourly fee-paying retries under a misleading log line, plus the shadowing effect that blocks genuine vouchers. The provider's admission check (`channel_auth.rs:71-95`) needs only the new payload function, since it already holds `from` and `to` in `ChannelView`. The voucher store and the settler need the changes listed in 3.4.

### 5.9 The retrieval protocol and iroh ids

Providers and clients connect through iroh, a peer-to-peer networking library. Its connections run over QUIC, an encrypted transport, and each node id is a public key. A client therefore only ever reaches whoever holds the private key for the node id it dialled, and the client takes that id from the on-chain provider registry (`client/argonaut-store/src/fetch.rs:96`).

S-10 (provider-daemon hardening) notes that the iroh id isn't bound to the provider's account. That lets a provider advertise a node it doesn't control, so its clients' connections fail or reach someone else. It can also let whoever runs that node take one stride's pre-payment without serving. It can't redirect payment, because only `channel.to` can settle (`pallets/payment-channels/src/lib.rs:192`). C2 doesn't need to sign `root`, `offset` or `length` in the request, because metering is per channel. When the signed iroh-id binding is built, it needs its own registry entry.

### 5.10 The frontend and the E6 tooling plan

Ship C2 before the F2 wallet exists, so it is built on the new format from day one. E6 (the ecosystem signing-tooling milestone) should then describe the new modes instead of `FalconWithKey` (`docs/IMPLEMENTATION_E_SPEC.md:366-368`).

If smart contracts (E4) can ever verify Falcon signatures, contract-defined messages need a domain that includes the contract's address, like EIP-712's `verifyingContract`. Otherwise one contract's signed permits can be replayed into another.

---

## 6. The proposed format, with worked byte counts

Here is a sketch; golden vectors pin the exact bytes. In this notation, `‖` means "followed by", `len` is one byte giving the label's length, `[32]` is a 32-byte field, and integers are little-endian as SCALE writes them.

```
tx_msg      = blake3( len ‖ "argonaut/tx" ‖ version=1 ‖ [32] network_id
                      ‖ scheme_id ‖ mode (0 = registry, 1 = bootstrap) ‖ [32] account
                      ‖ SCALE(SDK implication) )
tx_sig      = FnDsa.sign(context = "argonaut/tx/v1", raw message = tx_msg)

voucher_msg = blake3( len ‖ "argonaut/voucher" ‖ version=2 ‖ [32] network_id ‖ scheme_id
                      ‖ u64 channel_id ‖ [32] from ‖ [32] to ‖ u128 cumulative )
voucher_sig = FnDsa.sign(context = "argonaut/voucher/v2", raw message = voucher_msg)

rotate_msg  = blake3( len ‖ "argonaut/rotate" ‖ version=1 ‖ [32] network_id ‖ [32] account
                      ‖ u32 key_epoch ‖ new_scheme ‖ [32] blake3(new_pk) )
rotate_sig  = FnDsa.sign(context = "argonaut/rotate/v1", raw message = rotate_msg), by the NEW key
```

**Worked example 1: Alice's registry-mode transfer to Bob.** The pre-image consists of:

- 12 bytes of label (`0x0B` followed by the 11 characters of `argonaut/tx`);
- 1 version byte;
- 32 bytes of network id;
- 1 scheme byte;
- 1 mode byte (`0x00`, registry);
- Alice's 32-byte account;
- the ≈122-byte SDK implication from 1.2.

That's ≈201 bytes. It is hashed to 32 bytes and signed with a 14-byte context, producing a ≈666-byte signature. The transaction on the wire stays ≈754 bytes; only the variant index changes. Genesis now appears twice in the pre-image, once as Argonaut's network id and once in the SDK's implicit data. That's deliberate: the first is the one Argonaut owns and documents, and the second keeps the SDK's own check intact.

**Worked example 2: a voucher for channel 42 at cumulative 3,000.** The pre-image consists of:

- 17 bytes of label;
- 1 version byte;
- 32 bytes of network id;
- 1 scheme byte;
- 8 bytes of channel id;
- 32 bytes each for `from` and `to`;
- 16 bytes of cumulative.

That's 139 bytes, against 39 today. The wire voucher stays `{channel_id, cumulative}`, 24 bytes. The pallet and the provider each fill in the network id from their own chain and `from`/`to` from the channel record before verifying.

The label inside the hash is the canonical separator. It doesn't depend on the signature scheme, so any scheme C1 adds inherits it, including one with no context parameter. The fn-dsa context adds separation that the signer itself enforces.

---

## 7. Recommendation, open decisions, and conflicts

**Recommendation: option 1, shipped with C1 and W-4 in packet C**, with these refinements:

- an explicit network id as a separate field;
- mode, account and scheme bound into every transaction;
- vouchers bound to network and both parties without carrying them;
- per-type fn-dsa contexts through a version-2 host function;
- typed-only signing APIs;
- a format version carried both in the signed bytes and as new extension variants;
- golden, mutation and cross-domain test vectors, plus an `Executive` round-trip test;
- the classic `FalconWithKey` path rejected by policy in the production runtime.

**Decisions to make in packet C:**

1. **The fn-dsa version.** Upgrade to 0.4.0 before generating vectors, or stay on 0.2.0 and accept a second break at the upgrade. I lean towards upgrading before E0, provided it builds for WebAssembly and `no_std`, because every pre-E0 upgrade costs only a reset.
2. **The rotation-versus-voucher policy (a), (b) or (c).** I lean towards (a).
3. **The bootstrap rule.** I recommend the permanent key epoch rather than "reject if registered".
4. Whether the runtime rejects a non-zero extension-version byte. I recommend yes.
5. Whether the runtime rejects immortal transactions. I recommend that builders never emit them, with runtime rejection optional.

**Warnings to keep in front of you:**

1. Transactions already commit to genesis. Put it into the message explicitly and add mutation tests, so that nobody can drop it while repairing a builder.
2. Using contexts on-chain needs a version-2 host function, which means a node-binary change. After E0 that is a node-first, runtime-second rollout that belongs in the E5 runbook.
3. Specify "blake3 over the full message, never the SDK's blake2 prehash above 256 bytes".
4. Remove raw-digest signing from every API that another party can reach, before custody Tier 1 (F6) at the latest.
5. Don't fold the format version into C1's scheme tag.
6. Never take a signed constant from Rust enum order.
7. Keep the Prism rules version, block numbers and timestamps out of the signed message. Remember that every runtime upgrade already invalidates pre-signed transactions through the spec version.
8. Fix the provider's voucher store (per-network keys, local verification before recording and settling, quarantine) in the same packet. Otherwise the cutover costs providers both fees and revenue.
9. Genesis binding doesn't protect against a contentious fork. Keep `network_id` separate and read it from live chain state, and make sure E0 and every testnet have unique genesis state.
10. Wallets must pin each network's id and refuse a mismatch, because under D3 the node they connect to is trusted for reads but must not decide which network a signature is for.
11. Every future signed object or commitment needs a registry entry, a golden vector and a cross-domain negative test. That includes the A1 payout commitment or claim, the iroh-id binding, a delegated-repair grant if D1b changes, and contract permits (which need the contract address in their domain).

**Conflicts with your other choices:** none that block C2.

- **A1 (if you choose the private-mining commitment):** a sequencing request. Create the domain-registry module in packet A, or keep the claim an ordinary transaction. I'd like your OK before packet A starts.
- **A2:** you'll need a fee-attribution rule for duplicate transaction copies. That is A2's work, and C2 makes it easier by removing the re-wrap variant.
- **A4:** runtime upgrades invalidating pre-signed transactions is an existing property to document, not a conflict.

---

## External facts: what I verified and what I didn't

**Verified from upstream source code:**

- polkadot-sdk stable2412:
  - an extension's implication excludes its own explicit and implicit data;
  - for General transactions the base is `TxBaseImplication((extension_version, call))`;
  - `EXTENSION_VERSION` is 0 and `new_transaction` stamps it, but the decoder and `Checkable` accept any extension-version byte without comparing it (re-checked for this revision);
  - `SignedPayload` blake2-prehashes payloads over 256 bytes (re-checked);
  - `ExtrinsicBaseWeight` is 108,157 ns;
  - `pallet-transaction-payment`'s `get_priority` uses (tip + 1) × min(transactions per block by weight, by length), with `total_weight()` and the dispatch class's length limit (checked for this revision).
- fn-dsa-comm 0.2.0:
  - the raw-message hash input is nonce ‖ hashed public key ‖ 0x00 ‖ len(ctx) ‖ ctx ‖ message;
  - `DOMAIN_NONE` is empty;
  - `HASH_ID_RAW` is `[0x00]`;
  - contexts are at most 255 bytes.
- fn-dsa-comm 0.4.0: the message representative (mu) is computed separately as SHAKE256(hashed public key ‖ 0x00 ‖ len(ctx) ‖ ctx ‖ message) and then hashed with the nonce; contexts are still at most 255 bytes.
- crates.io: fn-dsa 0.3.0 was published 2025-01-26 and 0.4.0 on 2026-07-22.
- The rust-fn-dsa README: no backward compatibility before 1.0, and the 2026-07-22 "best guess" adjustment with a warning that it may change again.

**Verified from standards and specifications:**

- EIP-712: its domain fields, the "should refuse signing" wording for a mismatched chainId, and the `0x19 0x01` prefix argument.
- EIP-155: the chain id is part of the signed transaction hash.
- The Bitcoin Cash replay-protected sighash spec: fork id 0, a 24-bit fork-id field and a BIP143-derived digest.
- The BCH UAHF technical spec: REQ-6-2 makes `SIGHASH_FORKID` mandatory.

**From secondary write-ups or vendor documentation:**

- The ETHW/Omni-bridge message replay, from BlockSec (with Decrypt as corroboration): the stored chainId, and the 200 WETH bridged from Gnosis chain and 200 ETHW received; no total is given.
- MetaMask disabling `eth_sign` by default in 2023 and deprecating it, from MetaMask's own support and documentation pages.
- FIPS 206's status, which secondary sources describe as still unpublished; I didn't check NIST directly.

**Not verified (from memory, or my estimates):**

- the Substrate transaction pool's replace-by-priority rule for transactions with the same (account, nonce);
- the ≈1.6×10⁸ weight of `transfer_keep_alive`, estimated from the stock pallet weights;
- Falcon verification time and blake3 per-block cost;
- whether fn-dsa 0.4.0 also changes key encodings or key generation;
- whether one confirmed level always maps to exactly one Substrate block, which is my reading of the bridge and is used only for the ≈13-hour era example.

## Sources

- [polkadot-sdk stable2412 transaction_extension/mod.rs](https://raw.githubusercontent.com/paritytech/polkadot-sdk/stable2412/substrate/primitives/runtime/src/traits/transaction_extension/mod.rs)
- [polkadot-sdk stable2412 dispatch_transaction.rs](https://raw.githubusercontent.com/paritytech/polkadot-sdk/stable2412/substrate/primitives/runtime/src/traits/transaction_extension/dispatch_transaction.rs)
- [polkadot-sdk stable2412 unchecked_extrinsic.rs](https://raw.githubusercontent.com/paritytech/polkadot-sdk/stable2412/substrate/primitives/runtime/src/generic/unchecked_extrinsic.rs)
- [polkadot-sdk stable2412 extrinsic_weights.rs](https://raw.githubusercontent.com/paritytech/polkadot-sdk/stable2412/substrate/frame/support/src/weights/extrinsic_weights.rs)
- [polkadot-sdk stable2412 pallet-transaction-payment lib.rs](https://raw.githubusercontent.com/paritytech/polkadot-sdk/stable2412/substrate/frame/transaction-payment/src/lib.rs)
- [fn-dsa-comm 0.2.0 source](https://docs.rs/crate/fn-dsa-comm/0.2.0/source/src/lib.rs)
- [fn-dsa-comm 0.4.0 source](https://docs.rs/crate/fn-dsa-comm/0.4.0/source/src/lib.rs)
- [fn-dsa versions on crates.io](https://crates.io/crates/fn-dsa/versions)
- [rust-fn-dsa README](https://raw.githubusercontent.com/pornin/rust-fn-dsa/main/README.md)
- [EIP-712](https://eips.ethereum.org/EIPS/eip-712)
- [EIP-155](https://eips.ethereum.org/EIPS/eip-155)
- [BlockSec: message replay attacks on EthereumPoW](https://blocksec.com/blog/reveal-the-message-replay-attacks-on-ethereum-po-w)
- [Decrypt: ETHPoW bridge replay exploit](https://decrypt.co/110023/ethereum-fork-ethpow-suffers-bridge-replay-exploit-to)
- [Bitcoin Cash replay-protected sighash spec](https://github.com/bitcoincashorg/bitcoincash.org/blob/master/spec/replay-protected-sighash.md)
- [Bitcoin Cash UAHF technical spec](https://github.com/bitcoincashorg/bitcoincash.org/blob/master/spec/uahf-technical-spec.md)
- [MetaMask: what is eth_sign and why is it a risk](https://support.metamask.io/more-web3/learn/what-is-eth_sign-and-why-is-it-a-risk)
- [MetaMask signing methods docs](https://docs.metamask.io/wallet/concepts/signing-methods)
- [Encryption Consulting: FN-DSA / FIPS 206 status](https://www.encryptionconsulting.com/education-center/fn-dsa-fips-206/)
