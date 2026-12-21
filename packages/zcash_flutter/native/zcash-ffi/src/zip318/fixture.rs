//! Synthetic request-only engine for the historical schedule fixtures.
use super::*;
use zcash_keys::keys::UnifiedFullViewingKey;
use zcash_pool_migration::{build::AccountDerivation, engine::ProveOutcome};
// Signing takes place in this call only. Every source note is reconstructed
// and checked against its witness and the account derived from the seed.
struct Signer {
    store: Store,
    ufvk: UnifiedFullViewingKey,
    derivation: AccountDerivation,
    notes: Vec<orchard::Note>,
}
impl MigrationBackend for Signer {
    type Error = BuildError;
    type Crossing = OrchardToIronwood;
    fn spendable_source_note_values(&self) -> ResultOf<Vec<Zatoshis>> {
        self.notes
            .iter()
            .map(|n| zatoshis(n.value().inner(), "note"))
            .collect()
    }
    fn chain_tip_height(&self) -> ResultOf<BlockHeight> {
        Ok(self.store.tip)
    }
    fn scheduling_params(&self) -> SchedulingParams {
        SchedulingParams::ZIP_318
    }
}
impl MigrationCrypto for Signer {
    fn ufvk(&self) -> &UnifiedFullViewingKey {
        &self.ufvk
    }
    fn account_derivation(&self) -> ResultOf<Option<AccountDerivation>> {
        Ok(Some(self.derivation.clone()))
    }
    fn resolve_wallet_note(&self, index: usize) -> ResultOf<orchard::Note> {
        self.notes.get(index).cloned().ok_or_else(invalid)
    }
}
impl PoolMigrationRead for Signer {
    type Error = BuildError;
    type Crossing = OrchardToIronwood;
    fn get_migration(&self) -> ResultOf<Option<MigrationState>> {
        self.store.get_migration()
    }
    fn mined_height(&self, id: TxId) -> ResultOf<Option<BlockHeight>> {
        self.store.mined_height(id)
    }
    fn check_step_satisfiability(
        &self,
        tx: &MigrationTransaction,
        d: ReorgSettleDepth,
    ) -> ResultOf<StepSatisfiability> {
        self.store.check_step_satisfiability(tx, d)
    }
}
impl PoolMigrationWrite for Signer {
    fn replace_migration(&mut self, state: &MigrationState) -> ResultOf<()> {
        self.store.replace_migration(state)
    }
    fn update_transaction(&mut self, id: MigrationTransferId, s: MigrationTxState) -> ResultOf<()> {
        self.store.update_transaction(id, s)
    }
    fn store_proved_transaction(
        &mut self,
        state: &mut MigrationState,
        p: ProvedTransaction,
    ) -> ResultOf<()> {
        self.store.store_proved_transaction(state, p)
    }
}
pub(super) fn sign<P: Parameters + Copy>(
    params: P,
    req: &Value,
    tip: BlockHeight,
    preview: Option<Preview>,
    previous: Option<(MigrationState, MigrationTransferId)>,
) -> ResultOf<MigrationState> {
    if let Some(preview) = &preview {
        check_plan(&params, &preview.plan, tip)?;
    }
    let seed = hex::decode(req["seed"].as_str().ok_or_else(invalid)?).map_err(|_| invalid())?;
    let account = AccountId::ZERO;
    let fp = zip32::fingerprint::SeedFingerprint::from_seed(&seed).ok_or_else(invalid)?;
    let usk = UnifiedSpendingKey::from_seed(&params, &seed, account).map_err(|_| invalid())?;
    let spends = parse_orchard_family_spends(req, "orchard_spends", "orchard")?;
    let material = decode_orchard_notes(params, &seed, account, &spends)?;
    let actual = material
        .notes
        .iter()
        .map(|(n, _)| n.nullifier(&material.fvk).to_bytes())
        .collect::<Vec<_>>();
    let supplied = req["orchard_spends"]
        .as_array()
        .ok_or_else(invalid)?
        .iter()
        .map(|s| bytes(&s["nullifier"]))
        .collect::<ResultOf<Vec<_>>>()?;
    if actual != supplied || !params.is_nu_active(NetworkUpgrade::Nu6_3, tip + 1) {
        return Err(invalid());
    }
    let mut wallet = Signer {
        store: Store::new(tip, None),
        ufvk: usk.to_unified_full_viewing_key(),
        derivation: AccountDerivation::new(fp, account),
        notes: material.notes.into_iter().map(|(n, _)| n).collect(),
    };
    let sk = usk.orchard().ok_or_else(invalid)?;
    let mut rng = BuildRng::os();
    if let Some(preview) = preview {
        if preview.network != params.network_type()
            || preview.nu63 != params.activation_height(NetworkUpgrade::Nu6_3)
            || actual != preview.notes
        {
            return Err(invalid());
        }
        engine::commit_preparation(
            &params,
            tip + 1,
            &mut wallet,
            sk,
            &preview.plan,
            &mut rng,
            ReplanThreshold::DEFAULT,
        )
        .map_err(|_| {
            err(
                "commit_failed",
                "Migration signing failed. Review a fresh plan.",
            )
        })?;
        wallet.store.state.ok_or_else(invalid)
    } else {
        let (mut state, id) = previous.ok_or_else(invalid)?;
        engine::rebuild_expired_transfer(&params, &wallet, sk, &mut state, id, &mut rng)
            .map_err(|_| err("rebuild_failed", "Could not renew the expired transfer"))?;
        Ok(state)
    }
}

pub(super) fn prove<P: Parameters>(
    params: &P,
    req: &Value,
    store: &mut Store,
    state: &mut MigrationState,
    id: MigrationTransferId,
) -> ResultOf<Value> {
    let row = at(state, id)?;
    let anchor = height(&req["anchor_height"])?;
    if row.anchor_boundary().is_some_and(|h| h != anchor) {
        return Err(invalid());
    }
    let expected = row.txid().ok_or_else(invalid)?;
    let expiry = row.expiry_height();
    let mut prover = prover::RequestProver::new(req, anchor, store.tip)?;
    let result = if row.kind().transfer_crossing().is_some() {
        engine::prove_transfer(
            params,
            &mut prover,
            state,
            id,
            store.tip,
            &mut BuildRng::os(),
        )
    } else {
        engine::prove_preparation(&mut prover, state, id, anchor)
    }
    .map_err(|_| {
        err(
            "prove_failed",
            "Migration witnesses or proof could not be verified",
        )
    })?;
    let ProveOutcome::Proved(proved) = result else {
        return Ok(Value::Null);
    };
    let tx = prover::extract(proved.pczt())?;
    if tx.txid() != expected || tx.expiry_height() != expiry {
        return Err(invalid());
    }
    let mut raw = Vec::new();
    tx.write(&mut raw).map_err(|_| invalid())?;
    store.store_proved_transaction(state, proved)?;
    Ok(json!({"id":u32::from(id),"hex":hex::encode(raw)}))
}
