## 0.0.13

- **Breaking:** the transparent tracker is removed. The wallet database of
  `zcash_flutter` 0.0.7 finds a wallet's transparent coins in the compact
  blocks that it scans, so nobody has to ask a server about the wallet's
  addresses. Removed: `ZcashTransparentState`, `ZcashTransparentReceiver`,
  `ZcashTransparentReceiverScope`, `ZcashTransparentSpendState`,
  `ZcashTransparentOutput`, `ZcashTransparentOutputObservation`,
  `ZcashTransparentSpendObservation`, `ZcashTransparentRefresh`,
  `fetchTransparentRefresh`, `fetchTransparentRefreshFromLightwalletd`,
  `refreshTransparentStateFromLightwalletd`,
  `buildTransparentRefreshFromLightwalletd`, `fetchAddressUtxosInPages`,
  `TransparentCoinSet`, `TrackedTransparentCoin`, `TransparentCoinStatus` and
  `kCoinbaseMaturity`.
- `ZcashTransparentCoin` is one of the `outputs` of the database's `view`: an
  unspent coin with its value, its block and a `ZcashTransparentCoinStatus`,
  which says whether it can be moved and why not. **Breaking:**
  `ZcashWalletSyncState.transparent` and `ZcashAccountBalance.transparent` are
  lists of them. The balance counts every one of them.
- **Breaking:** `LightwalletdClient.getBlockRangeByHeight` has no `poolTypes`.
  It asks for the transparent data of the blocks too, which the database
  needs. It refuses a block without its coinbase transaction, and one that is
  not the next of the range.
- **Breaking:** a block range with `poolTypes` takes a server that supports
  version 0.5.0 of the lightwallet protocol. It was 0.4.0.
  `servesWalletBlocks` tells that from the server's `LightdInfo`, and the
  client asks for it once.
- `ZcashWalletSend` also reads a move of transparent coins, with the
  `outpoints` it spends, and `ZcashWalletPayment.own` says whether a payment
  stays in the wallet. **Breaking:** both are needed in the JSON of a send,
  and `ZcashSendSource` has a `transparent`.
- **Breaking:** what has no user is removed: `ZcashTransactionSummary` with its
  bundle summaries and `ZcashTransactionVersion`, the address queries of
  `LightwalletdClient` (`getTaddressTxids`, `getTaddressBalance`,
  `getTaddressUtxos` and `getAddressUtxos`), its `getBlock`, `getMempoolTx`,
  `getLatestTreeState`, `getSubtreeRoots` and `getCompleteSubtreeRoots`,
  `ZcashSubtreeRoot`, `unusableZatoshis` and `isFullyUsable` of
  `ZcashAccountBalance`, `hasCompleteSpendComponents` of the note sets, and
  `hasOrchard`, `hasSapling` and `hasTransparent` of `ZcashAccountMetadata`,
  whose `receivers` say the same.

## 0.0.12

- **Breaking:** the results of the standalone transaction builders are
  removed with the builders of `zcash_flutter`: `IronwoodBuildResult`,
  `IronwoodFeeQuote` and `OrchardBuildResult`. The wallet database builds
  every payment.
- **Breaking:** `NativeCapability.orchardTransactionBuild` is removed.
- **Breaking:** `ZcashNoteMemo`, `ZcashMemoPool` and
  `NativeCapability.memoRead` are removed with the standalone memo readers of
  `zcash_flutter`. The wallet database reads memos.
- **Breaking:** `parseZcashUri`, `ZcashPaymentRequest` and
  `ZcashPaymentTarget` moved to `zcash_flutter`, which reads payment requests
  with librustzcash. `formatZcashUri` is removed.
- **Breaking:** `zcashAddressIsTransparent` and its Base58Check and Bech32m
  decoding are removed. `decodeNativeAddress` of `zcash_flutter` reads
  addresses with librustzcash.
- **Breaking:** what had no user is removed: `ProposalRequest`,
  `ProposalFeeRule`, `PrivacyPolicy`, `zcashMemoRefusalReason`,
  `zatoshisToZecString`, `zatoshisToZecJsonValue`, `zecJsonValueToZatoshis`,
  the `ZcashTransparentClassification` types, the `ZcashDiversifier` and
  `ZcashDiversifiedAddressSet` types and `ZcashUnifiedAddressReceiverCounts`.
- **Breaking:** `ProposalRecipient` has no `pool`: `resolveProposalOutput`
  finds it from the address. `ProposalOutput`, `ZcashAddressMetadata`,
  `ZcashAddressReceiverPresence`, `ZcashUnifiedAddressReceiver` and
  `ZcashUnifiedAddressReceiverInventory` keep the fields that are read.
  `ProposalRoutingRefusal` loses `missingReceiverAddress` and `orchardClosed`.
- **Breaking:** `IronwoodPendingSendState`, `IronwoodPendingSendRecord`,
  `IronwoodPendingPaymentOutput`, `IronwoodPendingSendException`,
  `IronwoodPendingSendRefusal`, `IronwoodPendingBroadcastState`,
  `IronwoodDestinationPool` and `ShieldedPendingSourcePool` are removed. The
  wallet database records what was submitted, and `ZcashWalletSend` reads its
  `sends`. An application that stored `IronwoodPendingSendState` has to check
  those records against the database before it drops them.
- **Breaking:** `ZcashWalletSyncState.pendingIronwoodSends` is removed.
- **Breaking:** the position of a sync and the search for a reorg are removed:
  `ZcashLightwalletdSyncCursor`, `ZcashChainTrail`, `ZcashChainCheckpoint`,
  `ZcashReorgRecovery` and the exceptions of a reorg. The wallet database of
  `zcash_flutter` names the blocks to scan and reports a reorg.
  `ZcashWalletSyncState` takes `nextHeight` and `priorBlockHash` in place of
  `cursor`, and has no `toJson` and `fromJson`. `ZcashLightwalletdScanSource`
  keeps `blocks` and `lastBlockHash`.

## 0.0.11

- A wallet keeps its notes, witnesses, spends and sends in the encrypted
  wallet database of `zcash_flutter` 0.0.5, which is librustzcash's
  `zcash_client_sqlite`. What did that work in Dart is removed. The
  package keeps the node clients, the value objects that the database's
  answers are read into, and the regtest block tools.
- **Breaking:** the zcashd wallet client is removed: `ZcashdWalletClient`,
  `ZcashdWalletException`, `ZcashdReceiverType`, `ZImportKeyResult`,
  `ZSendRecipient`, `ZcashOperationStatus`, `ZcashTotalBalance` and
  `ShieldCoinbaseResult`. zcashd is deprecated, and a test chain is funded
  through `ZebraClient` and `BlockAssembler`.
- **Breaking:** the send planning, note selection and broadcast of a
  wallet that held its own notes are removed. The wallet database chooses
  the notes of a payment, proves, signs and records it.
  - Ironwood: `IronwoodSendPlan`, `IronwoodPaymentPlan`,
    `IronwoodPaymentBatchPlan`, `IronwoodPreparedSend`,
    `IronwoodPreparedPayment`, `IronwoodPreparedPayments`,
    `IronwoodInputSelection`, `IronwoodNoteReservations`,
    `IronwoodSendException`, `IronwoodSendRefusal`,
    `IronwoodBroadcastReceipt`, `IronwoodPaymentBroadcastReceipt`,
    `IronwoodBroadcastException`, `IronwoodBroadcastRefusal`,
    `broadcastIronwoodSend` and `broadcastIronwoodPayment`.
  - Sapling: `SaplingSendPlan`, `SaplingPaymentPlan`,
    `SaplingPreparedSend`, `SaplingPreparedPayment`,
    `SaplingInputSelection`, `SaplingNoteReservations`,
    `SaplingSelectionException`, `SaplingSelectionRefusal`,
    `SaplingSendException`, `SaplingSendRefusal`,
    `SaplingBroadcastReceipt`, `SaplingBroadcastException`,
    `SaplingBroadcastRefusal`, `broadcastSaplingSend`, `SaplingBuildResult`
    and `SaplingFeeQuote`.
  - Transparent: `TransparentInputSelection`,
    `TransparentSelectionException`, `TransparentSelectionRefusal` and
    `TransparentBuildResult`.
  - `IronwoodPendingSendState` loses `addPrepared`, `addPreparedPayment`,
    `addPreparedPayments`, `addPreparedSaplingPayment`,
    `requireBroadcastable`, `requireBroadcastablePayment`,
    `requireBroadcastablePayments` and
    `requireBroadcastableSaplingPayment`. `reserveWalletPayment` records a
    payment the wallet database prepared, without its signed bytes.
  - `IronwoodBuildResult` loses `spendsOrchard`, `orchardSpends`,
    `orchardActions`, `orchardInputZatoshis`, `orchardChangeOutputs`,
    `orchardChangeZatoshis`, `keptOrchardChange` and `zip318Canonical`,
    and `IronwoodFeeQuote` loses `orchardSpends`: the Ironwood builder
    spends no Orchard note.
- **Breaking:** the standalone compact-block scanner, its sync driver and
  the witness material read for a spend are removed. The wallet database
  scans the blocks it is given and keeps its own witnesses.
  - `ZcashChainSync`, `ZcashSyncOutcome`, `ZcashSyncAdvanced`,
    `ZcashSyncCaughtUp`, `ZcashSyncReorged`, `ZcashSyncWitnessing`,
    `CompactBlockScanInput`, `ScanInputEnvelope`,
    `encodeCompactBlocksForScan`, `encodeVersionedCompactBlocksForScan`,
    `ZcashSubtreeRoots`, `ZcashWatchedNullifiers`, `ZcashTrackedWitnesses`,
    `ZcashCompactBlockConversion`, `ZcashConvertedBlock`,
    `ZcashCommitmentTreeSizes`, `ZcashSpendMaterial`,
    `ZcashSpendMaterialRequest` and `ZcashSpendNoteIdentity`.
  - `ZcashWalletSyncState` loses `syncThrough`, `defaultWitnessDepth`,
    `witnessedThrough`, `witnessedBlockHash`, `keepIronwoodWitnesses` and
    `forgetIronwoodWitnesses`. `minedHistory` holds the history the wallet
    database gave.
  - `ZcashLightwalletdSyncCursor` loses `scanInputFor`. `advance` checks
    that a range follows the cursor, as before.
  - `ZcashLightwalletdScanSource` loses `toScanInputs`, `toScanEntries`,
    `blockHashAt`, `saplingOutputs`, `orchardActions`, `requireParityWith`,
    `requireSaplingParity`, `requireOrchardParity` and
    `requireIronwoodParity`.
  - `SaplingNoteStore`, `OrchardNoteStore` and `IronwoodNoteStore` lose
    `watchSet` and `nullifiersToWatch`, and `IronwoodNoteStore` loses
    `replaceWitnesses`.
  - `ZcashScanResult` loses `fromJson`, `fromRawJson` and
    `advancedWitnesses`, and `ZcashScannedNote`, `ZcashObservedSpend` and
    `ZcashScanBlockDiagnostic` lose `fromJson`: no scan answers in that
    form.
- **Breaking:** the ZIP 318 planning in Dart is removed. The migration
  engine of `zcash_flutter` plans, times and signs a migration.
  - `Zip318Schedule`, `Zip318ScheduledTransfer`, `Zip318TransferPlan`,
    `Zip318PreparationSchedule`, `Zip318Decomposition`,
    `Zip318Denominations`, `Zip318FundingSelection`,
    `Zip318ConsentChecklist`, `Zip318BroadcastSession`,
    `Zip318AnchorSelection`, `Zip318BoundaryAnchors`,
    `Zip318AnchorException`, `Zip318AnchorRefusal`, `Zip318PlanException`
    and `Zip318PlanRefusal`.
  - `Zip318Parameters` keeps the activation heights and gains `network`.
    It loses `isProvisional`, `nu63ActivationHeightOr`,
    `denomCapZatoshis`, `meanDelayBlocks`, `maxDelayBlocks`,
    `prepMeanDelayBlocks`, `prepMaxDelayBlocks`, `prepMiningMarginBlocks`,
    `prepActionsPerTransaction`, `expiryModulusBlocks`,
    `anchorBoundaryModulus` and `anchorAgeCapBoundaries`.
    `Zip318BlockSpacing` loses `advance` and `uniform`.
- **Breaking:** the capability matrix is removed: `ShieldedCapability`,
  `ShieldedCapabilityMatrix`, `CapabilitySurface`, `ShieldedPool`,
  `OrchardDataClassifier`, `OrchardParsedOnlyClassification` and
  `OrchardParsedDataSurface`. `NativeCapabilitySnapshot` reports what a
  native library can do.
- **Breaking:** `NativeCapability` loses `saplingScan`,
  `orchardCompactBlockParsing`, `orchardNoteDiscovery`,
  `ironwoodNoteDiscovery`, `saplingTransactionBuild` and
  `transparentTransactionBuild`, and gains `encryptedWalletDb`,
  `transactionRules`, `transparentInputDerivation`, `zip318Engine` and
  `zip318Scheduling`. `CapabilityStatus` loses `gated` and `parsedOnly`.
  A snapshot refuses a key it does not know, so this version reads the
  capabilities of the native library of `zcash_flutter` 0.0.5 and not of
  an earlier one.
- `ZcashTransactionHistory.fromWallet` reads the history rows of the
  wallet database. `ZcashHistoryEntry` gains `zip318Kind`, the database's
  classification of a ZIP 318 migration step, with `poolCrossingValue`
  and `ironwoodReceived`.
- `ZcashTransactionVersion` gains `v7`, and
  `ZcashTransparentBundleSummary.hasPq` says that a transaction has
  post-quantum inputs or outputs, which the summary's lists leave out.

## 0.0.10

- `zcashAddressIsTransparent` decodes the address: a P2PKH or P2SH address
  of mainnet, testnet or regtest, or a ZIP 320 TEX address, is
  transparent, and nothing else is. It took every address that starts with
  `t` to be one, so a memo to a ZIP 316 Revision 2 Unified Address with a
  transparent receiver, which starts with `tu`, was refused: by
  `parseZcashUri` and `formatZcashUri`, and by `IronwoodSendPlan` and
  `SaplingSendPlan`, though the payment goes to the address's Orchard or
  Sapling receiver. A Unified Address whose only receiver is transparent is
  no longer refused a memo when a request is read; `resolveProposalOutput`
  refuses it when the payment is routed.
- `fetchAddressUtxosInPages` stops at the first output above `chainHeight`
  and returns the outputs before it, where it failed. lightwalletd puts no
  upper height on the outputs it gives, so a block that paid the wallet
  between the tip read and the outputs read failed the transparent refresh;
  its output is now read by the next refresh.
- `ShieldedCapabilityMatrix.current` says a native Sapling transaction
  build needs the Sapling parameters and is refused without them, as it is
  in zcash_flutter 0.0.4. It said the build made placeholder proofs
  without them.
- The 0.0.9 entries are corrected. `getBlockRange` and
  `getBlockRangeByHeight` have no gRPC deadline in 0.0.9, which its Breaking
  entry said they had, but one of `rpcTimeout` on each block, where 0.0.8
  had none; and `socksProxy` takes a `Socks5Proxy` with credentials as well
  as one without.

## 0.0.9

- `Zip318MigrationPlan` reads a migration of Orchard funds to Ironwood as
  ZIP 318's reference engine draws it: the note-preparation transactions in
  layers (`Zip318PlannedPreparation`), each with its inputs
  (`Zip318PlannedInput`, a wallet note by index or an output of an earlier
  layer), its outputs (`Zip318PlannedOutput`) and its broadcast and expiry
  heights; the transfers, shuffled, with their amounts, funding values and
  heights (`Zip318PlannedTransfer`); the notes that fund a transfer as they
  are (`directFunding`); what stays in Orchard; and the fees. zcash_flutter's
  `planNativeZip318Migration` returns one.
- `LightwalletdClient.getBlockRange` and `getBlockRangeByHeight` fail when a
  block does not come within `rpcTimeout` of the one before it, or of the
  request, where 0.0.8 waited for as long as the server took. The
  deadline is on each block, not on the whole stream: a range is as long
  as its blocks are big, and one of full blocks over a slow link or Tor
  takes longer than any one deadline. The stream fails with a
  `LightwalletdClientException` whose `cause` is a `TimeoutException`.
- `Socks5Proxy` takes an optional `username` and `password`, which the
  connector offers with RFC 1929 authentication instead of none. Tor gives
  each pair of credentials circuits of its own, so a client made with a
  fresh pair shares no circuit with the others. A credential that is empty
  or over 255 bytes, or a username without a password, is refused with an
  `ArgumentError` when the connector is made, and a proxy that does not take
  the method, or refuses the credentials, fails the call with a
  `Socks5Exception` that says so.
- `fetchAddressUtxosInPages` refuses a full page that goes on past the
  height it starts at with no output the pages before it gave, as from a
  node that repeats itself, and takes `chainHeight`, above which it refuses
  an output. The lightwalletd transparent refresh passes the height of the
  tip it reads first. A node could keep the read going for as long as it
  answered, since `maxUtxos` counts only distinct outputs and a wallet can
  set none.
- Breaking: `Zip318TransferPlan.recipientAddress` is a `String?`, and
  `Zip318TransferPlan` and `Zip318TransferPlan.forTransfer` no longer
  require it. Null, the default, stands for the wallet's own internal
  Ironwood address, which ZIP 318 requires as the destination of a
  migration; zcash_flutter's builder derives that address from the seed.
- `fetchAddressUtxosInPages` reads the unspent outputs of a set of
  addresses a page at a time, in height order, and the lightwalletd
  transparent refresh reads through it, `utxoPageSize` (1000) at a time.
  `maxUtxos` defaults to 10000 and can be null for no bound. A refresh
  holds only the blocks it is built from, and reads the blocks since the
  last refresh only for outputs it held unspent that the node no longer
  reports, until it has found the spend of each. `fetchTransparentRefresh`
  and `fetchTransparentRefreshFromLightwalletd` take `knownSpentOutpoints`,
  spends the wallet already has from the history of its addresses, and do
  not look for those.
- `ZcashWalletSyncState.syncThrough` takes `witnessDepth`. With it, the
  sync carries the kept Ironwood witnesses (see `keepIronwoodWitnesses`)
  through the blocks it scans, from where Ironwood starts to that depth
  below the tip, so a restored wallet, or one refreshing after a pause,
  reads each block once. The note stores then get the notes as a scan
  without witnesses gives them. A scan with the witnesses that fails is
  run again without them, and the witnesses are dropped while the sync
  goes on. `ZcashChainSync` does this through the `ZcashSyncWitnessing` it
  takes as `witnessing`.
- `ZcashWalletSyncState.keepIronwoodWitnesses` brings the witnesses of the
  unspent Ironwood notes to the tree `depth` blocks below the wallet's
  position (`defaultWitnessDepth`, 3) and keeps them in the Ironwood note
  store, with the position they are rooted at saved beside the sync's own
  (`witnessedThrough`, `witnessedBlockHash`). The first call reads the
  blocks from the earliest unspent note, and each later call the blocks
  since the one before. The witnesses are dropped, and made again by the
  next call, when the chain no longer continues from where they are
  rooted, when a scan refuses one, and when a loaded state has them above
  its sync position. They stay when a server reports a lower tip than
  before but still serves the block they end on.
  `forgetIronwoodWitnesses` drops them, and
  `IronwoodNoteStore.replaceWitnesses` sets a store's witnesses.
- `LightwalletdClient` takes `socksProxy`, a `Socks5Proxy` such as the one
  Tor listens on. The proxy is given the host name and resolves it, so no
  DNS query leaves the machine, and TLS is negotiated with the server
  through the tunnel. A proxy that fails the handshake throws
  `Socks5Exception`. The package now depends on `http2` (`^2.3.1`).
- `IronwoodPendingSendState.dropSettledTransactions` empties the
  transaction of each pending send mined at least `settledConfirmations`
  (100) blocks below `chainHeight`, and records the height it was mined at
  as `IronwoodPendingSendRecord.settledHeight`. The mined height is the
  one `reconcileWithScan` confirmed, or the one `minedHeightOf` reports for
  the txid. A settled record keeps its amounts and recipients, and
  `reconcileWithScan` no longer checks its block.
- `zip318TransferFeeZatoshis` is the fee of one ZIP 318 transfer, and
  `Zip318Denominations.decomposeFunded` gives the denominations one note
  can fund when each transfer pays its fee from the change of the one
  before.
- `LightwalletdClient.getCompleteSubtreeRoots` returns the roots of the
  complete subtrees of 2^16 leaves of a pool's note commitment tree, as
  `ZcashSubtreeRoot` values with the height that completed each. A scan of
  no blocks takes them as `ScanInputEnvelope.subtreeRoots`
  (`ZcashSubtreeRoots`), checks them against the tree it starts from, and
  completes the tracked witnesses with them.
- `ZcashScannedNote.rcm` is the commitment randomness of a Sapling note
  from before ZIP 212, which has no rseed. The note stores keep it, and
  `SaplingNoteSet` counts such a note with a witness as spendable.
- `ZcashSpendMaterialRequest` names notes a wallet has already found
  (`ZcashSpendNoteIdentity`) and an anchor height, to reacquire their
  witnesses and note data for one build.
  `ZcashSpendMaterialRequest.forPool` takes Sapling, Orchard or Ironwood
  notes, and `ZcashSpendMaterialRequest.ironwood` Ironwood notes.
  `ZcashSpendMaterial` is the result, with the pool's anchor; it has no
  JSON form and is meant to be dropped after the build. zcash_flutter's
  `acquireNativeSpendMaterial` produces it.
- `ZcashTrackedWitnesses` holds note commitment witnesses by pool. A scan
  given them in `ScanInputEnvelope.trackedWitnesses` (also taken by
  `encodeVersionedCompactBlocksForScan` and
  `ZcashLightwalletdSyncCursor.scanInputFor`) returns them advanced over
  its blocks in `ZcashScanResult.advancedWitnesses`, so the witnesses of a
  long range can be had by scanning it in pieces.
- Breaking: the dependency constraints move down to `grpc: ^4.2.0` and
  `protobuf: ^4.1.0`, from `^5.1.0` and `^6.0.0`, so the package resolves
  next to dependencies that are still on grpc 4 and protobuf 4. An
  application that needs grpc 5 or protobuf 6 cannot use this release.
  The lightwalletd stubs in `lib/src/grpc` are generated again from the
  same proto sources with `protoc_plugin` 22.1.0; the message classes keep
  their names and fields and gain `createRepeated`.
- `IronwoodPaymentBatchPlan` and `IronwoodPreparedPayments` plan and check
  one transaction that pays an ordered list of recipients from Ironwood
  notes, and `IronwoodBuildResult.ironwoodOutputs` counts a build's
  Ironwood outputs. A pending send records each output it pays, with its
  receiver and memo, as an `IronwoodPendingPaymentOutput`
  (`IronwoodPendingSendState.addPreparedPayments` and
  `requireBroadcastablePayments`), and `recoverInterruptedSubmissions`
  marks a send whose submission was interrupted as indeterminate.
- `ZcashTransparentBundleSummary` lists a transaction's transparent
  `inputs` (`ZcashTransparentInputSummary`) and `outputs`
  (`ZcashTransparentOutputSummary`) and whether it is coinbase.
  `ZcashTransparentRefresh.historicalOutputs` carries outputs the wallet
  received and spent between two refreshes, which the caller reads from
  the history of its addresses, so the transparent state and history
  include them.
- `broadcastIronwoodPayment` submits an `IronwoodPreparedPayment` as
  `broadcastIronwoodSend` submits a send, and returns an
  `IronwoodPaymentBroadcastReceipt`. `IronwoodPendingSendState` records
  such payments (`addPreparedPayment`, `requireBroadcastablePayment`),
  including those to a transparent or Sapling recipient.
- Breaking: `LightwalletdClient` gives `getInfo`, `getLatestBlock`,
  `getBlock`, `getTaddressUtxos` and `getAddressUtxos` a gRPC timeout of
  `rpcTimeout`, 30 seconds by default, where 0.0.8 set none.
  `LightwalletdClient` and `LightwalletdClient.fromStub` take
  `rpcTimeout`.
- `ZcashTransparentState` keeps a wallet's transparent receivers
  (`ZcashTransparentReceiver`) and outputs, spent and unspent, with the
  canonical block of each. `refreshTransparentStateFromLightwalletd`, or
  `fetchTransparentRefresh` and `applyRefresh`, brings it to the tip, and
  `rollbackTo` rolls it back to a block. `ZcashWalletSyncState` saves it
  as `transparent` and refuses one of another network or account
  fingerprint; `balance()` counts its coins when no coin set is passed,
  and `history()` lists its transactions, with `timestamp` and
  `feeZatoshis` on `ZcashHistoryEntry`. `ZcashTransparentState.fromAccount`
  takes the fingerprint from `ZcashAccountMetadata.fingerprint`.
  `LightwalletdClient` adds `getAddressUtxos` and a `poolTypes` filter on
  `getBlockRangeByHeight`, which it refuses for a server that reports a
  lightwallet protocol older than v0.4.0. `TransparentInputSelection`
  orders coins of equal value by outpoint.
- `parseZcashUri` follows ZIP 321 strictly and returns null for URIs 0.0.8
  accepted: one with a fragment or a second `?`; an address that is not
  letters and digits; a parameter index of 0, with a leading zero or above
  9999; a repeated parameter; an `address`, `amount`, `memo`, `label` or
  `message` without `=`; an amount with more than 8 decimals or above
  `maxMoneyZatoshis`; a memo that is not base64url or that is paid to a
  transparent address; a `req-` parameter; or a value with characters
  ZIP 321 does not allow. `formatZcashUri` throws `ArgumentError` for an
  address, amount, memo or extra parameter that ZIP 321 does not allow
  and for more than 10000 payments, and writes the first payment of a
  request without an index, where 0.0.8 wrote `.0`.
- `SaplingPaymentPlan` and `SaplingPreparedPayment` plan and check a
  payment from Sapling notes to an Ironwood recipient, with any change
  paid back to Sapling. The check expects the two Sapling outputs the
  builder pads to, with or without change. `SaplingSendPlan.fromScan`
  takes `reservations` (`SaplingNoteReservations`), and
  `IronwoodPendingSendState` records these payments too
  (`addPreparedSaplingPayment`, `requireBroadcastableSaplingPayment`,
  `reservedSaplingNullifiersAt`), with the pool each record spends from as
  `IronwoodPendingSendRecord.sourcePool` (`ShieldedPendingSourcePool`).
- Breaking: `ZcashWalletSyncState` and `ZcashWalletSyncState.atBirthday`
  take a required `network`, which the state saves, and `syncThrough`
  refuses a `network` other than the wallet's.
  `ZcashWalletSyncState.fromJson` refuses a document written by 0.0.8
  (`wallet_sync_version` 1) or one without a network, so a wallet state
  saved with 0.0.8 does not load. `ZcashWalletSyncState.version` is now 3.
- The note stores keep each note's witness and the hash of the block of
  each note and spend (`blockHash` on `ZcashScannedNote`,
  `ZcashObservedSpend` and `ZcashHistoryEntry`). A sync takes the hash
  from its compact-block source (`ZcashLightwalletdScanSource.blockHashAt`)
  and fails when the source has none, and a store refuses a block hash
  that changes without a rollback. A note store written by 0.0.8 still
  loads. `zcashAccountFingerprint` and `ZcashAccountMetadata.fingerprint`
  derive an account fingerprint from the network, account index and UFVK.
- Breaking: `ProposalOutputPool` has a new value, `ironwood`, which an
  exhaustive `switch` over it has to handle.
- `resolveProposalOutput` checks a `ProposalRecipient` against its address
  metadata and picks the receiver to pay in ZIP 316 order: a Unified
  Address's Orchard receiver becomes an Ironwood output, then Sapling,
  then transparent. It returns a `ProposalOutput`, or throws
  `ProposalRoutingException` (`ProposalRoutingRefusal`) for another
  network, an expired address, a transaction expiry past the address's,
  an address with a time expiry and no current time, an Orchard output, a
  TEX address or a memo to a transparent output.
  `ZcashUnifiedAddressReceiver.address` is a receiver's own encoding.
  `IronwoodPaymentPlan` and `IronwoodPreparedPayment` plan and check a
  payment from Ironwood notes to any of these pools.
- `IronwoodPendingSendState` keeps the Ironwood sends a wallet has built,
  as `IronwoodPendingSendRecord`s, and reserves their notes until they
  expire: `IronwoodSendPlan.fromScan` takes it as `reservations`
  (`IronwoodNoteReservations`). `broadcastIronwoodSend` takes it as
  `pendingSends` and records each step of a broadcast, and
  `reconcileWithScan` marks a send confirmed when a scan shows its spends
  in a block the chain still holds. `ZcashWalletSyncState` saves it as
  `pendingIronwoodSends`. `IronwoodBroadcastException` messages no longer
  include the node's error or the txid it acknowledged; `cause` still
  carries them.

## 0.0.8

First release of the pure Dart package.

- `ZebraClient` and `ZcashdWalletClient` over JSON-RPC, `LightwalletdClient`
  over gRPC with the lightwalletd protocol at v0.4.1 plus the NU6.3 Ironwood
  fields.
- Account, key, address and proposal models, including ZIP 316 Revision 2
  address metadata and ZIP 321 payment requests.
- Note, balance and transaction-history accumulation across scans for the
  transparent, Sapling, Orchard and Ironwood pools.
- Wallet sync from lightwalletd with reorg recovery.
- ZIP 318 Orchard to Ironwood migration planning with per-network parameters.

## 0.0.1-dev.1

- Placeholder release.
