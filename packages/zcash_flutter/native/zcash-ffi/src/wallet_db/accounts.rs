//! Sequential ZIP 32 accounts share a single encrypted database, birthday,
//! block scan and writer lease. Database UUIDs are resolved from authenticated
//! account metadata, never accepted as payment authority from the caller.
use super::*;
use zcash_keys::keys::UnifiedSpendingKey;
use zip32::AccountId;

pub(super) struct AccountsMigration;
impl schemerz::Migration<Uuid> for AccountsMigration {
    fn id(&self) -> Uuid {
        Uuid::from_u128(0xeed3b4fd_26a0_4ba4_a043_ada29c467436)
    }
    fn dependencies(&self) -> HashSet<Uuid> {
        HashSet::from([WalletIdentity.id()])
    }
    fn description(&self) -> &'static str {
        "Bind secondary ZIP 32 account indices to verified WalletDb accounts."
    }
}
impl RusqliteMigration for AccountsMigration {
    type Error = WalletMigrationError;
    fn up(&self, tx: &rusqlite::Transaction) -> Result<(), Self::Error> {
        tx.execute_batch(
            "CREATE TABLE ext_stack_accounts(
               idx INTEGER PRIMARY KEY CHECK(idx > 0 AND idx < 2147483648),
               account BLOB UNIQUE NOT NULL, fingerprint TEXT UNIQUE NOT NULL
            )",
        )?;
        Ok(())
    }
}

fn fingerprint(network: NetworkType, index: u32, key: &str) -> String {
    let network = crate::network_type_label(network);
    hex::encode(Sha256::digest(format!(
        "zcash-account-fingerprint-v1\0{network}\0{index}\0{key}"
    )))
}

pub(crate) fn index(req: &Value) -> ResultOf<u32> {
    match req.get("account_index") {
        None => Ok(0),
        Some(i) => i
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or(Unavailable),
    }
}

impl Wallet {
    pub(super) fn account_at(&self, index: u32) -> ResultOf<AccountUuid> {
        if index == 0 {
            self.account.ok_or(Unavailable)
        } else {
            self.secondary
                .get((index - 1) as usize)
                .copied()
                .ok_or(Unavailable)
        }
    }

    pub(super) fn verify_accounts(&mut self, birthday: Option<Vec<u8>>) -> ResultOf<()> {
        let mut ids = self.db().get_account_ids()?;
        let mut slots = self
            .conn
            .prepare("SELECT idx,account,fingerprint FROM ext_stack_accounts ORDER BY idx")?
            .query_map([], |r| {
                Ok((
                    r.get::<_, u32>(0)?,
                    r.get::<_, Uuid>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let Some(encoded) = birthday else {
            return if ids.is_empty() && slots.is_empty() {
                Ok(())
            } else {
                Err(Unavailable)
            };
        };
        let prior = TreeState::decode(&*encoded).map_err(|_| Unavailable)?;
        for (offset, (index, uuid, _)) in slots.iter().enumerate() {
            if offset + 1 != *index as usize {
                return Err(Unavailable);
            }
            let id = AccountUuid::from_uuid(*uuid);
            ids.retain(|i| *i != id);
            self.secondary.push(id);
        }
        let [root] = ids.as_slice() else {
            return Err(Unavailable);
        };
        self.account = Some(*root);
        let root_fingerprint = self.conn.query_row(
            "SELECT fingerprint FROM ext_stack_identity WHERE id=1",
            [],
            |r| r.get::<_, String>(0),
        )?;
        slots.push((0, root.expose_uuid(), root_fingerprint));
        for (index, uuid, expected) in slots {
            let id = AccountUuid::from_uuid(uuid);
            let account = self.db().get_account(id)?.ok_or(Unavailable)?;
            let key = account.ufvk().ok_or(Unavailable)?;
            let ufvk = match self.params.kind {
                NetworkType::Regtest => key.encode(&TestNetwork),
                _ => key.encode(&self.params),
            }
            .map_err(|_| Unavailable)?;
            if fingerprint(self.params.kind, index, &ufvk) != expected
                || u64::from(u32::from(self.db().get_account_birthday(id)?)) != prior.height + 1
            {
                return Err(Unavailable);
            }
            Recovery::open(&mut self.conn, self.params, id).map_err(|_| Unavailable)?;
        }
        Ok(())
    }

    pub(super) fn add_account(&mut self, req: &Value) -> ResultOf<Value> {
        let index = index(req)?;
        if self.account.is_none()
            || self.prepared.is_some()
            || self.delivery.is_some()
            || index as usize != self.secondary.len() + 1
        {
            return Err(Unavailable);
        }
        let mut seed = hex::decode(string(req, "seed")?).map_err(|_| Unavailable)?;
        if !(32..=252).contains(&seed.len()) {
            return Err(Unavailable);
        }
        let derive = |id| {
            UnifiedSpendingKey::from_seed(&self.params, &seed, id)
                .map(|k| k.to_unified_full_viewing_key())
                .map_err(|_| Unavailable)
        };
        let root = derive(AccountId::ZERO)?;
        let child = derive(AccountId::try_from(index).map_err(|_| Unavailable)?)?;
        seed.fill(0);
        let encode = |key: &zcash_keys::keys::UnifiedFullViewingKey| {
            match self.params.kind {
                NetworkType::Regtest => key.encode(&TestNetwork),
                _ => key.encode(&self.params),
            }
            .map_err(|_| Unavailable)
        };
        self.verify_ufvk(&encode(&root)?)?;
        let identity = fingerprint(self.params.kind, index, &encode(&child)?);
        if identity != string(req, "fingerprint")? {
            return Err(Unavailable);
        }
        let prior = self.prior()?;
        let state = prior.to_chain_state().map_err(|_| Unavailable)?;
        let birthday = AccountBirthday::from_treestate(prior, None).map_err(|_| Unavailable)?;
        let id = self
            .db()
            .transactionally_with_extension(|db, ext| -> ResultOf<_> {
                // A new key may have received before it was added to this device.
                // No old scan range can certify an empty balance for that key.
                db.truncate_to_chain_state(state)?;
                let added = db.import_account_ufvk(
                    "Stack",
                    &child,
                    &birthday,
                    AccountPurpose::Spending { derivation: None },
                    None,
                )?;
                ext.execute(
                    "INSERT INTO ext_stack_accounts(idx,account,fingerprint) VALUES(?,?,?)",
                    (index, added.id().expose_uuid(), &identity),
                )?;
                Ok(added.id())
            })?;
        self.secondary.push(id);
        self.account_list()
    }

    pub(super) fn account_list(&mut self) -> ResultOf<Value> {
        let mut list = Vec::new();
        for id in self.account.into_iter().chain(self.secondary.clone()) {
            let account = self.db().get_account(id)?.ok_or(Unavailable)?;
            let key = account.ufvk().ok_or(Unavailable)?;
            let encoded = match self.params.kind {
                NetworkType::Regtest => key.encode(&TestNetwork),
                _ => key.encode(&self.params),
            }
            .map_err(|_| Unavailable)?;
            let index = list.len() as u32;
            let birthday = u32::from(self.db().get_account_birthday(id)?);
            list.push(json!({"index":index, "birthday":birthday,
                "fingerprint":fingerprint(self.params.kind, index, &encoded)}));
        }
        Ok(json!({"accounts":list}))
    }
}
