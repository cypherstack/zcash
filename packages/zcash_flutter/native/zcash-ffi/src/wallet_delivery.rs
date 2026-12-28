//! One live RPC at a time per open wallet. The durable encoding survives both
//! process death and an alternate authorization observed with the same txid.
use crate::{
    wallet_db::{self, Unavailable},
    wallet_recovery::{Delivery, Recovery, RecoveryError},
};
use serde_json::{json, Value};
use zcash_protocol::TxId;
#[path = "wallet_proposal.rs"]
mod proposal;
pub(crate) use proposal::Prepared;

type Result<T> = std::result::Result<T, Unavailable>;

fn field<'a>(request: &'a Value, name: &str) -> Result<&'a str> {
    request[name].as_str().ok_or(Unavailable)
}

pub(super) fn dispatch(req: &Value) -> Result<Value> {
    wallet_db::with_payment(
        field(req, "handle")?,
        req.get("account_index")
            .map(|_| wallet_db::accounts::index(req))
            .transpose()?,
        |conn, params, account, live, prepared| {
            let action = field(req, "action")?;
            if matches!(action, "prepare" | "preview") && live.is_none() {
                return proposal::prepare(conn, params, account, prepared, req);
            }
            if action == "reauthorize" && live.is_none() {
                let ids = req["txids"]
                    .as_array()
                    .ok_or(Unavailable)?
                    .iter()
                    .map(|id| {
                        TxId::from_hex(id.as_str().ok_or(Unavailable)?).map_err(|_| Unavailable)
                    })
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
            if action == "discard" {
                Prepared::take(prepared, txid, req)?;
                return Ok(json!({}));
            }
            if action == "begin" {
                let retry = req["retry"].as_bool().ok_or(Unavailable)?;
                if live.is_some() {
                    return Err(Unavailable);
                }
                let delivery = if req["migration"].as_bool().ok_or(Unavailable)? {
                    Recovery::open(conn, params, account)
                        .and_then(|mut r| {
                            if retry {
                                r.retry_migration(txid)
                            } else {
                                r.begin(txid)
                            }
                        })
                        .map_err(|_| Unavailable)?
                } else if retry {
                    match Recovery::open(conn, params, account)
                        .and_then(|mut r| r.retry_payment(txid))
                    {
                        Ok(delivery) => delivery,
                        Err(RecoveryError::ReplayIneligible) => {
                            return Ok(json!({"replay_ineligible":true}));
                        }
                        Err(_) => return Err(Unavailable),
                    }
                } else {
                    Prepared::take(prepared, txid, req)?.begin(conn, params, account)?
                };
                let reply = json!({"attempt":hex::encode(delivery.attempt), "hex":hex::encode(&delivery.raw), "initial": delivery.is_initial()});
                *live = Some(delivery);
                return Ok(reply);
            }
            if !matches!(action, "unknown" | "accepted" | "refused") {
                return Err(Unavailable);
            }
            let attempt = field(req, "attempt")?;
            let guard = live.as_ref().ok_or(Unavailable)?;
            if guard.txid() != txid || hex::encode(guard.attempt) != attempt {
                return Err(Unavailable);
            }
            let delivery = live.take().ok_or(Unavailable)?;
            if action != "unknown" {
                let mut recovery =
                    Recovery::open(conn, params, account).map_err(|_| Unavailable)?;
                match action {
                    "accepted" => recovery.accepted(delivery),
                    "refused" => recovery.refused(delivery),
                    _ => return Err(Unavailable),
                }
                .map_err(|_| Unavailable)?;
            }
            Ok(json!({}))
        },
    )
}
