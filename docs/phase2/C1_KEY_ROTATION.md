# C1 (D-10): key rotation and scheme migration, an architectural impact analysis (revised)

> **Phase 2 deep analysis, written 2026-12-29** against commit `083c0c5` on `integration/batch-2026-12`. Produced by a research pass, an adversarial fact-check against the code and primary sources, and a revision pass. Figures marked ≈ are estimates and say what they are derived from. Decisions themselves are recorded in [`../PHASE2_DECISIONS.md`](../PHASE2_DECISIONS.md); cross-decision conflicts are in [`CONFLICT_CHECK.md`](./CONFLICT_CHECK.md).
>
> **Superseded in part by the conflict check:**
> - §4.5's slow-path figure of ≈27–35 min is a single-chain mean. The slowest of 100 chains, which is what stage-1 waits for, is ≈125 levels (≈48 min) at k = 42 and ≈164 levels (≈63 min) at k ≈ 58 (CONFLICT_CHECK item 7). Size the devnet rotation delay at ≥ 4× the measured lag.
> - §4.5 describes B3b as a median lower bound. CONFLICT_CHECK item 3 finds that rule has no effect; the ≈2.5–3× compression figure is the MAX_STEP-only case.
> - C1 and C2 disagree on three points: prehash labels vs a v2 context host function, pinning fn-dsa 0.2.0 vs upgrading to 0.4.0, and which key `settle` checks after a rotation. Resolve them before Packet C (CONFLICT_CHECK item 5).

All line numbers refer to commit 083c0c5 on `integration/batch-2026-12`. Figures marked "≈" are estimates, and each one says what it is derived from.

## The short version

Option 1 is still the right choice. I recommend one change to the brief's wording: make rotation **delayed**. The owner announces the new key, waits a fixed period, then executes, and the current key can cancel during the wait. But the decision is bigger than the brief's tradeoff list (docs/PHASE2_DECISIONS.md:113-119) suggests, and several consequences reach into choices you have already made. In order of importance:

1. **One conflict needs settling before packet C: B3c.** Under your D2 choice, the rotation delay is measured in chain timestamps. Without B3c's rule that nodes drop blocks dated more than 120 s ahead of local time, a thief who also mines could make chain time run ≈2.5–3× faster than real time. A "7-day" cancel window would then pass in ≈2–3 real days (§4.5). The fix is to adopt B3c, or to require a minimum number of confirmed levels as well as the elapsed chain time. I recommend both.
2. **Rotation does nothing unless every "inline key" path refuses rotated accounts.** There are four ways an old, leaked key could keep working after a rotation. One shared rule closes all four (§3.2).
3. **The delay only protects owners who are watching.** If nobody sees a thief's announcement in time, it executes. For cold-storage or rarely used accounts, C1 therefore adds a takeover path that doesn't exist today. The known answer is "pre-rotation", where you commit in advance to your next key (§4.1, §4.6).
4. **C1 can't rescue anyone if Falcon itself becomes forgeable.** Whoever can forge signatures can also forge the rotation calls. Pre-rotation is the mitigation here too (§4.6).
5. **The work is much larger than "a registry field and a call".** It touches ≈50 code sites across ≈38 files. It breaks the wallet keystore, the browser signer and the storage provider's voucher files. The estimate is ≈23–35 engineer-days (§2, §9).
6. **Some costs are visible to users.** A strict key-to-account index is a second storage item, so the E0 key deposit roughly doubles, from ≈0.21 to ≈0.41 ARG per registered account. An ML-DSA account would pay ≈3.3–6.3× the bytes and fees of a Falcon account (§3.4).
7. **Two of your other choices need a small refinement.** First, C2's "use fn-dsa DomainContext" can't be checked on-chain, because today's verifier host function takes no context argument (§4.4). Second, the D1a deferral note must require the storage key K_deal to be independent of the signing key, and keystore v3 should reserve a slot for it (§8).
8. **Deferring is less final than the brief says, but more expensive after E0** (§7).
9. **FIPS 206 still has no published draft** as of 2026-12-29, so C1 is what keeps the launch options open (§5).

---

## 1. What changes conceptually

### Vocabulary

- **Key rotation** means replacing the key that controls an account without changing the account's address.
- A **signature scheme**, or just "scheme", is the signing algorithm. Examples are Falcon-512 as implemented by fn-dsa 0.2, a future final FIPS 206 FN-DSA, and ML-DSA from FIPS 204.
- **The registry** is `pallet-falcon-registry`, which stores the mapping from account to public key.
- In **bootstrap mode**, a transaction carries the sender's ≈897-byte public key inline, and the chain works out the account by hashing the key. In **registry mode**, the transaction carries only the signature and the account name, and the chain looks the key up in the registry.
- polkadot-sdk stable2412 has two transaction envelope formats ("preambles"):
  - The classic **Signed preamble** carries a sender, a signature and extension data. The signature is checked by the runtime's `Verify` trait, which can't read chain storage.
  - The newer **General preamble** carries no built-in signature. A transaction extension, here `CheckFalconSignature`, does the authorizing itself.
- The **implication** is the data that `CheckFalconSignature`'s signature covers: the call plus the data contributed by the later extensions, such as the genesis hash, the spec version and the nonce.
- **SCALE** is Substrate's compact binary encoding. Every on-chain type, and some off-chain files, are stored in it, so changing a type's shape breaks everything that decodes the old bytes.
- **SS58** is the text format used to display Substrate addresses.
- The **existential deposit** is the minimum balance an account needs to exist at all.
- A **hold** is an amount of an account's balance locked for a named reason. The account still owns it but can't spend it.

### Today and after C1

**Today.** Alice generates key pk1, and her account is A = blake3(pk1). Any tool can answer "which account is this key?" by hashing it, and "which key controls A?" with "whatever key hashes to A". The runtime builds this into its types. `AccountId` is defined as `<<Signature as Verify>::Signer as IdentifyAccount>::AccountId` (runtime/src/lib.rs:55-56), and `IdentifyAccount` maps `Falcon(pk)` to `blake3(pk)` (primitives/falcon/src/lib.rs:91-101).

**After C1.** A is still blake3(pk1), but the hash is now only the *creation rule*: it names an account once, at creation. After Alice rotates to pk2, the registry says "A is controlled by pk2, scheme 0, key epoch 1". Three consequences follow.

- **You can't derive an address from a key any more.** blake3(pk2) is some unrelated account B, so any tool that hashes a key to find "its" account gets the wrong answer for every rotated account.
- **A signature becomes a statement made at a point in time.** "Signed by A" now means "signed by whichever key A had at block N", so checking an old signature needs A's key history, not just A.
- **The address itself doesn't change.** It stays a 32-byte SS58 address, and this is the whole appeal. Exchange deposit addresses, multisig memberships, Vault owners, the sudo key, provider registrations and channel parties all stay where they are.

### How other chains do it (verified)

- **Algorand** calls this "rekeying". The address stays the same, an `auth-addr` field records which key authorizes it, and the current key can change that field. Algorand's documentation warns that a mistaken rekey can lose control of the account permanently.
- **Aptos** has two rotation paths. The *proven* path, `rotate_authentication_key`, requires a `RotationProofChallenge` (which includes the sequence number) signed by both the current and the new key. Only that path updates Aptos's `OriginatingAddress` reverse lookup table, and that table allows one entry per key. The *unproven* path, `rotate_authentication_key_call`, requires no signed challenge. It was added for non-standard key types such as passkeys, and it doesn't update the reverse table. Aptos's AIP-101 documents the failures that followed: rotations that were never recorded, silent overwrites, and keys mapped to more than one account. Both lessons support the design below: always require proof by the new key, and keep the reverse index strict.

---

## 2. Where the code assumes "the account is the hash of its key"

I opened every file listed here. This section explains, group by group, *why* each part breaks. The raw list of sites is in Appendix A. In total it comes to **≈50 code sites across ≈38 files**: ≈35 source files plus three Cargo manifests. On top of that come the registry and payment-channel tests and mocks, and ≈15 documentation passages.

### 2.1 The signature primitives and the verifier

The key and signature types are tied to one scheme. `FalconPublic` is a 897-byte bounded vector and `FalconSignature` a 752-byte one (primitives/falcon/src/lib.rs:20-29). They appear as call parameters in the registry and payment-channel pallets, in the storage provider's network protocol, and in its on-disk voucher files. A second scheme therefore needs scheme-tagged types. Because those types are SCALE-encoded on the wire and on disk, the change spreads to every place that stores or sends them (§2.5).

The account rule itself lives in `IdentifyAccount` (lib.rs:91-101) and `pk_hash` (lib.rs:136-138). Both can stay, but they must be documented as the creation rule only. The classic `Verify` implementation for `FalconWithKey` checks only `pk_hash(pk) == who` (lib.rs:103-125). It has no storage access, so it can never know that an account has rotated. That is the root of old-key path 2 in §3.2.

The verifier host function is `falcon_crypto::verify`, `#[version(1)]` (lib.rs:151-165). A host function is native code in the node binary that the wasm runtime calls. This one hardcodes `DOMAIN_NONE` and `HASH_ID_RAW` (lines 157 and 162), so it has no way to accept a domain-separation context. That matters for both C1's rotation proof and C2's vouchers (§4.4).

**Dependency pinning.** A Cargo version requirement such as `"0.2"` is a *caret requirement*: it accepts any 0.2.x release. These crates are all declared that way:

- `fn-dsa`, `fn-dsa-sign` and `fn-dsa-vrfy` in the workspace (Cargo.toml:54-56);
- `fn-dsa-comm` in primitives/falcon/Cargo.toml:17;
- `fn-dsa-comm`, `-kgen`, `-sign` and `-vrfy` in wallet/signer-core/Cargo.toml:13-16.

Cargo.lock currently resolves all five to 0.2.0 (Cargo.lock:3375-3422). The verifier depends on `fn-dsa-comm` (Cargo.lock:3416-3422), and primitives/falcon/Cargo.toml:26-28 notes that both crates need the `no_avx2` flag. Each has its own code paths, so both affect what verifies.

Once v1 has to mean "fn-dsa 0.2.0 behaviour forever", the fix is:

- pin `fn-dsa-vrfy` **and** `fn-dsa-comm` exactly (`=0.2.0`) everywhere they are declared;
- pin the signing-side crates too, so the golden test vectors stay meaningful;
- build release binaries with `cargo build --locked`.

The risk is a *future* patch release. crates.io lists only 0.1.0, 0.2.0, 0.3.0 and 0.4.0, so no 0.2.x patch exists today.

### 2.2 The runtime's signature check

`CheckFalconSignature` has three variants: `RegistryMode { sig, account }`, `Disabled` and `Bootstrap { sig, pk }` (runtime/src/extensions.rs:83-94). Each one breaks differently.

- **`Disabled`** is a pure passthrough for Signed-preamble transactions (line 140). It trusts whatever `Verify` decided, and `Verify` can't see rotations.
- **`RegistryMode`** looks up the key and verifies with the single Falcon host function (lines 142-158). It needs to dispatch on the account's stored scheme, and to check that the transaction's own scheme tag matches.
- **`Bootstrap`** derives the account as `pk_hash(pk)` (line 166) and authorizes it. The authorization decision never reads the registry. The only registry read, `can_auto_register` at line 175 (pallets/falcon-registry/src/lib.rs:179-181), decides whether to *auto-register* the key, not whether to authorize. So a rotated account's old key would still authorize it.

The extension's weight is a fixed placeholder per mode (extensions.rs:118-126). With several schemes, the transaction itself must say which scheme it uses, so the weight can be computed without reading storage.

All of this changes the transaction format, which means a `transaction_version` bump. That is the runtime's format version number, and wallets refuse to sign for a version they don't know. The flat key deposit (`FALCON_KEY_DEPOSIT`, runtime/src/lib.rs:233, checked in `can_afford_registration` at extensions.rs:66-78) must become per-scheme. The size test at runtime/src/tests.rs:256-315 needs per-scheme cases, plus tests that a rotated account is rejected on every old-key path.

### 2.3 The registry and payment-channel pallets

The registry stores `Keys: AccountId → FalconPublic` (pallets/falcon-registry/src/lib.rs:79-82) and keeps the held deposit in a separate map, `KeyDeposits` (lines 86-89). Registration requires `pk_hash(pk) == who` (lines 159-175, check at 162-165). That stays as the creation rule, while rotation becomes a separate path that deliberately skips it.

`deregister_key` deletes the record outright (lines 134-153, removal at 140), and §3.2 shows why that becomes dangerous after a rotation. `KeyProvider::key_of` returns a bare `FalconPublic` (lines 30-32 and 194-196). Payment channels consume it through runtime/src/lib.rs:338, so it must start returning `(scheme, pk)`.

Payment-channel `settle` accepts an inline key if its hash equals `channel.from` (pallets/payment-channels/src/lib.rs:196-204). Otherwise it uses the registry key (line 205), and verification is Falcon-only (lines 207-211). The benchmarks don't measure real verification. Registry benchmarks use fake keys and never check that a key is a valid Falcon key (pallets/falcon-registry/src/benchmarking.rs:10-15), and `settle` isn't benchmarked at all (pallets/payment-channels/src/benchmarking.rs:1-3). The unwired `agg-verify` pallet keeps a parallel `XmssKeys` registry whose comment says it "mirrors the Falcon registry pattern" (pallets/agg-verify/src/lib.rs:48-52). It is review item W-7 ("not safe to wire as-is"), so no action is needed now beyond reserving a scheme id for it.

### 2.4 Node binary, CLIs, genesis and examples

These are smaller but user-facing.

- `falcon-key generate` names the keystore file after the address (node/src/keygen.rs:94), and `inspect` prints the address stored in the file (keygen.rs:127-133).
- `falcon-sign` produces only bootstrap envelopes (node/src/falcon_sign.rs:9, 51), so it can't sign for a rotated account at all.
- The dev genesis accounts are derived by hashing (node/src/chain_spec.rs:246-253, test at 338-342). That stays valid as the creation rule.
- The registry-mode example derives the sender by hashing the keystore's key (node/examples/submit_transfer_registry.rs:68).
- The node registers the Falcon host functions (node/src/service.rs:25-29). Every new scheme's host function must ship there *before* any runtime uses it (§3.3).
- The benchmarking helpers use the Signed preamble with `Disabled` and sr25519 signatures (node/src/benchmarking.rs:136, 170; node/src/command_helper.rs:110-116). They are dev-only and are affected only if the Signed preamble is retired.

### 2.5 The storage platform's clients

The provider daemon assumes "account = hash of my key" in three places (client/storage-provider/src/main.rs:230, 259, 286), and it registers itself in bootstrap mode (main.rs:312-331).

It also reads the registry's raw storage and decodes the value as a `FalconPublic` (client/storage-provider/src/chain.rs:285-288). That is a hand-written dependency on the storage layout, and it breaks the moment the value type changes.

Channel admission takes the payer's key from the registry (client/storage-provider/src/channel_auth.rs:114), verifies with the Falcon host function (lines 59-61), and caches positive results for 6 s (main.rs:351). The settler always settles with `pk: None` and skips payers with no registered key (client/storage-provider/src/settler.rs:146-160). The watchtower picks registry or bootstrap mode by whether a registry key exists (client/storage-provider/src/watchtower.rs:105-115).

**The provider's on-disk voucher files break.** `client/storage-provider/src/vouchers.rs` persists `StoredVoucher { voucher, sig: FalconSignature }` as SCALE bytes (lines 20-24, written at 80-88). On startup it skips any file it can't decode, logging only "skipping unreadable voucher file" (line 54).

Suppose C1 makes `FalconSignature` scheme-tagged, or C2 adds genesis and both parties to `Voucher` (primitives/storage/src/lib.rs:133-145). Every existing voucher file would then fail to decode and be silently dropped. Vouchers the provider has already served data against but not yet settled are lost revenue.

On the devnet a genesis reset makes this moot. Still, packet C should introduce a versioned file format (a leading version byte, plus a decoder for the legacy layout), so that no later upgrade can lose vouchers. For any upgrade where that isn't possible, the runbook needs a "settle everything first" step.

The client side has the same pattern:

- chain-client signs in bootstrap or registry mode, Falcon only (client/chain-client/src/extrinsic.rs:24-32, 88-97) and `sign_voucher` is Falcon-only (client/chain-client/src/channels.rs:109-121);
- argonaut-store derives the account by hashing (client/argonaut-store/src/main.rs:104) and picks its mode by checking the registry (main.rs:150-168);
- argonaut-store signs a voucher every stride (client/argonaut-store/src/fetch.rs:106).

The retrieval protocol's 8,192-byte message cap (client/storage-provider/src/protocol.rs:266) still fits even an ML-DSA-87 signature (4,627 bytes) plus the request fields.

### 2.6 The wallet

This is where C1 hurts most.

**The keystore.** It recomputes the address from the public key (wallet/signer-core/src/keystore.rs:173-175) and refuses to open any file where the two differ (lines 177-188). That was review item W-1's deliberate hardening: Argon2id key derivation, the public key bound as AEAD associated data, and the address recomputed on load. ("Associated data" is data that an authenticated cipher doesn't encrypt but does authenticate. Tampering with it makes decryption fail.)

Every rotated account would fail that check. Keystore v3 should therefore store the account explicitly and bind it as associated data, next to the public key that is already bound (keystore.rs:109-113). The account stays authenticated; it just isn't derived any more. In other words, C1 partly reverses W-1's "recompute the address" decision, and replaces it with something equally safe.

**The browser signer.** It can only derive an address by hashing a 897-byte key (wallet/signer-wasm/src/lib.rs:44-54) and can only produce bootstrap envelopes (lines 59-73).

**The core signing library.** In signer-core, `sign_bootstrap` is the only complete signing flow (wallet/signer-core/src/lib.rs:121-131). The `registry_envelope` helper (lib.rs:116-120) builds a Signed-preamble `Falcon { sig }` envelope, which `Verify` always rejects (primitives/falcon/src/lib.rs:120). It is used only in a test (wallet/signer-core/src/tests.rs:58), so it isn't a usable registry-mode path.

**Large calls make the Signed preamble unusable anyway.** Review item W-4 notes that Substrate blake2-hashes Signed-preamble payloads over 256 bytes before signing, so today's signers produce invalid signatures for large calls. A rotation call is ≈1.6 KB, so it has to go through the General preamble regardless. C1 therefore pulls W-4's transaction builder into packet C. (W-4 is the plan for an Argonaut-owned signing format with a builder and golden test vectors.) It also pulls in the registry-mode signing work planned for the frontend's wallet milestone, F2.

**The test vectors.** The golden vectors (wallet/signer-core/src/tests.rs:205-215) and the AVX2-vs-portable differential CI script (scripts/ci-fndsa-differential.sh) need new vectors for every new byte format.

### 2.7 Web, documentation and dead code

- **The site.** The web copy tells users the address is "the BLAKE3 hash of the public key" and "AccountId = blake3(pubkey)" (web/src/config.js:133-134).
- **Docs that state the invariant:**
  - docs/ARCHITECTURE.md:136, 160, 176 and 233;
  - docs/ARGONAUT_ARCHITECTURE_GUIDE.md:19, 76-81, 147, 152 and the risk row at 447;
  - docs/DAPP_CATALOG_SPEC.md:30;
  - docs/FRONTEND_DAPP_SPEC.md:52, 95 and 221;
  - docs/IMPLEMENTATION_D_SPEC.md:23 and 586;
  - docs/IMPLEMENTATION_E_SPEC.md:33-40 (rule 3, "All accounts are `blake3(falcon_pk)`-derived").
- **A factual error in the guide.** docs/ARGONAUT_ARCHITECTURE_GUIDE.md:18 says "FIPS 206 (FN-DSA) is at Initial Public Draft". No FIPS 206 draft has been published as of 2026-12-29 (§5).
- **Dead code.** `primitives/src/lib.rs:28-41` belongs to a leftover crate that isn't a workspace member (Cargo.toml:3-26). It uses a different Falcon library and hard-codes address = blake3(pk). Delete it so nobody copies from it.

---

## 3. Architectural repercussions

### 3.1 The identity model

After C1 there are three things where today there is one:

- an **account**, a permanent 32-byte name;
- a **key record**, holding the scheme, the public key and an epoch counter;
- a **key history**, held in rotation events.

The practical effects follow from that split.

**Finding an account from a key needs the chain.** Suppose a wallet is restored from a backup of pk2. It can't compute A by hashing; it has to ask a node, through a new runtime API such as `account_of_key(scheme, pk)`, which reads a reverse index from key to account. That index must be strictly one-to-one: one key, one account. This is exactly the Aptos AIP-101 lesson.

**The new key's own hash is a real account.** blake3(pk2) is a valid, unrelated account B. I previously proposed an on-chain rule that B must be empty when a rotation executes. The fact-checker is right that the rule can be griefed: pk2 is public for the whole delay, so anyone can send the existential deposit to B and block the execution. It also can't stop funds arriving at B later. I drop it in that form. Instead I recommend three things.

- **Bootstrap doesn't consult the reverse index**, so the holder of pk2 can still spend anything mistakenly sent to B, in bootstrap mode only. This is safe only because C2 binds the account and the mode into the signed message, so a signature made for A can never be presented as one for B. If C2 slipped, bootstrap would have to consult the index as a stopgap.
- **An announce-time check, for a different reason.** A rotation to pk2 is refused if B = blake3(pk2) already exists. Without this check, a thief holding an *unregistered* victim's creation key pk1 could bind pk1 to the thief's own account via rotation. The victim's account A could then never register pk1, and so could never rotate away from the leaked key. Checking only at announce time can't be griefed during the delay. A front-runner who funds B first costs the victim one retry with a fresh key and costs the front-runner the deposit.
- **Retired keys stay in the reverse index**, marked retired, so a retired key can never be bound to another account. This costs ≈112 bytes of state per rotation, which the rotation's fee or a small non-refundable deposit should cover.

Wallets should still never display a rotation target's creation address.

**Checking old signatures off-chain needs key history.** Anything that later checks "A signed X" must know A's key at that time. Payment vouchers are affected (§3.5).

**Keystone is affected in meaning, not in code.** Its certificate field `subject_pk_hash` is blake3(falcon_pk) (docs/DAPP_CATALOG_SPEC.md:424), and the verifier compares it against a presented key (DAPP_CATALOG_SPEC.md:466-468). For a subject who has never rotated, that value equals their account id, which invites verifiers to treat it as one. After a rotation, certificates still name the old key, and a subject who rotated *because of a leak* keeps valid certificates on the leaked key until the controller revokes them.

The Keystone spec should define the field as a key hash that is always compared against the signing key, never against an account. Rotation in the wallet should prompt the user to have certificates bound to the old key revoked and reissued.

**The payoff: multisigs and Vaults survive a key change.** Multisig account ids are derived from member *account ids*, so rotating a member's key doesn't change the multisig. Without rotation, replacing a leaked member key means a new member account, and therefore a new multisig account. That is impossible for a Vault, whose `owners: AccountId` is fixed at instantiation and immutable by design (docs/DAPP_CATALOG_SPEC.md:664, 670-671; this immutability is the catalog's upgrade policy P-7). The E0 sudo and council ceremony keys can likewise be rotated without moving the roles they hold.

### 3.2 Bootstrap becomes creation-only: the four old-key paths

Bootstrap mode proves "this key hashes to this account". After C1 that statement is true only for an account's *first* key, so bootstrap has to become a creation-only path. Here is a worked example of why each path matters. Alice's key pk1 leaks, she rotates A to pk2, and Mallory still holds pk1.

- **Path 1, the `Bootstrap` extension.** Mallory sends a General-preamble transaction with `Bootstrap { sig_by_pk1, pk1 }`. The extension computes A = blake3(pk1) (runtime/src/extensions.rs:166), the signature verifies, and the origin becomes A. The authorization never reads the registry; the only read, at line 175, decides auto-registration. **Mallory spends from A.**
- **Path 2, the Signed preamble.** Mallory sends a classic transaction signed `FalconWithKey { sig, pk1 }`. `Verify` checks only blake3(pk1) == A (primitives/falcon/src/lib.rs:109-115), and `Disabled` passes it through (extensions.rs:140). `Verify` can't read storage, so this can't be fixed inside `Verify`. Either `Disabled` checks the signed account's rotation status, or the Signed preamble is retired for production, as W-4 already proposes.
- **Path 3, the inline key in `settle`.** Mallory colludes with a payee and signs a voucher with pk1. The payee settles it with `pk: Some(pk1)`, and the check `pk_hash == channel.from` passes (pallets/payment-channels/src/lib.rs:198-202).
- **Path 4, resurrection after deregistration.** If Alice ever calls `deregister_key` after rotating, the record is deleted (pallets/falcon-registry/src/lib.rs:140). A now looks like a never-registered account, and pk1 works again on every path above.

**One rule closes all four.** Write a single "creation-key" helper. It accepts a key pk for account A only when all of these hold:

- blake3(pk) == A;
- A has no key record holding a different key;
- A's key epoch is 0;
- A has no tombstone (a small marker left behind when a record is deleted, so the slot can't silently revert to "never used").

Call the helper from the `Bootstrap` extension, from `Disabled` (until the Signed preamble is retired), and from `settle`'s inline-key branch.

For deregistration, a rotated account should leave a tombstone with no hold attached. I previously suggested forbidding deregistration for rotated accounts instead. The fact-checker correctly points out that this locks the deposit forever, and the hold keeps the account from ever being removed from state. The tombstone is ≈84 bytes of unpaid state, the same pattern the registry already uses for `AutoRegisterOptOut` (pallets/falcon-registry/src/lib.rs:91-96, 150). Wallets must explain that deregistering a rotated account retires it permanently.

**The re-wrap variant.** A third party could take Alice's registry-mode transaction for A, signed by pk2, and re-wrap it as `Bootstrap { sig, pk2 }`. It would then execute as B = blake3(pk2). C2's binding of mode and account into the signed message closes this. That is why C1's safety depends on C2 shipping with it, as planned.

**The cost to wallets.** Wallets lose the ability to "sign without knowing any chain state" for rotated accounts. They need to know an account's key status, and under D3 they learn it from the node they trust (§8).

### 3.3 Host-function versioning

In Substrate, a runtime calls the newest version of a host function that isn't marked `register_only`. Older versions stay available so that old runtimes can still re-execute history. Marking a new version `register_only` ships it in node binaries before any runtime uses it, which is the standard way to get every node upgraded first. (I verified this in the `sp_runtime_interface` documentation.) Three consequences for C1 follow.

1. **`falcon_crypto::verify` v1 must mean "fn-dsa 0.2.0 semantics" forever, once E0 has happened.** Every historical block must re-verify identically on a fresh sync. The file's own comment says so (primitives/falcon/src/lib.rs:142-147), but only the exact pins in §2.1 enforce it. Two semver-incompatible versions, 0.2.0 and a later 1.0, can live side by side in one binary, so keeping 0.2.0 around is technically fine. Before E0, genesis resets wipe history, so the rule only starts to bind at E0.
2. **Use one host function per scheme, not one generic `verify(scheme_id, …)`.** A single function that dispatched internally would change its behaviour for ids that used to return false whenever a scheme was added. That is a semantic change to an existing host function, which is exactly what must never happen to history. Separate functions keep each scheme's meaning frozen, and the runtime holds the table that maps scheme ids to functions.
3. **Adding a scheme is a two-step upgrade, node first.** Step one is a node release with the new function marked `register_only`, which operators install. Step two is a runtime upgrade that enables the new scheme id. If the runtime goes first, nodes without the function can't execute blocks. This procedure belongs in A4's E5 hard-fork runbook. It needs neither A4's header version nor its Prism rules schedule, because it's a runtime-and-host change, not a consensus change.

### 3.4 How a second scheme flows through bytes, fees, weights and storage

**Transaction size.** The size test asserts a registry-mode transfer is *at most* 850 bytes (runtime/src/tests.rs:303). That is an upper bound, not the real size. Counting the SCALE bytes gives ≈749 B for an immortal `transfer_keep_alive` with a small nonce and no tip:

- 2 bytes of length prefix;
- 2 version bytes;
- 701 bytes for `CheckFalconSignature::RegistryMode` (1 variant byte, 2 length bytes, a fixed 666-byte fn-dsa signature, and the 32-byte account);
- 3 bytes for the era, nonce and tip extensions (runtime/src/lib.rs:367-379);
- 41 bytes for the call.

The E spec independently says "~0.75 KB" (docs/IMPLEMENTATION_E_SPEC.md:42). For other schemes, replace the 666-byte signature with that scheme's signature size. Sizes are from FIPS 204 and the fn-dsa README. Transfers per block use `MAX_TX_BLOCK_BYTES = 32 KiB` (primitives/prism/src/lib.rs:436). Throughput scales the brief's ≈18 tx/s for Falcon under B4 (docs/PHASE2_DECISIONS.md:101) by the size ratio. The absolute figure will change with B1, B4 and the testnet's real cadence, but the ratios won't. Fees use E1's planned starting rate of `TransactionByteFee = 10 MILLICENTS` (docs/IMPLEMENTATION_E_SPEC.md:204).

| Scheme | Public key (bytes) | Signature (bytes) | Registry-mode transfer | Transfers per tx block | Byte fee | Throughput vs. Falcon-512 |
|---|---|---|---|---|---|---|
| fn-dsa 0.2 Falcon-512 (today) | 897 | 666 | ≈750 B | ≈43 | ≈7.5 CENTS | 1× (≈18 tx/s) |
| FN-DSA-512, final FIPS 206 (sizes expected to match; not yet published) | 897 | 666 | ≈750 B | ≈43 | ≈7.5 CENTS | ≈1× |
| Falcon-1024 / FN-DSA-1024 | 1,793 | 1,280 | ≈1.36 KB | ≈24 | ≈13.6 CENTS | ≈0.55× (≈9.9 tx/s) |
| ML-DSA-44 | 1,312 | 2,420 | ≈2.50 KB | ≈13 | ≈25 CENTS | ≈0.30× (≈5.4 tx/s) |
| ML-DSA-65 | 1,952 | 3,309 | ≈3.39 KB | ≈9 | ≈34 CENTS | ≈0.22× (≈4.0 tx/s) |
| ML-DSA-87 | 2,592 | 4,627 | ≈4.71 KB | ≈6 | ≈47 CENTS | ≈0.16× (≈2.9 tx/s) |

So, relative to Falcon-512, the fee multiples are ≈1.8× for Falcon-1024, ≈3.3× for ML-DSA-44, ≈4.5× for ML-DSA-65 and ≈6.3× for ML-DSA-87. A bootstrap (first) transaction also carries the public key: ≈1.6 KB for Falcon-512, ≈3.8 KB for ML-DSA-44 and ≈5.3 KB for ML-DSA-65.

The rotation transactions themselves are bigger than a transfer:

- An announcement from Falcon to Falcon carries the new key and the proof signature: a call of ≈1.57 KB, ≈2.3 KB in total, ≈23 CENTS.
- An announcement to ML-DSA-65 is ≈6.0 KB, ≈60 CENTS.
- The execute call is ≈0.74 KB.

**Weights.** Verification time is a smaller cost axis than bytes on this chain. I haven't benchmarked either family, so I'm not quoting numbers. `CheckFalconSignature::weight()` (runtime/src/extensions.rs:118-126) must become per-scheme from the E1 benchmarks. An announcement costs two signature checks (the transaction and the proof) plus about four storage writes: the pending record, the index entry, the hold, and the event.

**Registry storage per account.** A `Keys` entry today is an 80-byte map key plus an 899-byte value, so 979 B. The separate `KeyDeposits` entry is 80 + 16 = 96 B. Together that is ≈1,075 B per account.

C1 makes the record 21 bytes larger (scheme 1, deposit 16, epoch 4), plus about 1 byte for an empty policy field (§4.6). It also adds a reverse-index entry of ≈112 B. If the deposit is folded into the record, which removes the 96-byte `KeyDeposits` entry, the net change is ≈+38 B, about **+3.5%**. Without the fold it is ≈+133 B, about +12%. An ML-DSA-65 account would hold ≈2.2 KB. As a worked example, 1M accounts take ≈1.1 GB of state on Falcon and ≈2.2 GB on ML-DSA-65.

**The deposit is a user-visible cost.** E0's standard deposit is 20 CENTS per storage item plus 1 MILLICENT per byte (docs/IMPLEMENTATION_E_SPEC.md:132-136), and E0 plans `FALCON_KEY_DEPOSIT = deposit(1, 917)` ≈ 0.209 ARG (line 138). With the strict reverse index, a registered key is *two* items. Falcon then costs deposit(2, ≈1,113) ≈ **0.41 ARG** and ML-DSA-65 costs deposit(2, ≈2,168) ≈ 0.42 ARG. That is roughly double E0's plan, unless the runtime deliberately charges the index entry as part of a single item (≈0.21 ARG). The per-item term exists to reflect per-entry state overhead, so two items is the honest charge. It is your call.

**The conclusion.** A second Falcon-family scheme is almost free. An ML-DSA scheme costs ≈3.3–6.3× in bytes, fees and throughput for the accounts that use it. Because the cost falls on each account, the chain can offer both, and B4's final split decides how much absolute throughput is at stake.

### 3.5 Payment channels and vouchers already in flight

Vouchers are signed off-chain by the payer and settled later, so rotation forces a choice about which key `settle` trusts. My original proposal was to snapshot the payer's key hash into the channel when it opens. The fact-checker correctly points out a gap in that design. After a rotation, pk1's bytes no longer exist anywhere in chain state: today the daemon gets the payer key from the registry (client/storage-provider/src/channel_auth.rs:114) and always settles with `pk: None` (client/storage-provider/src/settler.rs:146-160).

With the **delayed** rotation I recommend, a simpler design is better. A worked example shows how it plays out.

Bob opens a 10 ARG channel to provider P on day 0 and downloads 2 GB, sending vouchers signed with pk1 up to a cumulative 2 ARG. On day 1 he announces a rotation to pk2, executable on day 8.

- **Recommended design: `settle` verifies against the payer's *current* key.**
  - From day 1 to day 8, pk1 is still current. P's settler sees the announcement event and settles the 2 ARG voucher well before day 8. P can keep serving Bob during the delay, as long as it settles before the execution time minus a margin of at least one worst-case confirmation latency.
  - After day 8, Bob's new vouchers are signed by pk2 and continue the same cumulative count on the same channel.
  - If pk1 had instead been stolen, a thief plus a colluding payee could drain the channel deposits only *until* day 8. After that, pk1 is dead everywhere.
  - The residual risk is a provider offline for the whole delay, which would lose its unsettled vouchers. But a provider offline for ≈7 days is already failing its storage proofs, so that is a case the platform punishes anyway.
  - The extra bytes are zero. The inline-key branch of `settle` is restricted to payers that are unregistered and have never rotated, via the creation-key helper in §3.2.
- **The alternatives, if instant rotation is ever added** (for example, guardian-approved emergency rotation):
  - (a) Store `(scheme, blake3(pk))` in `Channel` at open (33 B). Every settle for a rotated payer must then carry pk1 inline, ≈+899 B or ≈+9 CENTS per settle, and the provider must keep pk1 next to its vouchers in `StoredVoucher`.
  - (b) Store the full key in `Channel`, ≈+900 B per channel. Today a channel holds only the reserved deposit (minimum 10 × the existential deposit; pallets/payment-channels/src/parameters.rs:4), so this would need a real state deposit.
  - (c) Keep retired keys in the registry until every channel that references them closes. This means reference counting.

  Each alternative also leaves a thief plus a colluding payee able to drain pre-rotation channels until the channel's expiry plus `SettleGraceBlocks` (100 blocks; pallets/payment-channels/src/parameters.rs:8). The payer can't close early, because `initiate_close` requires the current block to be at or past expiry (pallets/payment-channels/src/lib.rs:254-260).

Either way, the provider's voucher files need the versioned format described in §2.5. The exactly-once settlement accounting added under review item S-6 (durable vouchers and a periodic settle) doesn't change.

### 3.6 Who may rotate, and through what

**Keyless accounts can never get a key.** E rule 3 depends on multisig accounts, pure proxies, pallet accounts and contract accounts never signing (docs/IMPLEMENTATION_E_SPEC.md:281-285). Requiring an *existing* key record for rotation enforces this automatically. A key record can only be created through `do_register`'s check that blake3(pk) == account (pallets/falcon-registry/src/lib.rs:162-165), and nobody can find a key that hashes to a multisig's id.

**But requiring a record has two side effects.**

- **Unregistered users can't rotate.** In production, auto-registration on bootstrap is "per policy" (runtime/src/extensions.rs:49-57). If it's switched off, a user who never explicitly registered can't rotate a leaked key until they register and pay the deposit, which is ≈0.41 ARG under §3.4. The fix is to let one transaction both register the creation key and announce the rotation, either as an optional `current_pk` argument or as a batch once E3's utility pallet lands.
- **Deposits could be locked forever.** That was the deregistration lock-up, fixed by the tombstone in §3.2.

**Delegated origins need an explicit policy.**

- **Sudo.** `pallet_sudo` is in the runtime (runtime/src/lib.rs:225-229 and 353). Its `sudo_as` call dispatches any call with a Signed origin of *any* account, so root could announce a rotation for anyone's account, supplying its own new key and proof. Root can already do anything through a runtime upgrade, but a rotation through `sudo_as` is a quiet, legitimate-looking takeover, and an owner who isn't watching wouldn't cancel it. I recommend a `BaseCallFilter` rule that rejects rotation calls nested inside `sudo_as` or `utility.dispatch_as`. That filter can inspect the nested call.
- **Proxies.** E3's proxy types are `Any`, `NonTransfer` and `Governance` (docs/IMPLEMENTATION_E_SPEC.md:280). All three filters should exclude rotation calls, *including* `Any`, because a proxy that can rotate its principal's key has effectively taken the account over.
- **Account recovery.** `pallet-recovery` is optional at E3 and deferred by default (docs/IMPLEMENTATION_E_SPEC.md:273-275). Its `as_recovered` dispatches with the lost account's ordinary Signed origin, which the registry can't tell apart from the old key. If the "lost" key is actually in a thief's hands, the thief can cancel the rescuer's rotation forever. For the stolen-and-lost case, a guardian built into the registry is more robust than `pallet-recovery` (§4.7).

---

## 4. Security tradeoffs

### 4.1 Theft of the current key

Today, a thief and the owner both hold the key and race each other. For liquid balances the thief already wins, because a single transfer drains everything, and rotation doesn't change that.

What rotation changes is everything that *can't* be drained in one transaction:

- provider stake, deal escrow and channel deposits;
- E0 vesting schedules;
- multisig, sudo and council seats;
- Keystone controller and Vault owner roles.

Today the owner can still contest these. They can cancel a Keystone `rotate_controller` within its 7-day window (docs/DAPP_CATALOG_SPEC.md:448-462, 483), cancel a pending Vault spend (DAPP_CATALOG_SPEC.md:682-688), or race each vesting unlock.

**Instant rotation** lets the thief rotate first and then wait out every lock alone. The catalog's own line, "the delay window is only protective if someone is watching it" (DAPP_CATALOG_SPEC.md:1027), quietly assumes the owner can still sign during the window. Instant account-level rotation breaks that assumption one layer below every dApp.

**Delayed rotation** works like this:

- `announce_rotation(new_scheme, new_pk, proof)` records the request and emits an event;
- after `RotationDelay`, anyone can call `execute_rotation`;
- during the delay, the current key can call `cancel_rotation`.

To state the benefit honestly: delayed rotation is **no worse than today only if the owner, or a watcher acting for them, sees the announcement within the delay**. For an owner who doesn't watch, C1 adds a permanent-takeover path that doesn't exist today. Think of a cold-storage account, a multi-year vesting account, or a council key used twice a year. Today a thief who copies such a key can never lock the owner out of its non-liquid assets. Under delayed rotation, the thief's announcement simply executes after the delay.

Three mitigations, in rising order of strength:

- a watch service that alerts on announcements for your accounts (wallets, exchanges and the explorer should all offer this);
- an opt-in per-account policy such as "rotation needs a longer delay" or "rotation needs a guardian";
- pre-rotation, where the current key alone can't rotate at all (§4.6).

If owner and thief keep cancelling each other, the outcome is the same as today, because both still hold the key. Breaking that tie needs a guardian.

### 4.2 A lost key

Rotation doesn't help with a lost key. Authorizing a rotation needs the current key, so a lost key is still a lost account. Rotation even adds a new way to lose one: rotating to a key you then lose, for example because the wallet crashes between generating pk2 and saving it. The wallet must follow a strict order:

1. Generate pk2.
2. Write keystore v3 and fsync it (force the write to physical disk).
3. Sign the proof.
4. Announce.
5. Keep the pk1 keystore archived. Never delete it automatically.

The keystore also carries more than the signing key once D1a lands. If the storage master seed or per-deal K_deal keys live in keystore v3, the rotation flow must copy them into the new keystore. Deleting the pk1 keystore would then destroy every deal's decryption key, which is permanent data loss (§8).

### 4.3 Why `proof_by_new_key` is required

The proof is a signature by the *new* key over a rotation-specific message. It does three things.

1. **It stops rotating to a key you can't use.** A mistyped key, the wrong file, or a key whose secret was never saved would otherwise lock the account permanently. The proof shows the wallet held the new secret at the moment of rotation. It doesn't prove the secret is backed up, which is why the ordering in §4.2 still matters.
2. **It stops key substitution and squatting.** Without it, Mallory could bind *Alice's* public key to Mallory's account. Off-chain verifiers that map keys to accounts would then attribute Alice's signatures to Mallory. And because the reverse index is unique, Mallory could front-run Alice's announcement and squat on pk2. This is exactly the hole Aptos's unproven rotation path leaves open (§1).
3. **It proves the new key is well-formed.** The key decodes and verifies under the scheme it claims.

A note on the cryptography. Original Falcon lacked the "BUFF" key-binding properties defined by Cremers et al. (ePrint 2020/1525), such as exclusive ownership: the guarantee that a signature can't be made to verify under someone else's key. fn-dsa 0.2 mixes a 64-byte hash of the public key into every signed message, and its README says this "makes FN-DSA achieve BUFF security", citing Düzlü, Fiedler and Fischlin (ePrint 2024/710). The literature here is subtle, though:

- Don, Fehr, Huang and Struck ("On the (In)Security of the BUFF Transform", ePrint 2023/1634, CRYPTO 2024) show the BUFF transform does not achieve *non-resignability* once its random oracle is instantiated with any concrete hash function, and that earlier arguments for it were flawed.
- A follow-up by Don, Fehr, Huang, Liao and Struck ("Hide-and-Seek and the Non-Resignability of the BUFF Transform", ePrint 2024/793, TCC 2024) proves that BUFF does achieve nearly the strongest non-resignability notions that remain possible.

The practical conclusion is to make the rotation message name the account and the new key explicitly, so the binding never depends on one scheme's properties.

### 4.4 Replay protection and domain separation for the proof

The outer transaction is already protected by the nonce, genesis and era checks. The proof, though, is a detached signature inside the call, so it needs its own protection. Its message should commit to:

- the **genesis hash**, so a proof can't be reused on another network (the testnet-to-mainnet problem C2 fixes for vouchers);
- the **account**, so it can't be reused on a different account;
- the **key epoch**, so a retired key can't be re-installed with an old proof (Aptos uses the sequence number for the same purpose);
- the **current scheme and the hash of the current key**;
- the **new scheme and new key**;
- a **domain tag**, so a transaction or voucher signature can't be passed off as a rotation proof, or the reverse.

**Correction to my earlier draft.** I proposed carrying the domain tag in fn-dsa's 255-byte context string. That can't be verified on-chain. `falcon_crypto::verify` v1 takes no context argument and hardcodes `DOMAIN_NONE` (primitives/falcon/src/lib.rs:157, 162). The same limit applies to C2's "use fn-dsa DomainContext" for anything the chain itself must verify, such as vouchers in `settle`. There are two ways out.

- **(a) Add `#[version(2)] verify(sig, msg, pk, ctx)` for scheme 0 in packet C.** This uses the scheme's own domain separation, the same shape FIPS 204 ML-DSA's context string has. It brings the node-first upgrade rule (§3.3) into packet C. That is free before E0, but it's one more host function to freeze forever. And fn-dsa 0.2's context encoding is pre-standard anyway.
- **(b) Keep `DOMAIN_NONE` and do the domain separation inside the blake3 prehash** (the 32-byte digest that actually gets signed). This is what vouchers already do, `blake3(DS_VOUCHER ‖ scale(voucher))` (primitives/storage/src/lib.rs:138-145), and what C2's `blake3(DOMAIN ‖ genesis ‖ mode ‖ account ‖ implication)` does. The proof message becomes `blake3(DS_ROTATE_V1 ‖ genesis ‖ account ‖ key_epoch ‖ cur_scheme ‖ blake3(cur_pk) ‖ new_scheme ‖ new_pk)`. It needs no host-function change, it works the same for every future scheme, and on-chain and off-chain verifiers share one construction. The one requirement is that tags be prefix-free (fixed-length, or length-prefixed), so no tag's input can be confused with another's.

**I recommend (b)**, with the scheme id included in every prehash so a signature can never be reinterpreted under a different scheme. This refines the wording of your C2 choice, "use fn-dsa DomainContext for off-chain objects", without changing its substance. If you'd rather have native contexts, choose (a) and accept a second scheme-0 host function in packet C.

### 4.5 How long the delay is, and which clock measures it

**The clock (conflicts with B3c being undecided).** Under your D2 choice, user-facing security delays use bounded chain timestamps. The bridge sets each Substrate block's time to `max(leader_ts, prev + MinimumPeriod)` (node/src/bridge.rs:412-413). That ratchets time forward and never pulls it back.

With only B3a (a step of at most 10 expected level intervals per level) and B3b (the timestamp must be above the median of the last 11 leaders), honest leaders can't pull chain time back once it runs ahead. Suppose a thief who mines, or rents hash power, leads ≈25% of levels; that is the brief's β = 0.25, assuming its leader share is about its hash share. It can add up to 10 intervals at every level it leads, so chain time runs ≈10 × 0.25 = 2.5× real time. Counting the honest leaders' own small advances raises that to up to ≈3.25×. A "7-day" cancel window would pass in ≈2.2–2.8 real days.

With B3c, honest nodes drop and don't vote on any block dated more than 120 s ahead of their own clock. Chain time can then lead wall-clock time by only ≈2 minutes, so the window shrinks by at most ≈2 minutes.

**My recommendation:** adopt B3c, **and** define `RotationDelay` as an elapsed chain-time duration *and* a minimum number of confirmed levels. For example, at a measured ≈23 s per level, 7 days is ≈26,300 levels, and a floor at 50% of that is ≈13,150 levels. Level production follows total hash power, so the floor can't be compressed much without majority hash power. It costs ≈0.5 engineer-day and is a safety floor on top of D2, not a departure from it. The same compression applies to Keystone's `ROTATE_DELAY` and Vault's `large_delay` if B3c is declined, so this decision matters beyond C1.

Don't use the runtime's `DAYS` constant for the floor. It assumes 6-second blocks (runtime/src/lib.rs:118-122), so at ≈23 s per level, "7 × DAYS" in blocks would last ≈27 days.

**The length, and how B1 and B4 affect it.** The owner's cancel transaction must confirm before the thief's execute transaction does, so the delay must be far longer than the worst-case confirmation latency. Here is a devnet estimate built from the 2026-12-28 measurement:

- 113 levels in 44 minutes is ≈23.4 s per level.
- Today's equal split makes 1 in 102 blocks a proposer, so the total is ≈102 / 23.4 ≈ 4.4 blocks/s. (This assumes about one proposer per level.)
- Under B4, voter blocks are 49% spread over 100 chains, so each chain gets ≈0.0049 × 4.4 ≈ 0.022 blocks/s, one every ≈46 s.
- B1(A)'s k ≈ 35–45 then makes the stage-1 slow path ≈27–35 minutes.

The "minutes" devnet delay I originally proposed could therefore expire before an owner's cancel even confirms. Start the devnet at ≈2 hours, about 4× the slow path. Re-derive it on the testnet from the measured worst-case latency. Keep ≈7 days as the proposal for testnet and mainnet, with the final value decided at E0.

### 4.6 What C1 can't fix: a broken scheme, and the pre-rotation answer

If a verifier bug or a cryptanalytic break made scheme-0 signatures forgeable, the attacker could also forge announce, cancel and execute calls. In-place rotation helps only in two cases: planned deprecation, and signing-side flaws (a bad random number generator or a side-channel leak in some wallet version) for accounts whose keys haven't yet been exposed. My earlier claim that C1 provides "an in-place way out" of a Falcon flaw was too strong.

The established answer is **pre-rotation**, as used by KERI. In KERI, each key event publishes a digest of the *next* key set. The next rotation must reveal those keys and be signed by them, so a thief who steals only the current key can't rotate at all (KERI KID0005; IETF draft-ssmith-keri). For Argonaut, that looks like this:

- **The field.** Add `next_key_commitment: Option<[u8; 32]> = blake3(DS ‖ next_scheme ‖ next_pk)` to the key record, inside a small `policy` structure.
- **The rule.** When the field is set, a rotation must reveal next_pk, be signed by it, and install a new commitment. The current key alone can neither rotate nor change the commitment.
- **What it buys.**
  - Cold accounts become immune to silent takeover by a thief with only the current key. The thief could still drain liquid funds.
  - Accounts whose commitment is under another scheme (ML-DSA, or a hash-based scheme) could be rescued after a scheme-0 break. That would take an emergency runtime upgrade allowing scheme-0 accounts only pre-committed rotations, honouring only commitments recorded before a cut-off block.
- **What it costs.**
  - Users must keep a second secret offline. Losing it means the account can't rotate, though it can still be used.
  - About 33 bytes per record that uses it.
  - ≈3–5 engineer-days for the rule and the wallet flow.

Before E0, genesis resets are free, so the real deadline for the field's *shape* is E0. Putting it in packet C avoids a second change to the wallet and storage formats. Recommended default users are ceremony, sudo, council and vesting accounts.

### 4.7 The mitigation menu

These are all the mitigations I considered, with what each buys and costs.

- **Delayed rotation with a cancel window.** I recommend it for v1. It costs ≈3–4 engineer-days, including the level floor, plus a pending-rotation storage item, which should carry a refundable deposit so it can't be used to spam state.
  - Its real cost is that a genuine emergency rotation also takes the full delay. A thief can drain liquid funds in seconds either way, so the delay protects only non-liquid assets.
  - Allowing one pending rotation per account comes almost free and prevents churn in the reverse index.
- **Pre-rotation, opt-in.** This is described in §4.6. The field belongs in packet C and the logic should land before E0 if time allows.
- **A guardian built into the registry.** A guardian is an account registered in advance that can announce a rotation with a longer delay, for example ≈30 days, and can veto the holder's rotation. It fixes lost keys and breaks the owner-versus-thief stalemate.
  - It costs ≈5–8 engineer-days, adds a social-engineering surface on the guardians, and makes the wallet more complex.
  - `pallet-recovery` is cheaper, ≈1–2 days at E3, but as §3.6 explains its origin can't be distinguished from the old key. It works only when the lost key is truly lost, not stolen.
  - I recommend reserving a guardian slot in the policy structure and building it after packet C.
- **Instant emergency rotation, co-signed by the key and a guardian.** It needs guardians first, and it would need one of the channel snapshot designs in §3.5. Defer.
- **Freezing outgoing transfers.** A thief holding the key can simply unfreeze, so without guardians this is mostly theatre. Not recommended.

---

## 5. FIPS 206 (FN-DSA) as of late 2026, and what migrating would look like

**What I verified:**

- **NIST's post-quantum news page,** fetched on 2026-12-29, lists:
  - the FIPS 203/204/205 drafts on 24 August 2023;
  - their approval on 13 August 2024, so ≈11.6 months from draft to final;
  - the initial public draft of NIST IR 8547 ("Transition to PQC Standards") on 12 November 2024;
  - the final IR 8547 on 27 October 2026.

  It has no FIPS 206 or FN-DSA entry.
- **The draft URL is dead.** https://csrc.nist.gov/pubs/fips/206/ipd, where an initial public draft would live, returned 404 on 2026-12-29.
- **NIST changed its plan in September 2026.** On 28 September 2026, Ray Perlner (NIST) posted a "New plan for FN-DSA" to pqc-forum. Signing is to be specified exactly using fixed-point arithmetic (32.32 for key generation, 64.64 for signing), so that it can be validated with known-answer tests (KATs: fixed inputs with expected outputs). Key generation will be validated another way.
- **A researcher's forum reply.** On 14 October 2025, a researcher (not a NIST statement) reported that the standard samples the salt outside the retry loop and hashes the public key into the message.
- **The fn-dsa crate's history.** Releases are 0.1.0 (2024-11-08), **0.2.0 (2024-11-26, the version pinned here)**, 0.3.0 (2025-01-26) and 0.4.0 (2026-07-22). The 0.2.0 README (re-checked today) gives the message construction `SHAKE256(nonce ‖ hpk ‖ 0x00 ‖ len(ctx) ‖ ctx ‖ message)`, a context string of up to 255 bytes, and the warning that "backward compatibility will NOT be maintained", with stability promised only at 1.0. The signing-key encoding grew from 1,281 bytes in 0.2.0 to 1,345 in 0.4.0 at the 512 level. The verifying key (897) and signature (666) sizes did not change.

**What I infer (estimates, not facts):**

- fn-dsa 0.4.0 predates NIST's September 2026 plan, so expect at least one more breaking change before 1.0.
- If a FIPS 206 draft appears in the first half of 2027 and follows FIPS 203–205's ≈12-month path, a final standard around ≈2028 is plausible.
- Several docs are therefore out of date: the "late 2026/early 2027" expectation in docs/IMPLEMENTATION_E_SPEC.md:61-71 and docs/FRONTEND_DAPP_SPEC.md:479, and the claim at docs/ARGONAUT_ARCHITECTURE_GUIDE.md:18 that a draft exists. Read strictly, E rule 9 ("no real value before FIPS 206 final + fn-dsa 1.0") now probably means no value-bearing mainnet before ≈2028.

**What I couldn't verify:**

- IR 8547's exact wording about FN-DSA. The PDF couldn't be text-extracted, so the "NIST is developing a FIPS" phrasing comes only from search snippets.
- Whether fn-dsa 0.4's verifier accepts 0.2 signatures.
- Whether keys generated with 0.2 will pass the final FIPS 206 key checks. Assume neither.

**Why C1 matters here.** With C1, you can later choose between holding to rule 9, launching on scheme 0 and migrating accounts in place (a policy change to rule 9), or adding ML-DSA (final since August 2024) for value-bearing accounts at ≈3.3–4.5× the bytes. Without C1, each of those means new accounts and users moving funds by hand. That launch decision is separate from C1; I'm flagging it, not making it.

**What a migration looks like in practice:**

1. **Now, in packet C.** A scheme table with only scheme 0 enabled. Ids reserved for 1 = FN-DSA-512 final, 2 = an ML-DSA level, and one for a future aggregated scheme (agg-verify). The fn-dsa crates pinned exactly.
2. **When FIPS 206 is final and fn-dsa 1.0 is out and audited.** A node release adds `fndsa_crypto::verify` marked `register_only`, and operators upgrade. A runtime upgrade then enables scheme 1 for new accounts and as a rotation target.
3. **A dual-scheme window of ≈6–12 months.**
   - Wallets show "Upgrade your key": generate an FN-DSA key, sign the proof, announce, wait, execute.
   - Explorers show each account's scheme, and exchanges rotate their hot wallets without changing deposit addresses.
   - If the final key encoding turns out to accept the same key bytes, a "re-tag" (same key, new scheme id) could skip generating a new key. That's unknown until the standard exists.
4. **Sunset.** Scheme 0 stops being accepted for new accounts. Later, un-migrated scheme-0 keys may sign only rotation calls. The v1 host function is never removed, because history must replay.

---

## 6. Operational and ecosystem repercussions

**Wallets** need four things:

- keystore v3, holding the account explicitly and bound as associated data, plus the key epoch and a reserved slot for D1a's storage seed;
- a crash-safe rotation flow;
- registry-mode signing everywhere, which is W-4's builder in signer-core and the F2 work in signer-wasm;
- looking up an account through the node instead of `derive_address`.

They also need a watch feature that alerts on rotation announcements for the user's own accounts. Without it, the cancel window protects nobody.

**Block explorers and indexers** must index rotation events and show each account's current scheme, epoch and key history. They must stop assuming that an account address is the hash of a signer's key. The E6 types bundle must include the new storage and event types.

**Exchanges** come out ahead, because their deposit addresses survive a hot-wallet key rotation. They do need a key-to-account lookup in their signing systems, alerts on their own accounts' announcements, and an understanding of per-scheme fees.

**The provider daemon** needs:

- the account read from the keystore rather than derived;
- the "settle before execution" rule from §3.5;
- scheme-generic voucher checks;
- the versioned voucher store;
- no bootstrap mode for rotated providers.

C1 also partly answers review item S-10's "the proof hot key is also the staking key" (S-10 covers the provider's key hygiene): a compromised hot key can be rotated without unbonding the stake. A proper split between an operator key and a stash key is still the better long-term fix.

**Documentation and vectors.** The frontend copy at web/src/config.js:133-134 needs rewriting, and E rule 3 needs a rewrite too: "accounts are *created* as blake3(pk); keys can rotate; keyless accounts never get one". The passages in §2.7 need updating, and E6's onboarding doc needs a "how rotation works" page. New golden vectors are needed for the rotation-proof prehash, keystore v3, the key record's SCALE layout, the scheme-tagged envelopes, the reverse-index key derivation and the voucher file format. Each must be pinned natively and in wasm, the way wallet/README.md:27-39 describes for today's vectors.

---

## 7. If C1 is deferred (Option 2)

**A correction to the brief.** It says that without C1, every account created before the change "stays on fn-dsa 0.2 for good" (docs/PHASE2_DECISIONS.md:111, 119). That's too strong. The 32-byte account ids don't change, so rotation can be added after E0 with a `set_code` runtime upgrade (Substrate's call for replacing the runtime) plus a storage migration that rewrites the registry's values into key records. Existing accounts could rotate after that.

**What deferring really costs:**

1. **A breaking wire change on a live network.** Scheme-tagged signatures, new extension variants and new settle and voucher types mean a `transaction_version` bump that every signer must adopt at the same moment. If C2 ships at E0 without scheme tags, this becomes a second break. The provider's voucher files break as well (§2.5).
2. **Ecosystem lock-in.** Every wallet, exchange integration, explorer and contract written between E0 and the retrofit will compute addresses as blake3(pk).
3. **No answer to a leaked key in the meantime.** Vesting schedules, provider stake and roles, multisig membership and Vault ownership can't simply be moved to a new account. An immutable Vault whose owner multisig has a compromised member stays exposed until C1 lands.
4. **Migration under pressure.** This is limited by the caveat in §4.6: even with C1, a forgeable scheme can only be escaped by accounts that pre-committed to their next key.

**A middle option the brief doesn't list ("C1-lite").** Ship the forward-compatible *shape* in packet C:

- the scheme-tagged types;
- the key record with scheme, epoch and policy;
- the unique reverse index;
- the creation-key helper on all four paths;
- keystore v3;
- the versioned voucher store.

Add the announce, execute and cancel calls later, as an ordinary runtime upgrade with no wire break. That is ≈60% of the cost now (≈14–21 engineer-days). It removes the post-E0 wire break and leaves the security-sensitive state machine for later. The cost is that leaked keys still can't be fixed until that upgrade ships. I'd still take full Option 1. The remaining 40% is mostly the state machine and its tests, and testnet users with real leaked keys are exactly what will show whether the delay is calibrated right. C1-lite is the fallback if packet C runs long.

---

## 8. Interactions and conflicts with your other choices

**B3c, still undecided: a conflict to settle before packet B closes, because C1's design depends on it.** As §4.5 explains, a timestamp-based rotation delay under your D2 choice can be compressed ≈2.5–3× by a thief with ≈25% of hash power unless B3c is adopted. My recommendation is to adopt B3c *and* add the level-count floor. If you decline B3c, the floor becomes mandatory, and the same weakness applies to Keystone and Vault delays.

**B1(A) and B4: an interaction, not a conflict.** Together they set confirmation latency, ≈27–35 minutes for the devnet slow path (§4.5), so they set the minimum sensible rotation delay. Make the devnet delay a multiple of the measured worst case and re-derive it on the testnet. B4 also sets the absolute throughput cost of a second scheme (§3.4).

**C2: a hard dependency, shipped together as you planned, with one refinement.** C1 is safe only with C2's binding of account and mode into the signed message (§3.2's re-wrap, and the "latent issue" in design review D-10). The refinement is §4.4: on-chain-verified objects (vouchers, rotation proofs) should use domain tags in the blake3 prehash, because today's host function can't take an fn-dsa context. Otherwise packet C must add a second scheme-0 host function. C2's voucher change also breaks the provider's voucher files, so the versioned format in §2.5 serves both C1 and C2.

**D1a (deferred): record these constraints in the deferral note.** K_deal must never be derived from the signing key. If it were, rotating and retiring the old key would make old deals' shards impossible to decode, which is permanent data loss. Deriving it from signatures isn't workable anyway, because fn-dsa signing is randomized (wallet/signer-core/src/lib.rs:95 passes a random number generator). Use either a random per-deal key stored in the client's deal record (with its own backup story), or a separate "storage master seed" in keystore v3. Reserve that keystore slot in packet C so D1a doesn't force a keystore v4, and make the rotation flow carry it into the new keystore (§4.2).

**D1b (client-run repair, to revisit later): the same constraint applies.** Client-run repair needs the client's K_deal, so the K_deal-survives-rotation rule above is what keeps repair possible after a rotation. Note this in the future-plans entry for D1b.

**A1 (private-mining payout commitment, still undecided): no conflict, if the commitment binds an account and not a key.** For example, use `blake3(DOMAIN ‖ payout_account ‖ salt)`, claimed by an ordinary transaction from that account, authorized by whatever key it currently has, that reveals the salt. Rotation is then invisible to mining rewards. If the commitment bound a *key*, a rotation between mining and claiming would strand unclaimed rewards unless the chain kept key history. The plain-payout variant is an `AccountId` and is unaffected either way. Miners sign nothing for proof-of-work, so rotation never touches the Prism layer.

**A4 (upgrade path): compatible.** Adding a scheme is a node-first upgrade (§3.3), so E5's hard-fork runbook needs a "ship the host function `register_only`, then enable it in the runtime" procedure. A4's runtime-API work can also expose the enabled schemes and the `RotationDelay` to wallets. No header field is involved.

**D2 (hybrid clock): compatible, with the level floor as a belt-and-braces addition** (§4.5).

**D3 (trusted full node through mainnet v1): a caveat.** A wallet that trusts one node could be told "no pending rotation" while a thief's rotation is pending. Rotation watchers should query their own node or several independent nodes, and the D3 documentation should say so.

**A2, A3 and B2: no interaction.** Rewards are credited to account ids, which survive rotation. B2's ε affects all transactions equally.

**The E spec:**

- rule 3 needs a rewrite;
- E0's `FALCON_KEY_DEPOSIT = deposit(1, 917)` becomes per-scheme, and you must decide whether the index counts as a second item (≈0.41 versus ≈0.21 ARG);
- E0's ceremony step "record blake3(pk) account IDs" stays valid, and the ceremony keys become rotatable and are the natural first users of pre-rotation;
- E1 benchmarks the rotation calls and `settle` with real verification, which is the "update call that doesn't exist" (docs/IMPLEMENTATION_E_SPEC.md:187);
- E3's proxy filters must exclude rotation calls, and the recovery decision should weigh §3.6;
- E5 gets the host-function procedure;
- E6's SDK and onboarding cover rotation;
- rule 9's timeline is out of date (§5).

---

## 9. Rough effort for C1

This excludes C2 and W-4, which are separate packet-C items, although W-4's builder is a prerequisite. The estimates come from the ≈50 sites in §2 and from the size of today's code: the registry pallet is 198 lines (pallets/falcon-registry/src/lib.rs), the extension 208 lines (runtime/src/extensions.rs) and payment channels 297 lines.

| Work | ≈ engineer-days |
|---|---|
| Primitives: scheme-tagged types, per-scheme dispatch table, exact pins of all five fn-dsa crates, `--locked` release builds | 2–3 |
| Registry: key record with policy field, unique index with retired entries, announce/execute/cancel, pending-rotation deposit, combined register-and-announce, tombstone, announce-time target check, events, tests | 6–8 |
| Signature check: the shared creation-key helper on all four paths, scheme dispatch, retiring the Signed preamble (or a rotation check in `Disabled`), weight per scheme | 2–3 |
| Payment channels: current-key settle, restricted inline key, tests | 1–2 |
| Rotation-delay clock: timestamp plus level floor (after B3) | ≈1 |
| Runtime APIs `account_of_key` and `key_status` | ≈1 |
| Benchmarks with real verification | 1–2 |
| chain-client, provider daemon (settle before execution, versioned voucher store), argonaut-store | 3–4 |
| Wallet: keystore v3, rotation flow, `falcon-key rotate`, wasm API, golden vectors | 4–6 |
| Call filters for sudo and proxies (or at E3) | 0.5–1 |
| Docs and web copy | 1–2 |
| Live devnet verification: stolen key announces and owner cancels; old key refused on each of the four paths; provider settles before execution | 1–2 |
| **Total** | **≈23–35 (≈5–7 weeks for one engineer)** |

Delayed rotation is ≈3–4 of those days. Opt-in pre-rotation logic would add ≈3–5, and a registry guardian ≈5–8. Each later scheme costs ≈5–10 days (host function, crate audit and pin, benchmarks, wallet key generation and signing, vectors, a runbook rehearsal), assuming a mature Rust implementation exists.

---

## 10. Recommendation

Choose **Option 1**, shipped in packet C together with C2 and W-4, with these in v1:

1. **The key record.** `KeyRecord { scheme, pk, deposit, epoch, policy }`, where the policy reserves `next_key_commitment`, a guardian slot and a delay override. It comes with a **unique** reverse index that keeps retired keys, and a tombstone without a hold when a rotated account deregisters.
2. **Delayed rotation.** Announce, wait `RotationDelay`, execute. The current key can cancel, only one rotation may be pending at a time, and the pending item carries a deposit. The delay is both an elapsed chain time **and** a minimum number of confirmed levels: ≈2 hours on the devnet, re-derived from the measured worst-case confirmation latency on the testnet, and ≈7 days proposed for testnet and mainnet, decided at E0.
3. **`proof_by_new_key` over a domain-tagged blake3 prehash** that binds genesis, account, epoch, both schemes and both keys (§4.4). It comes with an announce-time check that the target key's own creation account doesn't exist. Drop my earlier execute-time "B must be empty" rule.
4. **One creation-key rule closing all four old-key paths**: the bootstrap extension, the Signed preamble (retired for production, per W-4), `settle`'s inline key, and resurrection after deregistration.
5. **Only key-created accounts can rotate**, with a combined register-and-announce for accounts that were never registered. Rotation calls are filtered out of `sudo_as`, `dispatch_as` and all proxy types.
6. **Payment channels verify against the payer's current key.** Providers settle before a payer's rotation executes, and the voucher store gets a versioned format.
7. **Scheme 0 only at first**, with ids reserved, one host function per scheme, and all five fn-dsa crates pinned `=0.2.0` with `--locked` release builds.
8. **Keystore v3** with the account bound as associated data, the key epoch, and a reserved storage-seed slot. Wallets follow the crash-safe ordering and watch for rotation announcements.
9. **Runtime APIs** for looking up an account by key and an account's key status, including any pending rotation.

**Decide before packet C starts:**

- (a) B3c. I recommend yes, with the level floor in any case.
- (b) Prehash domain tags (my recommendation) versus a context-taking scheme-0 host function. This refines C2's wording.
- (c) Whether the reverse index counts as a second deposit item (≈0.41 versus ≈0.21 ARG).
- (d) The sudo and proxy rotation policy.
- (e) Whether opt-in pre-rotation lands before E0 or only its field shape.

**Defer, with notes in the future plans:**

- a registry-native guardian, preferred over `pallet-recovery` for the stolen-and-lost case;
- instant emergency rotation, which needs guardians and a channel snapshot;
- implementing a second scheme, until FIPS 206 is final or you choose ML-DSA;
- folding XMSS and agg-verify into the registry.

Make the D1a and D1b deferral notes say that K_deal (or the storage seed) must be independent of the signing key and must survive rotation. Make the A1 design say that the payout commitment binds an account.

**Conflicts with your other choices, stated plainly.** C1 as recommended conflicts with nothing you have decided. It depends on one choice you haven't made yet, B3c, and it refines the wording of C2. Settle both before packet C begins.

---

## Appendix A: the code sweep, site by site

| Location | Today | Change needed |
|---|---|---|
| primitives/falcon/src/lib.rs:20-29 | Single-scheme key and signature types | Scheme-tagged types; maximum sizes grow to the largest enabled scheme |
| primitives/falcon/src/lib.rs:33-67 | `FalconWithKey` Signed-preamble envelope | Retire for production (W-4) |
| primitives/falcon/src/lib.rs:91-101, 136-138 | `IdentifyAccount` and `pk_hash` as the account rule | Keep, documented as the creation rule; tagged rule for future schemes |
| primitives/falcon/src/lib.rs:103-125 | `Verify` checks only the hash | Old-key path 2 (§3.2) |
| primitives/falcon/src/lib.rs:151-165 | Host function v1, `DOMAIN_NONE`/`HASH_ID_RAW` (157, 162) | Frozen as scheme 0; no context argument (§4.4) |
| Cargo.toml:54-56; primitives/falcon/Cargo.toml:17; wallet/signer-core/Cargo.toml:13-16 | Caret `"0.2"` requirements | Exact `=0.2.0` pins; `--locked` builds |
| runtime/src/extensions.rs:83-94, 118-126 | Three variants; fixed weights | Scheme on the wire; per-scheme weight; `transaction_version` bump |
| runtime/src/extensions.rs:140 | `Disabled` passthrough | Rotation check, or retire the Signed preamble |
| runtime/src/extensions.rs:142-158 | Registry mode, Falcon only | Dispatch on the stored scheme |
| runtime/src/extensions.rs:160-179 | Bootstrap authorizes by hash (166); registry read only for auto-registration (175) | Creation-key helper |
| runtime/src/extensions.rs:49-57, 66-78; runtime/src/lib.rs:233 | Auto-registration policy; flat deposit | Per-scheme deposit; combined register-and-announce |
| runtime/src/lib.rs:225-229, 353 | `pallet_sudo` wired | Filter rotation out of `sudo_as` |
| runtime/src/lib.rs:338 | Payment channels consume `KeyProvider` | `(scheme, pk)` |
| runtime/src/tests.rs:256-315 | Size test (≤ 850 B bound) | Per-scheme sizes; tests for the old-key paths |
| pallets/falcon-registry/src/lib.rs:79-89, 94-96 | `Keys`, `KeyDeposits`, `AutoRegisterOptOut` | Key record (deposit folded in), reverse index, tombstones |
| pallets/falcon-registry/src/lib.rs:134-153 | Deregister deletes | Tombstone for rotated accounts |
| pallets/falcon-registry/src/lib.rs:159-175 | Hash check at registration | Kept as the creation rule; rotation is a separate path |
| pallets/falcon-registry/src/lib.rs:30-32, 194-196 | `key_of` returns `FalconPublic` | Return `(scheme, pk)` |
| pallets/falcon-registry/src/benchmarking.rs:10-15 | Fake keys | Real verification at the worst-case scheme |
| pallets/payment-channels/src/lib.rs:182-235 | Inline key by hash (196-204); registry fallback (205); Falcon only (207-211) | Current-key verification; restricted inline key |
| pallets/payment-channels/src/benchmarking.rs:1-3 | `settle` not benchmarked | Benchmark it |
| pallets/agg-verify/src/lib.rs:48-52 | Parallel `XmssKeys` registry (unwired, W-7) | Reserve a scheme id |
| node/src/keygen.rs:94, 127-133 | File named by address; `inspect` prints the file's address | `falcon-key rotate`; `inspect` reads the account from the chain |
| node/src/falcon_sign.rs:9, 51 | Bootstrap only | Registry mode via the W-4 builder |
| node/src/chain_spec.rs:246-253, 338-342 | Dev accounts derived by hash | Valid as the creation rule |
| node/examples/submit_transfer_registry.rs:68 | Sender derived by hash | Account from the keystore |
| node/src/benchmarking.rs:136, 170; node/src/command_helper.rs:110-116 | Signed preamble with sr25519 (dev only) | Only affected if the Signed preamble is retired |
| node/src/service.rs:25-29 | Host-function registration | New schemes registered here first |
| client/storage-provider/src/main.rs:230, 259, 286, 312-331, 351 | Account derived by hash; bootstrap registration; 6 s cache | Account from the keystore; no bootstrap once rotated |
| client/storage-provider/src/chain.rs:285-288 | Raw decode of `Keys` | New value type |
| client/storage-provider/src/channel_auth.rs:59-61, 114 | Registry key; Falcon verify | Scheme dispatch; awareness of pending rotations |
| client/storage-provider/src/settler.rs:146-160 | `pk: None` only | Settle before a payer's rotation executes |
| client/storage-provider/src/watchtower.rs:105-115 | Mode chosen by registry presence | Bootstrap only for fresh accounts |
| client/storage-provider/src/protocol.rs:235-238, 266 | Voucher check; 8,192-byte cap | Scheme-generic; the cap still fits |
| client/storage-provider/src/vouchers.rs:20-24, 54, 80-88 | Unversioned SCALE files; undecodable files skipped | Versioned format, or a settle-first runbook step |
| primitives/storage/src/lib.rs:133-145, 197-207 | `Voucher`; prehash tag; `RetrievalRequest.sig` | Scheme-tagged signature; C2 fields |
| client/chain-client/src/extrinsic.rs:24-32, 88-97; client/chain-client/src/channels.rs:109-121 | Two modes, Falcon only | Scheme parameter; bootstrap only for fresh accounts |
| client/argonaut-store/src/main.rs:104, 150-168; client/argonaut-store/src/fetch.rs:106 | Account derived by hash; mode by registry check; voucher signing | Account from the keystore; scheme dispatch |
| wallet/signer-core/src/lib.rs:13, 62-66, 95, 102-131 | Account by hash; `DOMAIN_NONE`; bootstrap-only flow | Creation rule; prehash tags; registry builder |
| wallet/signer-core/src/keystore.rs:67-68, 109-113, 134, 173-188 | Address recomputed and enforced (W-1) | Keystore v3 with the account bound as associated data |
| wallet/signer-wasm/src/lib.rs:44-54, 59-73 | `derive_address`; bootstrap signing only | Account lookup; registry mode; rotation |
| wallet/signer-core/src/tests.rs:205-215; scripts/ci-fndsa-differential.sh | Golden vectors; differential CI | New vectors for every new format |
| web/src/config.js:133-134 | "address = BLAKE3 hash of the public key" | New copy |
| primitives/src/lib.rs:28-41 | Leftover crate | Delete |

---

## What I verified on the web and what I didn't

**Verified in this pass:**

- NIST's PQC news page: no FIPS 206 or FN-DSA entry; FIPS 203–205 drafted 24 August 2023 and approved 13 August 2024; IR 8547 initial draft 12 November 2024 and final 27 October 2026.
- The 404 at https://csrc.nist.gov/pubs/fips/206/ipd (2026-12-29).
- The fn-dsa 0.2.0 README: message construction, 255-byte context, the BUFF claim citing ePrint 2024/710, and the no-backward-compatibility warning.
- Aptos's two rotation paths and the one-entry-per-key `OriginatingAddress` table (aptos.dev key-rotation guide).
- Don–Fehr–Huang–Struck (ePrint 2023/1634, CRYPTO 2024) and Don–Fehr–Huang–Liao–Struck (ePrint 2024/793, TCC 2024): titles, authors, venues and main results, from listings and abstracts. I didn't read the full papers.
- KERI pre-rotation (KID0005 and the IETF draft; the commitment construction details vary by source).

**Verified in the earlier pass, and confirmed by the fact-checker:**

- the fn-dsa version dates and the signing-key size change;
- the ML-DSA sizes and the 255-byte ML-DSA context;
- Perlner's 28 September 2026 plan and the 14 October 2025 forum reply;
- `sp_runtime_interface`'s `#[version]` and `register_only` semantics;
- the AIP-101 failure modes;
- Algorand rekeying;
- `pallet-recovery`'s flow;
- the Cremers et al. BUFF paper.

**Not verified:**

- IR 8547's exact wording on FN-DSA (the PDF couldn't be text-extracted);
- whether fn-dsa 0.4 verifies 0.2 signatures;
- whether 0.2 keys pass the final FIPS 206 key checks;
- any verification-time benchmarks (deliberately not quoted).

`pallet_sudo::sudo_as` dispatching with a Signed origin is standard pallet behaviour that I didn't re-check on the web this session. All throughput, fee, storage, latency and effort figures are ≈ estimates derived as stated.

Sources:
- [NIST PQC news](https://csrc.nist.gov/projects/post-quantum-cryptography/news)
- [CSRC FIPS 206 IPD URL (404)](https://csrc.nist.gov/pubs/fips/206/ipd)
- [NIST IR 8547 (Oct 2026)](https://nvlpubs.nist.gov/nistpubs/ir/2026/NIST.IR.8547.pdf)
- [pqc-forum: New plan for FN-DSA (Perlner, 2026-09-28)](https://groups.google.com/a/list.nist.gov/g/pqc-forum/c/7z-y5qp-W2Y/m/a11CmUsuBQAJ)
- [pqc-forum: FIPS 206 Status Update thread](https://groups.google.com/a/list.nist.gov/g/pqc-forum/c/1HXzjlMUU6Y/m/KNSPqC02BgAJ)
- [fn-dsa 0.2.0 README](https://docs.rs/crate/fn-dsa/0.2.0/source/README.md)
- [fn-dsa 0.4.0 README](https://docs.rs/crate/fn-dsa/0.4.0/source/README.md)
- [fn-dsa versions](https://docs.rs/crate/fn-dsa/latest)
- [FIPS 204](https://nvlpubs.nist.gov/nistpubs/FIPS/NIST.FIPS.204.pdf)
- [IETF ML-DSA security considerations draft](https://www.ietf.org/archive/id/draft-connolly-cfrg-ml-dsa-security-considerations-02.html)
- [sp_runtime_interface docs](https://paritytech.github.io/polkadot-sdk/master/sp_runtime_interface/attr.runtime_interface.html)
- [Aptos key rotation guide](https://aptos.dev/build/guides/key-rotation)
- [Aptos account framework](https://aptos.dev/move-reference/devnet/aptos-framework/account)
- [AIP-101](https://gregnazario.github.io/AIPs/aips/101/)
- [Algorand rekeying](https://dev.algorand.co/concepts/accounts/rekeying)
- [pallet-recovery](https://paritytech.github.io/polkadot-sdk/master/pallet_recovery/pallet/enum.Call.html)
- [BUFF paper (Cremers et al., ePrint 2020/1525)](https://ia.cr/2020/1525)
- [Düzlü–Fiedler–Fischlin, ePrint 2024/710](https://eprint.iacr.org/2024/710)
- [Don–Fehr–Huang–Struck, On the (In)Security of the BUFF Transform, ePrint 2023/1634](https://eprint.iacr.org/2023/1634)
- [Don–Fehr–Huang–Liao–Struck, Hide-and-Seek and the Non-Resignability of the BUFF Transform, ePrint 2024/793](https://eprint.iacr.org/2024/793)
- [KERI KID0005 (pre-rotation)](https://identity.foundation/keri/kids/kid0005.html)
- [IETF draft-ssmith-keri](https://datatracker.ietf.org/doc/html/draft-ssmith-keri)
- [KERI paper (arXiv 1907.02143)](https://arxiv.org/pdf/1907.02143)
- [brandefense FIPS 206 status page](https://brandefense.io/pqc/standards/fips-206-fn-dsa/)
