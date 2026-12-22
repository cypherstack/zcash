//! Moves mined regtest coins to a shielded address, so that a live test has
//! notes to spend. There is no mainnet or testnet form of it: a wallet spends
//! through its database.

use orchard::{keys::OutgoingViewingKey, tree::MerkleHashOrchard, Address as OrchardAddress};
use serde_json::{json, Value};
use std::convert::Infallible;
use zcash_keys::{
    address::Address,
    keys::transparent::{AccountPrivKey, NonHardenedChildIndex},
};
use zcash_primitives::transaction::{
    builder::{BuildConfig, Builder, BundlePadding},
    fees::zip317::FeeRule,
    Transaction,
};
use zcash_protocol::{
    consensus::{BlockHeight, NetworkUpgrade, Parameters},
    memo::MemoBytes,
    value::Zatoshis,
};
use zcash_transparent::{
    address::TransparentAddress,
    builder::{NoPqKeys, TransparentSigningSet},
    bundle::{OutPoint, TxOut},
};
use zip32::AccountId;

use crate::prover_shims::{BuildRng, NoProver};

type Result<T> = std::result::Result<T, (String, String)>;

fn invalid(field: &str) -> (String, String) {
    ("invalid_request".into(), format!("{field} is invalid"))
}

fn failed(error: impl std::fmt::Display) -> (String, String) {
    ("build_failed".into(), error.to_string())
}

/// Mined coins that all pay one external address of a seed's first account.
pub(crate) struct Coins {
    pub key: secp256k1::SecretKey,
    pub coins: Vec<(OutPoint, Zatoshis)>,
}

pub(crate) struct Payment {
    pub to: OrchardAddress,
    pub value: Zatoshis,
    pub memo: MemoBytes,
    pub ovk: Option<OutgoingViewingKey>,
}

/// Spends all of `coins` on `payments`, which go to Orchard below NU6.3 and to
/// Ironwood from it on (ZIP 258). `anchor` is a root of that pool's tree.
pub(crate) fn prepare<P: Parameters>(
    params: P,
    height: BlockHeight,
    anchor: orchard::Anchor,
    coins: &Coins,
    payments: &[Payment],
) -> Result<(Builder<P, ()>, TransparentSigningSet)> {
    let ironwood = params.is_nu_active(NetworkUpgrade::Nu6_3, height);
    let mut builder = Builder::new(
        params,
        height,
        BuildConfig::Standard {
            sapling_anchor: None,
            orchard_anchor: (!ironwood).then_some(anchor),
            ironwood_anchor: ironwood.then_some(anchor),
            orchard_padding: BundlePadding::DEFAULT,
            ironwood_padding: BundlePadding::DEFAULT,
        },
    );
    let mut keys = TransparentSigningSet::new();
    let public = keys.add_key(coins.key);
    let script = TransparentAddress::from_pubkey(&public).script();
    for (outpoint, value) in &coins.coins {
        let coin = TxOut::new(*value, script.clone().into());
        builder
            .add_transparent_p2pkh_input(public, outpoint.clone(), coin)
            .map_err(failed)?;
    }
    for p in payments {
        let (ovk, memo) = (p.ovk.clone(), p.memo.clone());
        if ironwood {
            builder.add_ironwood_output::<Infallible>(ovk, p.to, p.value, memo)
        } else {
            builder.add_orchard_output::<Infallible>(ovk, p.to, p.value, memo)
        }
        .map_err(failed)?;
    }
    Ok((builder, keys))
}

pub(crate) fn build<P: Parameters>(
    (builder, keys): (Builder<P, ()>, TransparentSigningSet),
) -> Result<Transaction> {
    let built = builder
        .build(
            &keys,
            &NoPqKeys,
            &[],
            &[],
            BuildRng::os(),
            &NoProver,
            &NoProver,
            &FeeRule::standard(),
        )
        .map_err(failed)?;
    Ok(built.transaction().clone())
}

/// A root of the tree that lightwalletd or zebrad gives for the pool, whose
/// empty form is an empty string.
pub(crate) fn anchor(tree: &str) -> Option<orchard::Anchor> {
    if tree.is_empty() {
        return Some(orchard::Anchor::empty_tree());
    }
    const DEPTH: u8 = orchard::NOTE_COMMITMENT_TREE_DEPTH as u8;
    let tree = crate::read_frontier::<MerkleHashOrchard, DEPTH>(&hex::decode(tree).ok()?).ok()?;
    Some(tree.root().into())
}

pub(crate) fn coins<P: Parameters>(params: &P, request: &Value) -> Result<Coins> {
    let seed = request["seed"]
        .as_str()
        .and_then(|s| hex::decode(s).ok())
        .filter(|s| s.len() >= 32)
        .ok_or_else(|| invalid("seed"))?;
    let key = request["child_index"]
        .as_u64()
        .and_then(|i| NonHardenedChildIndex::from_index(i.try_into().ok()?))
        .and_then(|i| {
            let account = AccountPrivKey::from_seed(params, &seed, AccountId::ZERO).ok()?;
            account.derive_external_secret_key(i).ok()
        })
        .ok_or_else(|| invalid("child_index"))?;
    let coins = request["coins"]
        .as_array()
        .filter(|coins| !coins.is_empty())
        .and_then(|coins| coins.iter().map(coin).collect())
        .ok_or_else(|| invalid("coins"))?;
    Ok(Coins { key, coins })
}

fn coin(coin: &Value) -> Option<(OutPoint, Zatoshis)> {
    let mut txid: [u8; 32] = hex::decode(coin["txid"].as_str()?).ok()?.try_into().ok()?;
    txid.reverse();
    Some((
        OutPoint::new(txid, coin["vout"].as_u64()?.try_into().ok()?),
        Zatoshis::from_u64(coin["value_zatoshis"].as_u64()?).ok()?,
    ))
}

/// Sends all the coins of the request, less the ZIP 317 fee, to its address.
pub(crate) fn fund(request: &Value) -> Result<Value> {
    let height = |field: &str| {
        request[field]
            .as_u64()
            .and_then(|h| u32::try_from(h).ok())
            .filter(|h| *h > 0)
            .ok_or_else(|| invalid(field))
    };
    let params = crate::staged_regtest::params(Some(height("nu63_activation_height")?));
    let target = BlockHeight::from_u32(height("target_height")?);
    let anchor = request["tree"]
        .as_str()
        .and_then(anchor)
        .ok_or_else(|| invalid("tree"))?;
    let coins = coins(&params, request)?;
    let to = match request["address"]
        .as_str()
        .and_then(|a| Address::decode(&params, a))
    {
        Some(Address::Unified(ua)) => ua.orchard().copied(),
        _ => None,
    }
    .ok_or_else(|| invalid("address"))?;

    let mut payment = Payment {
        to,
        value: Zatoshis::ZERO,
        memo: MemoBytes::empty(),
        ovk: None,
    };
    let fee = prepare(
        params,
        target,
        anchor,
        &coins,
        std::slice::from_ref(&payment),
    )?
    .0
    .get_fee(&FeeRule::standard())
    .map_err(failed)?;
    let total: Option<Zatoshis> = coins.coins.iter().map(|(_, value)| *value).sum();
    payment.value = total
        .and_then(|total| total - fee)
        .filter(|value| value.is_positive())
        .ok_or_else(|| {
            let message = "the coins do not cover the fee";
            ("insufficient_funds".into(), message.to_owned())
        })?;

    let tx = build(prepare(params, target, anchor, &coins, &[payment])?)?;
    let mut raw = Vec::new();
    tx.write(&mut raw).map_err(failed)?;
    Ok(json!({
        "transaction": hex::encode(raw),
        "txid": tx.txid().to_string(),
        "fee_zatoshis": u64::from(fee),
    }))
}
