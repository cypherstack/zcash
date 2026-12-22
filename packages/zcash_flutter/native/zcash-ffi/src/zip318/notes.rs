//! Orchard notes as the tests of the migration engine describe them.

use super::{err, read_hex_32, BuildError};
use incrementalmerkletree::witness::IncrementalWitness;
use orchard::tree::MerkleHashOrchard;
use serde_json::Value;
use zcash_keys::{address::Address, keys::UnifiedSpendingKey};
use zcash_primitives::merkle_tree::read_incremental_witness;
use zcash_protocol::consensus::Parameters;
use zcash_protocol::value::MAX_MONEY;
use zip32::AccountId;

const TREE_DEPTH: u8 = orchard::NOTE_COMMITMENT_TREE_DEPTH as u8;

/// V2 (Orchard, ZIP 212) and V3 (Ironwood, ZIP 2005) notes commit differently.
pub(super) struct ParsedOrchardFamilySpend {
    pub(super) value: u64,
    recipient: String,
    rseed: [u8; 32],
    rho: [u8; 32],
    note_version: String,
    witness_bytes: Vec<u8>,
    anchor: [u8; 32],
}

pub(super) fn read_zatoshis(value: &Value, field: &str) -> Result<u64, BuildError> {
    let raw = value.get(field).and_then(Value::as_u64).ok_or_else(|| {
        err(
            "invalid_request",
            &format!("{field} must be a non-negative integer"),
        )
    })?;
    if raw > MAX_MONEY {
        return Err(err(
            "invalid_request",
            &format!("{field} exceeds max money"),
        ));
    }
    Ok(raw)
}

pub(super) fn parse_orchard_family_spends(
    request: &Value,
    field: &str,
    label: &str,
) -> Result<Vec<ParsedOrchardFamilySpend>, BuildError> {
    let mut spends = Vec::new();
    let Some(raw) = request.get(field) else {
        return Ok(spends);
    };
    let raw = raw
        .as_array()
        .ok_or_else(|| err("invalid_request", &format!("{field} must be an array")))?;
    for entry in raw {
        if !entry.is_object() {
            return Err(err(
                "invalid_request",
                &format!("each {field} entry must be a JSON object"),
            ));
        }
        let value = read_zatoshis(entry, "value_zatoshis")?;
        if value == 0 {
            return Err(err(
                "invalid_request",
                &format!("{label} spend value_zatoshis must be positive"),
            ));
        }
        let recipient = entry
            .get("recipient")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                err(
                    "invalid_request",
                    &format!("{label} spend recipient must be a string"),
                )
            })?
            .to_string();
        let rseed = read_hex_32(entry, "rseed", "invalid_request")?;
        let rho = read_hex_32(entry, "rho", "invalid_request")?;
        let note_version = entry
            .get("note_version")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                err(
                    "invalid_request",
                    &format!("{label} spend note_version must be a string ('v2' or 'v3')"),
                )
            })?
            .to_string();
        let witness_hex = entry
            .get("witness")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                err(
                    "invalid_request",
                    &format!("{label} spend witness must be a hex string"),
                )
            })?;
        let witness_bytes = hex::decode(witness_hex.trim()).map_err(|_| {
            err(
                "invalid_request",
                &format!("{label} spend witness is not valid hex"),
            )
        })?;
        let anchor = read_hex_32(entry, "anchor", "invalid_request")?;
        spends.push(ParsedOrchardFamilySpend {
            value,
            recipient,
            rseed,
            rho,
            note_version,
            witness_bytes,
            anchor,
        });
    }
    Ok(spends)
}

pub(super) struct PreparedOrchard {
    pub(super) fvk: orchard::keys::FullViewingKey,
    pub(super) notes: Vec<(orchard::Note, orchard::tree::MerklePath)>,
}

/// The Orchard notes of [spends], each checked against its witness and the
/// one anchor they all share, with the keys of the account that spends them.
pub(super) fn decode_orchard_notes<P: Parameters + Copy>(
    params: P,
    seed: &[u8],
    account: AccountId,
    spends: &[ParsedOrchardFamilySpend],
) -> Result<PreparedOrchard, BuildError> {
    use orchard::keys::FullViewingKey;
    use orchard::note::{ExtractedNoteCommitment, Note, NoteVersion, RandomSeed, Rho};
    use orchard::value::NoteValue as OrchardNoteValue;

    if spends.is_empty() {
        return Err(err("invalid_request", "no Orchard spends to decode"));
    }
    let usk = UnifiedSpendingKey::from_seed(&params, seed, account).map_err(|_| {
        err(
            "derivation_error",
            "could not derive a spending key from the seed",
        )
    })?;
    let sk = usk.orchard().expect("from_seed derives the Orchard key");
    let fvk = FullViewingKey::from(sk);

    let mut notes = Vec::with_capacity(spends.len());
    let mut anchor_bytes: Option<[u8; 32]> = None;
    for spend in spends {
        let version = match spend.note_version.as_str() {
            "v2" => NoteVersion::V2,
            "v3" => {
                return Err(err(
                    "unsupported_orchard_note_version",
                    "a v3 note is an Ironwood note, not an Orchard one: it is \
                         already in the destination pool, so there is nothing to \
                         migrate. The two pools share an action shape but have \
                         separate commitment trees and nullifier sets",
                ))
            }
            _ => {
                return Err(err(
                    "invalid_request",
                    "orchard spend note_version must be 'v2' or 'v3'",
                ))
            }
        };

        let recipient = match Address::decode(&params, &spend.recipient) {
            Some(Address::Unified(ua)) => ua.orchard().copied().ok_or_else(|| {
                err(
                    "invalid_request",
                    "orchard spend recipient must carry an Orchard receiver",
                )
            })?,
            _ => {
                return Err(err(
                    "invalid_request",
                    "orchard spend recipient must be a Unified Address with an \
                         Orchard receiver, for the request network",
                ))
            }
        };
        if fvk.scope_for_address(&recipient).is_none() {
            return Err(err(
                "note_not_spendable",
                "orchard spend recipient is not an address of the account viewing key",
            ));
        }

        let rho = Option::<Rho>::from(Rho::from_bytes(&spend.rho)).ok_or_else(|| {
            err(
                "invalid_request",
                "orchard spend rho is not a canonical value",
            )
        })?;
        let rseed = Option::<RandomSeed>::from(RandomSeed::from_bytes(spend.rseed, &rho))
            .ok_or_else(|| {
                err(
                    "invalid_request",
                    "orchard spend rseed does not belong to the supplied rho",
                )
            })?;
        let note = Option::<Note>::from(Note::from_parts(
            recipient,
            OrchardNoteValue::from_raw(spend.value),
            rho,
            rseed,
            version,
        ))
        .ok_or_else(|| {
            err(
                "invalid_request",
                "the orchard spend note components do not form a valid note",
            )
        })?;

        let witness: IncrementalWitness<MerkleHashOrchard, TREE_DEPTH> =
            read_incremental_witness(&spend.witness_bytes[..])
                .map_err(|_| err("invalid_request", "orchard spend witness is malformed"))?;
        let path = witness.path().ok_or_else(|| {
            err(
                "invalid_request",
                "orchard spend witness has no Merkle path",
            )
        })?;
        let path = orchard::tree::MerklePath::from(path);

        let anchor = Option::<orchard::Anchor>::from(orchard::Anchor::from_bytes(spend.anchor))
            .ok_or_else(|| {
                err(
                    "invalid_request",
                    "orchard spend anchor is not a canonical tree root",
                )
            })?;
        let cmx = ExtractedNoteCommitment::from(note.commitment());
        if path.root(cmx) != anchor {
            return Err(err(
                "witness_anchor_mismatch",
                "the orchard spend witness does not witness this note against the \
                     supplied anchor",
            ));
        }
        match anchor_bytes {
            None => anchor_bytes = Some(spend.anchor),
            Some(existing) if existing != spend.anchor => {
                return Err(err(
                    "anchor_mismatch",
                    "all Orchard spends in one build must share the same anchor",
                ))
            }
            Some(_) => {}
        }
        notes.push((note, path));
    }

    Ok(PreparedOrchard { fvk, notes })
}
