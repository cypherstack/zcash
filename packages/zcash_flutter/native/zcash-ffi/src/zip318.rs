//! ZIP 318 note preparation: the plan of a migration of Orchard funds to
//! Ironwood, drawn by the reference engine (`zcash_pool_migration`), and the
//! build of the send-to-self transactions that split the wallet's Orchard
//! notes into the exact funding notes its transfers spend.
//!
//! From NU6.3 an Orchard bundle disables cross-address transfers: each action
//! pays the address its spend came from. A preparation transaction still
//! builds, because each output is wallet change, which the Orchard builder
//! pairs with a spend of its own at the same address.

mod fees;
mod lifecycle;
mod prover;
mod spacing;
mod storage;

use super::ironwood_build::{
    decode_orchard_notes, err, map_build_error, parse_orchard_family_spends, regtest_params,
    zatoshis, BuildError,
};
use super::prover_shims::{BuildRng, NoProver};
use serde_json::{json, Value};
use std::convert::Infallible;
use zcash_pool_migration::engine::{plan_migration, MigrationBackend, MigrationError};
use zcash_pool_migration::preparation::{PrepInput, PrepOutput, PREP_TX_ACTIONS};
use zcash_pool_migration::scheduling::{draw_anchor_boundary, AnchorGrid, SchedulingParams};
use zcash_primitives::transaction::builder::{BuildConfig, Builder, BundlePadding};
use zcash_primitives::transaction::fees::zip317::FeeRule as Zip317FeeRule;
use zcash_protocol::consensus::{BlockHeight, Network, NetworkType, NetworkUpgrade, Parameters};
use zcash_protocol::memo::MemoBytes;
use zcash_protocol::value::Zatoshis;
use zcash_protocol::zip318::{expiry_height, BlockSpacing};
use zcash_transparent::builder::{NoPqKeys, TransparentSigningSet};
use zip32::AccountId;

fn read_network(request: &Value) -> Result<NetworkType, BuildError> {
    let label = request
        .get("network")
        .and_then(Value::as_str)
        .ok_or_else(|| err("invalid_request", "network must be a string"))?;
    super::parse_network_type_label(label).ok_or_else(|| {
        err(
            "unsupported_network",
            "network must be 'main', 'test', or 'regtest'",
        )
    })
}

fn read_height(request: &Value, field: &str) -> Result<u32, BuildError> {
    request
        .get(field)
        .and_then(Value::as_u64)
        .filter(|h| *h > 0 && *h <= u64::from(u32::MAX))
        .map(|h| h as u32)
        .ok_or_else(|| err("invalid_height", &format!("{field} is out of range")))
}

/// A seed makes a draw or a build reproducible, so only test builds take one.
fn read_rng(request: &Value) -> Result<BuildRng, BuildError> {
    match request.get("rng_seed") {
        None => Ok(BuildRng::os()),
        #[cfg(any(test, feature = "deterministic-build-rng"))]
        Some(_) => {
            use rand_chacha::rand_core::SeedableRng;
            Ok(BuildRng::Deterministic(Box::new(
                rand_chacha::ChaCha20Rng::from_seed(super::ironwood_build::read_hex_32(
                    request,
                    "rng_seed",
                    "invalid_rng_seed",
                )?),
            )))
        }
        #[cfg(not(any(test, feature = "deterministic-build-rng")))]
        Some(_) => Err(err(
            "rng_seed_not_permitted",
            "rng_seed makes a migration reproducible and is refused outside a \
                 library compiled with the deterministic-build-rng feature",
        )),
    }
}

/// What the planner reads of the wallet: its spendable Orchard notes and the
/// tip of the chain. The grid is ZIP 318's on every network.
struct RequestBackend {
    notes: Vec<Zatoshis>,
    tip: BlockHeight,
}

impl MigrationBackend for RequestBackend {
    type Error = Infallible;
    type Crossing = zcash_pool_migration::pools::crossing::OrchardToIronwood;

    fn spendable_source_note_values(&self) -> Result<Vec<Zatoshis>, Infallible> {
        Ok(self.notes.clone())
    }

    fn chain_tip_height(&self) -> Result<BlockHeight, Infallible> {
        Ok(self.tip)
    }

    fn scheduling_params(&self) -> SchedulingParams {
        SchedulingParams::ZIP_318
    }
}

// The wallet owns the step identities, readiness and slip policy. Pass only
// heights and retry kinds to the engine, never notes or signed transactions.
fn timing(request: &Value, rng: &mut BuildRng) -> Result<Value, BuildError> {
    let tip = BlockHeight::from_u32(read_height(request, "tip_height")?);
    let spacing = if request.get("nu7_height").is_some() {
        BlockSpacing::with_nu7_activation(read_height(request, "nu7_height")?.into())
    } else {
        BlockSpacing::UNIFORM
    };
    let schedule = SchedulingParams::ZIP_318;
    match request["timing"].as_str() {
        Some("anchor") => {
            let activation = read_height(request, "nu63_height")?.into();
            let funding = read_height(request, "funding_height")?.into();
            let grid = AnchorGrid::new(schedule.anchor_bucket_interval(), spacing);
            let boundary = draw_anchor_boundary(grid, activation, funding, tip, rng);
            Ok(json!({"boundary": boundary.map(u32::from)}))
        }
        Some("expiry") => Ok(json!({"expiry": u32::from(expiry_height(&spacing, tip))})),
        Some(mode @ ("shift" | "retry")) => {
            let steps = request["steps"]
                .as_object()
                .ok_or_else(|| err("invalid_request", "expected steps by id"))?;
            let from = if mode == "shift" {
                BlockHeight::from_u32(read_height(request, "from_height")?)
            } else {
                tip
            };
            let late = mode == "shift" && spacing.exceeds(from, tip, read_height(request, "slip")?);
            let mut result = serde_json::Map::new();
            for (id, step) in steps {
                let height = if mode == "shift" {
                    spacing.shift(read_height(&request["steps"], id)?.into(), from, tip)
                } else {
                    let delay = match step.as_bool() {
                        Some(true) => schedule.preparation_delay(),
                        Some(false) => schedule.transfer_delay(),
                        None => return Err(err("invalid_request", "expected preparation flag")),
                    };
                    spacing.advance(tip, delay.draw(rng))
                };
                let expiry = expiry_height(&spacing, height);
                if expiry <= height {
                    return Err(err("invalid_request", "no remaining expiry window"));
                }
                result.insert(id.clone(), json!([u32::from(height), u32::from(expiry)]));
            }
            Ok(json!({"late": late, "steps": result}))
        }
        _ => Err(err("invalid_request", "unknown ZIP 318 timing operation")),
    }
}

/// Plans the migration of the Orchard notes `note_values` as of `tip_height`:
/// the transfers (one canonical amount each, with its broadcast and expiry
/// heights, in the shuffled order ZIP 318 asks for), and the preparation
/// transactions that make their funding notes, in layers, each with its
/// inputs (a note of the request by its index, or an output of an earlier
/// layer), its outputs and its own broadcast and expiry heights.
pub fn plan_zip318_migration_json(request: &Value) -> Result<Value, BuildError> {
    if !request.is_object() {
        return Err(err("invalid_request", "request must be a JSON object"));
    }
    if let Some(op) = request.get("engine") {
        if ["timing", "fees", "rng_seed"]
            .iter()
            .any(|field| request.get(field).is_some())
        {
            return Err(err("invalid_request", "Ambiguous migration operation"));
        }
        if op != "preview" {
            return lifecycle::run(request);
        }
    }
    if request.get("fees").is_some() {
        if ["note_values", "timing", "rng_seed"]
            .iter()
            .any(|field| request.get(field).is_some())
        {
            return Err(err("invalid_request", "ambiguous fee request"));
        }
        return fees::quote(request);
    }
    if request.get("timing").is_some() {
        if request.get("note_values").is_some() {
            return Err(err("invalid_request", "ambiguous ZIP 318 request"));
        }
        return timing(request, &mut read_rng(request)?);
    }
    let network = read_network(request)?;
    let regtest_nu63 = super::staged_regtest::read_activation_height(request, network)?;
    let tip = read_height(request, "tip_height")?;
    let raw = request
        .get("note_values")
        .and_then(Value::as_array)
        .ok_or_else(|| err("invalid_request", "note_values must be an array"))?;
    let mut notes = Vec::with_capacity(raw.len());
    for value in raw {
        let value = value
            .as_u64()
            .ok_or_else(|| err("invalid_request", "each note value must be a u64"))?;
        notes.push(zatoshis(value, "note_values")?);
    }
    let mut rng = read_rng(request)?;
    let backend = RequestBackend {
        notes,
        tip: BlockHeight::from_u32(tip),
    };
    match network {
        NetworkType::Main => plan_for(Network::MainNetwork, &backend, &mut rng, request),
        NetworkType::Test => plan_for(Network::TestNetwork, &backend, &mut rng, request),
        NetworkType::Regtest => plan_for(regtest_params(regtest_nu63), &backend, &mut rng, request),
    }
}

fn plan_for<P: Parameters>(
    params: P,
    backend: &RequestBackend,
    rng: &mut BuildRng,
    request: &Value,
) -> Result<Value, BuildError> {
    let plan = plan_migration(&params, backend, rng).map_err(|e| match e {
        MigrationError::NothingToMigrate => err(
            "nothing_to_migrate",
            "the Orchard notes hold too little for a transfer and its fee",
        ),
        MigrationError::UnfundableSplit => err(
            "unfundable_split",
            "the Orchard notes cannot fund any transfer of the balance",
        ),
        MigrationError::Nu63NotActive => err(
            "ironwood_not_active",
            "NU6.3 has no activation height on this network",
        ),
        other => err("plan_failed", &other.to_string()),
    })?;
    let spacing = BlockSpacing::for_network(&params);
    let funding = plan.funding_notes();
    let preparation = plan.preparation();
    let layers: Vec<Value> = preparation
        .layers()
        .iter()
        .zip(plan.prep_schedule())
        .map(|(layer, heights)| {
            Value::Array(
                layer
                    .iter()
                    .zip(heights)
                    .map(|(tx, height)| {
                        json!({
                            "broadcast_height": u32::from(*height),
                            "expiry_height": u32::from(expiry_height(&spacing, *height)),
                            "inputs": tx.inputs().iter().map(|input| match input {
                                PrepInput::Wallet { index, value } => json!({
                                    "wallet": index,
                                    "value_zatoshis": u64::from(*value),
                                }),
                                PrepInput::Prior { layer, transaction, output, value } => json!({
                                    "layer": layer,
                                    "transaction": transaction,
                                    "output": output,
                                    "value_zatoshis": u64::from(*value),
                                }),
                            }).collect::<Vec<_>>(),
                            "outputs": tx.outputs().iter().map(|output| {
                                let (kind, value) = match output {
                                    PrepOutput::Funding(v) => ("funding", v),
                                    PrepOutput::Intermediate(v) => ("intermediate", v),
                                    PrepOutput::Change(v) => ("change", v),
                                };
                                json!({ "kind": kind, "value_zatoshis": u64::from(*value) })
                            }).collect::<Vec<_>>(),
                        })
                    })
                    .collect(),
            )
        })
        .collect();
    let transfers: Vec<Value> = plan
        .crossing_values()
        .iter()
        .zip(&funding)
        .zip(plan.schedule())
        .map(|((crossing, funding), schedule)| {
            json!({
                "denomination_zatoshis": u64::from(*crossing),
                "funding_zatoshis": u64::from(*funding),
                "broadcast_height": u32::from(schedule.broadcast_height()),
                "expiry_height": u32::from(schedule.expiry_height()),
            })
        })
        .collect();
    let denominations = plan.denominations();
    let mut result = json!({
        "transfers": transfers,
        "preparation": layers,
        "direct_funding": preparation
            .direct_funding_notes()
            .iter()
            .map(|(index, value)| json!({ "wallet": index, "value_zatoshis": u64::from(*value) }))
            .collect::<Vec<_>>(),
        "residual_zatoshis": preparation
            .residual_notes()
            .iter()
            .map(|v| u64::from(*v))
            .sum::<u64>(),
        "transfer_fee_zatoshis": u64::from(denominations.note_fee_buffer()),
        "preparation_fee_zatoshis": u64::from(denominations.prep_fees()),
        "preparation_transaction_count": preparation.transaction_count(),
        "migrated_zatoshis": u64::from(plan.value_migrated()),
    });
    if request["engine"] == "preview" {
        result["ticket"] = lifecycle::retain(&params, request, plan)?;
    }
    Ok(result)
}

/// Builds and proves one preparation transaction: it spends `orchard_spends`
/// (each with its witness at the one near-tip anchor they share) and pays
/// each value of `output_zatoshis` to the account's internal Orchard address,
/// in an Orchard bundle padded to the 16 actions of ZIP 318, with no other
/// pool, at `expiry_height`. The notes must hold the outputs and the ZIP 317
/// fee of 16 actions exactly: the plan reserved that fee.
pub fn build_zip318_preparation_json(request: &Value) -> Result<Value, BuildError> {
    if !request.is_object() {
        return Err(err("invalid_request", "request must be a JSON object"));
    }
    let network = read_network(request)?;
    let regtest_nu63 = super::staged_regtest::read_activation_height(request, network)?;
    let target_height = read_height(request, "target_height")?;
    let expiry = read_height(request, "expiry_height")?;
    if expiry <= target_height {
        return Err(err(
            "invalid_height",
            "expiry_height must be above target_height",
        ));
    }
    let seed = hex::decode(
        request
            .get("seed")
            .and_then(Value::as_str)
            .ok_or_else(|| err("invalid_request", "seed must be a hex string"))?
            .trim(),
    )
    .map_err(|_| err("invalid_seed", "seed is not valid hex"))?;
    if seed.len() < 32 {
        return Err(err("invalid_seed", "seed must be at least 32 bytes"));
    }
    let account = AccountId::try_from(
        request
            .get("account")
            .map(|v| {
                v.as_u64()
                    .filter(|a| *a <= u64::from(u32::MAX))
                    .ok_or_else(|| err("invalid_request", "account must be a u32"))
            })
            .transpose()?
            .unwrap_or(0) as u32,
    )
    .map_err(|_| err("invalid_request", "account index is out of range"))?;
    let spends = parse_orchard_family_spends(request, "orchard_spends", "orchard")?;
    let outputs: Vec<u64> = request
        .get("output_zatoshis")
        .and_then(Value::as_array)
        .ok_or_else(|| err("invalid_request", "output_zatoshis must be an array"))?
        .iter()
        .map(|v| {
            v.as_u64()
                .filter(|v| *v > 0)
                .ok_or_else(|| err("invalid_request", "each output value must be positive"))
        })
        .collect::<Result<_, _>>()?;
    if spends.is_empty() || outputs.is_empty() {
        return Err(err(
            "invalid_request",
            "a preparation transaction spends a note and makes one at least",
        ));
    }
    if spends.len() + outputs.len() > PREP_TX_ACTIONS {
        return Err(err(
            "too_many_actions",
            &format!(
                "a preparation transaction holds {PREP_TX_ACTIONS} notes at most, \
                     spent and made together"
            ),
        ));
    }
    let rng = read_rng(request)?;
    let req = PrepRequest {
        network,
        target_height,
        expiry,
        seed,
        account,
        spends,
        outputs,
    };
    match network {
        NetworkType::Main => build_prep_for(Network::MainNetwork, &req, rng),
        NetworkType::Test => build_prep_for(Network::TestNetwork, &req, rng),
        NetworkType::Regtest => build_prep_for(regtest_params(regtest_nu63), &req, rng),
    }
}

struct PrepRequest {
    network: NetworkType,
    target_height: u32,
    expiry: u32,
    seed: Vec<u8>,
    account: AccountId,
    spends: Vec<super::ironwood_build::ParsedOrchardFamilySpend>,
    outputs: Vec<u64>,
}

fn build_prep_for<P: Parameters + Copy>(
    params: P,
    req: &PrepRequest,
    rng: BuildRng,
) -> Result<Value, BuildError> {
    let target = BlockHeight::from_u32(req.target_height);
    if !params.is_nu_active(NetworkUpgrade::Nu6_3, target) {
        return Err(err(
            "ironwood_not_active",
            "NU6.3 is not active at target_height; this builder makes the \
                 post-NU6.3 shape only",
        ));
    }
    let orchard = decode_orchard_notes(params, &req.seed, req.account, &req.spends)?;
    let spent = req
        .spends
        .iter()
        .try_fold(0u64, |sum, spend| sum.checked_add(spend.value))
        .ok_or_else(|| err("invalid_request", "total input value overflows"))?;
    let made = req
        .outputs
        .iter()
        .try_fold(0u64, |sum, v| sum.checked_add(*v))
        .ok_or_else(|| err("invalid_request", "total output value overflows"))?;

    let mut builder = Builder::new(
        params,
        target,
        BuildConfig::Standard {
            sapling_anchor: None,
            orchard_anchor: Some(orchard.anchor),
            ironwood_anchor: None,
            orchard_padding: BundlePadding {
                bundle_required: false,
                pad_to_minimum: Some(PREP_TX_ACTIONS as u8),
            },
            ironwood_padding: BundlePadding::DEFAULT,
        },
    )
    .with_expiry_height(BlockHeight::from_u32(req.expiry));
    for (note, path) in orchard.notes {
        builder
            .add_orchard_spend::<Infallible>(orchard.fvk.clone(), note, path)
            .map_err(|_| err("invalid_request", "could not add an Orchard spend"))?;
    }
    for value in &req.outputs {
        builder
            .add_orchard_change_output::<Infallible>(
                orchard.fvk.clone(),
                Some(orchard.internal_ovk.clone()),
                orchard.change_address,
                zatoshis(*value, "output_zatoshis")?,
                MemoBytes::empty(),
            )
            .map_err(|_| err("invalid_output", "could not add an Orchard output"))?;
    }
    let fee_rule = Zip317FeeRule::standard();
    let fee = u64::from(
        builder
            .get_fee(&fee_rule)
            .map_err(|_| err("fee_failed", "could not compute the transaction fee"))?,
    );
    if spent != made.checked_add(fee).unwrap_or(u64::MAX) {
        return Err(err(
            "unbalanced_preparation",
            &format!(
                "the notes hold {spent} zatoshis, and the outputs and the fee of \
                     {fee} take {}: a preparation transaction has no other change",
                made.saturating_add(fee)
            ),
        ));
    }
    let result = builder
        .build(
            &TransparentSigningSet::new(),
            &NoPqKeys,
            &[],
            &[orchard.ask],
            rng,
            &NoProver,
            &NoProver,
            &fee_rule,
        )
        .map_err(map_build_error)?;
    let tx = result.transaction();
    let actions = tx.orchard_bundle().map_or(0, |b| b.actions().len());
    if actions != PREP_TX_ACTIONS
        || tx.ironwood_bundle().is_some()
        || tx.sapling_bundle().is_some()
        || tx
            .transparent_bundle()
            .is_some_and(|b| !b.vin().is_empty() || !b.vout().is_empty())
        || u32::from(tx.expiry_height()) != req.expiry
    {
        return Err(err(
            "non_canonical_preparation",
            "the built transaction is not the shape of a ZIP 318 preparation",
        ));
    }
    let mut raw = Vec::new();
    tx.write(&mut raw).map_err(|_| {
        err(
            "serialize_failed",
            "could not serialize the built transaction",
        )
    })?;
    Ok(json!({
        "network": super::network_type_label(req.network),
        "transaction": hex::encode(&raw),
        "txid": tx.txid().to_string(),
        "version": super::tx_version_label(tx.version()),
        "consensus_branch_id": super::branch_id_label(tx.consensus_branch_id()),
        "expiry_height": u32::from(tx.expiry_height()),
        "fee_zatoshis": fee,
        "orchard_actions": actions,
        "orchard_spends": req.spends.len(),
        "orchard_outputs": req.outputs.len(),
        "orchard_input_zatoshis": spent,
        "orchard_output_zatoshis": made,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use zcash_primitives::transaction::Transaction;

    pub(super) const SEED_HEX: &str =
        "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

    /// Orchard notes of account 0 at its internal address, all in one tree,
    /// each as an `orchard_spends` entry witnessed at that tree's root.
    pub(super) fn notes_in_one_tree(values: &[u64]) -> Vec<Value> {
        use incrementalmerkletree::witness::IncrementalWitness;
        use orchard::keys::{FullViewingKey, Scope};
        use orchard::note::{ExtractedNoteCommitment, Note, NoteVersion, RandomSeed, Rho};
        use orchard::tree::MerkleHashOrchard;
        use orchard::value::NoteValue;
        use zcash_address::unified::{Encoding, Receiver, Revision, Uitem};
        use zcash_keys::keys::UnifiedSpendingKey;
        use zcash_primitives::merkle_tree::{read_commitment_tree, write_incremental_witness};

        let params = regtest_params(Some(1));
        let usk = UnifiedSpendingKey::from_seed(
            &params,
            &hex::decode(SEED_HEX).unwrap(),
            AccountId::ZERO,
        )
        .unwrap();
        let fvk = FullViewingKey::from(usk.orchard().expect("from_seed derives the Orchard key"));
        let recipient = fvk.address_at(0u32, Scope::Internal);
        let recipient_ua = zcash_address::unified::Address::try_from_items(
            Revision::R0,
            vec![Uitem::Data(Receiver::Orchard(
                recipient.to_raw_address_bytes(),
            ))],
        )
        .unwrap()
        .encode(&NetworkType::Regtest);
        let mut tree = read_commitment_tree::<MerkleHashOrchard, _, 32>(&[0u8, 0, 0][..]).unwrap();
        let mut witnesses: Vec<IncrementalWitness<MerkleHashOrchard, 32>> = Vec::new();
        let mut parts = Vec::new();
        for (nonce, value) in values.iter().enumerate() {
            let (rho_bytes, rho, rseed) = (0u8..=255)
                .find_map(|i| {
                    let mut rho_bytes = [0u8; 32];
                    rho_bytes[0] = nonce as u8 + 1;
                    rho_bytes[1] = i;
                    let rho = Option::<Rho>::from(Rho::from_bytes(&rho_bytes))?;
                    let rseed = Option::<RandomSeed>::from(RandomSeed::from_bytes(
                        [nonce as u8 ^ i; 32],
                        &rho,
                    ))?;
                    Some((rho_bytes, rho, rseed))
                })
                .unwrap();
            let note = Option::<Note>::from(Note::from_parts(
                recipient,
                NoteValue::from_raw(*value),
                rho,
                rseed,
                NoteVersion::V2,
            ))
            .unwrap();
            let leaf =
                MerkleHashOrchard::from_cmx(&ExtractedNoteCommitment::from(note.commitment()));
            for witness in &mut witnesses {
                witness.append(leaf).unwrap();
            }
            tree.append(leaf).unwrap();
            witnesses.push(IncrementalWitness::from_tree(tree.clone()).unwrap());
            parts.push((
                hex::encode(note.nullifier(&fvk).to_bytes()),
                *value,
                hex::encode(rseed.as_bytes()),
                hex::encode(rho_bytes),
            ));
        }
        let anchor = hex::encode(tree.root().to_bytes());
        parts
            .into_iter()
            .zip(witnesses)
            .map(|((nullifier, value, rseed, rho), witness)| {
                let mut bytes = Vec::new();
                write_incremental_witness(&witness, &mut bytes).unwrap();
                json!({
                    "nullifier":nullifier,
                    "value_zatoshis": value,
                    "recipient": recipient_ua,
                    "rseed": rseed,
                    "rho": rho,
                    "note_version": "v2",
                    "witness": hex::encode(bytes),
                    "anchor": anchor,
                })
            })
            .collect()
    }

    #[test]
    fn committed_crossing_resumes_proves_and_survives_a_rewind() {
        let spends = notes_in_one_tree(&[1_015_000]);
        let nf = &spends[0]["nullifier"];
        let call = |op: &str, mut v: Value| {
            v["engine"] = json!(op);
            v["network"] = json!("regtest");
            if v.get("tip_height").is_none() {
                v["tip_height"] = json!(1000);
            }
            plan_zip318_migration_json(&v)
        };
        let preview = call(
            "preview",
            json!({"note_values":[1_015_000],"nullifiers":[nf]}),
        )
        .unwrap();
        let consent = json!({"ticket":preview["ticket"],"seed":SEED_HEX,"orchard_spends":spends});
        let committed = call("commit", consent.clone()).unwrap();
        assert!(call("commit", consent).is_err());
        let signed = &committed["snapshot"]["rows"][0];
        assert_eq!(signed["state"], "signed");
        assert_eq!(signed["amount"], 1_000_000);
        let tip = signed["height"].as_u64().unwrap();
        let mut req = json!({"snapshot":committed["snapshot"],"tip_height":tip,
             "notes":[[nf,10]],"spent":[]});
        let ready = call("advance", req.clone()).unwrap();
        assert_eq!(ready["snapshot"]["action"], "prove");
        assert_eq!(
            ready["snapshot"]["upcoming"],
            json!({"id": ready["snapshot"]["id"], "waits": false})
        );
        req["snapshot"] = ready["snapshot"].clone();
        req["id"] = signed["id"].clone();
        req["anchor_height"] = req["snapshot"]["rows"][0]["anchor"].clone();
        req["orchard_spends"] = json!(spends);
        req["orchard_anchor"] = spends[0]["anchor"].clone();
        req["ironwood_anchor"] = json!(hex::encode(orchard::Anchor::empty_tree().to_bytes()));
        let proved = call("prove", req.clone()).unwrap();
        assert_eq!(proved["snapshot"]["action"], "broadcast");
        let bytes = hex::decode(proved["built"]["hex"].as_str().unwrap()).unwrap();
        let tx = Transaction::read(&bytes[..], zcash_protocol::consensus::BranchId::Nu6_3).unwrap();
        assert_eq!(tx.txid().to_string(), signed["txid"]);
        req["snapshot"] = proved["snapshot"].clone();
        req["txid"] = signed["txid"].clone();
        let refused = call("refused", req.clone()).unwrap();
        let sent = call("broadcast", req.clone()).unwrap();
        req["snapshot"] = refused["snapshot"].clone();
        assert_eq!(
            call("advance", req.clone()).unwrap()["snapshot"]["action"],
            "broadcast"
        );
        req["snapshot"] = sent["snapshot"].clone();
        assert_eq!(
            call("advance", req.clone()).unwrap()["snapshot"]["action"],
            "wait"
        );
        req["tip_height"] = json!(tip + 1);
        req["spent"] = json!([[nf, hex::encode(tx.txid().as_ref()), tip + 1]]);
        let mined = call("advance", req.clone()).unwrap();
        assert_eq!(mined["snapshot"]["action"], "complete");
        req["spent"] = json!([]);
        req["snapshot"] = mined["snapshot"].clone();
        let rewind = call("advance", req.clone()).unwrap();
        assert_eq!(rewind["snapshot"]["rows"][0]["state"], "broadcast");
        req["snapshot"] = rewind["snapshot"].clone();
        req["tip_height"] = signed["expiry"].clone();
        let expired = call("advance", req.clone()).unwrap();
        assert_eq!(expired["snapshot"]["action"], "rebuild");
        req["snapshot"] = expired["snapshot"].clone();
        req["seed"] = json!(SEED_HEX);
        let rebuilt = call("rebuild", req).unwrap();
        assert_ne!(rebuilt["snapshot"]["rows"][0]["txid"], signed["txid"]);
    }

    #[test]
    fn commit_presigns_a_chain_before_its_feeder_exists() {
        let values = vec![123_456_789u64; 15];
        let notes = notes_in_one_tree(&values);
        let nfs: Vec<_> = notes.iter().map(|n| &n["nullifier"]).collect();
        let preview = plan_zip318_migration_json(
            &json!({"engine":"preview","network":"regtest","tip_height":130,
            "regtest_nu63_activation_height":122,"note_values":values,"nullifiers":nfs}),
        )
        .unwrap();
        let commit=plan_zip318_migration_json(&json!({"engine":"commit","network":"regtest","tip_height":130,
            "regtest_nu63_activation_height":122,"ticket":preview["ticket"],"orchard_spends":notes,"seed":SEED_HEX})).unwrap();
        let state = &commit["snapshot"];
        let rows = state["rows"].as_array().unwrap();
        assert!(rows.iter().all(|r| r["state"] == "signed"));
        assert_eq!(rows[1]["kind"], "preparation");
        assert!(state["state"]["transactions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tx| tx["kind"][0] == "preparation"
                && !tx["depends"].as_array().unwrap().is_empty()));
        // Once every independently funded step has gone out, each
        // remaining proof must wait for its producer to mine.
        let mut pending = storage::decode(&state["state"]).unwrap();
        let independent: Vec<_> = pending
            .transactions()
            .iter()
            .filter(|tx| tx.depends_on().is_empty())
            .map(|tx| tx.id())
            .collect();
        for id in independent {
            pending.mark_broadcast(id);
        }
        assert_eq!(
            lifecycle::upcoming(&pending, 130.into(), None).unwrap()["waits"],
            true
        );
        let tip = rows[0]["height"].as_u64().unwrap();
        let mut req = json!({"engine":"advance","network":"regtest","regtest_nu63_activation_height":122,
            "snapshot":state,"tip_height":tip,"spent":[],"notes":nfs.iter().map(|n|json!([n,10])).collect::<Vec<_>>()});
        let ready = plan_zip318_migration_json(&req).unwrap();
        assert_eq!(ready["snapshot"]["action"], "prove");
        assert_eq!(
            ready["snapshot"]["upcoming"],
            json!({"id": ready["snapshot"]["id"], "waits": false})
        );
        let mut missing = req.clone();
        missing["notes"] = json!([]);
        missing["tip_height"] = json!(tip + 10);
        let displaced = plan_zip318_migration_json(&missing).unwrap();
        assert_eq!(displaced["snapshot"]["action"], "replan");
        // A later wallet input can disappear while the first is still due.
        let later = nfs
            .iter()
            .find(|nf| !rows[0]["spends"].as_array().unwrap().contains(nf))
            .unwrap();
        req["spent"] = json!([[later, "02".repeat(32), tip]]);
        let held = plan_zip318_migration_json(&req).unwrap();
        assert_eq!(held["snapshot"]["action"], "replan");
        req["spent"] = json!([[rows[0]["spends"][0], "01".repeat(32), tip]]);
        let conflict = plan_zip318_migration_json(&req).unwrap();
        assert_eq!(conflict["snapshot"]["action"], "replan");
        req["engine"] = json!("cancel");
        assert_eq!(
            plan_zip318_migration_json(&req).unwrap()["snapshot"]["state"]["status"],
            "cancelled"
        );
    }

    fn plan(values: &[u64]) -> Result<Value, BuildError> {
        plan_zip318_migration_json(&json!({
            "network": "regtest",
            "regtest_nu63_activation_height": 100,
            "tip_height": 1000,
            "note_values": values,
            "rng_seed": "07".repeat(32),
        }))
    }

    #[test]
    fn anchor_uses_the_scanned_tip_and_never_the_newest_boundary() {
        for i in 0..64 {
            let mut request = json!({"timing": "anchor", "tip_height": 1439, "nu63_height": 40,
                "funding_height": 100, "rng_seed": format!("{i:02x}").repeat(32)});
            let draw = |r: &Value| plan_zip318_migration_json(r).unwrap()["boundary"].as_u64();
            assert!(matches!(draw(&request), Some(720 | 864 | 1008 | 1152)));
            request["funding_height"] = json!(1152);
            assert_eq!(draw(&request), Some(1152));
            request["funding_height"] = json!(1153);
            assert_eq!(draw(&request), None);
        }
    }

    #[test]
    fn retries_keep_ids_and_use_the_distribution_for_each_kind() {
        let mut rng = read_rng(&json!({"rng_seed": "07".repeat(32)})).unwrap();
        let mut reference = read_rng(&json!({"rng_seed": "07".repeat(32)})).unwrap();
        for _ in 0..128 {
            let batch = timing(
                &json!({"timing":"retry","tip_height": 1200,"nu7_height":1200,
                "steps":{"2":true,"7":false}}),
                &mut rng,
            )
            .unwrap();
            for (id, delay) in [
                ("2", SchedulingParams::ZIP_318.preparation_delay()),
                ("7", SchedulingParams::ZIP_318.transfer_delay()),
            ] {
                let blocks = delay.draw(&mut reference);
                assert_eq!(batch["steps"][id], json!([1200 + blocks * 3, 207360]));
            }
        }
    }

    #[test]
    fn a_plan_funds_each_transfer_from_a_note_of_its_amount_and_its_fee() {
        let notes = [370_060_000u64, 50_000_000, 1_234_567];
        let plan = plan(&notes).unwrap();
        let fee = plan["transfer_fee_zatoshis"].as_u64().unwrap();
        assert_eq!(fee, 15_000);
        let transfers = plan["transfers"].as_array().unwrap();
        assert!(!transfers.is_empty());
        let mut migrated = 0;
        for transfer in transfers {
            let denomination = transfer["denomination_zatoshis"].as_u64().unwrap();
            assert!(zcash_protocol::zip318::is_canonical_denomination(
                Zatoshis::const_from_u64(denomination)
            ));
            assert_eq!(
                transfer["funding_zatoshis"].as_u64().unwrap(),
                denomination + fee
            );
            let broadcast = transfer["broadcast_height"].as_u64().unwrap();
            assert!(broadcast >= 1000);
            assert_eq!(transfer["expiry_height"].as_u64().unwrap() % 34_560, 0);
            migrated += denomination;
        }
        assert_eq!(plan["migrated_zatoshis"].as_u64().unwrap(), migrated);
        // Every zatoshi is a funding note, the fee of a preparation
        // transaction, or left in Orchard.
        let funding: u64 = transfers
            .iter()
            .map(|t| t["funding_zatoshis"].as_u64().unwrap())
            .sum();
        let prep_count = plan["preparation_transaction_count"].as_u64().unwrap();
        assert!(prep_count >= 1);
        assert_eq!(
            plan["preparation_fee_zatoshis"].as_u64().unwrap(),
            prep_count * 80_000
        );
        assert_eq!(
            notes.iter().sum::<u64>(),
            funding + prep_count * 80_000 + plan["residual_zatoshis"].as_u64().unwrap()
        );
        let mut transactions = 0;
        for layer in plan["preparation"].as_array().unwrap() {
            for tx in layer.as_array().unwrap() {
                transactions += 1;
                let inputs = tx["inputs"].as_array().unwrap().len();
                let outputs = tx["outputs"].as_array().unwrap().len();
                assert!(inputs + outputs <= 16);
                assert!(tx["broadcast_height"].as_u64().unwrap() >= 1000);
                assert_eq!(tx["expiry_height"].as_u64().unwrap() % 34_560, 0);
            }
        }
        assert_eq!(transactions, prep_count);
    }

    #[test]
    fn a_plan_of_too_little_is_refused() {
        let error = plan(&[500_000]).unwrap_err();
        assert_eq!(error.0, "nothing_to_migrate");
    }

    #[test]
    fn a_plan_without_nu63_on_regtest_is_refused() {
        let error = plan_zip318_migration_json(&json!({
            "network": "regtest",
            "tip_height": 1000,
            "note_values": [100_000_000u64],
        }));
        // Regtest without a height gets NU6.3 at block 1, as the builders do.
        assert!(error.is_ok(), "{error:?}");
    }

    fn prep_request(spends: Vec<Value>, outputs: &[u64]) -> Value {
        json!({
            "network": "regtest",
            "regtest_nu63_activation_height": 100,
            "target_height": 1001,
            "expiry_height": 69_120,
            "seed": SEED_HEX,
            "account": 0,
            "orchard_spends": spends,
            "output_zatoshis": outputs,
            "rng_seed": "09".repeat(32),
        })
    }

    #[test]
    fn a_preparation_spends_its_notes_into_sixteen_orchard_actions() {
        let spends = notes_in_one_tree(&[100_000_000, 20_000_000]);
        // Two transfers of 0.5 and the rest, less the fee of 16 actions.
        let outputs = [
            50_015_000u64,
            50_015_000,
            120_000_000 - 100_030_000 - 80_000,
        ];
        let built = build_zip318_preparation_json(&prep_request(spends, &outputs)).unwrap();
        assert_eq!(built["fee_zatoshis"], 80_000);
        assert_eq!(built["orchard_actions"], 16);
        assert_eq!(built["expiry_height"], 69_120);
        let raw = hex::decode(built["transaction"].as_str().unwrap()).unwrap();
        let tx = Transaction::read(
            &raw[..],
            zcash_protocol::consensus::BranchId::for_height(
                &regtest_params(Some(100)),
                BlockHeight::from_u32(1001),
            ),
        )
        .unwrap();
        let bundle = tx.orchard_bundle().unwrap();
        assert_eq!(bundle.actions().len(), 16);
        // From NU6.3 an Orchard action pays the address it spends from.
        assert!(!bundle.flags().cross_address_enabled());
        assert_eq!(i64::from(*bundle.value_balance()), 80_000);
        assert!(tx.ironwood_bundle().is_none());
        assert!(tx.sapling_bundle().is_none());
        assert_eq!(tx.txid().to_string(), built["txid"].as_str().unwrap());
    }

    #[test]
    fn a_preparation_that_leaves_change_is_refused() {
        let spends = notes_in_one_tree(&[100_000_000]);
        let error =
            build_zip318_preparation_json(&prep_request(spends, &[50_015_000])).unwrap_err();
        assert_eq!(error.0, "unbalanced_preparation");
    }

    #[test]
    fn a_preparation_of_more_than_sixteen_notes_is_refused() {
        let spends = notes_in_one_tree(&[100_000_000]);
        let error =
            build_zip318_preparation_json(&prep_request(spends, &[1_000_000; 16])).unwrap_err();
        assert_eq!(error.0, "too_many_actions");
    }

    #[test]
    fn a_preparation_before_nu63_is_refused() {
        let spends = notes_in_one_tree(&[100_000_000]);
        let mut request = prep_request(spends, &[99_920_000]);
        request["regtest_nu63_activation_height"] = json!(5000);
        let error = build_zip318_preparation_json(&request).unwrap_err();
        assert_eq!(error.0, "ironwood_not_active");
    }
}
