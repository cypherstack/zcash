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
