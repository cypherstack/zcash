//! Check an approved payment against current spendability immediately before
//! recording the first handoff. Replays use the already reserved bytes.
use super::{ResultOf, Unavailable, WalletNetwork};
use crate::prover_shims::BuildRng;
use rusqlite::Connection;
use std::collections::HashSet;
use zcash_client_backend::data_api::{
    ll::TxMeta,
    wallet::{
        input_selection::{LockFilter, LockedInputPolicy},
        ConfirmationsPolicy, SpendPurpose, TargetHeight,
    },
    Account, CoinbaseFilter, InputSource, NullifierQuery, WalletRead,
};
use zcash_client_sqlite::{util::SystemClock, AccountUuid, WalletDb};
use zcash_primitives::transaction::Transaction;
use zcash_protocol::{consensus::BlockHeight, ShieldedPool};

pub(crate) fn verify_selection(
    conn: &mut Connection,
    params: WalletNetwork,
    account: AccountUuid,
    tx: &Transaction,
    height: BlockHeight,
    expected: &[String],
) -> ResultOf<()> {
    let db = WalletDb::from_connection(conn, params, SystemClock, BuildRng::os());
    let tip = db.block_fully_scanned()?.ok_or(Unavailable)?.block_height();
    if db.chain_height()? != Some(tip) || height != tip + 1 {
        return Err(Unavailable);
    }
    let target = TargetHeight::from(height);
    let filter = LockFilter::Policy(&LockedInputPolicy::Exclude);
    let inputs: Vec<_> = tx.transparent_spends().collect();
    if !inputs.is_empty() {
        let mut addresses = HashSet::new();
        for input in &inputs {
            let coin = db
                .get_unspent_transparent_output(input, target)?
                .ok_or(Unavailable)?;
            if coin.recipient_account() != Some(&account) || coin.mined_height().is_none() {
                return Err(Unavailable);
            }
            addresses.insert(coin.recipient());
        }
        let mut eligible: HashSet<_> = db
            .get_spendable_transparent_outputs_for_addresses(
                &addresses.into_iter().collect::<Vec<_>>(),
                target,
                ConfirmationsPolicy::MIN,
                SpendPurpose::Shielding,
                CoinbaseFilter::AllTransparentOutputs,
                filter,
            )?
            .into_iter()
            .map(|o| o.outpoint().clone())
            .collect();
        for input in &inputs {
            if !eligible.remove(*input) {
                return Err(Unavailable);
            }
        }
    }

    // Bundles may contain dummy spends. Intersect with every wallet nullifier
    // before comparing to the review, including those already spent or locked.
    let mut approved: HashSet<_> = expected
        .iter()
        .map(|s| {
            let mut bytes = [0u8; 32];
            hex::decode_to_slice(s, &mut bytes).map_err(|_| Unavailable)?;
            Ok(bytes)
        })
        .collect::<ResultOf<_>>()?;
    if approved.len() != expected.len() || approved.is_empty() && inputs.is_empty() {
        return Err(Unavailable);
    }
    let owner = db.get_account(account)?.ok_or(Unavailable)?;
    let key = owner.ufvk().ok_or(Unavailable)?;
    let mut check =
        |pool: ShieldedPool, nullifiers: Vec<[u8; 32]>, known: HashSet<[u8; 32]>| -> ResultOf<()> {
            let required: Vec<_> = nullifiers
                .into_iter()
                .filter(|nf| known.contains(nf))
                .collect();
            if required.is_empty() {
                return Ok(());
            }
            let notes = db.select_unspent_notes(account, &[pool], target, &[], filter)?;
            let mut spendable = HashSet::new();
            for n in notes.sapling() {
                let nk = key
                    .sapling()
                    .ok_or(Unavailable)?
                    .to_nk(n.spending_key_scope());
                spendable.insert(
                    n.note()
                        .nf(&nk, u64::from(n.note_commitment_tree_position()))
                        .0,
                );
            }
            for n in notes.orchard().iter().chain(notes.ironwood()) {
                spendable.insert(
                    n.note()
                        .nullifier(key.orchard().ok_or(Unavailable)?)
                        .to_bytes(),
                );
            }
            for nf in required {
                if !approved.remove(&nf) || !spendable.contains(&nf) {
                    return Err(Unavailable);
                }
            }
            Ok(())
        };
    if tx.sapling_bundle().is_some() {
        check(
            ShieldedPool::Sapling,
            tx.sapling_spent_note_nullifiers().map(|nf| nf.0).collect(),
            db.get_sapling_nullifiers(NullifierQuery::All)?
                .into_iter()
                .map(|(_, nf)| nf.0)
                .collect(),
        )?;
    }
    if tx.orchard_bundle().is_some() {
        check(
            ShieldedPool::Orchard,
            tx.orchard_spent_note_nullifiers()
                .map(|nf| nf.to_bytes())
                .collect(),
            db.get_orchard_nullifiers(NullifierQuery::All)?
                .into_iter()
                .map(|(_, nf)| nf.to_bytes())
                .collect(),
        )?;
    }
    if tx.ironwood_bundle().is_some() {
        check(
            ShieldedPool::Ironwood,
            tx.ironwood_spent_note_nullifiers()
                .map(|nf| nf.to_bytes())
                .collect(),
            db.get_ironwood_nullifiers(NullifierQuery::All)?
                .into_iter()
                .map(|(_, nf)| nf.to_bytes())
                .collect(),
        )?;
    }
    if approved.is_empty() {
        Ok(())
    } else {
        Err(Unavailable)
    }
}
