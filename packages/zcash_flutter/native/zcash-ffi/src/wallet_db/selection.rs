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
    CoinbaseFilter, InputSource, WalletRead,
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
    let db = WalletDb::from_connection(&*conn, params, SystemClock, BuildRng::os());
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

    let approved: HashSet<_> = expected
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
    let sapling = tx
        .sapling_spent_note_nullifiers()
        .map(|nf| (ShieldedPool::Sapling, nf.0));
    let orchard = tx
        .orchard_spent_note_nullifiers()
        .map(|nf| (ShieldedPool::Orchard, nf.to_bytes()));
    let ironwood = tx
        .ironwood_spent_note_nullifiers()
        .map(|nf| (ShieldedPool::Ironwood, nf.to_bytes()));
    verify_notes(
        &db,
        account,
        target,
        sapling.chain(orchard).chain(ironwood),
        approved,
    )
}

fn verify_notes(
    db: &WalletDb<&Connection, WalletNetwork, SystemClock, BuildRng>,
    account: AccountUuid,
    target: TargetHeight,
    nullifiers: impl Iterator<Item = (ShieldedPool, [u8; 32])>,
    mut approved: HashSet<[u8; 32]>,
) -> ResultOf<()> {
    for (pool, nf) in nullifiers {
        let Some((owner, id)) = db.note_id_for_nullifier(pool, nf)? else {
            // A dummy nullifier has no corresponding note. Any missing
            // reviewed input still fails the exact-set check below.
            continue;
        };
        if account != owner || !approved.remove(&nf) {
            return Err(Unavailable);
        }
        // Stack builds at the last scanned block minus three. The target
        // is the block after the tip, so the minimum depth is four.
        let anchor = u32::from(target).checked_sub(1 + 3).ok_or(Unavailable)?;
        let note = db
            .get_spendable_note(
                id.txid(),
                pool,
                id.output_index().into(),
                target,
                LockFilter::Policy(&LockedInputPolicy::Exclude),
            )?
            .ok_or(Unavailable)?;
        if u32::from(note.mined_height().ok_or(Unavailable)?) > anchor {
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
    use zcash_protocol::{
        consensus::{NetworkType, NetworkUpgrade},
        value::Zatoshis,
    };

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
            let params = WalletNetwork {
                kind: NetworkType::Regtest,
                activation: Some(100_000),
            };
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
