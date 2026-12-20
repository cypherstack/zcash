//! Versioned payload inside the wallet's authenticated pending-send store.
use super::{err, BuildError};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::{collections::BTreeSet, num::NonZeroU32};
use zcash_pool_migration::{
    denomination::DenominationPlan,
    engine::{
        BuiltTransaction, MigrationLockOwner, MigrationState, MigrationStatus,
        MigrationTransaction, MigrationTransferId, MigrationTxKind, MigrationTxState,
    },
    pczt_txid::pczt_txid,
    pools::crossing::{Crossing, OrchardToIronwood},
    preparation::{PrepInput, PrepOutput, PrepTransaction, PreparationPlan},
    satisfiability::{ReplanThreshold, UnsatisfiableKind},
    scheduling::AnchorBucketInterval,
};
use zcash_protocol::{
    consensus::BlockHeight, value::Zatoshis, zip318::is_canonical_denomination, PoolType,
};

pub(super) fn encode(state: &MigrationState) -> Value {
    let plan = state.denominations();
    let prep = state.preparation();
    let layers = prep
        .layers()
        .iter()
        .map(|layer| {
            layer
                .iter()
                .map(|tx| {
                    let inputs = tx
                        .inputs()
                        .iter()
                        .map(|input| match *input {
                            PrepInput::Wallet { index, value } => json!([index, u64::from(value)]),
                            PrepInput::Prior {
                                layer,
                                transaction,
                                output,
                                value,
                            } => json!([layer, transaction, output, u64::from(value)]),
                        })
                        .collect::<Vec<_>>();
                    let outputs = tx
                        .outputs()
                        .iter()
                        .map(|o| (o.as_ref(), u64::from(o.value())))
                        .collect::<Vec<_>>();
                    json!([inputs, outputs])
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    json!({
        "version": 1,
        "status": state.status().wire_name(),
        "interval": state.anchor_bucket_interval().block_count().get(),
        "threshold": state.replan_threshold().percent(),
        "denominations": [
            plan.crossing_values().iter().copied().map(u64::from).collect::<Vec<_>>(),
            u64::from(plan.note_fee_buffer()), plan.change().map(u64::from),
            u64::from(plan.prep_fees()), u64::from(plan.total_input()), u64::from(plan.total_migratable()),
        ],
        "layers": layers,
        "direct": prep.direct_funding_notes().iter().map(|&(i, v)| (i, u64::from(v))).collect::<Vec<_>>(),
        "transactions": state.transactions().iter().map(encode_transaction).collect::<Vec<_>>(),
    })
}

fn encode_transaction(tx: &MigrationTransaction) -> Value {
    let kind = tx.kind();
    json!({
        "id": u32::from(tx.id()),
        "kind": [kind.as_ref(), kind.preparation_indices(), kind.transfer_crossing()],
        "depends": tx.depends_on().iter().copied().map(u32::from).collect::<Vec<_>>(),
        "scheduled": u32::from(tx.scheduled_height()),
        "expiry": u32::from(tx.expiry_height()),
        "anchor": tx.anchor_boundary().map(u32::from),
        "state": tx.state().as_ref(),
        "mined": tx.state().mined_height().map(u32::from),
        "artifact": tx.built().map(|b| (hex::encode(b.txid().as_ref()), STANDARD.encode(b.pczt()))),
        "owner": tx.lock_owner().map(|o| hex::encode(o.as_bytes())),
        "unsatisfiable": tx.unsatisfiable().map(|(h, k)| json!([u32::from(h), k.as_ref()])),
        "failure": tx.broadcast_failure_at().map(u32::from),
        "spends": tx.spend_nullifiers().iter().map(hex::encode).collect::<Vec<_>>(),
        "change": tx.orchard_change().map(u64::from),
    })
}

pub(super) fn decode(value: &Value) -> Result<MigrationState, BuildError> {
    read(value).ok_or_else(|| {
        err(
            "invalid_migration_state",
            "Invalid stored ZIP 318 migration",
        )
    })
}

fn list<T>(v: &Value, parse: impl FnMut(&Value) -> Option<T>) -> Option<Vec<T>> {
    v.as_array()?.iter().map(parse).collect()
}

fn optional<T>(v: &Value, parse: impl FnOnce(&Value) -> Option<T>) -> Option<Option<T>> {
    if v.is_null() {
        Some(None)
    } else {
        parse(v).map(Some)
    }
}

fn number<T: TryFrom<u64>>(v: &Value) -> Option<T> {
    v.as_u64()?.try_into().ok()
}

fn amount(v: &Value) -> Option<Zatoshis> {
    Zatoshis::from_u64(v.as_u64()?).ok()
}

fn height(v: &Value) -> Option<BlockHeight> {
    Some(BlockHeight::from_u32(number(v)?))
}

fn bytes(v: &Value) -> Option<[u8; 32]> {
    let mut data = [0; 32];
    hex::decode_to_slice(v.as_str()?, &mut data).ok()?;
    Some(data)
}

fn read(v: &Value) -> Option<MigrationState> {
    if v.as_object()?.len() != 8 || v["version"] != 1 {
        return None;
    }
    let [values, fee, change, fees, total, moved] = v["denominations"].as_array()?.as_slice()
    else {
        return None;
    };
    let plan = DenominationPlan::from_stored_parts(
        list(values, amount)?,
        amount(fee)?,
        optional(change, amount)?,
        amount(fees)?,
        amount(total)?,
        amount(moved)?,
    )
    .ok()?;
    let prep = read_plan(v, |i, _| number(i))?;
    let transactions = list(&v["transactions"], read_transaction)?;
    validate(&plan, &prep, &transactions, v)?;
    Some(MigrationState::from_parts(
        MigrationStatus::try_from(v["status"].as_str()?).ok()?,
        plan,
        prep,
        transactions,
        AnchorBucketInterval::custom(NonZeroU32::new(number(&v["interval"])?)?),
        ReplanThreshold::new(number(&v["threshold"])?)?,
    ))
}

fn read_plan(
    v: &Value,
    mut wallet: impl FnMut(&Value, Zatoshis) -> Option<usize>,
) -> Option<PreparationPlan> {
    Some(PreparationPlan::from_parts(
        list(&v["layers"], |l| {
            list(l, |tx| read_preparation(tx, &mut wallet))
        })?,
        list(&v["direct"], |note| {
            let [index, value] = note.as_array()?.as_slice() else {
                return None;
            };
            let value = amount(value)?;
            Some((wallet(index, value)?, value))
        })?,
    ))
}

fn read_preparation(
    v: &Value,
    wallet: &mut impl FnMut(&Value, Zatoshis) -> Option<usize>,
) -> Option<PrepTransaction> {
    let [inputs, outputs] = v.as_array()?.as_slice() else {
        return None;
    };
    Some(PrepTransaction::from_parts(
        list(inputs, |input| {
            Some(match input.as_array()?.as_slice() {
                [i, v] => PrepInput::Wallet {
                    index: wallet(i, amount(v)?)?,
                    value: amount(v)?,
                },
                [l, t, o, v] => PrepInput::Prior {
                    layer: number(l)?,
                    transaction: number(t)?,
                    output: number(o)?,
                    value: amount(v)?,
                },
                _ => return None,
            })
        })?,
        list(outputs, |o| {
            let [role, value] = o.as_array()?.as_slice() else {
                return None;
            };
            PrepOutput::from_role(role.as_str()?, amount(value)?).ok()
        })?,
    ))
}

// Wallet-note indices may be sparse. Compact them for the official validator
// so no allocation is sized by a stored index. Keep the original coordinates.
fn validate(
    plan: &DenominationPlan,
    prep: &PreparationPlan,
    rows: &[MigrationTransaction],
    v: &Value,
) -> Option<()> {
    let mut used = BTreeSet::new();
    let mut available = Vec::new();
    let dense = read_plan(v, |i, amount| {
        if !used.insert(number::<u32>(i)?) {
            return None;
        }
        available.push(amount);
        Some(available.len() - 1)
    })?;
    let parts = plan.crossing_values();
    let funding = plan.migration_outputs();
    let fees = u64::from(plan.prep_fees());
    let count = prep.transaction_count();
    let each = fees / count.max(1) as u64;
    if parts.is_empty()
        || parts.iter().any(|&p| !is_canonical_denomination(p))
        || parts.iter().copied().sum::<Option<Zatoshis>>()? != plan.total_migratable()
        || funding
            .iter()
            .copied()
            .chain(plan.change())
            .chain([plan.prep_fees()])
            .sum::<Option<Zatoshis>>()?
            != plan.total_input()
        || each * count as u64 != fees
        || !dense.is_valid(&available, &funding, Zatoshis::from_u64(each).ok()?)
        || rows.len() != count + parts.len()
    {
        return None;
    }

    let mut ids = BTreeSet::new();
    let mut kinds = BTreeSet::new();
    let mut spends = BTreeSet::new();
    for tx in rows {
        let coord = tx.kind().preparation_indices();
        let crossing = tx.kind().transfer_crossing();
        let inputs = match tx.kind() {
            MigrationTxKind::Preparation { layer, index } => {
                prep.layers().get(layer)?.get(index)?.inputs().len()
            }
            MigrationTxKind::Transfer { crossing } => {
                parts.get(crossing)?;
                1
            }
        };
        if tx.depends_on().iter().any(|d| !ids.contains(d))
            || !ids.insert(tx.id())
            || !kinds.insert((coord, crossing))
            || tx.spend_nullifiers().iter().any(|nf| !spends.insert(nf))
            || tx.spend_nullifiers().len() != if tx.state().is_built() { inputs } else { 0 }
            || (tx.state().is_built() && tx.anchor_boundary().is_some() != crossing.is_some())
        {
            return None;
        }
    }
    Some(())
}

fn read_transaction(v: &Value) -> Option<MigrationTransaction> {
    if v.as_object()?.len() != 14 {
        return None;
    }
    let [name, prep, crossing] = v["kind"].as_array()?.as_slice() else {
        return None;
    };
    let indices = optional(prep, |p| {
        let [l, i] = p.as_array()?.as_slice() else {
            return None;
        };
        Some((number(l)?, number(i)?))
    })?;
    let crossing = optional(crossing, number)?;
    if indices.is_some() == crossing.is_some() {
        return None;
    }
    let kind = MigrationTxKind::from_stored(
        name.as_str()?,
        indices.map(|p| p.0),
        indices.map(|p| p.1),
        crossing,
    )
    .ok()?;
    let expiry = height(&v["expiry"])?;
    let spends = list(&v["spends"], bytes)?;
    let built = optional(v.get("artifact")?, |a| {
        let [id, encoded] = a.as_array()?.as_slice() else {
            return None;
        };
        let data = STANDARD.decode(encoded.as_str()?).ok()?;
        let pczt = pczt::Pczt::parse(&data).ok()?;
        let shape = if crossing.is_some() {
            OrchardToIronwood::TRANSFER_SHAPE
        } else {
            OrchardToIronwood::PREPARATION_SHAPE
        };
        let actions = pczt.orchard().actions();
        // Proving installs the witnesses. Check membership without inferring
        // which spends are real from the now-populated witness fields.
        if pczt.has_data_in_pool(PoolType::TRANSPARENT)
            || pczt.has_data_in_pool(PoolType::SAPLING)
            || actions.len() != shape.orchard_actions() as usize
            || pczt.ironwood().actions().len() != shape.ironwood_actions() as usize
            || spends
                .iter()
                .any(|nf| !actions.iter().any(|a| a.spend().nullifier() == nf))
        {
            return None;
        }
        let txid = pczt_txid(&pczt).ok()?;
        if txid.as_ref() != &bytes(id)? || *pczt.global().expiry_height() != u32::from(expiry) {
            return None;
        }
        Some(BuiltTransaction::from_parts(data, txid))
    })?;
    let mined = optional(v.get("mined")?, height)?;
    let state = MigrationTxState::from_stored(
        v["state"].as_str()?,
        built.as_ref().map(|b| b.txid().into()),
        mined,
    )
    .ok()?;
    if state.mined_height() != mined {
        return None;
    }
    MigrationTransaction::from_parts(
        MigrationTransferId::new(number(&v["id"])?),
        kind,
        built,
        list(&v["depends"], |d| {
            Some(MigrationTransferId::new(number(d)?))
        })?,
        height(&v["scheduled"])?,
        expiry,
        optional(v.get("anchor")?, height)?,
        state,
        optional(v.get("owner")?, bytes)?.map(MigrationLockOwner::from_bytes),
        optional(v.get("unsatisfiable")?, |u| {
            let [h, k] = u.as_array()?.as_slice() else {
                return None;
            };
            Some((height(h)?, UnsatisfiableKind::try_from(k.as_str()?).ok()?))
        })?,
        spends,
        optional(v.get("failure")?, height)?,
        optional(v.get("change")?, amount)?,
    )
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn planned() -> MigrationState {
        let amount = Zatoshis::from_u64(1_000_000).unwrap();
        let fee = Zatoshis::from_u64(15_000).unwrap();
        let note = (amount + fee).unwrap();
        let row = MigrationTransaction::from_parts(
            MigrationTransferId::new(0),
            MigrationTxKind::Transfer { crossing: 0 },
            None,
            vec![],
            1000.into(),
            69120.into(),
            None,
            MigrationTxState::Planned,
            None,
            None,
            vec![],
            None,
            None,
        )
        .unwrap();
        MigrationState::from_parts(
            MigrationStatus::Planning,
            DenominationPlan::from_stored_parts(
                vec![amount],
                fee,
                None,
                Zatoshis::ZERO,
                note,
                amount,
            )
            .unwrap(),
            PreparationPlan::from_parts(vec![], vec![(0, note)]),
            vec![row],
            AnchorBucketInterval::ZIP_318,
            ReplanThreshold::DEFAULT,
        )
    }

    #[test]
    fn preserves_a_planned_crossing_without_an_artifact() {
        let state = planned();
        assert_eq!(decode(&encode(&state)).unwrap(), state);
    }

    #[test]
    fn rejects_inconsistent_funding_and_transaction_references() {
        for (path, replacement) in [
            ("/version", json!(2)),
            ("/threshold", json!(101)),
            ("/interval", json!(0)),
            ("/transactions/0/state", json!("signed")),
            ("/transactions/0/unsatisfiable", json!([900, "unknown"])),
            ("/transactions/0/owner", json!("abcd")),
            ("/transactions/0/artifact", json!(["", "!!"])),
            ("/transactions/0/spends", json!([42])),
            ("/transactions/0/depends", json!([0])),
            ("/transactions/0/kind/2", json!(1)),
            ("/transactions", json!([])),
            ("/direct/0/1", json!(1_014_999)),
            ("/direct/0/0", json!(u64::MAX)),
            ("/denominations/4", json!(1_014_999)),
            ("/denominations/5", json!(999_999)),
        ] {
            let mut payload = encode(&planned());
            *payload.pointer_mut(path).unwrap() = replacement;
            assert!(decode(&payload).is_err(), "accepted {path}");
        }
    }
}
