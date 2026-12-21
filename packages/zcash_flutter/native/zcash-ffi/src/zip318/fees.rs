use super::{err, read_height, read_network, regtest_params, BuildError};
use serde_json::{json, Value};
use std::iter::repeat_n;
use zcash_client_backend::fees::canonical_crossing_fee;
use zcash_pool_migration::pools::crossing::{Crossing, OrchardToIronwood};
use zcash_primitives::transaction::{
    fees::{transparent, zip317, FeeRule},
    TxVersion,
};
use zcash_protocol::{
    consensus::{
        default_tx_expiry_delta, BlockHeight, BranchId, Network, NetworkType, NetworkUpgrade,
        Parameters,
    },
    constants::MAX_BLOCK_BYTES,
    value::Zatoshis,
};

pub(super) fn quote(request: &Value) -> Result<Value, BuildError> {
    let network = read_network(request)?;
    let nu63 = crate::staged_regtest::read_activation_height(request, network)?;
    let height = read_height(request, "target_height")?.into();
    let shape = &request["fees"];
    match network {
        NetworkType::Main => quote_for(Network::MainNetwork, height, shape),
        NetworkType::Test => quote_for(Network::TestNetwork, height, shape),
        NetworkType::Regtest => quote_for(regtest_params(nu63), height, shape),
    }
}

fn quote_for<P: Parameters>(
    params: P,
    height: BlockHeight,
    shape: &Value,
) -> Result<Value, BuildError> {
    let shape = shape
        .as_object()
        .ok_or_else(|| err("invalid_request", "fees must be an object"))?;
    // A P2PKH output is the smallest supported component. Bound work even for
    // an untrusted count and stream the transparent sizes without a vector.
    let count = |key: &str| match shape.get(key) {
        None => Ok(0),
        Some(n) => n
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| *n <= MAX_BLOCK_BYTES / zip317::P2PKH_STANDARD_OUTPUT_SIZE)
            .ok_or_else(|| err("invalid_request", &format!("{key} is out of range"))),
    };
    let (fee, ironwood) = Shape {
        transparent_inputs: count("transparent_inputs")?,
        transparent_outputs: count("transparent_outputs")?,
        sapling_inputs: count("sapling_inputs")?,
        sapling_outputs: count("sapling_outputs")?,
        ironwood_inputs: count("ironwood_inputs")?,
        ironwood_outputs: count("ironwood_outputs")?,
    }
    .quote(&params, height)?;
    let fee_error = |e: zip317::FeeError| err("fee_error", &e.to_string());
    let transfer = canonical_crossing_fee(&params, height).map_err(fee_error)?;
    let preparation = OrchardToIronwood::PREPARATION_SHAPE
        .zip317_fee(&params, height)
        .map_err(fee_error)?;
    let branch = BranchId::for_height(&params, height);
    Ok(json!({
        "expiry_height": u32::from(height + default_tx_expiry_delta(branch)),
        "sapling_deposits_closed": params.is_nu_active(NetworkUpgrade::Nu8, height),
        "ironwood_actions": ironwood,
        "marginal": u64::from(zip317::marginal_fee(&params, height)),
        "minimum": u64::from(zip317::minimum_fee(&params, height)),
        "transfer": u64::from(transfer),
        "preparation": u64::from(preparation),
        "fee": u64::from(fee),
    }))
}

#[derive(Default)]
pub(crate) struct Shape {
    pub transparent_inputs: usize,
    pub transparent_outputs: usize,
    pub sapling_inputs: usize,
    pub sapling_outputs: usize,
    pub ironwood_inputs: usize,
    pub ironwood_outputs: usize,
}

impl Shape {
    pub(crate) fn quote<P: Parameters>(
        &self,
        params: &P,
        height: BlockHeight,
    ) -> Result<(Zatoshis, usize), BuildError> {
        let version = TxVersion::suggested_for_height(params, height);
        let input = transparent::InputSize::Legacy(transparent::standard_p2pkh_input_size(version));
        let sapling = self.sapling_inputs;
        let outputs = sapling::builder::BundleType::DEFAULT
            .num_outputs(sapling, self.sapling_outputs)
            .map_err(|e| err("invalid_request", e))?;
        let ironwood = orchard::builder::BundleType::DEFAULT
            .num_actions(
                orchard::bundle::BundleVersion::ironwood_v3().default_flags(),
                self.ironwood_inputs,
                self.ironwood_outputs,
            )
            .map_err(|e| err("invalid_request", e))?;
        let fee_error = |e: zip317::FeeError| err("fee_error", &e.to_string());
        let fee = zip317::FeeRule::standard()
            .fee_required(
                params,
                height,
                repeat_n(input, self.transparent_inputs),
                repeat_n(zip317::P2PKH_STANDARD_OUTPUT_SIZE, self.transparent_outputs),
                sapling,
                outputs,
                0,
                ironwood,
            )
            .map_err(fee_error)?;

        Ok((fee, ironwood))
    }
}
