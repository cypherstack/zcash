//! Stack releases a transaction at its scheduled tip. The engine judges
//! expiry at the next mining height and would move an overdue transaction
//! to that height, postponing it again on every infrequent sync.
use super::*;
use zcash_pool_migration::{
    engine::{MigrationState, MigrationTransaction, MigrationTxState},
    satisfiability::{overdue_shift_tolerance, DuenessTargets},
    scheduling::redraw_anchor_boundary,
    state::Blocker,
};

pub(super) fn respace(
    state: &mut MigrationState,
    spacing: BlockSpacing,
    tip: BlockHeight,
    at_open: Option<BlockHeight>,
    mined: impl Fn(&MigrationTransaction) -> bool,
) -> Result<(), BuildError> {
    if state.is_terminal() {
        return Ok(());
    }
    let target = tip + 1;
    let Some(first) = state
        .transaction_statuses(DuenessTargets::at(target))
        .iter()
        .filter(|row| row.scheduled_height() < tip)
        .filter(|row| {
            // A dependency that mined while the wallet slept is promoted by
            // advance_migration just after this scheduling decision.
            row.ready()
                || (row.blocked_on() == Some(Blocker::Dependencies)
                    && row.depends_on().iter().all(|id| {
                        state
                            .transactions()
                            .iter()
                            .any(|tx| tx.id() == *id && mined(tx))
                    }))
        })
        .map(|row| row.scheduled_height())
        .min()
    else {
        return Ok(());
    };

    // On open a prior unanswered handoff may occupy this tip instead.
    // A repeated open at the same tip has no overdue pending row.
    let interval = state.anchor_bucket_interval();
    let delay = SchedulingParams::new_with_default_distributions(interval).transfer_delay();
    let from = match at_open {
        Some(earlier) => first.min(earlier),
        None if spacing.exceeds(first, target, overdue_shift_tolerance(&delay)) => first,
        None => return Ok(()),
    };
    let grid = AnchorGrid::new(interval, spacing);
    let mut rng = BuildRng::os();
    adjust(state, |row| {
        if row.unsatisfiable().is_some() || row.expiry_height() <= tip {
            return None;
        }
        let scheduled = spacing.shift(row.scheduled_height(), from, tip);
        let anchor = match row.state() {
            MigrationTxState::Signed => row.anchor_boundary().map(|prior| {
                redraw_anchor_boundary(grid, prior, scheduled, &mut rng).unwrap_or(prior)
            }),
            MigrationTxState::Proved => row.anchor_boundary(),
            _ => return None,
        };
        Some((scheduled, anchor))
    })
}

// Scheduling metadata may change before handoff. Preserve the exact signed
// artifact, including its expiry, and every chain observation.
pub(super) fn adjust(
    state: &mut MigrationState,
    mut timing: impl FnMut(&MigrationTransaction) -> Option<(BlockHeight, Option<BlockHeight>)>,
) -> Result<(), BuildError> {
    let mut rows = Vec::with_capacity(state.transactions().len());
    for row in state.transactions() {
        let Some((scheduled, anchor)) = timing(row) else {
            rows.push(row.clone());
            continue;
        };
        rows.push(
            MigrationTransaction::from_parts(
                row.id(),
                row.kind(),
                row.built().cloned(),
                row.depends_on().clone(),
                scheduled,
                row.expiry_height(),
                anchor,
                row.state(),
                row.lock_owner(),
                row.unsatisfiable(),
                row.spend_nullifiers().clone(),
                row.broadcast_failure_at(),
                row.orchard_change(),
            )
            .map_err(|_| err("invalid_migration", "Invalid migration transaction"))?,
        );
    }
    *state = MigrationState::from_parts(
        state.status(),
        state.denominations().clone(),
        state.preparation().clone(),
        rows,
        state.anchor_bucket_interval(),
        state.replan_threshold(),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{tests::*, *};

    #[test]
    fn release_at_the_scanned_tip_and_reopen_without_compressing_the_gaps() {
        let spends = notes_in_one_tree(&[1_015_000]);
        let nf = &spends[0]["nullifier"];
        let call = |op: &str, mut req: Value| {
            req["engine"] = json!(op);
            req["network"] = json!("regtest");
            plan_zip318_migration_json(&req).unwrap()
        };
        let preview = call(
            "preview",
            json!({"tip_height":1000,"note_values":[1_015_000],"nullifiers":[nf]}),
        );
        let signed = &call(
            "commit",
            json!({"ticket":preview["ticket"],"seed":SEED_HEX,"orchard_spends":spends,"tip_height":1000}),
        )["snapshot"];
        let row = &signed["rows"][0];
        let due = row["height"].as_u64().unwrap();
        let advance = |snapshot: &Value, tip: u64, from: Option<u64>| {
            let mut req =
                json!({"snapshot":snapshot,"tip_height":tip,"notes":[[nf,10]],"spent":[]});
            if let Some(h) = from {
                req["respace_from"] = json!(h);
            }
            call("advance", req)["snapshot"].clone()
        };
        assert_eq!(advance(signed, due - 1, None)["action"], "wait");
        let late = advance(signed, due + 100, None);
        assert_eq!(late["action"], "prove");
        assert_eq!(late["rows"][0]["height"], due + 100);
        let later = advance(&late, due + 200, None);
        assert_eq!(later["action"], "prove");
        assert_eq!(later["rows"][0]["height"], due + 200);

        // An earlier unanswered delivery gets this opening. Preserve this
        // note's gap from that delivery even inside the ordinary tolerance.
        let shifted = advance(signed, due + 3, Some(due - 7));
        assert_eq!(shifted["action"], "wait");
        assert_eq!(shifted["rows"][0]["height"], due + 10);
        let reopened = advance(&shifted, due + 3, Some(due - 7));
        assert_eq!(reopened["rows"][0]["height"], due + 10);
        assert_eq!(reopened["rows"][0]["expiry"], row["expiry"]);
        assert_eq!(reopened["rows"][0]["txid"], row["txid"]);
        assert_eq!(advance(&reopened, due + 10, None)["action"], "prove");
    }

    #[test]
    fn an_opening_shift_preserves_elapsed_spacing_across_nu7() {
        use super::*;
        // With multiple inputs the planner initially reserves a preparation
        // fee. A small extra note lets both exact matches fund direct transfers.
        let amounts = [2_015_000, 1_015_000, 500_000];
        let notes = notes_in_one_tree(&amounts);
        let nfs: Vec<_> = notes.iter().map(|n| &n["nullifier"]).collect();
        let preview = plan_zip318_migration_json(
            &json!({"engine":"preview","network":"regtest","tip_height":9990,
                "note_values":amounts,"nullifiers":nfs}),
        )
        .unwrap();
        let committed = plan_zip318_migration_json(
            &json!({"engine":"commit","network":"regtest","tip_height":9990,
                "ticket":preview["ticket"],"seed":SEED_HEX,"orchard_spends":notes}),
        )
        .unwrap();
        let mut state = storage::decode(&committed["snapshot"]["state"]).unwrap();
        assert_eq!(state.transactions().len(), 2);
        let mut heights = [9998u32, 10006].into_iter();
        // Keep both anchors settled on the synthetic timeline, independent
        // of the random offsets chosen for the original schedule.
        adjust(&mut state, |_| {
            Some((heights.next().unwrap().into(), Some(9600.into())))
        })
        .unwrap();
        let spacing = BlockSpacing::with_nu7_activation(10000.into());
        respace(&mut state, spacing, 10003.into(), Some(9998.into()), |_| {
            false
        })
        .unwrap();
        let rows = state.transactions();
        assert_eq!(u32::from(rows[0].scheduled_height()), 10003);
        assert_eq!(u32::from(rows[1].scheduled_height()), 10015);
    }
}
