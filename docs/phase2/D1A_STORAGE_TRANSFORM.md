# D1a (S-1): the storage distinctness transform. What it is, what deferring it costs, and what to write down for later

> **Phase 2 deep analysis, written 2026-12-29** against commit `083c0c5` on `integration/batch-2026-12`. Produced by a research pass, an adversarial fact-check against the code and primary sources, and a revision pass. Figures marked ≈ are estimates and say what they are derived from. Decisions themselves are recorded in [`../PHASE2_DECISIONS.md`](../PHASE2_DECISIONS.md); cross-decision conflicts are in [`CONFLICT_CHECK.md`](./CONFLICT_CHECK.md).
>
> **Superseded in part by the conflict check:**
> - §3.9's confirmation-lag estimate (≈105–130 levels) matches the conflict check at k = 42. At the exact-formula k ≈ 58 it is ≈164 levels, which leaves only ≈35 levels of the ≈199-block proof window. The conflict check recommends retuning the storage and channel windows when Packet B lands, not in Packet D (CONFLICT_CHECK item 6).

A note on names first. Your Phase 2 decisions are called D1a, D1b, D2 and D3. Implementation D (the storage build) also has milestones called D3, D4 and D5, and they are different things. In this analysis "milestone D4" and "milestone D5" always mean the storage build milestones. Plain "D1a", "D2" and "D3" always mean your decisions.

## The short version

Today the storage system can't tell n independent providers apart from one operator who keeps a single copy of the file and computes the other shards only when challenged. For some files the operator needs to keep nothing at all. Four facts in the code combine to allow this (§1.2):

- Reed–Solomon shards can be computed from one another.
- The data shards are the file's own bytes, unencrypted.
- A challenge asks for one 1 KiB piece, which can be computed after the question is asked.
- The answer window is ≈210 blocks long.

The same facts mean the data isn't private. Today anyone with a registered key can read a deal's data for about one minimum channel deposit per provider, because of a separate metering gap in retrieval (§1.6). Anyone at all can also check from public chain state, for free, whether a deal holds a given known file and which account owns that deal (§1.5).

The proposed fix masks every shard with its own keystream after encoding: `shard_i ⊕ ChaCha20(K_deal, i)`. **The transform itself is client-only.** No pallet, runtime, proof, host-function or provider-daemon code has to change, because the chain only ever sees 32-byte roots and checks proofs against whatever bytes those roots commit to. Some things you would want alongside it are on-chain changes, though, mainly where the per-deal salt is stored. That gives five consequences for your decision.

1. **Deferring the transform costs no genesis reset.** The transform can land at any time, even after E0.
2. **Its on-chain follow-ups have a deadline.** The salt field, plus optionally a duration cap, a repair-agent field, a client allowlist or a "deals by client" index, are changes to `DealParams` or deal storage. They are cheapest inside the free-reset window, so decide them by E0 at the latest, even if the transform ships later. The salt matters most (§4.2). Nobody stores the manifest today, so without a durable salt the recommended key design would turn the manifest into a single point of data loss.
3. **The cheapest time to land the transform** is before the production chain hosts its first storage deal, which in practice means by E0. It is also cheapest before anyone writes the storage frontend or the Press SDK, and neither exists yet. After that, deals in the old format (v1) and the new one (v2) have to coexist, and live v1 deals can't be converted in place.
4. **It must land before storage deals carry real value.** Until then, clients pay for redundancy and privacy they may not be getting.
5. **Two existing bugs should be fixed whether or not D1a is deferred.** The provider daemon serves data against vouchers larger than the channel deposit (§1.6), and the decoder ignores the manifest version byte (§3.5).

Deferring is fine for the devnet. It is also fine for a testnet whose token has no value, as long as there is a clear warning. **None of your other choices conflict with deferring it.** There is one coordination point: Packet C should leave room in the wallet keystore for a storage secret that never rotates. There is one deadline: the `DealParams` follow-ups, by E0. And there is one dependency to note: B1 and B4 will shrink the proof window that honest providers can actually use. That matters when the storage constants are re-derived under D2, not for D1a.

The transform fixes three problems: one copy pretending to be n, small files whose shards are pure zeros, and readable shards. It does **not** fix three others: one operator legitimately storing all n distinct shards on one disk, a provider colluding with the client, and content whose key is handed out to readers, as in the Press dApp.

---

## 1. How storage works today, from the code

### 1.1 The pipeline

**Encoding.** `argonaut-store encode` turns a file into shards with a *Reed–Solomon (RS) erasure code*. An erasure code cuts data into k pieces and adds n − k extra "parity" pieces, so that any k of the n are enough to rebuild everything.

The code computes `shard_size = ceil(file_size / k)`, with a floor of 1024 bytes, rounded up to a multiple of 1024 (`client/argonaut-store/src/lib.rs:52`). It pads the file with zeros to exactly `k × shard_size` bytes and slices it into the k *data shards*. These are literally consecutive byte ranges of the file (`lib.rs:56-60`). It then asks the `reed-solomon-simd` library for the n − k *parity shards* (`lib.rs:63-65`). A code that leaves the original pieces untouched like this is called *systematic*.

Each shard is identified by its BLAKE3 root (`lib.rs:68`). A `Manifest` records `version = 1`, the file size, a plain hash of the file, k, n, the shard size and the n roots (`lib.rs:69-77`; the type is at `primitives/storage/src/lib.rs:116`). The CLI defaults are k = 10 and n = 16 (`client/argonaut-store/src/main.rs:29-33`). Decoding gathers any k shards, rebuilds the missing data shards, cuts off the padding and checks the file hash (`lib.rs:88-129`, check at `:127`).

**On-chain deal.** `create_deal` stores `DealParams`: the manifest's root plus one `ShardSpec { root, size }` per shard (`primitives/storage/src/lib.rs:53`, `:60-62`). It reserves `n × duration × price` of escrow from the client up front (`pallets/storage-deals/src/lib.rs:273-292`). The chain never sees the manifest, only its root. The type's own comment says the manifest is "stored as a plain iroh blob" (`primitives/storage/src/lib.rs:112-114`), but no code actually stores it anywhere. §4.2 explains why that matters.

**Assignment and delivery.** Any active provider can call `accept_shard` on any open slot, first come first served (`pallets/storage-deals/src/lib.rs:320-377`). The consequence for the client is documented at `client/argonaut-store/src/deal.rs:12-21`. The only identity rule is "one shard per provider *account* per deal" (`DealProviders`, checked at `storage-deals/src/lib.rs:342-345`). Accepting also requires the provider's stake to be at least twice the escrow it has at risk (`pallets/provider-registry/src/lib.rs:278-283`), and it reserves a small accept bond (`storage-deals/src/lib.rs:355-356`). The client then pushes the shard bytes. The provider checks `blake3(bytes)` against the on-chain root and stores the file under that root (`client/storage-provider/src/protocol.rs:142-167`, `blobs.rs:87-89`).

**Activation and challenges.** A *Merkle tree* hashes data in small pieces, then hashes pairs of those hashes, and so on up to a single root. A *Merkle path* is the list of sibling hashes from one piece up to the root, and it proves that the piece belongs under that root. A *bao proof* is BLAKE3's version of this: one 1 KiB chunk plus its Merkle path.

`activate_shard` demands one such proof, for a chunk chosen by a later epoch's beacon (`storage-deals/src/lib.rs:382-413`). After that, at each epoch boundary (every 100 blocks, `pallets/storage-proofs/src/parameters.rs:7`), `storage-proofs` records a *beacon*: the hash of the block `BeaconDelay` = 10 blocks earlier (`pallets/storage-proofs/src/lib.rs:188-204`, `parameters.rs:10`). Each shard is challenged with probability `challenge_rate_ppm` (CLI default 5%, `main.rs:55`) at the chunk `challenged_chunk(beacon, deal, shard, size)` (`primitives/storage/src/lib.rs:95-108`). The provider must submit the proof during epoch e or e+1 (`storage-proofs/src/lib.rs:229-233`), and the chain checks it with a native host function (`:244-248`).

**Retrieval.** `fetch` opens a payment channel to each assigned provider and pulls the shard stride by stride. It checks the whole shard against the root in the client's local manifest (`client/argonaut-store/src/main.rs:198-223`, check at `fetch.rs:131-137`) and decodes once it has k shards. On the provider side, `RetrievalHandler` checks that the voucher pays this provider and is validly signed, then serves whatever root and byte range was asked for (`client/storage-provider/src/protocol.rs:231-259`). It does not check whether the requester is the deal's client.

### 1.2 The four facts that let one operator pass every shard's challenges

**(a) RS shards can be computed from one another.** Every parity shard is a fixed recipe applied to the data shards. At each position, the data shards' values are multiplied by fixed coefficients and added up, in a special arithmetic (GF(2^16)) where "add" means XOR. That is exactly what makes recovery possible. It also means anyone holding any k shards can produce any of the others.

**(b) The data shards are the file's own bytes.** Whoever has the file, or a public copy of it, already has the data shards.

**(c) The challenge is small and can be answered after it is asked.** A proof is one 1 KiB chunk plus its Merkle path. A provider that rebuilds the shard, or just that chunk, after seeing the challenge passes exactly like one that stored it.

**(d) The window is long.** The beacon block's hash is public about 10 blocks before the epoch starts, and the proof can arrive until the end of the next epoch. That gives ≈10 + 2 × 100 = 210 blocks. The bridge keeps block number equal to Prism level (`node/src/bridge.rs:143-144`, enforced at `:172-175`), so each block here is one confirmed level. At the ≈23 s per level measured on the localhost devnet, the window is ≈80 minutes; at 6 s per level it would be ≈21 minutes. Rebuilding a shard takes seconds, so neither number comes close to being tight.

Two further facts make the attack cheap. First, provider accounts are cheap to create. Each one needs only refundable deposits plus transaction fees:

- a key deposit when its Falcon key is registered (`pallets/falcon-registry/src/lib.rs:158-172`; 1 × ED = 500 raw units, `runtime/src/lib.rs:233`);
- a minimum stake at provider registration (`pallets/provider-registry/src/lib.rs:139-142`; 1,000 × ED, `pallets/provider-registry/src/parameters.rs:8`);
- an accept bond for each slot it takes (2 × ED, `pallets/storage-deals/src/parameters.rs:14`).

(ED is the existential deposit, the minimum balance an account must hold; here it is 500 raw units, `runtime/src/lib.rs:196`.)

Second, the stake rule puts a price on *misbehaviour*, because stake can be slashed, but not on *storage*. Because of the 2× rule, a Sybil with 16 accounts ties up exactly the same capital as 16 honest providers and gets all of it back at the end. (A *Sybil* is one party posing as many.)

### 1.3 Worked example: a 100 MiB file, k = 10, n = 16

`shard_size` comes out at 10 MiB, so each shard is 10,240 one-KiB chunks and the deal stores 16 × 10 MiB = 160 MiB. The CLI defaults (`main.rs:51-55`) are a price of 10⁹ raw units per shard-epoch and 1000 epochs. With those:

- Each shard's escrow is 10¹², so the client reserves 1.6 × 10¹³.
- Each slot's provider needs stake of at least 2 × 10¹².
- The deal runs 100,000 blocks, ≈26.6 days at the devnet's ≈23 s per level.
- Each shard can expect ≈50 challenges (5% × 1000 epochs), ≈800 across the deal.
- A proof is ≈1 KiB plus 14 levels × 64 bytes of hashes ≈ 1.9 KB, under `MAX_PROOF_BYTES` = 4096 (`primitives/storage/src/lib.rs:39`).

**The honest case.** Sixteen operators each hold 10 MiB on 16 separate machines. The file survives any 6 failures.

**Attack A: a private file, and one Sybil takes all 16 slots.** A bot watches for `DealCreated`, has 16 accounts ready, and accepts every slot first. The client pushes all 16 shards to it. The bot keeps only the 10 data shards (100 MiB, which is simply the file) and deletes the 6 parity shards. When parity shard 12 is challenged, it re-runs the RS encode, hashes the rebuilt 10 MiB shard with BLAKE3, and cuts out the proof. That takes a few seconds against a window of ≈80 minutes. (The seconds figure is an estimate: RS and BLAKE3 both run at hundreds of MB/s or more on ordinary hardware.)

The bot passes every challenge, earns all 16 slots' payment, and stores 100 MiB instead of 160 MiB. That 37.5% saving is the smaller harm. The bigger harm is that the client paid for "survives 6 failures" and got "survives 0". When that one disk dies, all 16 slots fail together and the deal goes `Lost` (`storage-deals/src/lib.rs:875-881`). Slashes then pay the client money (`storage-proofs/src/lib.rs:301-308`), but the data is gone.

**Attack B: a well-known public file.** Suppose the client stores a public dataset or a Linux ISO. The Sybil keeps almost nothing. It can keep the 16 *outboards* and fetch the bytes it needs from a public mirror when challenged. An outboard is the bao hash tree stored separately from the data: 64 bytes of hashes per 1 KiB chunk, so ≈640 KiB per shard and ≈10 MiB in total. A data-shard challenge is literally a 1 KiB HTTP range request, because data shard 3 is bytes 30–40 MiB of the file. The Sybil stores ≈10 MiB instead of 160 MiB. Even a single provider holding one data slot can play this game without being a Sybil at all.

**Attack C: one slot, outsourced to the other providers.** The provider of parity shard 12 keeps only its ≈640 KiB outboard. When challenged at chunk c, it buys the 1 KiB at that offset from each of the 10 data-shard providers through the normal paid retrieval protocol, which accepts any offset and length (`RetrievalRequest`, `primitives/storage/src/lib.rs:197`). From those it recomputes chunk c of shard 12 and attaches the Merkle path it kept.

Here is what that costs. Each request is billed as one full 1 MiB stride whatever its length (`protocol.rs:216-226`; the stride size is at `primitives/storage/src/lib.rs:160`). So each challenge costs ≈10 strides, and the whole deal ≈500. The default retrieval price is 10⁸ per stride, the same in the client CLI (`client/argonaut-store/src/main.rs:77-78`) and the provider daemon (`client/storage-provider/src/main.rs:145-146`). That makes ≈5 × 10¹⁰ over the deal, ≈5% of the 10¹² the slot earns, in exchange for not storing 10 MiB.

The metering gap in §1.6 makes the real cost far lower. It comes to about one minimum channel deposit (5,000 raw units) plus one channel-opening fee per data-shard provider per challenge, so ≈2.5 × 10⁶ raw units plus ≈500 transaction fees over the whole deal. Price alone does not deter Attack C today. Once tokens have value, outsourcing is almost certainly cheaper than storing the shard for as long as that gap exists.

The chain can't see any difference. This cheap variant assumes the usual property of shard-based RS codes that each byte position across the shards forms its own small codeword (see the verification notes at the end). If that is wrong, the attacker fetches whole data shards instead, which costs more but still works.

### 1.4 Small files: data shards that are pure zeros

Because `shard_size` has a 1024-byte floor and always rounds up (`client/argonaut-store/src/lib.rs:52`, padding at `:57`), small files produce data shards made entirely of padding zeros.

Take a 3 KiB file at k = 10. `shard_size` is 1 KiB, the file is padded to 10 KiB, data shards 0–2 hold the file, and data shards 3–9 (seven of them) are all zeros. Rounding causes the same thing for some larger files. A 51,201-byte file gets `shard_size` = ceil(51,201 / 10) = 5,121, rounded up to 6 KiB. Data shard 9 then covers bytes 55,296–61,439, entirely past the end of the file, so it is all zeros. Working through the arithmetic, every file of 9 KiB or less has at least one all-zero data shard, and some sizes up to 90 KiB do too.

An all-zero shard has a constant BLAKE3 root that anyone can compute, and it needs no storage at all, because any proof for it can be built from nothing. It is also identical across every small-file deal on the network that has the same shard size. A bot could accept every all-zero slot it sees, store nothing, and pass every challenge. In the 3 KiB example, 7 of the 16 slots are free money. The transform fixes this completely, because masking turns a zero shard into a random-looking one that is unique to the deal.

### 1.5 Two side effects of the same facts: privacy and deduplication

**Privacy.** Data shard 3 *is* file bytes 30–40 MiB. Shard roots (in `Deals`) and assignees (in `ShardAssignments`) are public chain state, and retrieval checks only payment. Today, anyone with a registered key can read a deal's data for about one channel deposit per provider (§1.6). Two caveats apply: the client could have encrypted the file first, but `argonaut-store` doesn't; and no payment is needed at all just to *recognise* a file.

Here is why. Shard roots and the manifest root are a deterministic function of the file and (k, n). Anyone can encode a candidate file with the common defaults (10-of-16), compute its manifest root, and compare that one 32-byte value with every deal's `DealParams.manifest`. A match shows the deal stores that file, and `Deal.client` names the account that stored it. That costs nothing and leaves no trace. The transform, with a secret per-deal key, removes both the paid reading and the free recognition.

**Deduplication across deals.** Two clients who store the same file with the same k and n produce byte-identical shards. `DiskBlobStore` names files by their root (`client/storage-provider/src/blobs.rs:87-89`), so a provider that holds that shard in both deals stores one file and is paid twice. There is also a hazard for the future. The store exposes `delete(root)` (`blobs.rs:189`); today only a test calls it (`blobs.rs:295`). If the daemon later deletes blobs when a deal ends, it would delete a shard still owed to another deal with the same bytes. Until v2 makes roots unique per deal, any garbage collection must count references by (deal, shard), not by root.

### 1.6 A separate, existing bug: serving beyond the deposit

This bug is independent of D1a, but it makes both the reading exposure and Attack C much cheaper, so it belongs here.

`settle` pays `min(cumulative, deposit) − claimed` (`pallets/payment-channels/src/lib.rs:216`). The provider's admission check refuses service only once the deposit has been *fully claimed on-chain* (`client/storage-provider/src/channel_auth.rs:87-89`). Its comment says on purpose that a voucher above the deposit is acceptable because "it simply pays the remaining deposit" (`channel_auth.rs:66-70`). But the stride meter compares the amount owed with `voucher.cumulative` (`protocol.rs:216-226`, called at `:249`), not with `min(cumulative, deposit)`.

So a payer can open a channel with the minimum deposit and sign one voucher for an enormous cumulative amount. The provider then serves every stride asked for until its own settle transaction lands and drains the deposit. The minimum deposit is `ChannelMinDeposit` = 10 × ED = 5,000 raw units (`runtime/src/lib.rs:290-291`). The settler runs every 60 s by default (`client/storage-provider/src/main.rs:155-156`), and its transaction then still has to be included. A 10 MiB shard is only 10 strides, so the whole shard comes out long before that.

Reading the full 100 MiB example file this way costs ≈10 × 5,000 = 50,000 raw units plus fees. The advertised price is 100 strides × 10⁸ = 10¹⁰. The fix is small: meter against `min(cumulative, deposit)`, or refuse vouchers above the remaining deposit. It should be scheduled whether or not D1a is deferred.

---

## 2. The proposed transform

### 2.1 What it is, step by step

1. RS-encode exactly as today.
2. For **every** shard i, data and parity alike, generate `mask_i`: the first `shard_size` bytes of the ChaCha20 *keystream* under key `K_deal` with *nonce* = i. Then compute `masked_i = shard_i ⊕ mask_i`. A keystream is the pseudorandom byte stream that a stream cipher produces from a key and a nonce. A nonce is a per-message number that must never repeat under the same key.
3. Compute the roots over the **masked** bytes. Those roots go into the manifest and into `DealParams.shards`.
4. Bump the manifest to v2. It records the transform id, the key-derivation salt (§4), file size, k, n, shard size and the masked roots. It should commit to the plaintext with a *keyed* hash, one that only someone holding a key can compute, rather than today's bare `file_hash`. A bare hash would let anyone test "is this deal storing file X?". The manifest must never contain `K_deal`.
5. To decode, fetch the masked shards (checked against their roots as today), XOR off each `mask_i`, RS-decode, and verify.
6. To repair, rebuild `shard_j` and re-apply `mask_j`. You get the **same bytes and the same on-chain root**. That works only because the masks are a deterministic function of (`K_deal`, i). They must never be random per upload.

**What changes in the code:** the `argonaut-store` encode, decode and fetch paths, the (future) repair path, the manifest format, and wallet key storage. **What doesn't change:** the four pallets, the runtime, the bao host function, the provider daemon, shard push, retrieval and proofs. All of these work on opaque bytes.

There is one caveat about the word "client-only". `Manifest` lives in `primitives/storage`, a crate the runtime depends on, even though only `argonaut-store` uses it and the type "NEVER enters runtime storage" (`primitives/storage/src/lib.rs:112-114`; a grep finds no pallet that uses it). Define v2 additively, as a new type, or inside `argonaut-store`, so that the runtime crate is untouched. §3.4 separates the client-only core from the on-chain follow-ups.

**Technical notes.**

- IETF ChaCha20 allows 256 GiB per key and nonce, far above the 256 MiB push limit (`protocol.rs:131`).
- No *authentication tag* is needed. A tag is the extra bytes an authenticated cipher attaches to detect tampering. Here the roots and the plaintext commitment already provide integrity, and a tag would change the shard lengths.
- A 256-bit symmetric key keeps ≈128-bit strength against Grover's algorithm (a quantum search speed-up), which fits the project's post-quantum stance.
- ChaCha20 can jump to any 64-byte block of its keystream through its block counter. So ranged reads and bao-verified streaming, as in the Press read flow (`docs/DAPP_CATALOG_SPEC.md:570-575`), still work on masked shards without downloading whole shards: verify the masked bytes against the root, then unmask just that range.
- The `chacha20` crate is already in the dependency tree (`Cargo.lock:1571-1572` and `:1582-1583`, versions 0.9.1 and 0.10.1).
- The CPU cost is in the GB/s class in software (an estimate), which is negligible next to network transfer.

### 2.2 Why it defeats regeneration

Masked parity shard j equals recipe(data) ⊕ mask_j. Suppose a Sybil holds only the masked data shards. Rewriting recipe(data) in terms of those, masked parity shard j becomes recipe(masked data) ⊕ **correction_j**, where correction_j = recipe(masks of the data shards) ⊕ mask_j. The correction is shard-sized, looks random, and only `K_deal` can produce it. To answer challenges for shard j you must therefore hold either masked shard j or its correction, and either one costs a full shard of storage.

Holding the plaintext doesn't help either. You could compute `mask_i = masked_i ⊕ shard_i`, but only after receiving `masked_i`, and storing that mask costs as much as storing the shard.

### 2.3 What it fixes and what it doesn't

**A Sybil holding one copy (Attack A): fixed for bytes, not for independence.** To pass all 16 slots reliably, the Sybil now has to store (nearly) all 160 MiB. How close to all of it is set by the challenge rate and the miss and slash rules, not by the transform. A provider that keeps a fraction f of its masked shard passes each challenge with probability f.

With today's defaults, each reported miss costs that epoch's price plus 5% of the shard's escrow (`pallets/storage-proofs/src/lib.rs:302-303`, `parameters.rs:22`), ≈5.1 × 10¹⁰ in the worked example. Dropping a fraction f′ of the shard means ≈50·f′ expected misses over the deal. The expected slash is then ≈2.55·f′ × the slot's whole 10¹² revenue (an estimate). That outweighs any storage saving, as long as somebody reports the misses. A report must come within 4 epochs (`parameters.rs:14`), and the reporter earns a cut (`parameters.rs:24`).

What the transform does not do is make those 160 MiB sit in separate failure domains. They can still be on one disk in one building. The transform removes the profit motive, because a Sybil now pays the same storage as 16 honest providers. It does not stop a large operator from simply putting everything in one place.

**Outsourcing to another provider: the recompute variant is fixed, storage for hire isn't.** Attack C dies, because other providers' masked chunks don't yield chunk c of shard 12 without its correction. A provider that pays someone else (a cloud bucket, or another provider) to hold its distinct bytes is not stopped. The guide explicitly accepts that ("Product sells *availability*, not physical locality", `docs/ARGONAUT_ARCHITECTURE_GUIDE.md:621`). The bytes really exist; the remaining risk is correlated failure.

**Public files and all-zero shards (Attack B and §1.4): fixed, as long as providers never learn `K_deal`.** Knowing the plaintext, or knowing that a shard is all zeros, no longer lets anyone produce the masked shard.

**Public files that must be publicly *readable*: not protected.** Readers need `K_deal` to unmask. Once readers have it, any provider can become a reader, learn the key, delete its shards and rebuild them on demand from a public copy. This hits the Press dApp directly. Its read flow is "fetch manifest → shards → reassemble" (`docs/DAPP_CATALOG_SPEC.md:570-575`), and it treats the manifest root as content identity (`:535`). Under v2 that root becomes per-deal, and every buyer, any provider among them, has to receive the key. There are four ways to handle content meant to be read widely:

- Accept a weaker guarantee for "public deals" and label them that way.
- Serve readers through the publisher instead of handing out the key.
- Hand out keys only for the data shards, which keeps the parity slots protected. This needs per-shard subkeys `K_i = KDF(K_deal, i)`, where a *KDF* (key-derivation function) turns one secret into many independent keys.
- In the long term, use an encoding whose security comes from being slow to compute rather than from a secret (§5).

**A provider colluding with the client: no client-held key can fix this.** The client can simply give the provider `K_deal`. Today that is harmless, because providers are paid only from the client's own escrow, so collusion just moves the client's own money around. It becomes an attack if anything rewards providers from *outside* the deal. That could be storage subsidies or emission (A2, as you chose it, rewards only mined blocks), or reputation and ranking built on "proofs passed" (relevant to client-directed selection, §5). Under any of those, self-dealing farms the reward cheaply. Only *proof-of-replication* (PoRep) helps, explained in §5: an encoding deliberately so slow that a provider can't rebuild its copy within the deadline.

**Privacy: fixed against providers, paying strangers and free file recognition,** as long as `K_deal` stays secret and each deal has its own key. It also makes the risk-register line "Providers see only shard hashes of RS-coded fragments" true (`ARGONAUT_ARCHITECTURE_GUIDE.md:625`); today it is false. File and shard sizes still leak.

| Threat | Today | With the transform |
|---|---|---|
| One Sybil, one copy, all n slots | passes | must store (nearly) all n shards |
| All-zero data shards of small files | need no storage | must be stored like any shard |
| Recompute from other providers' chunks | works | blocked |
| Near-zero storage for public files (key kept secret) | works | blocked |
| Key handed to readers (Press) | not applicable | protection collapses |
| All n distinct shards on one disk | possible | still possible |
| Client–provider collusion | possible | still possible |
| Providers and strangers reading the data | yes (≈ one deposit each) | no |
| Free "is file X stored, and by whom?" check | yes | no |
| Cross-deal deduplication of identical files | automatic | gone (per-deal keys) |

---

## 3. What deferring means

### 3.1 What stays broken, and who carries the risk

Everything in §1.3–1.6 stays true. **Clients** carry most of the risk. They pay 1.6× (n/k) for redundancy that may sit on one machine. They discover this only when the deal goes `Lost`, which means permanent loss, compensated in money and capped by the provider's stake. Their data can be read by any stranger with a registered key, and anyone can recognise known files they stored.

**Honest providers** get undercut by operators who store less or nothing. **Providers as legal entities** hold readable plaintext, so they are exposed to illegal-content risk that the guide says they don't have. **The project** carries a reputational risk: the guide's §9.1 decision 2 ("Deduplication-resistance comes from Reed-Solomon", `ARGONAUT_ARCHITECTURE_GUIDE.md:500`) is false until this lands.

### 3.2 Devnet and testnet

**Devnet: fine.** Nothing has value, you run the providers, and genesis resets wipe the deals anyway.

**Testnet: fine, with conditions.** The token must have no value. The docs, the UI and `argonaut-store` should warn that storage redundancy and confidentiality aren't guaranteed (S-1). People shouldn't upload sensitive files: a public testnet invites real users, retrieval is open to anyone with a registered key, and known files can be linked to the accounts that stored them.

There is also a subtler cost. Any storage *economics* measured on the testnet, such as prices, provider margins and stake ratios, is skewed while S-1 is open, because a dishonest provider's costs are lower than an honest one's. Treat storage price discovery as valid only after D1a lands.

### 3.3 The latest point and the cheapest point

Because the chain can't see the shard format, "landing" means shipping clients that create v2 by default and refuse to create v1. Today the only such client is `argonaut-store`. No storage frontend or Press SDK exists yet: `web/` holds only visual components, and its one mention of storage is descriptive text (`web/src/config.js:67-68`). So landing v2 before those are written means they are only ever written once.

The **latest acceptable point** is before the first storage deal that carries real value. That means before mainnet storage opens, before any value-bearing testnet storage, before any storage reward or reputation system, and before Press or any dApp promises durability.

The **cheapest point** is before the production chain hosts *any* storage deal from official tools, which in practice means by E0. Then v1 never exists on the production chain, and the v1 decoding code can be deleted.

### 3.4 What is client-only and what isn't

The core transform (masking, v2 manifest, decode, repair) is client-only and can ship at any time. Several follow-ups that this analysis recommends or lists are on-chain changes to `DealParams` or deal storage. Each one needs a runtime migration, or a genesis reset while resets are free:

1. **The salt field.** It stores the per-deal salt on-chain so that the storage secret alone is enough to recover data (§4.2). This is the important one.
2. **A duration cap, or a higher minimum price.** These bound how long v1 deals can outlive a sunset date (§3.5).
3. **A `repair_agent` field**, which lets a delegated repairer be barred from also providing in that deal (§4.7).
4. **A client allowlist** for client-directed provider selection (§5).
5. **A "deals by client" index**, so that recovery doesn't have to scan every deal (§4.2).

You don't need to build any of these now. But decide by E0 at the latest which of them you want, even if D1a itself ships later. If Packet D carries a runtime change or a reset anyway for D-8 (your D2 choice), adding a reserved salt field there costs almost nothing.

### 3.5 What gets harder the longer it waits

**v1 and v2 manifests coexisting.** The version byte comes first, which is good, but `decode` ignores it today (`client/argonaut-store/src/lib.rs:88-129`). A v1 client fed a v2 manifest would either mis-parse it or RS-decode masked bytes and fail at the hash check (`:127`). That is safe, but the error would be confusing. The cheap fix, independent of D1a, is to dispatch on the version and reject unknown versions. Do it early.

**Migrating live deals.** In-place conversion is impossible. Masking changes every shard's bytes and therefore every root, and roots are fixed in `DealParams`. Migration means a new deal and a full re-upload (n/k × the file size). The old deal then has to be terminated or left to expire. Terminating pays the providers what has vested plus a fee of 2 epochs' price per activated shard (`storage-deals/src/lib.rs:628-677`, `parameters.rs:21`). Leaving it to expire means the client pays for both deals in the meantime.

**How long v1 deals can live.** There is no protocol cap on duration; the pallet checks only that it is above zero (`storage-deals/src/lib.rs:278`). The only practical limit is how much escrow the client will lock, since `n × duration × price` is reserved up front (`:292`). With today's devnet minimum price of 1 raw unit per shard-epoch (`pallets/storage-deals/src/parameters.rs:15-17`, marked "raise it before a value-bearing network"), that limit is low. A v1 deal created just before a switch could therefore outlive any reasonable v1 sunset date, unless E0 raises the minimum price or caps duration.

**Providers' stored bytes, proofs and retrieval.** Nothing changes for providers: v2 shards are just new opaque blobs. Proofs don't care about the format. Retrieval is unchanged on the wire; only the client's post-processing differs.

**Repair (milestone D5).** The spec's third-party "keeper" fetches any k shards, rebuilds, and calls `accept_shard` and `activate_shard` itself (`docs/IMPLEMENTATION_D_SPEC.md:670-672`). That works only without the transform. If milestone D5 is built that way now, it breaks when D1a lands. Your D1b choice of client-run repair avoids this.

**Press.** If Press ships on v1 rules ("anyone with the manifest can read"), D1a later changes both its read flow and its content identity. Decide the key-distribution policy before Press is built.

**Wallets.** Adding storage keys after wallets have real users means a second keystore format and a second backup ceremony for every existing user.

**Garbage collection.** Any blob deletion added to the daemon before v2 must count references by (deal, shard) (§1.5).

### 3.6 Content moderation: a policy trade-off you should make knowingly

The guide's risk register says illegal content will be handled with a "per-provider deny-list hook in the serving gate" (`ARGONAUT_ARCHITECTURE_GUIDE.md:625`). No such hook exists; there is no deny-list anywhere in `client/storage-provider`. Under v1, a deny-list keyed on content hashes could in principle work. Shard and manifest roots are deterministic, so a provider could refuse known-bad files by root.

After D1a that can never work, because the same file gets different roots in every deal. Providers could then refuse only by deal or by client account. This is the same determinism that leaks privacy in §1.5, so you can't have both full client privacy and content-hash filtering by providers.

In fairness to D1a, content-hash deny-lists were never robust. Any uploader who encrypts before encoding defeats them today, so they catch only naive re-uploads of known files. Still, this is a policy and legal decision. It should be written down, and the guide's line 625 corrected either way.

### 3.7 Which storage milestones can honestly be called done

The brief's table says Packet D blocks "D4/D5 being called done" (`docs/PHASE2_DECISIONS.md:14`). Those are milestones D4 and D5 of the storage build. With D1a deferred, use two labels: **"functionally complete (v1 format)"** and **"complete"**.

**Milestone D4.** Its criteria are: a 100 MiB file at 10-of-16, fetched from at least 10 providers, byte-identical, with revenue equal to the vouchers, and a provider that stops within one stride when the client stops paying (`IMPLEMENTATION_D_SPEC.md:705-707`). It can be called functionally complete once `activate_shard` and `fetch` are verified on a live network, which is still open (`docs/IMPLEMENTATION_D_PROGRESS.md:29`). Note that "from at least 10 providers" on a devnet you control proves nothing about whether those providers are distinct. Note also that the §1.6 gap means the "stops within one stride" criterion holds only for vouchers within the deposit.

**Milestone D5.** It is not started (`IMPLEMENTATION_D_PROGRESS.md:17`). Rewrite its acceptance criteria for client-run repair:

1. The client detects the fault.
2. A replacement provider accepts the `Faulted` slot (`storage-deals/src/lib.rs:339`).
3. The client rebuilds the shard and pushes it, and the root matches.
4. The provider activates through the repair path (`:446-470`).
5. The bounty vests over `RepairBountyProofs` = 4 proofs (`parameters.rs:19`).

The spec's "repair_pot paid" wording predates the S-5 vesting change. Milestone D5 can be called functionally complete on v1 if its code takes the deal key as a parameter, which does nothing for v1.

**What can't be claimed while D1a is open:** "Implementation D complete", "redundant across n independent providers", "confidential", "Sybil-resistant", or the guide's statements at lines 500, 621 and 625.

### 3.8 Corrections the brief and the guide need

The brief overstates what D1a breaks. `docs/PHASE2_DECISIONS.md:147` says "The manifest version bump invalidates existing devnet deals." That isn't so: v1 deals keep working on-chain, and stay readable as long as clients keep v1 decoding. The packet table (line 14), read with line 7's "each packet is one breaking change and one genesis reset", frames S-1 as part of a reset. The core transform needs none. Any reset in Packet D comes from D-8 or D-9 constants, or from the optional `DealParams` follow-ups in §3.4. Line 179 lists "a storage manifest version bump (D1)" among breaking changes. It is a client format change, not a chain change.

The guide needs three lines corrected:

- **Line 500** (§9.1 decision 2): "Deduplication-resistance comes from Reed-Solomon" is false until D1a lands.
- **Line 621**: "tight proof deadlines make cold storage uneconomic anyway" is not true. The window is ≈210 blocks (≈80 minutes on the devnet, ≈21 minutes at 6 s) and the read is 1 KiB, so any storage tier that can return 1 KiB within minutes passes. I did not check specific cloud products.
- **Line 625**: "Providers see only shard hashes of RS-coded fragments" is false until D1a, and the deny-list hook it mentions doesn't exist (§3.6).

### 3.9 Interactions with your other choices, and conflicts

None of your other choices conflict with deferring D1a.

**D1b (client-run repair)** works with and without the transform. It is the only repair model that survives D1a unchanged.

**D2 (storage epochs in block counts)** is unaffected as a choice, but B1 and B4 create a dependency worth noting. Under your B4 split, voter blocks are 49% of all blocks spread across 100 chains, so each chain gets ≈0.49 voter blocks per proposer level. Your B1 rule needs a k-deep vote on every chain. On one chain, that takes ≈(k + 1)/0.49 ≈ 2k levels, so ≈73–94 levels for k = 35–45. The slowest of 100 chains takes longer. Treating each chain's block count as random gives ≈105–130 levels (my estimate, not measured).

A provider learns the beacon only when the beacon block is confirmed. Because block number equals level (`node/src/bridge.rs:143-144`), its proof then executes at a block number that much later. If the bridge relies on the stage-1 rule alone, that eats roughly half of the ≈210-block window; a faster stage-2 path (B2) would shrink the effect. This does not change the D1a conclusion, because regeneration still takes seconds. It does matter for honest providers' margins, so it belongs on the list for when the storage constants are re-derived under D2.

**D3 (trust a full node)** is unaffected. To be precise: a browser or phone client's view of its deals, assignments and roots depends on that node's honesty. Today `fetch` checks bytes against the roots in the client's own local manifest (`client/argonaut-store/src/main.rs:205-215`), so a lying node can only deny service. Under v2, recovering from the storage secret alone would read roots from the node. Then the keyed plaintext commitment is what preserves end-to-end integrity, which is one more reason to keep it somewhere durable (§4.2).

**A2** rewards only mining, and that is what keeps client–provider collusion harmless. If storage rewards are ever added, D1a is no longer enough (§2.3).

**A1**, whichever way you choose it, doesn't touch storage. **B3's** timestamp rules don't interact either, because storage epochs stay in blocks.

**C1** is the one coordination point (§4.6).

---

## 4. Managing K_deal once the transform lands

### 4.1 Requirements

Masks must be a deterministic function of (`K_deal`, i), so that repair reproduces the on-chain root. Keys must be unique per deal. Reusing one key on two different files leaks the XOR of the two files (the classic "two-time pad" mistake), and reusing it on the same file brings back cross-deal deduplication.

The key can't be derived from the on-chain `deal_id`. The masked roots must already be in the `create_deal` call that assigns the id, and today the client only guesses the id in advance (`client/argonaut-store/src/deal.rs:131-136`). So any derivation needs a salt chosen by the client.

### 4.2 The manifest is stored by nobody, and that decides where the salt lives

`deal-create` pushes only the n shards to providers (`client/argonaut-store/src/deal.rs:175-190`). The manifest is not one of the `DealParams.shards`, so no provider is paid or challenged to keep it. Nothing in `client/storage-provider` handles manifests at all (a grep finds no match). `fetch` needs the local file (`fetch.rs:6-9`, a documented scope cut in `IMPLEMENTATION_D_PROGRESS.md:46`).

**Under v1 this is survivable.** Roots, k, n and the shard size are all on-chain, so losing the manifest costs only the file size and the plain file hash. You recover the file plus some trailing zero padding, and you lose the end-to-end check. **Under v2, with the salt only inside the manifest, losing the manifest means losing `K_deal`, and therefore the data.** That is true even when the storage secret is safe. Providers would keep being paid for bytes nobody can decode.

There are three ways out. **The first, which I recommend, is to put the salt on-chain**, as a 32-byte field in `DealParams`, or a small client-metadata field that can also hold the keyed plaintext commitment. A public salt is fine, because the key also depends on the secret. This is a runtime change, so decide it by E0. With it, the storage secret plus chain state is enough to recover every deal.

**The second is a salt the client can re-derive without the manifest**, such as a counter per storage secret. Recovery would then try counter values against each deal. Testing a candidate means fetching one chunk from k + 1 shards, unmasking it and checking RS consistency, which is workable but clumsy. There is also a real danger: two devices sharing one storage secret, each with its own counter, would reuse `K_deal` on different files, which is the two-time pad.

**The third is to store the manifest itself** under a paid, challenged deal of its own. That is the most new code. Until one of these is chosen, treat the manifest as being as critical as the key.

Finding your own deals is a smaller related gap. `Deals` has no index by client, so recovery means scanning every deal for `client == you`. That is feasible early on and gets slower as the chain grows. An index would be another on-chain addition (§3.4).

### 4.3 Option R: a random key per deal

In Option R, the client draws 32 random bytes for each deal and keeps them in an encrypted local keyring. The keyring can reuse the keystore's encryption scheme (§4.5). Each deal has its own unrelated key, so there is no single master secret whose leak exposes everything. A leaked keyring file still exposes every deal in it, just as in Option D.

The cost is backup. Every new deal changes what must be backed up, and the per-deal key becomes one more thing that must not be lost on top of the manifest problem in §4.2. Lose the keyring and the providers keep holding, and being paid for, bytes nobody can decode. The client's only move then is to terminate.

### 4.4 Option D: keys derived from a wallet secret

In Option D, `K_deal = blake3::derive_key("argonaut/store/k_deal/v2", storage_root ‖ salt)`, with a random 32-byte salt per deal. `blake3::derive_key` is already used this way in signer-core (`wallet/signer-core/src/lib.rs:47-50`). The benefit is that one backup of `storage_root` covers every deal, past and future, **provided the salt is durable** (§4.2).

The cost is that a leak of `storage_root` exposes every deal made under it. Both options let you share one deal's key safely. In Option D the derivation is one-way, so handing someone one `K_deal` reveals neither `storage_root` nor any other deal's key. The real difference between the options is only what a leak of the root secret exposes.

A hybrid, with "wrapped" keys, would draw a random `K_deal`, encrypt it under a wallet key, and store it in the manifest. That inherits the manifest-durability problem in full. And because the manifest root is fixed on-chain, the wrapped key can never be re-wrapped in place, which erases most of its advantage over Option D.

### 4.5 Where the storage secret lives

The repo has no *seed phrase* or *HD wallet*. Those are a list of words from which a wallet deterministically re-derives all its keys ("hierarchical deterministic"). Falcon keys here come from the operating system's random generator (`wallet/signer-core/src/lib.rs:35-41`). Keystores hold the full 1281-byte Falcon signing key, not a recoverable seed (`lib.rs:27-33`).

When a passphrase is set, that key is encrypted with ChaCha20-Poly1305 under a key derived by Argon2id (`wallet/signer-core/src/keystore.rs:85-107`, `:119-160`). *Argon2id* is a deliberately slow, memory-hungry function that turns a passphrase into a key, so that guessing passphrases is expensive. The current format version is already 2 (`keystore.rs:27`), so a storage secret would go into a "v3".

Deriving `storage_root` *from the Falcon key* is the wrong choice (see C1 below). A dedicated random secret in keystore v3 works now. A future master seed could derive both.

One caution, which is my inference and not verified. `dev_keypair` feeds a ChaCha20 random-number generator into fn-dsa key generation (`lib.rs:56-60`). Nothing guarantees that key generation consumes randomness the same way across fn-dsa versions, or under the final FIPS 206 text, which as far as I could find was not final when this was written. So a seed that rebuilds Falcon keys may not stay stable, while BLAKE3-derived storage keys will.

### 4.6 Interaction with C1 key rotation

If `K_deal` were derived from the Falcon key, then rotating that key, or migrating to final FIPS 206, would orphan every deal unless the old key were kept forever. So derive it from a separate secret.

C1 Option 1 helps storage in another way. The account stays the same across rotations, so `Deal.client` keeps control of its deals. Deals can't be transferred, so moving to a new account instead would strand them.

There is one warning. If you are rotating because a keystore leaked, and `storage_root` was in that keystore, `rotate_key` saves the funds and control of the deals but not the stored data. Every deal can be read and rebuilt by whoever holds the secret, and the only remedy is re-uploading under a new storage root.

Packet C ships before Packet D, so decide in Packet C where the storage secret lives: a keystore v3 field in both `signer-core` and `signer-wasm`, or a separate file. Nothing uses it until D1a.

### 4.7 Interaction with D1b, and delegated repair later

Without the transform, anyone holding k shards can repair; that is the spec's keeper. With it, only someone who holds `K_deal` can.

Client-run repair works the same either way. In the worked example, the client fetches 10 of the 15 surviving shards (≈100 MiB down, ≈100 strides of fees). It unmasks them, RS-decodes, re-encodes shard j and re-masks it, then pushes it to whichever provider accepted the `Faulted` slot. The cost is that the client must come back online before the 7th fault, since n − k = 6 is all the slack there is. The S-2 watchtower already reports misses (`client/storage-provider/src/watchtower.rs`), but nothing repairs automatically yet.

If you revisit D1b later, delegated repair comes in three variants.

**Full escrow of `K_deal`** is the simplest: the agent gets the key. It can then read the data, and if it also runs providers, they get the one-copy shortcut back.

**A two-key split** encrypts the file with a read key the client keeps, before RS, and gives the agent only the mask key used after RS. The agent can repair without reading anything, but it can still rebuild shards for providers it controls.

**Barring the agent from providing in that deal** would add a `repair_agent` field and reuse the existing `BarredProviders` mechanism. It is an on-chain change (§3.4), and nothing can bar the agent's Sybil accounts.

Any delivery of a key to an agent, or to Press readers, needs either an out-of-band channel or a post-quantum *key-encapsulation mechanism* (KEM), which lets someone send a fresh key to a public key. The standard one is ML-KEM (FIPS 203). There is none in the repo today; I searched.

---

## 5. Alternatives

**Encrypt before RS.** The client encrypts the file and RS-encodes the ciphertext. This can be done today as a pure wrapper, with no format or chain change. It gives confidentiality, it ends cross-deal deduplication and the free file-recognition check, and it stops the near-zero-storage trick on public files and the all-zero small-file shards, because ciphertext is never zeros. It leaves Attack A open (keep k shards, rebuild the rest, all on one machine), and Attack C too (rebuild from other providers' data). It carries the same key-management burden as D1a. It is a good **interim** step for confidentiality while D1a is deferred, and later it is one half of the two-key design.

**Proof-of-replication and sealing, as in Filecoin.** Each provider "seals" the data into a unique replica using a deliberately slow, sequential encoding. Filecoin's Stacked DRG (SDR) is described as "a sequential and regeneration resistant encoding". Its replica id is derived from the prover id, the sector id, randomness, CommD (Filecoin's Merkle commitment to the unsealed data) and the PoRep id. Proofs are *SNARKs*: small proofs that a computation was done correctly, cheap to check on-chain.

PoRep defeats client–provider collusion and works even when the key is public, because rebuilding takes longer than the deadline. That is what would make storage-based rewards safe. The costs are heavy. Sealing a 32 GiB sector takes ≈1.5–3 hours depending on hardware (Filecoin's own docs disagree), with 384 GiB of scratch space and a GPU. Filecoin's WindowPoSt, its recurring proof that sealed sectors are still stored, divides each 24-hour proving period into 48 deadlines of 30 minutes. A sealed copy also has to be unsealed, or a second copy kept, for fast retrieval. And Argonaut would need a SNARK verifier on-chain.

Argonaut's small, arbitrarily sized shards don't fit fixed large sectors, and the guide deliberately designed PoRep out (`ARGONAUT_ARCHITECTURE_GUIDE.md:500`). It becomes relevant only if storage is ever paid from emission.

**Provider-specific encodings: Arweave's packing.** Arweave 2.6 packs each chunk with a key `SHA256(chunk_offset ‖ tx_root ‖ miner_address)`, fed into RandomX, a CPU-heavy hash function originally from Monero. This makes replicas "unique per mining address". The key is public. Security comes from cost: by the spec's calculator, packing on demand is ≈19.86× as expensive as operating pre-packed replicas.

The appeal is that there is no client secret, public content works, and anyone can repair. But with Argonaut's sparse challenges (≈5% per shard per epoch, ≈80-minute windows), packing one challenged chunk on demand would be cheap. The scheme only works with much more frequent or faster challenges, or with slow whole-shard encodings, which brings back PoRep. Roots would also become per-provider: the client would have to compute each assignee's packed root after `accept_shard`, which needs a new extrinsic, and the client pays the packing cost too. It is a long-term research direction for public content such as Press.

**Client-directed provider selection.** Here the client chooses, or allowlists, who may take each slot. This is the "longer term" item in S-4 and S-1; `deal.rs:23-27` points to the frontend deal wizard. Storj, for example, reportedly puts at most one node from each /24 subnet into a segment. A /24 subnet is a block of 256 consecutive IPv4 addresses, used as a rough stand-in for "same operator or same data centre".

This is the only item on the list that addresses *where* shards live, which is the correlated-failure gap the transform leaves. It also ends first-come-first-served slot grabbing. But on a permissionless chain, identities and IP addresses are cheap, and diversity heuristics are only probabilistic. It also needs an on-chain allowlist field (§3.4) and a ranking market, and without PoRep any reputation signal can be farmed by self-dealing. It complements the transform; it doesn't replace it.

**Precedent for the transform itself.** Sia's renterd erasure-codes each slab into shards and then "xors shards with the keystream derived from" the slab key, "using a different nonce for each shard". That is essentially the proposed design, plus a separate key at the object level, which corresponds to encrypting before RS.

---

## 6. Note for future development (copy into the plan)

```markdown
### DEFERRED: D1a (S-1) storage distinctness transform; D1b repair model (recorded 2026-12-29)

**Status.** D1a deferred. D1b = client-run repair for now; revisit together with D1a.
(Milestone D4/D5 below = Implementation D build milestones, not Phase 2 questions.)

**What is open.** One operator can hold one copy (or nothing, for public files and for the all-zero data
shards of small files) and pass all n shards' challenges. Data shards are plaintext and readable by any
party with a registered key (for ~one channel deposit per provider while the over-deposit gap exists).
Anyone can check for free whether a deal stores a known file and which account owns it. Identical files
dedupe across deals. Guide lines 500, 621, 625 are false until this lands.

**Fix when revisited.** shard_i XOR ChaCha20(K_deal, nonce=i) after RS, on all n shards; roots over masked
bytes; manifest v2 (transform id, salt, keyed plaintext commitment, never K_deal), defined additively or in
argonaut-store so primitives/storage is untouched. The transform is client-only: no pallet/runtime/daemon/
proof change, no genesis reset.

**Decide by E0 even though D1a is deferred (on-chain, cheapest before E0).**
- Where the per-deal salt lives. Recommended: a salt (+ optional keyed commitment) field in DealParams.
- Deal-duration cap and/or a raised MinPricePerShardEpoch (bounds v1 tails; parameters.rs:15-17).
- Optional: repair_agent field; client allowlist; a deals-by-client index.

**Fix now, independent of D1a.**
- Provider retrieval meter: charge against min(voucher.cumulative, deposit) (protocol.rs:216-226, :249;
  channel_auth.rs:66-70, 87-89). Today one minimum deposit buys unlimited strides until settle.
- argonaut-store decode dispatches on Manifest.version and rejects unknown versions.

**Interim rules while deferred.**
- Testnet storage carries a warning: no redundancy or confidentiality guarantee (S-1); no sensitive data;
  stored known files can be linked to the storing account.
- Milestone D5 repair is built client-run, with the deal key as a parameter (no-op for v1); no keeper.
- Milestones D4/D5 may be marked "functionally complete (v1 format)", never "complete".
- Any blob garbage collection must reference-count by (deal, shard), not by root.
- Optional: client-side encrypt-before-RS wrapper for confidentiality.
- Packet C: decide where a non-rotating storage secret lives (keystore v3 field in signer-core and
  signer-wasm, or a separate file).
- Do not build Press's read path or the storage frontend until the public-content policy is decided.
- Treat testnet storage-price data as provisional.

**Triggers to revisit (any one).** Public testnet opens storage to outside users; storage token gains
value; any storage reward, subsidy or reputation/ranking system is proposed; client-directed provider
selection work starts; Press, the storage frontend, or any dApp marketing durability is scheduled;
milestone D5 implementation begins; E0 planning starts.

**Hard deadline.** Official clients create v2 by default before the first value-bearing storage deal.
Preferred: by E0, so v1 never exists on the production chain and v1 code can be deleted.

**Prerequisites.** A durable salt (on-chain field, or re-derivable, or a paid manifest deal); a client
"my deals" scan or index; the storage-secret slot in the wallet keystore; a KDF/manifest-v2 spec with
golden vectors (fixed published inputs and expected outputs, alongside W-4); if delegation or reader
keys are wanted: a PQ KEM (ML-KEM) dependency.

**Dependencies to remember.** B1 (k ~35-45) + B4 (49% voter over 100 chains) delay beacon confirmation by
an estimated ~105-130 levels on the stage-1 path, roughly halving the usable ~210-block proof window
(block number == level). Re-derive storage constants with this when doing D-8/D2.

**Decision points.**
1. Key model: derived from a dedicated storage secret + per-deal salt (recommended; requires a durable
   salt) / random per-deal keyring.
2. Salt location: on-chain DealParams field (recommended) / re-derivable counter / paid manifest deal.
3. One key, or two-key split (read key before RS + mask key after RS).
4. Public-content policy (Press): weaker "public deal" label / publisher-served reads / data-shard-only
   keys / research packing.
5. Content moderation: accept that content-hash deny-lists cannot work after v2; providers refuse by deal
   or account; record the ToS position.
6. v1 sunset: refuse v1 creation from date X; keep v1 decode until the last v1 deal ends; cap duration?
7. D1b revisit: client-run only / delegated repair agent (escrow vs two-key; bar agent) / both.
8. Client-directed provider selection (allowlist in DealParams; diversity ranking).
9. If storage is ever paid from emission: transform is insufficient; PoRep-class sealing required.

**Docs to correct.** PHASE2_DECISIONS.md:147 ("version bump invalidates existing devnet deals": it does
not), :14 and :179 (S-1 is a client format change, not a reset); guide lines 500, 621, 625.

**Acceptance when it lands.** (a) holding k masked shards cannot produce a valid proof for another shard;
(b) a provider holding the plaintext cannot produce its masked shard; (c) an all-zero plaintext shard
yields a non-constant masked root; (d) shard bytes are unreadable without K_deal; (e) full recovery from
the storage secret plus chain state, without the manifest; (f) client-run repair reproduces the on-chain
root; (g) existing v1 deals still decode; (h) unknown manifest versions are rejected cleanly.
```

---

## 7. Recommendation

**Defer the transform, as you chose. Nothing in your other choices conflicts with that.** Deferring is safe on the devnet and on a no-value testnet that carries a warning. The transform is client-only, so deferring costs no genesis reset. Do five small things now or on the way, so that deferring stays cheap:

1. **Fix the over-deposit serving gap** in the provider daemon (§1.6). It is a real bug today, independent of D1a.
2. **Make `decode` dispatch on the manifest version** and reject unknown versions (§3.5).
3. **In Packet C, reserve a place for a storage secret that never rotates** in keystore v3, in both signer-core and signer-wasm (§4.6). This is the one coordination point with C1.
4. **By E0, decide the on-chain follow-ups.** Above all, put the per-deal salt on-chain in `DealParams`. Also decide on a duration cap or a higher minimum price (§3.4, §4.2). This is the one item with a deadline. It doesn't conflict with "defer", but it can't wait as long as the transform can.
5. **Correct the brief and the guide** (§3.8). Add the testnet warning, and record the content-moderation position (§3.6).

When D1a does land, use Option D: keys derived from a dedicated storage secret, with a random salt per deal stored on-chain. Land it by E0 if you can, and in any case before the first value-bearing storage deal, before Press or the storage frontend is written, and before any storage reward exists. Under these conditions, your D1b choice of client-run repair is the right one, because it is the only repair model that works unchanged before and after the transform.

---

## External facts: what I verified and what I didn't

**Verified by web search or by fetching the page:**

- **reed-solomon-simd** is based on Leopard-RS and works over GF(2^16). Shards are read as arrays of field elements laid out in 64-byte blocks (32 low bytes, then 32 high bytes). docs.rs for 3.1.0 says "Shard size must be even", and that sizes not divisible by 64 are supported from 3.0.0 on. The repo pins 3.1.0 (`Cargo.lock:9518-9519`), so the note in `IMPLEMENTATION_D_PROGRESS.md` that shard sizes must be multiples of 64 (C-D1.3) describes older versions. It's harmless here, because shards are multiples of 1024.
- **Filecoin:** SDR is described as sequential and regeneration resistant, and the replica id is built from prover id, sector id, randomness, CommD and PoRep id. WindowPoSt uses a 24-hour proving period split into 48 non-overlapping 30-minute deadlines (spec.filecoin.io, PoSt page). Sealing a 32 GiB sector takes ≈3 hours according to the sealing-pipeline page and the mainnet network-performance page, and ≈1.5 hours on minimum hardware according to an older network-performance page. PC1 needs 384 GiB of scratch space.
- **Arweave 2.6:** the packing key is SHA256(chunk_offset ‖ tx_root ‖ miner_address), fed into RandomX, which makes replicas unique per address. The spec's calculator puts on-demand packing at "19.86 times more expensive than operating prepacked replicas".
- **Sia renterd:** slabs are erasure-coded, then shards are XORed with a keystream from the slab key, using a different nonce for each shard. There is a separate object key. That the object key is applied before slabbing is my inference; the page doesn't say so.
- **Storj:** "Data is client-side encrypted before it is erasure coded into erasure shares" (storj.dev; the old docs.storj.io address now redirects there).
- **FIPS 206 (FN-DSA):** I found no final NIST publication. The latest sources I found, IETF drafts and secondary explainers, still describe it as expected in late 2026 or early 2027.

**Not fully verified:**

- The Storj /24 rule comes from developer forum posts and Go package docs (`AutoExcludeSubnets`), not an official spec. Its current behaviour is unconfirmed.
- Whether reed-solomon-simd encodes each byte position independently. That is standard for shard-based RS, but the crate's docs don't say so. Only Attack C's cheap variant depends on it.
- Whether fn-dsa key generation consumes randomness identically across versions (my inference, §4.5).
- All throughput figures (RS, BLAKE3, ChaCha20), the slash-versus-saving estimate in §2.3, and the B1/B4 confirmation-lag estimate in §3.9 are my calculations from the parameters in the code, not measurements.
- The devnet timings come from the localhost run on 2026-12-28, which is not representative of a real network.
- Claims about cloud storage tiers' read latency (§3.8) were not checked against specific products.

Sources:
- [reed-solomon-simd 3.1.0 docs](https://docs.rs/reed-solomon-simd/3.1.0/reed_solomon_simd/)
- [reed-solomon-simd algorithm notes](https://docs.rs/crate/reed-solomon-simd/latest/source/src/algorithm.md)
- [Filecoin SDR spec](https://spec.filecoin.io/algorithms/sdr/)
- [Filecoin PoRep spec](https://spec.filecoin.io/algorithms/pos/porep/)
- [Filecoin PoSt spec (48 × 30-minute deadlines)](https://spec.filecoin.io/algorithms/pos/post/)
- [Filecoin sealing pipeline](https://docs.filecoin.io/provide-storage/architecture/sealing-pipeline)
- [Filecoin network performance (mainnet)](https://docs.filecoin.io/networks-and-tools/networks/mainnet/network-performance)
- [Filecoin network performance (older page)](https://docs.filecoin.io/networks/network-performance)
- [Arweave 2.6 spec](https://2-6-spec.ar.io/)
- [Sia renterd object package](https://pkg.go.dev/go.sia.tech/renterd/object)
- [Sia renting storage docs](https://docs.sia.tech/renting/renting-storage)
- [Storj definitions](https://storj.dev/dcs/concepts/definitions)
- [Storj nodeselection package](https://pkg.go.dev/storj.io/storj@v1.103.2/satellite/nodeselection)
- [Storj forum on /24 selection](https://forum.storj.io/t/multiple-nodes-behind-same-ip/22144)
- [FN-DSA / FIPS 206 explainer (Encryption Consulting)](https://www.encryptionconsulting.com/education-center/fn-dsa-fips-206/)
- [IETF draft: FN-DSA in certificates](https://datatracker.ietf.org/doc/html/draft-ietf-lamps-fn-dsa-certificates)
