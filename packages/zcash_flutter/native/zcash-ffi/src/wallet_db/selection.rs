//! Check an approved payment against current spendability immediately before
//! recording the first handoff. Replays use the already reserved bytes.
use super::{ResultOf, Unavailable, WalletNetwork};
use crate::prover_shims::BuildRng;
use rusqlite::Connection;
use std::{borrow::Borrow, collections::HashSet};
#[cfg(test)]
use zcash_client_backend::data_api::WalletRead;
use zcash_client_backend::data_api::{
    wallet::{
        input_selection::{LockFilter, LockedInputPolicy},
        ConfirmationsPolicy, SpendPurpose, TargetHeight,
    },
    CoinbaseFilter, InputSource,
};
use zcash_client_backend::wallet::{Note, ReceivedNote, WalletTransparentOutput};
use zcash_client_sqlite::{util::SystemClock, AccountUuid, ReceivedNoteId, WalletDb};
use zcash_keys::address::TransparentReceiver;
#[cfg(test)]
use zcash_protocol::consensus::BlockHeight;
use zcash_protocol::ShieldedPool;
use zcash_transparent::bundle::OutPoint;

/// The coins at `addresses` that a transaction mined at `target` can spend.
pub(crate) fn spendable_coins(
    db: &WalletDb<impl Borrow<Connection>, WalletNetwork, SystemClock, BuildRng>,
    addresses: HashSet<TransparentReceiver>,
    target: TargetHeight,
) -> ResultOf<HashSet<OutPoint>> {
    Ok(db
        .get_spendable_transparent_outputs_for_addresses(
            &addresses.into_iter().collect::<Vec<_>>(),
            target,
            ConfirmationsPolicy::MIN,
            SpendPurpose::Shielding,
            CoinbaseFilter::AllTransparentOutputs,
            LockFilter::Policy(&LockedInputPolicy::Exclude),
        )?
        .into_iter()
        .map(|o| o.outpoint().clone())
        .collect())
}

// WalletDb filters by address. Intersect its eligible set with the exact
// outpoints so that two coins at one receiver remain independently selectable.
pub(crate) fn selected_coins(
    db: &WalletDb<impl Borrow<Connection>, WalletNetwork, SystemClock, BuildRng>,
    account: AccountUuid,
    target: TargetHeight,
    inputs: &[OutPoint],
) -> ResultOf<Vec<WalletTransparentOutput<()>>> {
    let mut addresses = HashSet::new();
    let mut coins = Vec::new();
    for input in inputs {
        let coin = db
            .get_unspent_transparent_output(input, target)?
            .ok_or(Unavailable)?;
        if coin.recipient_account() != Some(&account)
            || coin.mined_height().is_none()
            || coin.recipient().legacy().is_none()
        {
            return Err(Unavailable);
        }
        addresses.insert(coin.recipient());
        coins.push(
            WalletTransparentOutput::from_parts(
                input.clone(),
                coin.txout().clone(),
                coin.mined_height(),
                Some(()),
                coin.recipient_key_scope(),
                None,
            )
            .ok_or(Unavailable)?,
        );
    }
    let mut eligible = spendable_coins(db, addresses, target)?;
    if inputs.iter().all(|input| eligible.remove(input)) {
        Ok(coins)
    } else {
        Err(Unavailable)
    }
}

// Unknown nullifiers are allowed only when checking padding in a signed
// bundle. Callers selecting inputs require a matching note for every entry.
pub(crate) fn selected_note(
    db: &WalletDb<impl Borrow<Connection>, WalletNetwork, SystemClock, BuildRng>,
    account: AccountUuid,
    target: TargetHeight,
    pool: ShieldedPool,
    nf: [u8; 32],
) -> ResultOf<Option<ReceivedNote<ReceivedNoteId, Note>>> {
    let Some((owner, id)) = db.note_id_for_nullifier(pool, nf)? else {
        return Ok(None);
    };
    let note = db
        .get_spendable_note(
            id.txid(),
            pool,
            id.output_index().into(),
            target,
            LockFilter::Policy(&LockedInputPolicy::Exclude),
        )?
        .ok_or(Unavailable)?;
    if account != owner
        || note.mined_height().ok_or(Unavailable)? > super::confirmations().anchor_height(target)
    {
        return Err(Unavailable);
    }
    Ok(Some(note))
}

pub(crate) fn verify_notes(
    db: &WalletDb<&Connection, WalletNetwork, SystemClock, BuildRng>,
    account: AccountUuid,
    target: TargetHeight,
    nullifiers: impl Iterator<Item = (ShieldedPool, [u8; 32])>,
    mut approved: HashSet<[u8; 32]>,
) -> ResultOf<()> {
    for (pool, nf) in nullifiers {
        if selected_note(db, account, target, pool, nf)?.is_some() && !approved.remove(&nf) {
            return Err(Unavailable);
        }
    }
    if approved.is_empty() {
        Ok(())
    } else {
        Err(Unavailable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zcash_client_backend::data_api::{
        testing::{
            orchard::OrchardPoolTester, pool::ShieldedPoolTester, sapling::SaplingPoolTester,
            AddressType, FakeCompactOutput, IronwoodFvk, TestBuilder,
        },
        Account, WalletWrite,
    };
    use zcash_client_sqlite::testing::{db::TestDbFactory, BlockCache};
    use zcash_primitives::block::BlockHash;
    use zcash_protocol::{consensus::NetworkUpgrade, value::Zatoshis};

    #[test]
    fn explicitly_selected_small_notes_can_share_the_fee_of_a_larger_input() {
        for pool in [ShieldedPool::Sapling, ShieldedPool::Ironwood] {
            selected(pool, true);
        }
    }

    #[test]
    fn own_nullifier_requires_mined_funding_at_the_three_block_anchor() {
        for pool in [ShieldedPool::Sapling, ShieldedPool::Ironwood] {
            selected(pool, false);
        }
    }

    fn selected(pool: ShieldedPool, small: bool) {
        let network = TestBuilder::<(), ()>::DEFAULT_NETWORK
            .activating_through(NetworkUpgrade::Nu6_3, 100_000u32.into())
            .unwrap();
        let mut sim = TestBuilder::new()
            .with_network(network)
            .with_data_store_factory(TestDbFactory::file_backed())
            .with_block_cache(BlockCache::new())
            .with_account_from_sapling_activation(BlockHash([0; 32]))
            .build();
        let account = sim.test_account().unwrap().id();
        let before = sim.generate_and_scan_empty_blocks(1);
        let values = [
            Zatoshis::const_from_u64(500_000),
            Zatoshis::const_from_u64(1_000),
        ];
        let (funding, spends): (BlockHeight, Vec<[u8; 32]>) = if pool == ShieldedPool::Sapling {
            let key = SaplingPoolTester::test_account_fvk(&sim);
            let (h, _, nfs) = sim.generate_next_block_multi(
                &values
                    .map(|v| FakeCompactOutput::new(key.clone(), AddressType::DefaultExternal, v)),
            );
            (h, nfs.into_iter().map(|nf| nf.0).collect())
        } else {
            let key = IronwoodFvk(OrchardPoolTester::test_account_fvk(&sim));
            let (h, _, nfs) = sim.generate_next_block_multi(
                &values
                    .map(|v| FakeCompactOutput::new(key.clone(), AddressType::DefaultExternal, v)),
            );
            (h, nfs.into_iter().map(|nf| nf.to_bytes()).collect())
        };
        sim.scan_cached_blocks(funding, 1);
        sim.generate_and_scan_empty_blocks(3);
        let check = |conn: &Connection| {
            let params = WalletNetwork::regtest(100_000);
            let db = WalletDb::from_connection(conn, params, SystemClock, BuildRng::os());
            let target = TargetHeight::from(db.chain_height().unwrap().unwrap() + 1);
            let required = &spends[..if small { 2 } else { 1 }];
            verify_notes(
                &db,
                account,
                target,
                required.iter().copied().map(|nf| (pool, nf)),
                required.iter().copied().collect(),
            )
            .is_ok()
        };
        assert!(check(sim.wallet().conn()), "{pool:?} at the anchor");
        if !small {
            sim.wallet_mut().truncate_to_height(funding + 2).unwrap();
            assert!(!check(sim.wallet().conn()), "{pool:?} above the anchor");
            sim.wallet_mut().truncate_to_height(before).unwrap();
            assert!(!check(sim.wallet().conn()), "{pool:?} no longer mined");
        }
    }
}
