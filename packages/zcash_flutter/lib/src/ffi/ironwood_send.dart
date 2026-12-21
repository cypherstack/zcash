import 'dart:typed_data';

import 'package:zcash/zcash.dart';

import '../sapling_proving_parameters.dart';
import 'address_utils.dart';
import 'ironwood_build_request.dart';
import 'native_result.dart';
import 'transparent_build_request.dart';
import 'zcash_ffi_bindings.dart';

class IronwoodPaymentNativeRequest {
  const IronwoodPaymentNativeRequest({
    required this.targetHeight,
    required this.expiryHeight,
    required this.anchorHex,
    this.saplingSpends = const [],
    required this.ironwoodSpends,
    required this.outputs,
    required this.ironwoodOutput,
    this.additionalIronwoodOutputs = const [],
    this.ironwoodChangeZatoshis,
    this.provingParameters,
  });

  final int targetHeight;
  final int? expiryHeight;
  final String anchorHex;
  final List<IronwoodBuildSpendNote> saplingSpends;
  final List<IronwoodBuildIronwoodSpendNote> ironwoodSpends;
  final List<TransparentBuildOutput> outputs;
  final IronwoodBuildOutput ironwoodOutput;
  final List<IronwoodBuildOutput> additionalIronwoodOutputs;
  final int? ironwoodChangeZatoshis;
  final SaplingProvingParameters? provingParameters;
}

abstract interface class IronwoodPaymentBackend {
  IronwoodFeeQuote quote(IronwoodPaymentNativeRequest request);

  IronwoodBuildResult build(IronwoodPaymentNativeRequest request);
}

class _NativeIronwoodPaymentBackend implements IronwoodPaymentBackend {
  const _NativeIronwoodPaymentBackend({
    required this.network,
    required this.seedHex,
    required this.account,
    required this.regtestNu63ActivationHeight,
    required this.spendParamsPath,
    required this.outputParamsPath,
    required this.now,
    required this.bindings,
  });

  final ZcashNetwork network;
  final String seedHex;
  final int account;
  final int? regtestNu63ActivationHeight;
  final String? spendParamsPath;
  final String? outputParamsPath;
  final DateTime? now;
  final ZcashFfiBindings? bindings;

  @override
  IronwoodFeeQuote quote(IronwoodPaymentNativeRequest request) =>
      quoteNativeIronwoodFee(
        network: network,
        targetHeight: request.targetHeight,
        expiryHeight: request.expiryHeight,
        regtestNu63ActivationHeight: regtestNu63ActivationHeight,
        anchor: IronwoodAnchorSource.anchor(request.anchorHex),
        inputs: const [],
        outputs: request.outputs,
        saplingSpends: request.saplingSpends,
        ironwoodSpends: request.ironwoodSpends,
        ironwoodOutput: request.ironwoodOutput,
        additionalIronwoodOutputs: request.additionalIronwoodOutputs,
        ironwoodChangeZatoshis: request.ironwoodChangeZatoshis,
        seedHex: seedHex,
        account: account,
        spendParamsPath:
            request.provingParameters?.spendParamsPath ?? spendParamsPath,
        outputParamsPath:
            request.provingParameters?.outputParamsPath ?? outputParamsPath,
        now: now,
        allowExperimentalIronwoodBuild: true,
        bindings: bindings,
      );

  @override
  IronwoodBuildResult build(IronwoodPaymentNativeRequest request) =>
      buildNativeIronwoodTransaction(
        network: network,
        targetHeight: request.targetHeight,
        expiryHeight: request.expiryHeight,
        regtestNu63ActivationHeight: regtestNu63ActivationHeight,
        anchor: IronwoodAnchorSource.anchor(request.anchorHex),
        inputs: const [],
        outputs: request.outputs,
        saplingSpends: request.saplingSpends,
        ironwoodSpends: request.ironwoodSpends,
        ironwoodOutput: request.ironwoodOutput,
        additionalIronwoodOutputs: request.additionalIronwoodOutputs,
        ironwoodChangeZatoshis: request.ironwoodChangeZatoshis,
        seedHex: seedHex,
        account: account,
        spendParamsPath:
            request.provingParameters?.spendParamsPath ?? spendParamsPath,
        outputParamsPath:
            request.provingParameters?.outputParamsPath ?? outputParamsPath,
        now: now,
        allowExperimentalIronwoodBuild: true,
        bindings: bindings,
      );
}

/// Builds the post-NU6.3 Path B shape: Sapling spends, an Ironwood payment,
/// and any remainder returned to a Sapling change receiver.
///
/// With [toInternalAddress] the Ironwood output is paid to the wallet's
/// internal address, which the native builder derives from [seedHex], and
/// [output] gives its amount and memo and the checks of the build only: a
/// move of the wallet's own funds, whose destination ZIP 318 asks to be that
/// address.
///
/// With [sweep], [scan] must contain exactly the notes selected for a move
/// to the internal address. The builder sends their full value less its
/// ZIP 317 fee. The result must match [output] without any Sapling change.
SaplingPreparedPayment prepareNativeSaplingPayment({
  required ZcashScanResult scan,
  required ProposalOutput output,
  required String saplingChangeAddress,
  required int targetHeight,
  required int expiryHeight,
  required SaplingProvingParameters provingParameters,
  ZcashNetwork network = ZcashNetwork.mainnet,
  String seedHex = '',
  int account = 0,
  SaplingNoteReservations? reservations,
  int? maxNotes,
  int? regtestNu63ActivationHeight,
  DateTime? now,
  bool allowExperimentalIronwoodBuild = false,
  ZcashFfiBindings? bindings,
  IronwoodPaymentBackend? backend,
  bool toInternalAddress = false,
  bool sweep = false,
}) {
  if (sweep && !toInternalAddress) {
    throw ArgumentError('a Sapling sweep requires the internal address');
  }
  if (backend == null && !allowExperimentalIronwoodBuild) {
    throw StateError(
      'prepareNativeSaplingPayment is native-backed; set '
      'allowExperimentalIronwoodBuild: true to opt in',
    );
  }
  if (backend == null && seedHex.isEmpty) {
    throw ArgumentError.value(
      seedHex,
      'seedHex',
      'Sapling-funded payment proving requires the wallet seed',
    );
  }
  if (output.actualOutputPool != ProposalOutputPool.ironwood) {
    throw ArgumentError(
      'Sapling-funded post-NU6.3 Path B requires an actual Ironwood output',
    );
  }
  final addressNetwork = switch (network) {
    ZcashNetwork.mainnet => ZcashAddressNetwork.mainnet,
    ZcashNetwork.testnet => ZcashAddressNetwork.testnet,
    ZcashNetwork.regtest => ZcashAddressNetwork.regtest,
  };
  if (output.network != addressNetwork ||
      output.targetHeight != targetHeight ||
      output.transactionExpiryHeight != expiryHeight) {
    throw StateError(
      'the resolved output network, target, or expiry does not match this build',
    );
  }
  final addressExpiryTime = output.addressExpiryTime;
  if (addressExpiryTime != null) {
    final buildTime = now;
    if (buildTime == null ||
        buildTime.toUtc().millisecondsSinceEpoch ~/ 1000 > addressExpiryTime) {
      throw StateError(
        'the recipient time expiry must be checked immediately before proving',
      );
    }
  }
  final saplingAnchor = scan.saplingAnchor;
  if (saplingAnchor == null) {
    throw SaplingSendException(
      SaplingSendRefusal.noSaplingAnchor,
      'the scan reports no Sapling anchor',
    );
  }
  final ironwoodAnchor =
      scan.ironwoodAnchor ?? (sweep ? orchardFamilyEmptyTreeRootHex : null);
  if (ironwoodAnchor == null) {
    throw IronwoodSendException(
      IronwoodSendRefusal.noIronwoodAnchor,
      'the scan reports no Ironwood anchor for the destination output',
    );
  }
  final native =
      backend ??
      _NativeIronwoodPaymentBackend(
        network: network,
        seedHex: seedHex,
        account: account,
        regtestNu63ActivationHeight: regtestNu63ActivationHeight,
        spendParamsPath: null,
        outputParamsPath: null,
        now: now,
        bindings: bindings,
      );

  List<IronwoodBuildSpendNote> spendNotes(Iterable<ZcashScannedNote> notes) => [
    for (final note in notes)
      IronwoodBuildSpendNote.fromScannedNote(note, anchorHex: saplingAnchor),
  ];

  IronwoodPaymentNativeRequest requestFor(
    Iterable<ZcashScannedNote> notes, {
    required int? changeZatoshis,
  }) => IronwoodPaymentNativeRequest(
    targetHeight: targetHeight,
    expiryHeight: expiryHeight,
    anchorHex: ironwoodAnchor,
    saplingSpends: spendNotes(notes),
    ironwoodSpends: const [],
    outputs: changeZatoshis == null
        ? const []
        : [
            TransparentBuildOutput(
              address: saplingChangeAddress,
              valueZatoshis: changeZatoshis,
            ),
          ],
    ironwoodOutput: toInternalAddress
        ? IronwoodBuildOutput.internal(
            valueZatoshis: sweep ? null : output.amountZatoshis,
            memoHex: _memoHex(output.memo),
          )
        : IronwoodBuildOutput(
            address: output.receiverAddress,
            valueZatoshis: output.amountZatoshis,
            memoHex: _memoHex(output.memo),
          ),
    provingParameters: provingParameters,
  );

  int quoteFor(List<ZcashScannedNote> notes) {
    // The approved sweep amount fixes the fee for the whole set. Check
    // the builder's quote for that set once, after checking reservations.
    if (sweep) return scan.totalValue - output.amountZatoshis;
    final withChange = native
        .quote(requestFor(notes, changeZatoshis: 1))
        .feeZatoshis;
    final input = notes.fold(0, (sum, note) => sum + note.value);
    final changeWith = input - output.amountZatoshis - withChange;
    if (changeWith > 0) return withChange;
    final withoutChange = native
        .quote(requestFor(notes, changeZatoshis: null))
        .feeZatoshis;
    return input - output.amountZatoshis - withoutChange == 0
        ? withoutChange
        : withChange;
  }

  final plan = SaplingPaymentPlan.fromScan(
    scan: scan,
    output: output,
    saplingChangeAddress: saplingChangeAddress,
    targetHeight: targetHeight,
    expiryHeight: expiryHeight,
    reservations: reservations,
    maxNotes: maxNotes,
    feeForSpends: quoteFor,
  );
  if (sweep &&
      (plan.spentNullifiers.length != scan.notes.length ||
          plan.changeZatoshis != 0)) {
    throw SaplingSendException(
      SaplingSendRefusal.planBuildMismatch,
      'a sweep must spend every selected Sapling note without change',
    );
  }
  final buildRequest = requestFor(
    plan.notes,
    changeZatoshis: plan.changeZatoshis > 0 ? plan.changeZatoshis : null,
  );
  final finalQuote = native.quote(buildRequest);
  if (finalQuote.feeZatoshis != plan.feeZatoshis ||
      finalQuote.feeRule != 'zip317') {
    throw SaplingSendException(
      SaplingSendRefusal.planBuildMismatch,
      'the final native ZIP 317 quote differs from note selection; rebuild '
      'instead of silently changing the approved fee',
    );
  }
  final transaction = native.build(buildRequest);
  return SaplingPreparedPayment(plan: plan, transaction: transaction);
}

/// Plans, quotes, and builds one post-NU6.3 payment funded by Ironwood notes.
/// Address decoding and receiver selection must already have produced [output].
///
/// Its change is paid to the wallet's internal Ironwood address, which the
/// native builder derives from [seedHex], with the internal outgoing viewing
/// key, whichever pool [output] pays.
IronwoodPreparedPayment prepareNativeIronwoodPayment({
  required ZcashScanResult scan,
  required ProposalOutput output,
  required int targetHeight,
  required int expiryHeight,
  ZcashNetwork network = ZcashNetwork.mainnet,
  String seedHex = '',
  int account = 0,
  IronwoodNoteReservations? reservations,
  int? maxNotes,
  int? regtestNu63ActivationHeight,
  SaplingProvingParameters? provingParameters,
  @Deprecated('Use provingParameters') String? spendParamsPath,
  @Deprecated('Use provingParameters') String? outputParamsPath,
  DateTime? now,
  bool allowExperimentalIronwoodBuild = false,
  ZcashFfiBindings? bindings,
  IronwoodPaymentBackend? backend,
}) {
  if (provingParameters != null &&
      (spendParamsPath != null || outputParamsPath != null)) {
    throw ArgumentError(
      'provingParameters cannot be combined with legacy parameter paths',
    );
  }
  if ((spendParamsPath == null) != (outputParamsPath == null)) {
    throw ArgumentError(
      'legacy Sapling proving-parameter paths must be supplied as a pair',
    );
  }
  if (backend == null && !allowExperimentalIronwoodBuild) {
    throw StateError(
      'prepareNativeIronwoodPayment is native-backed; set '
      'allowExperimentalIronwoodBuild: true to opt in',
    );
  }
  final addressNetwork = switch (network) {
    ZcashNetwork.mainnet => ZcashAddressNetwork.mainnet,
    ZcashNetwork.testnet => ZcashAddressNetwork.testnet,
    ZcashNetwork.regtest => ZcashAddressNetwork.regtest,
  };
  if (output.network != addressNetwork ||
      output.targetHeight != targetHeight ||
      output.transactionExpiryHeight != expiryHeight) {
    throw StateError(
      'the resolved output was validated for ${output.network.name} at target '
      '${output.targetHeight} with transaction expiry '
      '${output.transactionExpiryHeight}; re-resolve it for this build',
    );
  }
  final addressExpiryTime = output.addressExpiryTime;
  if (addressExpiryTime != null) {
    final buildTime = now;
    if (buildTime == null) {
      throw StateError(
        'the recipient has a time expiry; supply now when building so it can '
        'be checked again immediately before proving',
      );
    }
    if (buildTime.toUtc().millisecondsSinceEpoch ~/ 1000 > addressExpiryTime) {
      throw StateError(
        'the recipient address expired before the transaction was built; '
        'resolve the payment again',
      );
    }
  }
  final native =
      backend ??
      _NativeIronwoodPaymentBackend(
        network: network,
        seedHex: seedHex,
        account: account,
        regtestNu63ActivationHeight: regtestNu63ActivationHeight,
        spendParamsPath: spendParamsPath,
        outputParamsPath: outputParamsPath,
        now: now,
        bindings: bindings,
      );

  List<TransparentBuildOutput> paymentOutputs() =>
      output.actualOutputPool == ProposalOutputPool.ironwood
      ? const []
      : [
          TransparentBuildOutput(
            address: output.receiverAddress,
            valueZatoshis: output.amountZatoshis,
            memoHex: _memoHex(output.memo),
          ),
        ];

  List<IronwoodBuildIronwoodSpendNote> spendNotes(
    Iterable<ZcashScannedNote> notes,
    String anchor,
  ) => [
    for (final note in notes)
      IronwoodBuildIronwoodSpendNote.fromScannedNote(note, anchorHex: anchor),
  ];

  final anchor = scan.ironwoodAnchor;
  if (anchor == null) {
    throw IronwoodSendException(
      IronwoodSendRefusal.noIronwoodAnchor,
      'the scan reports no Ironwood anchor',
    );
  }
  final plan = IronwoodPaymentPlan.fromScan(
    scan: scan,
    output: output,
    targetHeight: targetHeight,
    expiryHeight: expiryHeight,
    reservations: reservations,
    maxNotes: maxNotes,
    feeForSpends: (notes) => native
        .quote(
          IronwoodPaymentNativeRequest(
            targetHeight: targetHeight,
            expiryHeight: expiryHeight,
            anchorHex: anchor,
            ironwoodSpends: spendNotes(notes, anchor),
            outputs: paymentOutputs(),
            ironwoodOutput:
                output.actualOutputPool == ProposalOutputPool.ironwood
                ? IronwoodBuildOutput(address: output.receiverAddress)
                : const IronwoodBuildOutput.internal(),
            provingParameters: provingParameters,
          ),
        )
        .feeZatoshis,
  );
  final paysIronwood = output.actualOutputPool == ProposalOutputPool.ironwood;
  final transaction = native.build(
    IronwoodPaymentNativeRequest(
      targetHeight: plan.targetHeight,
      expiryHeight: plan.expiryHeight,
      anchorHex: plan.anchorHex,
      ironwoodSpends: spendNotes(plan.notes, plan.anchorHex),
      outputs: paymentOutputs(),
      ironwoodOutput: paysIronwood
          ? IronwoodBuildOutput(
              address: output.receiverAddress,
              valueZatoshis: plan.amountZatoshis,
              memoHex: _memoHex(output.memo),
            )
          : IronwoodBuildOutput.internal(valueZatoshis: plan.changeZatoshis),
      ironwoodChangeZatoshis: paysIronwood && plan.changeZatoshis > 0
          ? plan.changeZatoshis
          : null,
      provingParameters: provingParameters,
    ),
  );
  return IronwoodPreparedPayment(plan: plan, transaction: transaction);
}

/// Plans and builds one exact transaction for an ordered set of recipients.
/// Its change is paid to the wallet's internal Ironwood address, as that of
/// [prepareNativeIronwoodPayment] is.
IronwoodPreparedPayments prepareNativeIronwoodPayments({
  required ZcashScanResult scan,
  required List<ProposalOutput> outputs,
  required int targetHeight,
  required int expiryHeight,
  ZcashNetwork network = ZcashNetwork.mainnet,
  String seedHex = '',
  int account = 0,
  IronwoodNoteReservations? reservations,
  int? maxNotes,
  int? regtestNu63ActivationHeight,
  SaplingProvingParameters? provingParameters,
  DateTime? now,
  bool allowExperimentalIronwoodBuild = false,
  ZcashFfiBindings? bindings,
  IronwoodPaymentBackend? backend,
}) {
  if (outputs.isEmpty) {
    throw ArgumentError.value(outputs, 'outputs', 'must not be empty');
  }
  if (backend == null && !allowExperimentalIronwoodBuild) {
    throw StateError(
      'prepareNativeIronwoodPayments is native-backed; set '
      'allowExperimentalIronwoodBuild: true to opt in',
    );
  }
  final addressNetwork = switch (network) {
    ZcashNetwork.mainnet => ZcashAddressNetwork.mainnet,
    ZcashNetwork.testnet => ZcashAddressNetwork.testnet,
    ZcashNetwork.regtest => ZcashAddressNetwork.regtest,
  };
  for (final output in outputs) {
    if (output.network != addressNetwork ||
        output.targetHeight != targetHeight ||
        output.transactionExpiryHeight != expiryHeight) {
      throw StateError(
        'every resolved output must match this build network, target, and expiry',
      );
    }
    final addressExpiryTime = output.addressExpiryTime;
    if (addressExpiryTime != null &&
        (now == null ||
            now.toUtc().millisecondsSinceEpoch ~/ 1000 > addressExpiryTime)) {
      throw StateError(
        'every recipient time expiry must be checked immediately before proving',
      );
    }
  }
  final native =
      backend ??
      _NativeIronwoodPaymentBackend(
        network: network,
        seedHex: seedHex,
        account: account,
        regtestNu63ActivationHeight: regtestNu63ActivationHeight,
        spendParamsPath: null,
        outputParamsPath: null,
        now: now,
        bindings: bindings,
      );
  final anchor = scan.ironwoodAnchor;
  if (anchor == null) {
    throw IronwoodSendException(
      IronwoodSendRefusal.noIronwoodAnchor,
      'the scan reports no Ironwood anchor',
    );
  }
  final ironwoodPayments = outputs
      .where((output) => output.actualOutputPool == ProposalOutputPool.ironwood)
      .toList();
  final ordinaryPayments = outputs
      .where((output) => output.actualOutputPool != ProposalOutputPool.ironwood)
      .toList();

  List<IronwoodBuildIronwoodSpendNote> spendNotes(
    Iterable<ZcashScannedNote> notes,
  ) => [
    for (final note in notes)
      IronwoodBuildIronwoodSpendNote.fromScannedNote(note, anchorHex: anchor),
  ];

  IronwoodBuildOutput buildOutput(ProposalOutput output) => IronwoodBuildOutput(
    address: output.receiverAddress,
    valueZatoshis: output.amountZatoshis,
    memoHex: _memoHex(output.memo),
  );

  IronwoodPaymentNativeRequest requestFor(
    Iterable<ZcashScannedNote> notes, {
    required int? changeZatoshis,
  }) {
    final paymentOutputs = [
      for (final output in ironwoodPayments) buildOutput(output),
    ];
    final primary = paymentOutputs.isEmpty
        ? IronwoodBuildOutput.internal(valueZatoshis: changeZatoshis)
        : paymentOutputs.first;
    return IronwoodPaymentNativeRequest(
      targetHeight: targetHeight,
      expiryHeight: expiryHeight,
      anchorHex: anchor,
      ironwoodSpends: spendNotes(notes),
      outputs: [
        for (final output in ordinaryPayments)
          TransparentBuildOutput(
            address: output.receiverAddress,
            valueZatoshis: output.amountZatoshis,
            memoHex: _memoHex(output.memo),
          ),
      ],
      ironwoodOutput: primary,
      additionalIronwoodOutputs: paymentOutputs.skip(1).toList(),
      ironwoodChangeZatoshis: paymentOutputs.isNotEmpty ? changeZatoshis : null,
      provingParameters: provingParameters,
    );
  }

  final amount = outputs.fold(0, (sum, output) => sum + output.amountZatoshis);
  int feeFor(List<ZcashScannedNote> notes) {
    final input = notes.fold(0, (sum, note) => sum + note.value);
    final withChange = native
        .quote(requestFor(notes, changeZatoshis: 1))
        .feeZatoshis;
    if (input - amount - withChange > 0) return withChange;
    if (ironwoodPayments.isEmpty) return withChange;
    final withoutChange = native
        .quote(requestFor(notes, changeZatoshis: null))
        .feeZatoshis;
    return input - amount - withoutChange == 0 ? withoutChange : withChange;
  }

  final plan = IronwoodPaymentBatchPlan.fromScan(
    scan: scan,
    outputs: outputs,
    targetHeight: targetHeight,
    expiryHeight: expiryHeight,
    reservations: reservations,
    maxNotes: maxNotes,
    feeForSpends: feeFor,
  );
  final buildRequest = requestFor(
    plan.notes,
    // Payments that all leave the pool and spend their notes exactly have
    // no change: the builder is then asked for an Ironwood output of zero,
    // which it leaves out.
    changeZatoshis: plan.changeZatoshis > 0 || ironwoodPayments.isEmpty
        ? plan.changeZatoshis
        : null,
  );
  final finalQuote = native.quote(buildRequest);
  if (finalQuote.feeZatoshis != plan.feeZatoshis ||
      finalQuote.feeRule != 'zip317') {
    throw IronwoodSendException(
      IronwoodSendRefusal.planBuildMismatch,
      'the final native ZIP 317 quote differs from note selection',
    );
  }
  return IronwoodPreparedPayments(
    plan: plan,
    transaction: native.build(buildRequest),
  );
}

IronwoodPreparedSend prepareNativeIronwoodSend({
  required ZcashNetwork network,
  required ZcashScanResult scan,
  required String toAddress,
  required int amountZatoshis,
  required int targetHeight,
  required String seedHex,
  int account = 0,
  Iterable<IronwoodSendPlan> inFlight = const [],
  IronwoodNoteReservations? reservations,
  int? maxNotes,
  int? expiryHeight,
  Uint8List? memo,
  int? regtestNu63ActivationHeight,
  DateTime? now,
  bool allowExperimentalIronwoodBuild = false,
  ZcashFfiBindings? bindings,
}) {
  if (!allowExperimentalIronwoodBuild) {
    throw StateError(
      'prepareNativeIronwoodSend is experimental and native-backed; set '
      'allowExperimentalIronwoodBuild: true to opt in. It requires a native '
      'library built with the off-by-default ironwood-tx-build feature, and it '
      'does not broadcast: the caller submits the transaction and is '
      'responsible for not spending its notes again until it is mined.',
    );
  }

  final plan = IronwoodSendPlan.fromScan(
    scan: scan,
    recipientAddress: toAddress,
    amountZatoshis: amountZatoshis,
    targetHeight: targetHeight,
    expiryHeight: expiryHeight,
    inFlight: inFlight,
    reservations: reservations,
    maxNotes: maxNotes,
    memo: memo,
    feeForSpends: (spends) => quoteNativeIronwoodFee(
      network: network,
      targetHeight: targetHeight,
      expiryHeight: expiryHeight,
      regtestNu63ActivationHeight: regtestNu63ActivationHeight,
      anchor: IronwoodAnchorSource.anchor(scan.ironwoodAnchor!),
      inputs: const [],
      ironwoodSpends: [
        for (final note in spends)
          IronwoodBuildIronwoodSpendNote.fromScannedNote(
            note,
            anchorHex: scan.ironwoodAnchor!,
          ),
      ],
      ironwoodOutput: IronwoodBuildOutput(
        address: toAddress,
        memoHex: _memoHex(memo),
      ),
      seedHex: seedHex,
      account: account,
      now: now,
      allowExperimentalIronwoodBuild: true,
      bindings: bindings,
    ).feeZatoshis,
  );

  final transaction = buildNativeIronwoodTransaction(
    network: network,
    targetHeight: plan.targetHeight,
    expiryHeight: plan.expiryHeight,
    regtestNu63ActivationHeight: regtestNu63ActivationHeight,
    anchor: IronwoodAnchorSource.anchor(plan.anchorHex),
    inputs: const [],
    ironwoodSpends: [
      for (final note in plan.notes)
        IronwoodBuildIronwoodSpendNote.fromScannedNote(
          note,
          anchorHex: plan.anchorHex,
        ),
    ],
    ironwoodOutput: IronwoodBuildOutput(
      address: plan.recipientAddress,
      valueZatoshis: plan.amountZatoshis,
      memoHex: plan.memoHex,
    ),
    ironwoodChangeZatoshis: plan.changeZatoshis,
    seedHex: seedHex,
    account: account,
    now: now,
    allowExperimentalIronwoodBuild: true,
    bindings: bindings,
  );

  return IronwoodPreparedSend(plan: plan, transaction: transaction);
}

/// The root of an empty depth-32 Orchard-family tree, Orchard and Ironwood
/// alike (`Anchor::empty_tree`, from the orchard crate's test vectors).
const String orchardFamilyEmptyTreeRootHex =
    'ae2935f1dfd8a24aed7c70df7de3a668eb7a49b1319880dde2bbd9031ae5d82f';

/// The roots of the two trees in [anchors], computed natively: a scan of no
/// blocks from those frontiers reports exactly their roots.
({String orchardAnchorHex, String ironwoodAnchorHex}) nativeZip318BoundaryRoots(
  Zip318BoundaryAnchors anchors, {
  required String ufvk,
  required String network,
  ZcashFfiBindings? bindings,
}) {
  final orchardTree = anchors.orchardTreeHex.isEmpty
      ? null
      : anchors.orchardTreeHex;
  final ironwoodTree = anchors.ironwoodTreeIsEmpty
      ? null
      : anchors.ironwoodTreeHex;
  ZcashScanResult? scan;
  if (orchardTree != null || ironwoodTree != null) {
    scan = scanCompactBlocks(
      ufvk: ufvk,
      network: network,
      blocks: const [],
      includeOrchardWitnesses: true,
      priorOrchardFrontier: orchardTree,
      priorIronwoodFrontier: ironwoodTree,
      bindings: bindings,
    );
  }
  // A frontier of size zero reports no root; that is the empty tree's.
  return (
    orchardAnchorHex: scan?.orchardAnchor ?? orchardFamilyEmptyTreeRootHex,
    ironwoodAnchorHex: scan?.ironwoodAnchor ?? orchardFamilyEmptyTreeRootHex,
  );
}

/// [Zip318TransferPlan.forTransfer] with the anchor roots computed from the
/// boundary tree state in [anchors], so the roots cannot drift from the
/// height they are checked against. Leave [recipientAddress] null for the
/// internal address ZIP 318 requires: see [Zip318TransferPlan.recipientAddress].
Zip318TransferPlan planNativeZip318Transfer({
  required Zip318ScheduledTransfer transfer,
  required Zip318FundingSelection funding,
  required Zip318BoundaryAnchors anchors,
  required int observedTipHeight,
  String? recipientAddress,
  required String ufvk,
  required String network,
  int? activationHeight,
  Zip318Parameters? parameters,
  ZcashFfiBindings? bindings,
}) {
  final roots = nativeZip318BoundaryRoots(
    anchors,
    ufvk: ufvk,
    network: network,
    bindings: bindings,
  );
  return Zip318TransferPlan.forTransfer(
    transfer: transfer,
    funding: funding,
    anchorHeight: anchors.boundaryHeight,
    orchardAnchorHex: roots.orchardAnchorHex,
    ironwoodAnchorHex: roots.ironwoodAnchorHex,
    observedTipHeight: observedTipHeight,
    recipientAddress: recipientAddress,
    activationHeight: activationHeight,
    parameters:
        parameters ??
        Zip318Parameters.forNetwork(ZcashConsensusNetwork.fromJson(network)),
  );
}

/// Builds and proves the transfer of [plan]: one Orchard spend, the Ironwood
/// output of its denomination, and Orchard change when the funding note is
/// not exact. [regtestNu63ActivationHeight] is for regtest only.
IronwoodBuildResult buildNativeZip318Transfer({
  required String network,
  required Zip318TransferPlan plan,
  required String seedHex,
  int account = 0,
  int? regtestNu63ActivationHeight,
  DateTime? now,
  ZcashFfiBindings? bindings,
}) {
  final ffi = bindings ?? ZcashFfiBindings.instance;
  final raw = ffi.buildIronwoodTransaction(
    encodeZip318MigrationRequest(
      network: network,
      plan: plan,
      seedHex: seedHex,
      account: account,
      currentUnixTime: (now ?? DateTime.now()).millisecondsSinceEpoch ~/ 1000,
      regtestNu63ActivationHeight: regtestNu63ActivationHeight,
    ),
  );
  return IronwoodBuildResult.fromJson(
    parseNativeJsonObject(
      raw,
      context: 'build_ironwood_transaction/zip318',
      redactSensitive: [seedHex],
    ),
  );
}

String? _memoHex(Uint8List? memo) {
  if (memo == null) {
    return null;
  }
  final buffer = StringBuffer();
  for (final byte in memo) {
    buffer.write(byte.toRadixString(16).padLeft(2, '0'));
  }
  return buffer.toString();
}
