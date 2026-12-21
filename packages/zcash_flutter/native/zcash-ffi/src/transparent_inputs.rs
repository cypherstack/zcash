use secp256k1::SecretKey;
use serde_json::Value;
use std::collections::HashSet;
use zcash_keys::address::Address;
use zcash_keys::keys::transparent::{AccountPrivKey, NonHardenedChildIndex};
use zcash_primitives::transaction::builder::Builder;
use zcash_protocol::consensus::{Network, NetworkType, Parameters};
use zcash_protocol::value::Zatoshis;
use zcash_transparent::address::Script;
use zcash_transparent::builder::TransparentSigningSet;
use zcash_transparent::bundle::{OutPoint, TxOut};
use zip32::AccountId;

type BuildError = (String, String);

fn invalid(message: &str) -> BuildError {
    ("invalid_input".into(), message.into())
}

pub(super) struct ParsedInput {
    outpoint: OutPoint,
    coin: TxOut<Zatoshis>,
    key: SecretKey,
}

impl ParsedInput {
    pub(super) fn value(&self) -> u64 {
        self.coin.value().into()
    }
}

pub(super) fn seed_account(request: &Value) -> Result<(Option<Vec<u8>>, AccountId), BuildError> {
    let seed = request
        .get("seed")
        .map(|v| {
            let encoded = v.as_str().ok_or_else(|| {
                (
                    "invalid_request".to_owned(),
                    "seed must be a hex string".to_owned(),
                )
            })?;
            hex::decode(encoded.trim())
                .ok()
                .filter(|b| b.len() >= 32)
                .ok_or_else(|| {
                    (
                        "invalid_seed".to_owned(),
                        "seed must be at least 32 bytes".to_owned(),
                    )
                })
        })
        .transpose()?;
    let account = match request.get("account") {
        None => AccountId::ZERO,
        Some(value) => value
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .and_then(|v| AccountId::try_from(v).ok())
            .ok_or_else(|| {
                (
                    "invalid_request".to_owned(),
                    "account index is out of range".to_owned(),
                )
            })?,
    };
    Ok((seed, account))
}

pub(super) fn parse_inputs(
    request: &Value,
    network: NetworkType,
    seed: Option<&[u8]>,
    account: AccountId,
) -> Result<Vec<ParsedInput>, BuildError> {
    let inputs = match request.get("inputs") {
        None => return Ok(vec![]),
        Some(Value::Array(inputs)) if inputs.is_empty() => return Ok(vec![]),
        Some(Value::Array(inputs)) => inputs,
        _ => return Err(("invalid_request".into(), "inputs must be an array".into())),
    };
    let seed = seed.ok_or_else(|| {
        (
            "invalid_request".to_owned(),
            "transparent signing needs the seed".to_owned(),
        )
    })?;
    match network {
        NetworkType::Main => derive_inputs(&Network::MainNetwork, inputs, seed, account),
        NetworkType::Test => derive_inputs(&Network::TestNetwork, inputs, seed, account),
        NetworkType::Regtest => {
            derive_inputs(&super::staged_regtest::params(None), inputs, seed, account)
        }
    }
}

fn derive_inputs<P: Parameters>(
    params: &P,
    inputs: &[Value],
    seed: &[u8],
    account: AccountId,
) -> Result<Vec<ParsedInput>, BuildError> {
    let account = AccountPrivKey::from_seed(params, seed, account)
        .map_err(|_| invalid("could not derive the transparent account"))?;
    let mut seen = HashSet::new();
    inputs
        .iter()
        .map(|input| {
            if input.get("secret_key").is_some() {
                return Err(invalid("transparent inputs cannot supply private keys"));
            }
            let index = |field: &str| input[field].as_u64().and_then(|n| u32::try_from(n).ok());
            let mut txid: [u8; 32] = input["txid"]
                .as_str()
                .and_then(|s| hex::decode(s).ok())
                .and_then(|bytes| bytes.try_into().ok())
                .ok_or_else(|| {
                    (
                        "invalid_txid".to_owned(),
                        "txid must be 32 bytes of hex".to_owned(),
                    )
                })?;
            txid.reverse();
            let outpoint = OutPoint::new(
                txid,
                index("vout").ok_or_else(|| invalid("vout must be a u32"))?,
            );
            if !seen.insert(outpoint.clone()) {
                return Err(invalid("duplicate transparent outpoint"));
            }
            let value = input["value_zatoshis"]
                .as_u64()
                .filter(|v| *v > 0)
                .and_then(|v| Zatoshis::from_u64(v).ok())
                .ok_or_else(|| invalid("invalid transparent input value"))?;
            let child = index("child_index")
                .and_then(NonHardenedChildIndex::from_index)
                .ok_or_else(|| invalid("invalid transparent child index"))?;
            let key = match input["scope"].as_str() {
                Some("external") => account.derive_external_secret_key(child),
                Some("internal") => account.derive_internal_secret_key(child),
                _ => return Err(invalid("invalid transparent receiver scope")),
            }
            .map_err(|_| invalid("could not derive the transparent signing key"))?;
            let address = input["address"]
                .as_str()
                .and_then(|address| Address::decode(params, address));
            let Some(Address::Transparent(address)) = address else {
                return Err(invalid("invalid transparent receiver"));
            };
            let script = input["script"]
                .as_str()
                .and_then(|s| hex::decode(s).ok())
                .map(|bytes| Script(zcash_script::script::Code(bytes)))
                .ok_or_else(|| invalid("invalid transparent previous output script"))?;
            if script != Script::from(address.script()) {
                return Err(invalid(
                    "previous output script does not match its receiver",
                ));
            }
            Ok(ParsedInput {
                outpoint,
                coin: TxOut::new(value, script),
                key,
            })
        })
        .collect()
}

pub(super) fn add_inputs<P: Parameters>(
    builder: &mut Builder<P, ()>,
    inputs: &[ParsedInput],
) -> Result<TransparentSigningSet, BuildError> {
    let mut keys = TransparentSigningSet::new();
    for input in inputs {
        let public = keys.add_key(input.key);
        // The upstream builder checks the derived key against the actual previous output.
        builder
            .add_transparent_p2pkh_input(public, input.outpoint.clone(), input.coin.clone())
            .map_err(|_| invalid("transparent signing path does not own the previous output"))?;
    }
    Ok(keys)
}
