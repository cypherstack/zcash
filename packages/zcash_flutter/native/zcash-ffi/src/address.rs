//! Addresses, as `zcash_keys` reads them.
use serde_json::{json, Value};
use zcash_address::{ConversionError, ZcashAddress};
use zcash_keys::address::{Address, Receiver, UnifiedAddress};
use zcash_protocol::{consensus::NetworkType, PoolType};
use zcash_transparent::address::TransparentAddress;

/// What `encoded` is and which receivers it has, or the category and the
/// message of the error. A testnet transparent address is a regtest one too.
pub(crate) fn decode(
    encoded: &str,
    network: NetworkType,
) -> Result<Value, (&'static str, &'static str)> {
    let address = ZcashAddress::try_from_encoded(encoded)
        .map_err(|_| ("invalid_address", "invalid Zcash address"))?
        .convert_if_network::<Address>(network)
        .map_err(|e| match e {
            ConversionError::IncorrectNetwork { .. } => {
                ("wrong_network", "address is not valid for expected network")
            }
            ConversionError::Unsupported(_) => {
                ("unsupported_address", "address type is unsupported")
            }
            ConversionError::User(_) => ("invalid_address", "invalid Zcash address"),
        })?;
    let orchard = address.can_receive_as(PoolType::ORCHARD);
    let sapling = address.can_receive_as(PoolType::SAPLING);
    // Not `can_receive_as`: it counts a post-quantum receiver as well.
    let transparent = address.to_transparent_address().is_some();
    let unified = match &address {
        Address::Unified(unified) => Some(unified),
        _ => None,
    };
    Ok(json!({
        "network": super::network_type_label(network),
        "receiver_type": match &address {
            Address::Sapling(_) => "sapling",
            Address::Transparent(TransparentAddress::PublicKeyHash(_)) => "p2pkh",
            Address::Transparent(TransparentAddress::ScriptHash(_)) => "p2sh",
            Address::Tex(_) => "tex",
            Address::Unified(_) => "unified",
        },
        "pool": match (orchard, sapling, transparent) {
            (true, false, false) => "orchard",
            (false, true, false) => "sapling",
            (false, false, true) => "transparent",
            _ => "mixed",
        },
        "receivers": {"orchard": orchard, "sapling": sapling, "transparent": transparent},
        "unified_receivers": unified.map(|unified| receivers(unified, network)),
        "expiry_height": unified.and_then(|unified| unified.expiry_height()).map(u32::from),
        "expiry_time": unified.and_then(|unified| unified.expiry_time()),
    }))
}

/// The receivers a wallet can pay, Orchard first, then Sapling, then
/// transparent. An Orchard receiver has no encoding of its own.
fn receivers(unified: &UnifiedAddress, network: NetworkType) -> Vec<Value> {
    let receivers = unified.as_understood_receivers();
    let receivers = receivers.iter().filter_map(|receiver| {
        let kind = match receiver {
            Receiver::Orchard(_) => return Some(json!({"kind": "orchard", "address": null})),
            Receiver::Sapling(_) => "sapling",
            Receiver::Transparent(TransparentAddress::PublicKeyHash(_)) => "p2pkh",
            Receiver::Transparent(TransparentAddress::ScriptHash(_)) => "p2sh",
            Receiver::PqP2sh(_) => return None,
        };
        let address = receiver.to_zcash_address(network).encode();
        Some(json!({"kind": kind, "address": address}))
    });
    receivers.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use zcash_address::{
        unified::{self, Encoding, PqP2shReceiver, Receiver, Revision, Uitem},
        ToAddress,
    };
    use zcash_keys::keys::{UnifiedAddressRequest, UnifiedSpendingKey};
    use zcash_protocol::consensus::MainNetwork;
    use NetworkType::{Main, Regtest, Test};

    /// An Orchard and a Sapling receiver.
    fn shielded() -> (Receiver, Receiver) {
        let usk = UnifiedSpendingKey::from_seed(&MainNetwork, &[7; 32], zip32::AccountId::ZERO);
        let ufvk = usk.unwrap().to_unified_full_viewing_key();
        let request = UnifiedAddressRequest::AllAvailableKeys;
        let (ua, _) = ufvk.default_address(request).unwrap();
        (
            Receiver::Orchard(ua.orchard().unwrap().to_raw_address_bytes()),
            Receiver::Sapling(ua.sapling().unwrap().to_bytes()),
        )
    }

    fn unified(network: NetworkType, receivers: &[Receiver]) -> String {
        let items = receivers.iter().cloned().map(Uitem::Data).collect();
        let address = unified::Address::try_from_items(Revision::R2, items).unwrap();
        ZcashAddress::from_unified(network, address).encode()
    }

    fn category(address: &str, network: NetworkType) -> &'static str {
        decode(address, network).unwrap_err().0
    }

    #[test]
    fn a_receiver_type_is_read_on_its_own_network() {
        for network in [Main, Test, Regtest] {
            let Receiver::Sapling(sapling) = shielded().1 else {
                unreachable!()
            };
            let p2pkh = ZcashAddress::from_transparent_p2pkh(network, [4; 20]);
            let p2sh = ZcashAddress::from_transparent_p2sh(network, [4; 20]);
            let tex = ZcashAddress::from_tex(network, [4; 20]);
            let sapling = ZcashAddress::from_sapling(network, sapling);
            for (kind, pool, address) in [
                ("p2pkh", "transparent", p2pkh),
                ("p2sh", "transparent", p2sh),
                ("tex", "transparent", tex),
                ("sapling", "sapling", sapling),
            ] {
                let address = address.encode();
                // Testnet and regtest share the transparent prefixes.
                let shared = kind.starts_with("p2") && network != Main;
                for on in [Main, Test, Regtest] {
                    if on == network || shared && on != Main {
                        let read = decode(&address, on).unwrap();
                        assert_eq!(read["receiver_type"], kind);
                        assert_eq!(read["pool"], pool);
                        assert_eq!(read["network"], crate::network_type_label(on));
                        assert!(read["unified_receivers"].is_null());
                    } else {
                        assert_eq!(category(&address, on), "wrong_network", "{address}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_receivers_of_a_unified_address_come_in_the_order_of_payment() {
        let (orchard, sapling) = shielded();
        let p2pkh = Receiver::P2pkh([4; 20]);
        let p2sh = Receiver::P2sh([7; 20]);
        let pq = Receiver::PqP2sh(PqP2shReceiver::from_bytes([1; 33]));
        let unknown = Receiver::Unknown {
            typecode: 0x20,
            data: vec![9; 24],
        };
        let t1 = ZcashAddress::from_transparent_p2pkh(Main, [4; 20]).encode();
        let t3 = ZcashAddress::from_transparent_p2sh(Main, [7; 20]).encode();
        let Receiver::Sapling(zs) = sapling else {
            unreachable!()
        };
        let zs = ZcashAddress::from_sapling(Main, zs).encode();
        let to = |kind: &str, address: &str| json!({"kind": kind, "address": address});
        let to_orchard = json!({"kind": "orchard", "address": null});
        for (receivers, pool, expected) in [
            (
                vec![p2pkh.clone(), sapling.clone(), orchard.clone()],
                "mixed",
                json!([to_orchard, to("sapling", &zs), to("p2pkh", &t1)]),
            ),
            (vec![orchard.clone()], "orchard", json!([to_orchard])),
            (
                vec![p2sh.clone(), sapling.clone()],
                "mixed",
                json!([to("sapling", &zs), to("p2sh", &t3)]),
            ),
            (vec![p2pkh], "transparent", json!([to("p2pkh", &t1)])),
            (vec![p2sh], "transparent", json!([to("p2sh", &t3)])),
            // What this wallet cannot pay is not listed.
            (
                vec![orchard.clone(), pq.clone()],
                "orchard",
                json!([to_orchard]),
            ),
            (vec![orchard, unknown], "orchard", json!([to_orchard])),
            (vec![pq], "mixed", json!([])),
        ] {
            let read = decode(&unified(Main, &receivers), Main).unwrap();
            assert_eq!(read["receiver_type"], "unified");
            assert_eq!(read["pool"], pool, "{receivers:?}");
            assert_eq!(read["unified_receivers"], expected);
        }
    }

    #[test]
    fn only_the_case_and_the_space_around_an_address_may_differ() {
        let (orchard, _) = shielded();
        for address in [
            unified(Main, &[orchard]),
            ZcashAddress::from_tex(Main, [4; 20]).encode(),
        ] {
            let read = decode(&address, Main).unwrap();
            assert_eq!(decode(&address.to_uppercase(), Main).unwrap(), read);
            assert_eq!(decode(&format!(" {address}\n"), Main).unwrap(), read);
            let mixed = format!("{}{}", address[..1].to_uppercase(), &address[1..]);
            assert_eq!(category(&mixed, Main), "invalid_address");
        }
        let p2pkh = ZcashAddress::from_transparent_p2pkh(Main, [4; 20]).encode();
        assert_eq!(category(&p2pkh.to_uppercase(), Main), "invalid_address");
    }

    #[test]
    fn sprout_and_receivers_that_are_no_points_are_refused() {
        let (orchard, sapling) = shielded();
        let sprout = ZcashAddress::from_sprout(Main, [5; 64]).encode();
        assert_eq!(category(&sprout, Main), "unsupported_address");
        for address in [
            ZcashAddress::from_sapling(Main, [0xff; 43]).encode(),
            unified(Main, &[Receiver::Orchard([0xff; 43]), sapling]),
            unified(Main, &[orchard, Receiver::Sapling([0xff; 43])]),
        ] {
            assert_eq!(category(&address, Main), "invalid_address");
        }
    }
}
