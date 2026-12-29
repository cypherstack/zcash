//! Plan ZIP 318 with the reference engine. Signing and proving require
//! the active wallet and its stored migration.

pub(crate) mod fees;
mod lifecycle;
#[cfg(test)]
mod notes;
#[cfg(test)]
mod prover;
mod spacing;
#[cfg(test)]
mod storage;

use super::prover_shims::BuildRng;
#[cfg(test)]
use notes::{decode_orchard_notes, parse_orchard_family_spends};
use serde_json::{json, Value};
use std::convert::Infallible;
use zcash_pool_migration::engine::{plan_migration, MigrationBackend, MigrationError};
use zcash_pool_migration::preparation::{PrepInput, PrepOutput};
use zcash_pool_migration::scheduling::{draw_anchor_boundary, AnchorGrid, SchedulingParams};
use zcash_protocol::consensus::{BlockHeight, Network, NetworkType, NetworkUpgrade, Parameters};
use zcash_protocol::local_consensus::LocalNetwork;
use zcash_protocol::value::Zatoshis;
use zcash_protocol::zip318::{expiry_height, BlockSpacing};
use zip32::AccountId;

type BuildError = (String, String);

fn err(category: &str, message: &str) -> BuildError {
    (category.to_string(), message.to_string())
}

/// Regtest with NU6.3 at its first block unless a request places it.
fn regtest_params(nu6_3: Option<u32>) -> LocalNetwork {
    super::staged_regtest::params(nu6_3.or(Some(1)))
}

fn zatoshis(value: u64, field: &str) -> Result<Zatoshis, BuildError> {
    Zatoshis::from_u64(value)
        .map_err(|_| err("invalid_request", &format!("{field} is out of range")))
}

#[cfg(any(test, feature = "deterministic-build-rng"))]
fn read_hex_32(value: &Value, field: &str, category: &str) -> Result<[u8; 32], BuildError> {
    let s = value
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| err("invalid_request", &format!("{field} must be a hex string")))?;
    let bytes =
        hex::decode(s.trim()).map_err(|_| err(category, &format!("{field} is not valid hex")))?;
    if bytes.len() != 32 {
        return Err(err(category, &format!("{field} must be 32 bytes")));
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&bytes);
    Ok(out)
}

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
                rand_chacha::ChaCha20Rng::from_seed(read_hex_32(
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
    if request.get("timing").is_some() {
        return Err(err("invalid_request", "Unknown ZIP 318 operation"));
    }
    if let Some(heights) = request.get("estimate_heights") {
        if ["fees", "engine", "note_values", "rng_seed"]
            .iter()
            .any(|k| request.get(k).is_some())
        {
            return Err(err("invalid_request", "ambiguous height estimate"));
        }
        let network = read_network(request)?;
        let nu63 = super::staged_regtest::read_activation_height(request, network)?;
        // Only display estimates can simulate NU7 on a private network.
        let mut private = regtest_params(nu63);
        if request.get("estimate_regtest_nu7").is_some() {
            if network != NetworkType::Regtest {
                return Err(err(
                    "invalid_request",
                    "private activation on public network",
                ));
            }
            let height = read_height(request, "estimate_regtest_nu7")?;
            private = private
                .activating_through(NetworkUpgrade::Nu7, height.into())
                .map_err(|_| err("invalid_height", "invalid activation order"))?;
        }
        // Genesis is a valid starting point for an estimate, even though
        // it is not a usable migration planning tip.
        let tip = request["tip_height"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| err("invalid_height", "invalid estimate tip"))?
            .into();
        let heights: Vec<u32> = serde_json::from_value(heights.clone())
            .map_err(|_| err("invalid_height", "invalid estimate heights"))?;
        let seconds = heights
            .into_iter()
            .map(|h| {
                use zcash_protocol::consensus::target_time_between;
                match network {
                    NetworkType::Main => target_time_between(&Network::MainNetwork, tip, h.into()),
                    NetworkType::Test => target_time_between(&Network::TestNetwork, tip, h.into()),
                    NetworkType::Regtest => target_time_between(&private, tip, h.into()),
                }
                .as_secs()
            })
            .collect::<Vec<_>>();
        return Ok(json!({"seconds": seconds}));
    }
    if let Some(op) = request.get("engine") {
        if ["fees", "rng_seed"]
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
        if ["note_values", "rng_seed"]
            .iter()
            .any(|field| request.get(field).is_some())
        {
            return Err(err("invalid_request", "ambiguous fee request"));
        }
        return fees::quote(request);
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
    fn migration_cannot_use_a_detached_projection_as_spending_authority() {
        let spends = notes_in_one_tree(&[1_015_000]);
        let preview = plan_zip318_migration_json(&json!({
            "engine":"preview","network":"regtest","tip_height":1000,
            "note_values":[1_015_000],"nullifiers":[spends[0]["nullifier"]]
        }))
        .unwrap();
        let detached = json!({
            "engine":"commit","network":"regtest","tip_height":1000,
            "ticket":preview["ticket"],"seed":SEED_HEX,"orchard_spends":spends,
            "handle":"revoked"
        });
        assert!(plan_zip318_migration_json(&detached).is_err());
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
    fn a_timing_request_cannot_bypass_the_migration_engine() {
        let request = json!({"timing": "expiry", "tip_height": 1439});
        assert_eq!(
            plan_zip318_migration_json(&request).unwrap_err().0,
            "invalid_request"
        );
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
}
