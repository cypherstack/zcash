use super::parse_network_type_label;
use super::prover_shims::{NoProver, ZeroRng};
use super::transparent_inputs::{add_inputs, parse_inputs, seed_account, ParsedInput};
use serde_json::{json, Value};
use zcash_keys::address::Address;
use zcash_primitives::transaction::builder::{BuildConfig, Builder, BundlePadding};
use zcash_primitives::transaction::fees::fixed::FeeRule as FixedFeeRule;
use zcash_protocol::consensus::{BlockHeight, Network, NetworkType, NetworkUpgrade, Parameters};
use zcash_protocol::local_consensus::LocalNetwork;
use zcash_protocol::value::{Zatoshis, MAX_MONEY};
use zcash_transparent::address::TransparentAddress;
use zcash_transparent::builder::NoPqKeys;

const TRANSPARENT_BUILD_VERSION: u64 = 1;

type BuildError = (String, String);

fn err(category: &str, message: &str) -> BuildError {
    (category.to_string(), message.to_string())
}

fn read_zatoshis(value: &Value, field: &str) -> Result<u64, BuildError> {
    let raw = value.get(field).and_then(Value::as_u64).ok_or_else(|| {
        err(
            "invalid_request",
            &format!("{field} must be a non-negative integer"),
        )
    })?;
    if raw > MAX_MONEY {
        return Err(err(
            "invalid_request",
            &format!("{field} exceeds max money"),
        ));
    }
    Ok(raw)
}

pub fn build_transparent_transaction_json(request: &Value) -> Result<Value, BuildError> {
    if !request.is_object() {
        return Err(err("invalid_request", "request must be a JSON object"));
    }
    if let Some(version) = request.get("transparent_build_version") {
        match version.as_u64() {
            Some(v) if v == TRANSPARENT_BUILD_VERSION => {}
            _ => {
                return Err(err(
                    "unsupported_transparent_build_version",
                    "transparent_build_version must be 1",
                ))
            }
        }
    }

    let network_label = request
        .get("network")
        .and_then(Value::as_str)
        .ok_or_else(|| err("invalid_request", "network must be a string"))?;
    let network = parse_network_type_label(network_label).ok_or_else(|| {
        err(
            "unsupported_network",
            "network must be 'main', 'test', or 'regtest'",
        )
    })?;

    let target_height = request
        .get("target_height")
        .and_then(Value::as_u64)
        .ok_or_else(|| {
            err(
                "invalid_request",
                "target_height must be a non-negative integer",
            )
        })?;
    if target_height == 0 || target_height > u64::from(u32::MAX) {
        return Err(err("invalid_height", "target_height is out of range"));
    }
    let target_height = target_height as u32;

    let fee = read_zatoshis(request, "fee_zatoshis")?;

    let (seed, account) = seed_account(request)?;
    let inputs = parse_inputs(request, network, seed.as_deref(), account)?;
    let outputs = request
        .get("outputs")
        .and_then(Value::as_array)
        .ok_or_else(|| err("invalid_request", "outputs must be an array"))?;
    if inputs.is_empty() {
        return Err(err("invalid_request", "inputs must not be empty"));
    }
    if outputs.is_empty() {
        return Err(err("invalid_request", "outputs must not be empty"));
    }

    match network {
        NetworkType::Main => build_generic(
            Network::MainNetwork,
            network,
            target_height,
            fee,
            &inputs,
            outputs,
        ),
        NetworkType::Test => build_generic(
            Network::TestNetwork,
            network,
            target_height,
            fee,
            &inputs,
            outputs,
        ),
        NetworkType::Regtest => build_generic(
            regtest_params(),
            network,
            target_height,
            fee,
            &inputs,
            outputs,
        ),
    }
}

pub(crate) fn regtest_params() -> LocalNetwork {
    LocalNetwork::new(&[(NetworkUpgrade::Nu5, BlockHeight::from_u32(1))]).expect("one activation")
}

#[cfg(test)]
pub(crate) fn regtest_nu63_params() -> LocalNetwork {
    LocalNetwork::new(&[(NetworkUpgrade::Nu6_3, BlockHeight::from_u32(1))]).expect("one activation")
}

#[cfg(test)]
pub(crate) fn regtest_nu7_params() -> LocalNetwork {
    LocalNetwork::new(&[(NetworkUpgrade::Nu7, BlockHeight::from_u32(1))]).expect("one activation")
}

fn zatoshis(value: u64, field: &str) -> Result<Zatoshis, BuildError> {
    Zatoshis::from_u64(value)
        .map_err(|_| err("invalid_request", &format!("{field} is out of range")))
}

pub(crate) fn build_generic<P: Parameters + Copy>(
    params: P,
    network: NetworkType,
    target_height: u32,
    fee: u64,
    inputs: &[ParsedInput],
    outputs: &[Value],
) -> Result<Value, BuildError> {
    let build_config = BuildConfig::Standard {
        sapling_anchor: None,
        orchard_anchor: None,
        ironwood_anchor: None,
        orchard_padding: BundlePadding::DEFAULT,
        ironwood_padding: BundlePadding::DEFAULT,
    };
    let mut builder = Builder::new(params, BlockHeight::from_u32(target_height), build_config);
    let signing_set = add_inputs(&mut builder, inputs)?;
    let total_input = inputs
        .iter()
        .try_fold(0u64, |acc, i| acc.checked_add(i.value()))
        .ok_or_else(|| err("invalid_request", "total input value overflows"))?;

    let mut total_output: u64 = 0;
    for output in outputs {
        if !output.is_object() {
            return Err(err("invalid_request", "each output must be a JSON object"));
        }
        let address = output
            .get("address")
            .and_then(Value::as_str)
            .ok_or_else(|| err("invalid_request", "output address must be a string"))?;
        let value = read_zatoshis(output, "value_zatoshis")?;
        if value == 0 {
            return Err(err(
                "invalid_request",
                "output value_zatoshis must be positive",
            ));
        }
        let transparent = transparent_output_address(&params, address)?;
        builder
            .add_transparent_output(&transparent, zatoshis(value, "value_zatoshis")?)
            .map_err(|_| err("invalid_output", "could not add transparent output"))?;
        total_output = total_output
            .checked_add(value)
            .ok_or_else(|| err("invalid_request", "total output value overflows"))?;
    }

    let fee_rule = FixedFeeRule::non_standard(zatoshis(fee, "fee_zatoshis")?);
    let result = builder
        .build(
            &signing_set,
            &NoPqKeys,
            &[],
            &[],
            ZeroRng,
            &NoProver,
            &NoProver,
            &fee_rule,
        )
        .map_err(map_build_error)?;
    let tx = result.transaction();

    let mut raw = Vec::new();
    tx.write(&mut raw).map_err(|_| {
        err(
            "serialize_failed",
            "could not serialize the built transaction",
        )
    })?;

    Ok(json!({
        "network": super::network_type_label(network),
        "transaction": hex::encode(&raw),
        "txid": tx.txid().to_string(),
        "version": super::tx_version_label(tx.version()),
        "expiry_height": u32::from(tx.expiry_height()),
        "fee_zatoshis": fee,
        "transparent": {
            "vin": inputs.len(),
            "vout": outputs.len(),
        },
        "total_input_zatoshis": total_input,
        "total_output_zatoshis": total_output,
    }))
}

/// A ZIP 320 TEX address is taken as its P2PKH address.
fn transparent_output_address<P: Parameters>(
    params: &P,
    address: &str,
) -> Result<TransparentAddress, BuildError> {
    match Address::decode(params, address) {
            Some(Address::Transparent(t)) => Ok(t),
            Some(Address::Tex(hash)) => Ok(TransparentAddress::PublicKeyHash(hash)),
            Some(Address::Sapling(_)) | Some(Address::Unified(_)) => Err(err(
                "unsupported_shielded_output",
                "transparent build supports transparent outputs only; shielded outputs are not supported",
            )),
            None => Err(err("invalid_output_address", "output address is invalid for the network")),
        }
}

fn map_build_error<FE: std::fmt::Display>(
    error: zcash_primitives::transaction::builder::Error<FE>,
) -> BuildError {
    use zcash_primitives::transaction::builder::Error;
    match error {
        Error::InsufficientFunds(_) => {
            err("insufficient_funds", "inputs do not cover outputs plus fee")
        }
        Error::ChangeRequired(_) => err(
            "change_required",
            "inputs exceed outputs plus fee; transparent build requires an exact balance",
        ),
        _ => err(
            "build_failed",
            "could not build the transparent transaction",
        ),
    }
}
