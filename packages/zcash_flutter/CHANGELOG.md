## Unreleased

- Estimate ZIP 318 display times with consensus block spacing across upgrades.
- Use the validated ZIP 321 request for both the payment total and the proposal.
- Look up transparent input derivations in one batch before signing.
- Use `decodePaymentAddress` for the metadata and receiver inventory in one call.
## 0.0.9

- When a pending transaction cannot use its inputs, the wallet now returns
  `replay_ineligible` for that retry. A caller can keep the transaction
  pending and retry the next one. Database failures still report an error.

## 0.0.8

- No host needs Perl or OpenSSL for the build any more. SQLCipher takes its
  cryptography from Rust crates, on every platform. Before, that was an
  OpenSSL built from source for Android and Windows, the `libcrypto.so.3` of
  the system on Linux, and Apple's own library on macOS and iOS. The format
  of the wallet file is the same.
- On Windows the path of the application's directory can be longer than 45
  characters.
- The library for Android builds on a Windows host too.
- Takes `zcash` 0.0.13 only. The constraint before took every later 0.0.x, and
  those can have breaking changes.
- SQLCipher is 4.21.0 with SQLite 3.54.1, which does not have
  RUSTSEC-2026-0459 (CVE-2026-119375). `serde_json` is updated past three
  advisories.

## 0.0.7

- Needs `zcash` 0.0.13 (`zcash: ^0.0.13`).
- The wallet database finds the transparent coins, and what spends them, in
  the compact blocks that it scans for notes. The server is not told which
  addresses are the wallet's. `scan` needs blocks with their transparent data,
  as `LightwalletdClient.getBlockRangeByHeight` of `zcash` asks for them, and
  refuses a block without its coinbase transaction. The wallet watches the 200
  addresses that follow the last used one, and the same for its internal
  addresses, so it does not find a payment to an address further on. The
  coins, their dates and what spent them are in `view` and `history`.
- **Breaking:** the `outputs` of `view` are the unspent coins that a block
  holds, each with a `status`. `spendable` ones can be moved. `immature` is a
  mining reward with less than a hundred confirmations, `uneconomic` a coin
  worth no more than the fee for spending it, and `held` a coin that a
  transaction spends which is not mined and still can be. `scan` and `write`
  no longer take `transparent_transactions`.
- `sends` lists the moves of transparent coins too, with the `outpoints` they
  spend, and says of each payment whether it stays in the wallet (`own`).
- Coins on the wallet's ephemeral addresses, such as the refund of a payment
  to a TEX address, can be moved. A coin that waits there for the second
  transaction of such a payment is `held` until that has expired.
- `memos` answers that there are none for a transaction that does no more than
  pay transparent addresses of the wallet, so nobody has to ask a server for
  it.
- **Breaking:** the database keeps no document about the state of a sync.
  `view` and `history` say what is on the chain, a page of `history` takes the
  `hash` of the last scanned block, and `read` and `write` serve one document
  of the application. `scan` answers with `scanned`, the block that the
  wallet is scanned up to, or with `reorg`, the height from which the blocks
  are of another chain than the wallet's. It has to go back below that with
  `rewind`. `initialize` and `rewind` answer as `info` does.
- A scan can end before the first block of the wallet, and `next` then starts
  there again. That is so when new blocks bring an address into view that an
  older transaction of the wallet pays too: only a new scan tells whether that
  coin was spent.
- **Breaking:** the wallet file of an earlier version is refused, because it
  was scanned without transparent data. Make a new one and scan again.
- A coin that is received and spent in the same block is no longer listed as
  unspent.
- A wallet with two finished migrations to Ironwood can go back to a block
  before the end of the first one, for a new scan or because the chain has
  changed. `rewind` failed there.
- The library is built with fixes for `zcash_client_backend` and
  `zcash_client_sqlite` that upstream does not have yet.
- **Breaking:** `decodeNativeTransaction` and `zcashNativeDecodeTransaction`
  are removed, and the native library no longer exports
  `zcash_ffi_decode_transaction`.
- On Windows the library builds in an application whose path has up to 45
  characters. It was 29, which `C:\Users\name\dev\stack_wallet` is longer than.
  The error for a longer path names the cause.

## 0.0.6

- Needs `zcash` 0.0.12 (`zcash: ^0.0.12`).
- **Breaking:** the standalone Orchard and Ironwood builders are removed. A
  wallet builds and signs its payments with `delivery` of the wallet
  database. Removed: `buildNativeOrchardTransaction`,
  `buildNativeIronwoodTransaction`, `quoteNativeIronwoodFee`,
  `encodeOrchardBuildRequest`, `encodeIronwoodBuildRequest`,
  `orchardBuildRequestVersion`, `ironwoodBuildRequestVersion`,
  `OrchardBuildOutput`, `OrchardAnchorSource`, `IronwoodBuildOutput`,
  `IronwoodAnchorSource`, `IronwoodBuildSpendNote`,
  `IronwoodBuildIronwoodSpendNote`, `TransparentBuildInput` and
  `TransparentBuildOutput`. The native library no longer exports
  `zcash_ffi_build_orchard_transaction` and
  `zcash_ffi_build_ironwood_transaction`, and its `orchard-tx-build`
  feature is gone.
- **Breaking:** `readNativeNoteMemo` and `readNativeTransactionMemos` are
  removed, with `zcash_ffi_read_note_memo`,
  `zcash_ffi_read_transaction_memos` and the `memo_read` capability of the
  native library. `memos` of the wallet database takes the raw transaction
  as `transaction` when the wallet does not have it yet, stores it through
  librustzcash and returns its memos. While a send is on its way the
  transaction is read and not stored.
- `sends` of the wallet database lists the payments and the Sapling moves that
  were submitted, from the moment they may have left the wallet: the txid, the
  fee, the heights, the notes spent, the recipients with their memos, and
  whether a node took it. `ZcashWalletSend` of `zcash` reads them. They are the
  database's own transactions, so an application needs no second record.
- `parseZcashUri` reads ZIP 321 payment requests with librustzcash's `zip321`
  crate, in place of the Dart parser of `zcash`. It checks each address, with
  its checksum, and refuses Sprout addresses, an amount of zero to a
  transparent address and a parameter without `=`. A memo comes without the
  zeros that pad it. **Breaking:** `ZcashPaymentTarget` has no `other`, and
  `formatZcashUri` is removed.
- `decodeNativeAddress` and `inventoryUnifiedAddressReceivers` read an address
  with librustzcash's `zcash_keys`. A Sprout address, a Sapling or Orchard
  receiver that is not a valid point and an address with a NUL character are
  now refused. The inventory lists the receivers that a wallet can pay,
  Orchard first, then Sapling, then transparent.
- **Breaking:** `classifyAddress`, `AddressType`,
  `classifyNativeTransparentAddress`, `classifyNativeTransparentScript`,
  `deriveNativeDiversifierSearch` and `zcashNativeUfvkToDiversifierSearch`
  are removed. The native library no longer exports
  `zcash_ffi_unified_address_receivers`,
  `zcash_ffi_classify_transparent_address`,
  `zcash_ffi_classify_transparent_script`, `zcash_ffi_address_type`,
  `zcash_ffi_is_transparent_address` and `zcash_ffi_is_shielded_address`:
  `zcash_ffi_decode_address` answers for all of them.
- The wallet database says what to scan. `next` takes the height of the
  chain's tip and a limit, and answers with the lowest range of blocks that
  librustzcash still wants. `block` answers with the hash of a scanned block,
  and `info`, `next` and `view` have the `hash` of the last one.
- `scan` no longer fails when the blocks belong to another chain than the
  wallet. It stores nothing and answers `{"reorg": height}`, so a caller has to
  look at the answer. `prior` can be left out for the blocks after the
  birthday.
- `write` and `scan` no longer read the `cursor` of a caller's document. The
  database of 0.0.5 opens as it is and goes on after its last scanned block.
- **Breaking:** `ZcashWalletStateFile` is removed. It kept a wallet in a plain
  file, which the wallet database replaced.
- `fundRegtestWallet` sends mined regtest coins to a shielded address, so
  that a live test has notes to spend. It works on regtest only.
- The patched `zcash_client_sqlite` 0.24.0 is no longer vendored in the
  package. Cargo takes it, and the librustzcash crates of the same release,
  from a pinned commit of `https://github.com/cypherstack/librustzcash`, so
  the first build downloads that repository (about 37 MB).

## 0.0.5

- Needs `zcash` 0.0.11 (`zcash: ^0.0.11`).
- `accessWalletDatabase` creates, opens and drives an encrypted wallet
  database: librustzcash's `zcash_client_sqlite` 0.24.0 over SQLCipher,
  keyed with 32 bytes that the application keeps in the platform's secure
  storage. One request, a JSON object with an `op`, does one thing:
  `create`, `open`, `close` and `delete` a store; `initialize` it with a
  unified full viewing key and a birthday; `scan` compact blocks and
  `rewind` them; `info`, `view`, `balances`, `history` and `memos` read
  what it holds; `read` and `write` keep the caller's own documents in the
  same file; and `delivery` proposes, proves, signs and records a payment
  or a step of a ZIP 318 migration, and takes the node's answer to it. The
  database keeps the notes, the witnesses and the transparent coins, and
  chooses what a payment spends. The key is zeroed in memory after each
  call.
- `NativeZcashFees` quotes the ZIP 317 fee of a transaction and the fees
  of a ZIP 318 preparation and transfer at the height they are to be
  mined at.
- `NativeZip318Engine`, with `Zip318Operation`, `Zip318Update` and
  `Zip318Preview`, previews a ZIP 318 migration without a key and applies
  its steps through a wallet database.
- **Breaking:** `TransparentBuildInput` takes `utxo` and `receiver`, and
  no longer `txid`, `vout`, `valueZatoshis` and `secretKeyHex`. The native
  builders derive the signing key of a transparent input from the account
  seed and check the receiver and the previous output's script.
  `deriveNativeTransparentSpendingKey`, `ZcashTransparentSpendingKey` and
  `zcashNativeSeedToTransparentSpendingKey` are removed: no spending key
  leaves the native library.
- **Breaking:** the standalone compact-block scanner is removed. The
  wallet database scans the blocks it is given and keeps its own
  witnesses. Removed: `scanCompactBlocks`, `zcashNativeScanCompactBlocks`,
  `openNativeLightwalletdSync`, `ZcashSyncTimings`,
  `convertNativeRawBlocks`, `encodeCompactBlockRequest`,
  `compactBlockRequestVersion`, `ZcashSubtreeRootSource`,
  `ZcashSpendMaterialSource`, `NativeLightwalletdSpendMaterialSource`,
  `acquireNativeSpendMaterial`, `defaultSpendMaterialChunkBlocks` and
  `orchardFamilyEmptyTreeRootHex`.
- **Breaking:** the send preparation of a wallet that held its own notes
  is removed. A payment is prepared with `delivery` of the wallet
  database. Removed: `prepareNativeIronwoodSend`,
  `prepareNativeIronwoodPayment`, `prepareNativeIronwoodPayments`,
  `prepareNativeSaplingSend`, `prepareNativeSaplingPayment`,
  `prepareNativeShieldingSend`, `IronwoodPaymentBackend`,
  `IronwoodPaymentNativeRequest`, `ShieldingPreparedSend`,
  `ShieldingException`, `ShieldingDestination` and `ShieldingRefusal`.
- **Breaking:** the standalone Sapling and transparent builders are
  removed: `buildNativeSaplingTransaction`,
  `buildNativeTransparentTransaction`, `quoteNativeSaplingFee`,
  `encodeSaplingBuildRequest`, `encodeTransparentBuildRequest`,
  `SaplingBuildSpendNote`, `SaplingBuildOutput`,
  `saplingBuildRequestVersion` and `transparentBuildRequestVersion`.
  `buildNativeIronwoodTransaction` and `buildNativeOrchardTransaction`
  stay, and fund the wallets of a test against a regtest node. The
  Ironwood builder spends no Orchard note: `IronwoodBuildOrchardSpendNote`
  is removed. The functions that took a request as text are removed:
  `zcashNativeBuildIronwoodTransaction`,
  `zcashNativeBuildOrchardTransaction`,
  `zcashNativeBuildSaplingTransaction` and
  `zcashNativeBuildTransparentTransaction`.
- **Breaking:** the ZIP 318 builders that took a caller's notes are
  removed: `buildNativeZip318Preparation`, `buildNativeZip318Transfer`,
  `planNativeZip318Transfer`, `nativeZip318BoundaryRoots`,
  `encodeZip318MigrationRequest` and `Zip318PreparationBuildResult`.
- **Breaking:** `ZcashFfiBindings` loses `scanCompactBlocksRaw`,
  `compactBlocksFromRawBlocks`, `buildSaplingTransaction`,
  `buildTransparentTransaction`, `buildZip318Preparation` and
  `seedToTransparentSpendingKey`.
- **Breaking:** the native library, `zcash-ffi` 0.0.3, exports
  `zcash_ffi_wallet_db` and no longer `zcash_ffi_scan_compact_blocks`,
  `zcash_ffi_compact_blocks_from_raw_blocks`,
  `zcash_ffi_estimate_scan_work`, `zcash_ffi_hex_decode`,
  `zcash_ffi_build_sapling_transaction`,
  `zcash_ffi_build_transparent_transaction`,
  `zcash_ffi_build_zip318_preparation` and
  `zcash_ffi_seed_to_transparent_spending_key`. Its features
  `ironwood-note-discovery`, `orchard-note-discovery`,
  `sapling-spend-build` and `transparent-tx-build` are removed, and its
  default feature is `ironwood-tx-build`.
  `productionWalletNativeFeatureProfile` builds it with
  `ironwood-tx-build` and `orchard-tx-build`. Its capabilities lose
  `sapling_scan`, `orchard_compact_block_parsing`,
  `orchard_note_discovery`, `ironwood_note_discovery`,
  `sapling_transaction_build` and `transparent_transaction_build`, and
  gain `transparent_input_derivation`, `zip318_scheduling`,
  `zip318_engine`, `encrypted_wallet_db` and `transaction_rules`.
- `requireProductionWalletNativeCapabilities` needs the five new
  capabilities, and `nativeCapabilities` refuses the keys this version
  removed, so a library built from 0.0.4 or earlier is not taken for this
  one.
- The build hook builds with `cargo --locked`. `zcash_client_sqlite`
  0.24.0 is vendored under `native/zcash-ffi/vendor`, with what a wallet's
  transactions need of it changed and the upstream licenses kept;
  `vendor/README.md` says how to compare it with the released crate.
- SQLCipher is built from source with the library. Its crypto is the
  system's on Apple platforms, the OpenSSL of the build host on Linux,
  which needs its development files (`libssl-dev` on Debian and Ubuntu)
  and `libcrypto.so.3` where the application runs, and an OpenSSL built
  from source for Android and Windows, which needs Perl on the build
  host. On Windows that is a full Perl such as Strawberry Perl, ahead of
  the one Git for Windows ships on `PATH`: OpenSSL's configuration does
  not run on Git's.
- An existing store that is opened has the schema migrations run that it
  lacks, as a new one has. It was opened as it stood, so a store made by
  an earlier build of the library failed on the first query that needed a
  later schema.
- A scan refuses a compact block whose hashes, transaction ids, indexes
  or note commitments have the wrong length, before the database reads
  it.

## 0.0.4

- Needs `zcash` 0.0.10 (`zcash: ^0.0.10`).
- The Ironwood and Sapling builders spend a Sapling note sent to the
  account's internal key, as change is (ZIP 32), and sign it with the
  internal spending key. They refused such a note with `note_not_spendable`,
  so Sapling change could not be spent or moved into Ironwood.
- The build hook takes `manifest_dir` and `cargo_profile` from
  `hooks.user_defines.zcash_flutter`, as it takes `enabled`. The
  `ZCASH_FFI_MANIFEST_DIR` and `ZCASH_FFI_CARGO_PROFILE` variables it read
  never reached it: the hook runner starts a hook with only the variables of
  its own list, so the bundled crate was always built, for release.
- `buildNativeSaplingTransaction` refuses `rngSeedHex` with
  `rng_seed_not_permitted` unless the native library is built with the
  test-only `deterministic-build-rng` feature, as the Ironwood, Orchard and
  ZIP 318 builders do, and refuses to build without the spend and output
  parameters (`sapling_params_required`); a quote needs none. It signed with
  randomness from the caller's seed, and over mock proofs when it had no
  parameters. The `sapling-spend-build` feature no longer enables
  `sapling-crypto`'s `test-dependencies`, which put the mock prover and
  `proptest` in the library.
- The Ironwood and Sapling builders refuse an output to a ZIP 320 TEX
  address from a transaction that spends shielded notes
  (`tex_from_shielded_inputs`), and a memo for a transparent output
  (`memo_to_transparent_output`), which they dropped.

## 0.0.3

- Needs `zcash` 0.0.9 (`zcash: ^0.0.9`), whose changes several of the
  entries below rely on: see its changelog.
- `planNativeZip318Migration` plans the migration of a wallet's spendable
  Orchard notes to Ironwood with ZIP 318's reference engine
  (`zcash_pool_migration` 0.2.0) and returns a `Zip318MigrationPlan`.
  `buildNativeZip318Preparation` builds and proves one note-preparation
  transaction of the plan: it spends the given Orchard notes at the anchor
  they share and pays each requested value to the account's internal Orchard
  address, in an Orchard bundle of 16 actions with no other pool, and the
  expiry the plan gave it. It refuses before NU6.3, more than 16 notes spent
  or made, and notes that do not hold the outputs and the fee of 16 actions
  exactly. Both need the `ironwood-tx-build` feature, which is on by default.
- A scan with `include_sapling_witnesses` witnesses each Sapling note at its
  own position in the tree. It took the first leaf of the scan whose
  commitment equalled the note's, so a wallet paid the same Sapling note
  twice, which a sender can do, had the first note witnessed at the second
  one's position and the second note not at all. A leaf at a note's position
  with another commitment, or a position outside the tree the scan builds,
  fails the scan with `witness_position_mismatch`.
- `SaplingProvingParameterCache.resolve` fails with
  `SaplingParameterFailure.storageFailure` when it cannot write a parameter
  file, as on a full disk. It failed with `sourceInterrupted`, which a wallet
  tells its user as a failed connection.
- A scan refuses a compact block whose height is above 2^32 - 1, whose
  hash, parent hash or transaction id is not 32 bytes, whose transaction
  index is above 65535, or whose Sapling note commitment is not 32 bytes,
  with `invalid_protobuf` and the block's index and height. The commitment
  was checked only for a scan with `include_sapling_witnesses`. A scan
  refuses a prior frontier, and the Orchard and Ironwood builders a tree,
  with a right leaf and no left one (`invalid_prior_frontier`,
  `invalid_orchard_tree`, `invalid_ironwood_tree`). The native library
  panicked on each of these, which a lightwalletd server can send.
- A panic in the native library comes back as an error where it aborted the
  process, and the app with it. Every export runs its body under a guard
  that gives the export's failure value on a panic: an error result with the
  category `internal_panic`, or, from an export that returns a flag or a
  number, `false`, an unknown address type, 0 or -1.
- `readNativeNoteMemo` no longer aborts the process when asked for a Sapling
  output whose value is above the most a transaction can hold, which only a
  forged transaction has: the value check panicked across the FFI boundary.
  Such an output, in any pool, is now left out, by `readNativeTransactionMemos`
  as well.
- `readNativeTransactionMemos` reads every output of a transaction that a
  key opens, with its memo, from one decryption of the transaction.
  `readNativeNoteMemo` decrypts the whole transaction to read one output.
- A payment to an Ironwood address is encrypted to the external outgoing
  viewing key of the account the request's seed derives when it names no
  key of its own, as a Sapling payment is, so a wallet restored from its
  seed reads what it paid and the memo with it. A request without a seed,
  which spends only transparent coins, still gives its payment no key.
- `prepareNativeIronwoodPayment` and `prepareNativeIronwoodPayments` pay
  their change to the wallet's internal Ironwood address, which the native
  builder derives from the seed, with the internal outgoing viewing key,
  whichever pool the recipient is in. They take no change address.
- `prepareNativeSaplingPayment` takes `toInternalAddress`, which pays the
  Ironwood output to the wallet's internal address; the `ProposalOutput`
  then gives only the amount, the memo and the checks of the build. A
  wallet moves its Sapling funds to Ironwood with it, as ZIP 318 asks of a
  migration's destination.
- `IronwoodBuildOutput.internal` pays an Ironwood output to the internal
  address of the account the request's seed derives, encrypted to its
  internal outgoing viewing key; the builder refuses it without a seed or
  with an address or outgoing viewing key of its own.
  `prepareNativeShieldingSend` takes `toInternalAddress` in place of
  `toAddress`, which it no longer requires, and `planNativeZip318Transfer`
  and `buildNativeZip318Transfer` pay a plan without a `recipientAddress`,
  now the default, to that address, as ZIP 318 requires of a migration.
- Breaking: `IronwoodBuildOutput.address` is a `String?`, null for an
  output to the internal address.
- `acquireNativeSpendMaterial` uses the witnesses a wallet keeps with
  `ZcashWalletSyncState.keepIronwoodWitnesses` when an Ironwood request is
  anchored where they are rooted: it reads the anchor block and its tree
  state only, and the scan checks the kept witnesses against that tree.
  Without them, at another anchor, or when the tree does not bear them
  out, it reads the blocks as before.
- A payment from Ironwood notes to a transparent or Sapling recipient can
  spend its notes exactly and leave no change. The builder leaves out an
  Ironwood output asked for with a value of zero when the transaction
  spends Ironwood notes and pays a transparent or Sapling output, and the
  ZIP 317 fee is the same. An Ironwood payment of zero is still refused.
- `buildNativeZip318Transfer` builds and proves a planned ZIP 318 transfer.
  `encodeZip318MigrationRequest` takes the regtest NU6.3 activation height:
  without it a regtest transfer was signed for a chain on which NU6.3 never
  activates.
- `acquireNativeSpendMaterial` reads the blocks of an old note only to the
  end of the note's own subtree of 2^16 leaves when the source reports
  subtree roots (`ZcashSubtreeRootSource`, which the lightwalletd source
  is). A scan of no blocks takes `subtree_roots`, checks them against the
  tree it starts from, and completes the tracked witnesses with them.
- A Sapling note from before ZIP 212 can be moved to Ironwood. Such a note
  has no rseed: the scan exports its commitment randomness as `rcm`, and the
  Ironwood builder rebuilds the note from it.
  `IronwoodBuildSpendNote.beforeZip212` takes it as `rcmHex`, and
  `IronwoodBuildSpendNote.fromScannedNote` picks the form a note needs.
- Breaking: `IronwoodBuildSpendNote.rseedHex` is a `String?`, null for a
  note from before ZIP 212.
- `acquireNativeSpendMaterial` reads the blocks from the oldest note to the
  anchor in pieces (`chunkBlocks`, 1000 by default) and carries the witnesses
  from one to the next, so that spending an old note no longer holds every
  block since it in memory. It reports progress, takes notes of the Sapling
  and Orchard pools as well (`ZcashSpendMaterialRequest.forPool`), and returns
  the roots of the other shielded trees at the anchor.
- A scan takes `tracked_witnesses`, witnesses from the scan of the blocks
  before it, and returns them advanced over its own blocks in
  `advanced_witnesses`.
- The build hook builds with the Rust release named in
  `native/zcash-ffi/rust-toolchain.toml` (1.99.1), installing it through
  rustup when it is missing and adding cross targets to it. rustup must be
  on `PATH`; it needs no default toolchain.
- An application that depends on `zcash_flutter` but has no Zcash wallets
  can set `hooks.user_defines.zcash_flutter.enabled` to false. The build
  hook then compiles and bundles nothing, and a call into the native
  library fails to find it. The default is true.
- `SaplingProvingParameterCache.resolve` takes `isCancelled` and stops an
  installation with `SaplingParameterFailure.cancelled` once every caller
  sharing it reports cancellation. It cleans up after an installation that
  was interrupted: it deletes the staging directories left behind,
  restores a verified pair that a replacement had moved aside when no pair
  is in place, and puts the previous pair back when a replacement cannot
  be published.
- `prepareNativeIronwoodPayments` builds one transaction from Ironwood
  notes that pays an ordered list of `ProposalOutput`s.
  `buildNativeIronwoodTransaction`, `quoteNativeIronwoodFee`,
  `encodeIronwoodBuildRequest` and `IronwoodPaymentNativeRequest` take
  `additionalIronwoodOutputs`, and the native builder takes several
  Ironwood outputs.
- `decodeNativeTransaction` fills the transparent `inputs`, `outputs` and
  `isCoinbase` of `ZcashTransparentBundleSummary`: each input's prevout and
  each output's address, script and value.
- `deriveNativeTransparentAddressFromViewingKey` derives an external or
  internal (`ZcashTransparentKeyScope`) transparent address from an
  incoming viewing key, and `deriveNativeTransparentSpendingKey` the
  spending key of one child from the seed, as a
  `ZcashTransparentSpendingKey`, which redacts its secret in `toString`
  and zeroes it on `destroy`. `UnifiedAddressSet` reports `requestedIndex`
  and `nextValidIndex`, the diversifier index asked for and the one the
  address was derived at.
- `prepareNativeSaplingPayment` builds a payment from Sapling notes to an
  Ironwood recipient, with any change paid back to Sapling, and refuses a
  final ZIP 317 quote that differs from note selection. It needs
  `provingParameters` and the seed. `IronwoodBuildSpendNote.fromScannedNote`
  makes a Sapling spend from a scanned note, and
  `IronwoodPaymentNativeRequest.saplingSpends` carries them.
- Breaking: `ZcashWalletStateFile.load` refuses a file saved with
  zcash_flutter 0.0.2, because `ZcashWalletSyncState.fromJson` in zcash no
  longer reads wallet state written by zcash 0.0.8. `ZcashWalletSyncState`
  also takes a required `network`. See the zcash changelog.
- `SaplingProvingParameterCache` installs and resolves the Sapling proving
  parameters, checking each file's size and SHA-256 against a
  `SaplingParameterManifest` (`officialSaplingParameterManifestV1` by
  default), and returns their paths as `SaplingProvingParameters`. It
  installs them from a `SaplingParameterSource`, such as
  `FileSaplingParameterSource` for a local pair, and downloads nothing
  itself. `prepareNativeSaplingSend` and `prepareNativeIronwoodPayment`
  take `provingParameters`; their `spendParamsPath` and `outputParamsPath`
  are deprecated. Failures throw `SaplingParameterException` with a
  `SaplingParameterFailure`. The package now depends on `crypto`.
- `prepareNativeIronwoodPayment` plans, quotes and builds a payment from
  Ironwood notes to a `ProposalOutput`: an Ironwood, Sapling or
  transparent recipient. `IronwoodPaymentBackend` and
  `IronwoodPaymentNativeRequest` let a caller stand in for the native
  builder. The Ironwood builder accepts a Sapling output without a Sapling
  spend, encrypted to the account's Sapling outgoing viewing key from the
  seed, and needs the Sapling proving parameters for it.
  `TransparentBuildOutput.memoHex` carries such an output's memo, and the
  receiver inventory of a Unified Address gives each Sapling and
  transparent receiver's own encoding (`ZcashUnifiedAddressReceiver.address`).
- `prepareNativeIronwoodSend` takes `reservations`, such as the wallet's
  `IronwoodPendingSendState`, and does not select the notes they hold.
- `acquireNativeSpendMaterial` reacquires, for one build, the witnesses
  and note data of notes the wallet has already found, named by a
  `ZcashSpendMaterialRequest`. It scans the blocks from the oldest note to
  the anchor through a `ZcashSpendMaterialSource`
  (`NativeLightwalletdSpendMaterialSource` reads them from lightwalletd),
  refuses a note that does not match the wallet's or was spent in that
  range, and checks the scan's root against the tree state at the anchor.
  The wallet state is left unchanged.
- Build host, Android and iOS native assets with a validated production-wallet
  Cargo feature profile, and expose a runtime capability assertion for apps.
- The build hook depends on `hooks: ^2.2.0` (from `^1.0.2`) and on
  `code_assets` 1.2.1 through 2.x (from `^1.0.0`). An app can now depend on
  this package together with `tract_flutter`, whose `tract` dependency needs
  `hooks` 2, and alongside native packages that have not moved to
  `code_assets` 2; with 0.0.2 pub could not resolve them together. The hook
  uses only APIs that `code_assets` 1.2.1 has.

## 0.0.2

- Removed the `zcash_tool` executable. It continues as the unpublished
  `zcash_cli` package in the repository.
- Added the Flutter example app and device check under `example/`.

## 0.0.1

First release, continuing the unpublished `zcash_ffi` package under its new
name.

- `dart:ffi` bindings to the bundled `zcash-ffi` crate: BIP 39 mnemonics, key
  derivation, address parsing, mining helpers, compact-block scanning, note
  memos and compiled-capability reporting.
- Transparent, Sapling, Orchard and Ironwood transaction building, shielding
  and broadcast behind the crate's feature flags.
- Native wallet sync from lightwalletd.
- A build hook that compiles the crate with cargo as a code asset for the
  host, Android and iOS. `ZCASH_FFI_MANIFEST_DIR` overrides the crate,
  `ZCASH_FFI_CARGO_PROFILE` selects `release` or `debug`, and `ZCASH_FFI_LIB`
  overrides the library at runtime.
- The `zcash_tool` CLI.
