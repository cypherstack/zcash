//! One live RPC at a time per open wallet. The durable encoding survives both
//! process death and an alternate authorization observed with the same txid.
use crate::{
    prover_shims::BuildRng,
    wallet_db::{self, Unavailable, WalletNetwork},
    wallet_recovery::{Delivery, Recovery},
};
use rusqlite::Connection;
use serde_json::{json, Value};
use zcash_client_backend::{
    data_api::{wallet::TargetHeight, Account, SentTransaction, SentTransactionOutput, WalletRead},
    decrypt_transaction,
    wallet::{Note, Recipient},
    TransferType,
};
use zcash_client_sqlite::{util::SystemClock, AccountUuid, WalletDb};
use zcash_primitives::transaction::Transaction;
use zcash_protocol::{
    consensus::{BlockHeight, BranchId},
    value::Zatoshis,
    TxId,
};

type Result<T> = std::result::Result<T, Unavailable>;

fn field<'a>(request: &'a Value, name: &str) -> Result<&'a str> {
    request[name].as_str().ok_or(Unavailable)
}

pub(super) fn dispatch(req: &Value) -> Result<Value> {
    wallet_db::with_wallet(field(req, "handle")?, |conn, params, account, live| {
        let action = field(req, "action")?;
        if action == "reauthorize" && live.is_none() {
            let ids = req["txids"]
                .as_array()
                .ok_or(Unavailable)?
                .iter()
                .map(|id| TxId::from_hex(id.as_str().ok_or(Unavailable)?).map_err(|_| Unavailable))
                .collect::<Result<Vec<_>>>()?;
            Recovery::open(conn, params, account)
                .and_then(|mut r| r.reauthorize_migration(&ids))
                .map_err(|_| Unavailable)?;
            return Ok(json!({}));
        }
        let txid = TxId::from_hex(field(req, "txid")?).map_err(|_| Unavailable)?;
        if action == "status" {
            let status = Recovery::open(conn, params, account)
                .and_then(|r| r.status(txid))
                .map_err(|_| Unavailable)?;
            return Ok(json!({"delivery_status":status}));
        }
        if action == "begin" {
            let retry = req["retry"].as_bool().ok_or(Unavailable)?;
            if live.is_some() {
                return Err(Unavailable);
            }
            let delivery = if req["migration"] == true {
                Recovery::open(conn, params, account)
                    .and_then(|mut r| {
                        if retry {
                            r.retry_migration(txid)
                        } else {
                            r.begin(txid)
                        }
                    })
                    .map_err(|_| Unavailable)?
            } else {
                payment(conn, params, account, txid, retry, req)?
            };
            let reply = json!({"attempt":hex::encode(delivery.attempt), "hex":hex::encode(&delivery.raw), "initial": delivery.is_initial()});
            *live = Some(delivery);
            return Ok(reply);
        }
        let attempt = field(req, "attempt")?;
        let guard = live.as_ref().ok_or(Unavailable)?;
        if guard.txid() != txid || hex::encode(guard.attempt) != attempt {
            return Err(Unavailable);
        }
        let delivery = live.take().ok_or(Unavailable)?;
        if action != "unknown" {
            let mut recovery = Recovery::open(conn, params, account).map_err(|_| Unavailable)?;
            match action {
                "accepted" => recovery.accepted(delivery),
                "refused" => recovery.refused(delivery),
                _ => return Err(Unavailable),
            }
            .map_err(|_| Unavailable)?;
        }
        Ok(json!({}))
    })
}

fn payment(
    conn: &mut Connection,
    params: WalletNetwork,
    account: AccountUuid,
    id: TxId,
    retry: bool,
    req: &Value,
) -> Result<Delivery> {
    let raw = hex::decode(field(req, "hex")?).map_err(|_| Unavailable)?;
    if retry {
        return Recovery::open(conn, params, account)
            .and_then(|mut r| r.retry(id, &raw))
            .map_err(|_| Unavailable);
    }
    let tip = req["tip"]
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v < u32::MAX)
        .ok_or(Unavailable)?;
    let target = BlockHeight::from(tip + 1);
    let branch = BranchId::for_height(&params, target);
    let mut reader = raw.as_slice();
    let tx = Transaction::read(&mut reader, branch).map_err(|_| Unavailable)?;
    if !reader.is_empty() || tx.txid() != id || tx.consensus_branch_id() != branch {
        return Err(Unavailable);
    }
    let mut verified = Vec::new();
    tx.write(&mut verified).map_err(|_| Unavailable)?;
    if verified != raw {
        return Err(Unavailable);
    }
    let fee =
        Zatoshis::from_u64(req["fee"].as_u64().ok_or(Unavailable)?).map_err(|_| Unavailable)?;
    let inputs: Vec<_> = tx
        .transparent_bundle()
        .into_iter()
        .flat_map(|b| b.vin().iter())
        .map(|v| v.prevout().clone())
        .collect();
    let expected: Vec<String> =
        serde_json::from_value(req["nullifiers"].clone()).map_err(|_| Unavailable)?;
    wallet_db::verify_selection(conn, params, account, &tx, target, &expected)?;
    let db = WalletDb::from_connection(&*conn, params, SystemClock, BuildRng::os());
    let key = db
        .get_account(account)?
        .and_then(|a| a.ufvk().cloned())
        .ok_or(Unavailable)?;
    let decrypted = decrypt_transaction(
        &params,
        None,
        Some(tip.into()),
        &tx,
        &[(account, key)].into(),
    );
    let mut outputs = Vec::new();
    let mut record = |index, note: Note, memo| {
        let value = note.value();
        outputs.push(SentTransactionOutput::from_parts(
            index,
            Recipient::InternalShielded {
                receiving_account: account,
                external_address: None,
                note: Box::new(note),
            },
            value,
            Some(memo),
        ));
    };
    for out in decrypted.sapling_outputs() {
        if out.transfer_type() != TransferType::Outgoing {
            record(
                out.index(),
                Note::Sapling(out.note().clone()),
                out.memo().clone(),
            );
        }
    }
    for out in decrypted
        .orchard_outputs()
        .iter()
        .chain(decrypted.ironwood_outputs())
    {
        if out.transfer_type() != TransferType::Outgoing {
            let (note, pool) = *out.note();
            record(
                out.index(),
                Note::Orchard { note, pool },
                out.memo().clone(),
            );
        }
    }
    let sent = SentTransaction::new(
        &tx,
        std::time::SystemTime::now().into(),
        TargetHeight::from(tip + 1),
        account,
        &outputs,
        fee,
        &inputs,
    );
    Recovery::open(conn, params, account)
        .and_then(|mut r| r.send(&sent))
        .map_err(|_| Unavailable)
}
