//! A signed proposal lives only on the handle that prepared it. A preview
//! reads spendability without reserving inputs or touching spending keys.
use super::{field, Delivery, Recovery, Result, Unavailable};
use crate::wallet_db::WalletNetwork;
use crate::{prover_shims::BuildRng, wallet_db, zip318::fees::Shape};
use nonempty::NonEmpty;
use pczt::roles::{prover::Prover, signer::Signer, updater::Updater};
use rand_core::Rng;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashMap},
    convert::Infallible,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use zcash_client_backend::{
    data_api::{
        wallet::{create_pczt_from_proposal, TargetHeight},
        Account, WalletRead,
    },
    fees::{ChangeValue, StandardFeeRule, TransactionBalance},
    proposal::{Proposal, ShieldedInputs},
    wallet::{OvkPolicy, TransparentAddressMetadata},
};
use zcash_client_sqlite::{util::SystemClock, AccountUuid, ReceivedNoteId, WalletDb};
use zcash_keys::keys::transparent::NonHardenedChildIndex;
use zcash_keys::{
    address::Address,
    keys::{transparent::TransparentKeyScope, UnifiedSpendingKey},
};
use zcash_primitives::{
    block::BlockHash,
    transaction::{
        builder::{cached_orchard_proving_key, BundlePadding},
        components::orchard::bundle_version_for_branch,
        fees::zip317,
    },
};
use zcash_proofs::prover::LocalTxProver;
use zcash_protocol::{
    consensus::{BlockHeight, BranchId, NetworkUpgrade, Parameters},
    memo::MemoBytes,
    value::Zatoshis,
    PoolType, ShieldedPool, TxId,
};
use zcash_transparent::bundle::OutPoint;
use zip32::Scope;
use zip321::{Payment, TransactionRequest};

type SaplingKeys = (
    sapling::circuit::SpendVerifyingKey,
    sapling::circuit::OutputVerifyingKey,
);

pub(crate) struct Prepared {
    signed: pczt::Pczt,
    keys: Option<SaplingKeys>,
    token: [u8; 32],
    txid: TxId,
    tip: BlockHeight,
    hash: BlockHash,
    expires_at: Option<u64>,
    nullifiers: Vec<[u8; 32]>,
}

impl Prepared {
    pub(super) fn take(slot: &mut Option<Self>, id: TxId, req: &Value) -> Result<Self> {
        let item = slot.as_ref().ok_or(Unavailable)?;
        if item.txid != id || hex::encode(item.token) != field(req, "token")? {
            return Err(Unavailable);
        }
        slot.take().ok_or(Unavailable)
    }

    pub(super) fn begin(
        self,
        conn: &mut Connection,
        params: WalletNetwork,
        account: AccountUuid,
    ) -> Result<Delivery> {
        let db = WalletDb::from_connection(&*conn, params, SystemClock, BuildRng::os());
        // A new block during review is harmless if the reviewed tip is
        // still canonical. Recheck all inputs for the current mining height.
        let tip = db.chain_height()?.ok_or(Unavailable)?;
        if expired(self.expires_at)?
            || tip < self.tip
            || u32::from(tip) >= *self.signed.global().expiry_height()
            || db.get_block_hash(self.tip)? != Some(self.hash)
        {
            return Err(Unavailable);
        }
        let target = (tip + 1).into();
        let outpoints: Vec<_> = self
            .signed
            .transparent()
            .inputs()
            .iter()
            .map(|i| OutPoint::new(*i.prevout_txid(), *i.prevout_index()))
            .collect();
        if !outpoints.is_empty() {
            wallet_db::selection::selected_coins(&db, account, target, &outpoints)?;
        }
        wallet_db::verify_notes(
            &db,
            account,
            target,
            self.signed
                .sapling()
                .spends()
                .iter()
                .map(|s| (ShieldedPool::Sapling, *s.nullifier()))
                .chain(
                    self.signed
                        .ironwood()
                        .actions()
                        .iter()
                        .map(|a| (ShieldedPool::Ironwood, *a.spend().nullifier())),
                ),
            self.nullifiers.into_iter().collect(),
        )?;
        Recovery::open(conn, params, account)
            .and_then(|mut r| r.extract_payment(self.txid, self.signed, self.keys))
            .map_err(|_| Unavailable)
    }
}

fn expired(expiry: Option<u64>) -> Result<bool> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Unavailable)?
        .as_secs();
    Ok(expiry.is_some_and(|e| now > e))
}

struct Destinations {
    request: TransactionRequest,
    pools: BTreeMap<usize, PoolType>,
    shape: Shape,
    expires_at: Option<u64>,
    total: Zatoshis,
}

#[test]
fn request_total_is_checked_before_funding() {
    use zcash_keys::keys::UnifiedAddressRequest;
    let params = WalletNetwork::regtest(1);
    let recipient = UnifiedSpendingKey::from_seed(&params, &[42; 32], zip32::AccountId::ZERO)
        .unwrap()
        .default_address(UnifiedAddressRequest::ORCHARD)
        .0
        .encode(&params);
    let parse = |amount| {
        Destinations::parse(
            &json!({"payments":[
                {"address":recipient,"amount":1,"pool":"ironwood"},
                {"address":recipient,"amount":amount,"pool":"ironwood"}
            ]}),
            &params,
            50.into(),
        )
    };
    let max = 2_100_000_000_000_000_u64;
    assert_eq!(parse(max - 1).ok().unwrap().total.into_u64(), max);
    assert!(parse(max).is_err());
}

impl Destinations {
    fn parse(req: &Value, params: &WalletNetwork, expiry: BlockHeight) -> Result<Self> {
        let mut payments = vec![];
        let mut shape = Shape::default();
        let mut pools = BTreeMap::new();
        let mut expires_at: Option<u64> = None;
        for (i, p) in req["payments"]
            .as_array()
            .ok_or(Unavailable)?
            .iter()
            .enumerate()
        {
            let addr = field(p, "address")?
                .parse::<zcash_address::ZcashAddress>()
                .map_err(|_| Unavailable)?;
            let recipient =
                Address::try_from_zcash_address(params, addr.clone()).map_err(|_| Unavailable)?;
            if let Address::Unified(ua) = &recipient {
                if ua.expiry_height().is_some_and(|e| expiry > e) {
                    return Err(Unavailable);
                }
                if let Some(e) = ua.expiry_time() {
                    expires_at = Some(expires_at.map_or(e, |prev| prev.min(e)));
                }
            }
            let pool = match field(p, "pool")? {
                "ironwood" => {
                    shape.ironwood_outputs += 1;
                    PoolType::IRONWOOD
                }
                "sapling" => {
                    shape.sapling_outputs += 1;
                    PoolType::SAPLING
                }
                "transparent"
                    if recipient.to_transparent_address().is_some()
                        && !matches!(recipient, Address::Tex(_)) =>
                {
                    shape.transparent_outputs += 1;
                    PoolType::TRANSPARENT
                }
                _ => return Err(Unavailable),
            };
            pools.insert(i, pool);
            let memo = if p["memo"].is_null() {
                None
            } else {
                let bytes = hex::decode(field(p, "memo")?).map_err(|_| Unavailable)?;
                Some(MemoBytes::from_bytes(&bytes).map_err(|_| Unavailable)?)
            };
            let amount =
                Zatoshis::from_u64(p["amount"].as_u64().filter(|v| *v > 0).ok_or(Unavailable)?)
                    .map_err(|_| Unavailable)?;
            payments.push(
                Payment::new(addr, Some(amount), memo, None, None, vec![])
                    .map_err(|_| Unavailable)?,
            );
        }
        if expired(expires_at)? {
            return Err(Unavailable);
        }
        let request = TransactionRequest::new(payments).map_err(|_| Unavailable)?;
        let total = request
            .total()
            .map_err(|_| Unavailable)?
            .ok_or(Unavailable)?;
        Ok(Self {
            request,
            pools,
            shape,
            expires_at,
            total,
        })
    }

    // Adding a change output can itself cross a ZIP 317 fee boundary. A
    // payment with no change must balance exactly at its own quoted fee.
    fn funded(
        &mut self,
        params: &WalletNetwork,
        target: BlockHeight,
        input: Zatoshis,
    ) -> Result<Option<(Zatoshis, Zatoshis)>> {
        let (fee, _) = self.shape.quote(params, target).map_err(|_| Unavailable)?;
        let Some(left) = input - self.total else {
            return Ok(None);
        };
        if left == fee {
            return Ok(Some((fee, Zatoshis::ZERO)));
        }
        self.shape.ironwood_outputs += 1;
        let (fee, _) = self.shape.quote(params, target).map_err(|_| Unavailable)?;
        self.shape.ironwood_outputs -= 1;
        Ok((left - fee).filter(|v| v.is_positive()).map(|v| (fee, v)))
    }
}

fn outpoint(id: &Value) -> Result<OutPoint> {
    let (txid, index) = id
        .as_str()
        .and_then(|s| s.split_once(':'))
        .ok_or(Unavailable)?;
    let id = TxId::from_hex(txid).map_err(|_| Unavailable)?;
    Ok(OutPoint::new(
        *id.as_ref(),
        index.parse().map_err(|_| Unavailable)?,
    ))
}

fn bounded_inputs(raw: Option<&Value>) -> Result<&[Value]> {
    match raw {
        Some(v) => v
            .as_array()
            .filter(|v| v.len() <= 50)
            .map(Vec::as_slice)
            .ok_or(Unavailable),
        None => Ok(&[]),
    }
}

pub(super) fn prepare(
    conn: &mut Connection,
    params: WalletNetwork,
    account: AccountUuid,
    slot: &mut Option<Prepared>,
    req: &Value,
) -> Result<Value> {
    let mut db = WalletDb::from_connection(conn, params, SystemClock, BuildRng::os());
    let block = db.block_fully_scanned()?.ok_or(Unavailable)?;
    let tip = block.block_height();
    let expiry = req["expiry"]
        .as_u64()
        .and_then(|h| u32::try_from(h).ok())
        .map(BlockHeight::from)
        .ok_or(Unavailable)?;
    if req["tip"] != u32::from(tip)
        || db.chain_height()? != Some(tip)
        || expiry <= tip
        || u32::from(tip) < 3
    {
        return Err(Unavailable);
    }
    let target = tip + 1;
    let policy = wallet_db::confirmations();
    let anchor = policy.anchor_height(TargetHeight::from(target));
    if !params.is_nu_active(NetworkUpgrade::Nu6_3, target) {
        return Err(Unavailable);
    }
    let pool = match field(req, "source")? {
        "sapling" => Some(ShieldedPool::Sapling),
        "ironwood" => Some(ShieldedPool::Ironwood),
        "transparent" => None,
        _ => return Err(Unavailable),
    };
    let mut dest = Destinations::parse(req, &params, expiry)?;
    let sweep = pool != Some(ShieldedPool::Ironwood);
    let send_all = req["send_all"].as_bool().ok_or(Unavailable)?;
    if sweep != dest.request.payments().is_empty()
        || (send_all && dest.request.payments().len() != 1)
    {
        return Err(Unavailable);
    }
    let approved = bounded_inputs(req.get("nullifiers"))?;
    let selected = bounded_inputs(req.get("outpoints"))?;
    if approved.is_empty() != pool.is_none() || selected.is_empty() != pool.is_some() {
        return Err(Unavailable);
    }
    let coins = if pool.is_none() {
        let inputs = selected.iter().map(outpoint).collect::<Result<Vec<_>>>()?;
        if let Some(excluded) = req.get("excluded") {
            for coin in excluded.as_array().ok_or(Unavailable)? {
                if inputs.contains(&outpoint(coin)?) {
                    return Err(Unavailable);
                }
            }
        }
        wallet_db::selection::selected_coins(&db, account, target.into(), &inputs)?
    } else {
        vec![]
    };
    let mut notes = Vec::new();
    let mut funded = None;
    let mut scopes = HashMap::new();
    let mut nullifiers = Vec::new();
    let mut total = coins
        .iter()
        .map(|coin| coin.value())
        .sum::<Option<Zatoshis>>()
        .ok_or(Unavailable)?;
    for nf in approved {
        let pool = pool.ok_or(Unavailable)?;
        let mut bytes = [0; 32];
        hex::decode_to_slice(nf.as_str().ok_or(Unavailable)?, &mut bytes)
            .map_err(|_| Unavailable)?;

        let note = wallet_db::selection::selected_note(&db, account, target.into(), pool, bytes)?
            .ok_or(Unavailable)?;
        if (sweep && note.note().value() <= zip317::marginal_fee(&params, target))
            || nullifiers.contains(&bytes)
        {
            return Err(Unavailable);
        }
        if pool == ShieldedPool::Sapling {
            scopes.insert(bytes, note.spending_key_scope());
        }
        nullifiers.push(bytes);
        total = (total + note.note().value()).ok_or(Unavailable)?;
        notes.push(note);
        if !sweep {
            dest.shape.ironwood_inputs = notes.len();
            funded = dest.funded(&params, target, total)?;
            if funded.is_some() && !send_all {
                break;
            }
        }
    }
    let (fee, amount, change, internal) = if sweep {
        dest.shape.sapling_inputs = notes.len();
        dest.shape.transparent_inputs = coins.len();
        dest.shape.ironwood_outputs = 1;
        let (fee, _) = dest.shape.quote(&params, target).map_err(|_| Unavailable)?;
        let value = (total - fee)
            .filter(|v| v.is_positive())
            .ok_or(Unavailable)?;
        (fee, value, Zatoshis::ZERO, value)
    } else {
        let (fee, change) = funded.ok_or(Unavailable)?;
        if send_all && change.is_positive() {
            return Err(Unavailable);
        }
        (fee, dest.total, change, change)
    };
    let changes = internal
        .is_positive()
        .then(|| ChangeValue::shielded(ShieldedPool::Ironwood, internal, None))
        .into_iter()
        .collect();
    let proposal = Proposal::single_step(
        dest.request,
        dest.pools,
        coins,
        NonEmpty::from_vec(notes).map(ShieldedInputs::from_parts),
        anchor,
        TransactionBalance::new(changes, fee).map_err(|_| Unavailable)?,
        StandardFeeRule::Zip317,
        target.into(),
        policy,
        pool.is_none(),
        true,
    )
    .map_err(|_| Unavailable)?;
    let mut reply = json!({"amount":amount.into_u64(),"input":total.into_u64(),"fee":fee.into_u64(),"change":change.into_u64(),"expiry":u32::from(expiry),"nullifiers":&approved[..nullifiers.len()],"outpoints":selected});
    if req["action"] == "preview" {
        return Ok(reply);
    }
    let (signed, txid, keys) = sign(&mut db, account, req, &proposal, scopes, expiry)?;
    let mut token = [0; 32];
    BuildRng::os().fill_bytes(&mut token);
    reply["token"] = json!(hex::encode(token));
    reply["txid"] = json!(txid.to_string());
    *slot = Some(Prepared {
        signed,
        keys,
        txid,
        token,
        tip,
        hash: block.block_hash(),
        expires_at: dest.expires_at,
        nullifiers,
    });
    Ok(reply)
}

// The wallet returns one slot per input, including repeated receivers.
// A missing slot must never shift a later key onto a different input.
fn signing_paths(
    count: usize,
    metadata: Vec<Option<TransparentAddressMetadata>>,
) -> Result<Vec<(TransparentKeyScope, NonHardenedChildIndex)>> {
    if metadata.len() != count {
        return Err(Unavailable);
    }
    metadata
        .into_iter()
        .map(|entry| {
            let entry = entry.ok_or(Unavailable)?;
            let scope = entry.scope().ok_or(Unavailable)?;
            if !matches!(
                scope,
                TransparentKeyScope::INTERNAL | TransparentKeyScope::EXTERNAL
            ) {
                return Err(Unavailable);
            }
            Ok((scope, entry.address_index().ok_or(Unavailable)?))
        })
        .collect()
}

#[test]
fn signing_requires_one_complete_derivation_per_input() {
    assert!(signing_paths(1, vec![]).is_err());
    assert!(signing_paths(1, vec![None]).is_err());
    assert!(signing_paths(0, vec![None]).is_err());
}

// The imported wallet has no ZIP 32 derivation metadata. Resolve Sapling
// scopes from its notes and transparent derivations from address metadata.
fn sign(
    db: &mut WalletDb<&mut Connection, WalletNetwork, SystemClock, BuildRng>,
    account: AccountUuid,
    req: &Value,
    proposal: &Proposal<StandardFeeRule, ReceivedNoteId>,
    mut scopes: HashMap<[u8; 32], Scope>,
    expiry: BlockHeight,
) -> Result<(pczt::Pczt, TxId, Option<SaplingKeys>)> {
    let params = *db.params();
    let target = BlockHeight::from(proposal.min_target_height());
    let seed = hex::decode(field(req, "seed")?).map_err(|_| Unavailable)?;
    if !(32..=252).contains(&seed.len()) {
        return Err(Unavailable);
    }
    let usk = UnifiedSpendingKey::from_seed(&params, &seed, zip32::AccountId::ZERO)
        .map_err(|_| Unavailable)?;
    // get_account_for_ufvk matches *any* one incoming key item. Spending
    // requires all components of the imported account to agree with the seed.
    let stored = db.get_account(account)?.ok_or(Unavailable)?;
    if stored
        .ufvk()
        .ok_or(Unavailable)?
        .encode(&params)
        .map_err(|_| Unavailable)?
        != usk
            .to_unified_full_viewing_key()
            .encode(&params)
            .map_err(|_| Unavailable)?
    {
        return Err(Unavailable);
    }
    let inputs = proposal.steps().first().transparent_inputs();
    let paths = if inputs.is_empty() {
        vec![]
    } else {
        let receivers = inputs
            .iter()
            .map(|coin| coin.recipient())
            .collect::<Vec<_>>();
        signing_paths(
            inputs.len(),
            db.get_transparent_addresses_metadata(account, &receivers)?,
        )?
    };
    let mut rng = BuildRng::os();
    let pczt = create_pczt_from_proposal::<_, _, Infallible, _, Infallible, _>(
        db,
        &params,
        &SystemClock,
        &mut rng,
        account,
        OvkPolicy::Sender,
        proposal,
        Some(expiry),
        BundlePadding::DEFAULT,
    )
    .map_err(|_| Unavailable)?;
    let txid = pczt.txid().map_err(|_| Unavailable)?;
    if !pczt
        .transparent()
        .inputs()
        .iter()
        .map(|i| OutPoint::new(*i.prevout_txid(), *i.prevout_index()))
        .eq(inputs.iter().map(|coin| coin.outpoint().clone()))
    {
        return Err(Unavailable);
    }
    let sapling = usk.sapling().ok_or(Unavailable)?;
    let internal = sapling.derive_internal().ok_or(Unavailable)?;
    let spends = pczt
        .sapling()
        .spends()
        .iter()
        .enumerate()
        .filter(|(_, s)| s.spend_auth_sig().is_none())
        .map(|(i, s)| {
            let key = match scopes.remove(s.nullifier()).ok_or(Unavailable)? {
                Scope::Internal => &internal,
                Scope::External => sapling,
            };
            Ok((i, key.expsk()))
        })
        .collect::<Result<Vec<_>>>()?;
    if !scopes.is_empty() {
        return Err(Unavailable);
    }
    let pczt = Updater::new(pczt)
        .map_err(|_| Unavailable)?
        .update_sapling_with(|mut u| {
            for (i, key) in &spends {
                u.update_spend_with(*i, |mut spend| {
                    spend.set_proof_generation_key(key.proof_generation_key())
                })?;
            }
            Ok(())
        })
        .map_err(|_| Unavailable)?
        .finish();
    let ironwood = pczt
        .ironwood()
        .actions()
        .iter()
        .enumerate()
        .filter_map(|(i, a)| a.spend().spend_auth_sig().is_none().then_some(i))
        .collect::<Vec<_>>();
    let mut prover = Prover::new(pczt).map_err(|_| Unavailable)?;
    let keys = if prover.requires_sapling_proofs() {
        let spend = Path::new(field(req, "spend_params")?);
        let output = Path::new(field(req, "output_params")?);
        if !spend.is_file() || !output.is_file() {
            return Err(Unavailable);
        }
        let p = std::panic::catch_unwind(|| LocalTxProver::new(spend, output))
            .map_err(|_| Unavailable)?;
        prover = prover
            .create_sapling_proofs(&mut rng, &p, &p)
            .map_err(|_| Unavailable)?;
        Some(p.verifying_keys())
    } else {
        None
    };
    let version = bundle_version_for_branch(
        BranchId::for_height(&params, target),
        orchard::ValuePool::Ironwood,
    )
    .ok_or(Unavailable)?;
    let pk = cached_orchard_proving_key(version.circuit_version());
    let proved = prover
        .create_ironwood_proof(&mut rng, pk)
        .map_err(|_| Unavailable)?
        .finish();
    let mut signer = Signer::new(proved, params.network_type()).map_err(|_| Unavailable)?;
    for (i, (scope, index)) in paths.into_iter().enumerate() {
        let key = usk
            .transparent()
            .ok_or(Unavailable)?
            .derive_secret_key(scope, index)
            .map_err(|_| Unavailable)?;
        signer.sign_transparent(i, &key).map_err(|_| Unavailable)?;
    }
    for (i, key) in spends {
        signer
            .sign_sapling(&mut rng, i, key.ask())
            .map_err(|_| Unavailable)?;
    }
    let ask = orchard::keys::SpendAuthorizingKey::from(usk.orchard().ok_or(Unavailable)?);
    for i in ironwood {
        signer
            .sign_ironwood(&mut rng, i, &ask)
            .map_err(|_| Unavailable)?;
    }
    let signed = signer.finish();
    if signed.txid().map_err(|_| Unavailable)? != txid
        || *signed.global().expiry_height() != u32::from(expiry)
    {
        return Err(Unavailable);
    }
    Ok((signed, txid, keys))
}
