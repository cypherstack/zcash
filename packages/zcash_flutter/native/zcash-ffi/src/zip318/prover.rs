//! Install Stack's checkpoint witnesses into the engine's pre-signed PCZT.
use super::{err, BlockHeight, BuildError, BuildRng, SchedulingParams, Value};
use crate::ironwood_build::read_hex_32;
use orchard::{
    circuit::OrchardCircuitVersion,
    tree::{MerkleHashOrchard, MerklePath},
    Anchor,
};
use pczt::{
    roles::{prover::Prover, tx_extractor::TransactionExtractor, updater::Updater},
    Pczt,
};
use std::collections::BTreeMap;
use zcash_pool_migration::{
    engine::{MigrationLockOwner, MigrationProver, ProveFailure},
    pczt_spends::real_spend_nullifiers,
    pools::crossing::OrchardToIronwood,
    scheduling::AnchorBucketInterval,
};
use zcash_primitives::{
    merkle_tree::read_incremental_witness,
    transaction::{builder::cached_orchard_proving_key, Transaction},
};
use zcash_protocol::{
    zip318::{CROSSING_DESTINATION_ACTIONS, CROSSING_SOURCE_ACTIONS, PREP_TX_ACTIONS},
    PoolType,
};

pub(crate) struct RequestProver {
    height: BlockHeight,
    orchard: Anchor,
    ironwood: Option<Anchor>,
    witnesses: BTreeMap<[u8; 32], MerklePath>,
}

fn invalid_pczt() -> BuildError {
    err("invalid_pczt", "invalid ZIP 318 transaction")
}

fn invalid_witness() -> BuildError {
    err("invalid_witness", "expected one witness per Orchard spend")
}

fn read_anchor(request: &Value, field: &str) -> Result<Anchor, BuildError> {
    let bytes = read_hex_32(request, field, "invalid_anchor")?;
    Option::from(Anchor::from_bytes(bytes))
        .ok_or_else(|| err("invalid_anchor", "expected a canonical tree root"))
}

impl RequestProver {
    pub(crate) fn new(
        request: &Value,
        anchor_height: BlockHeight,
        tip: BlockHeight,
    ) -> Result<Self, BuildError> {
        if anchor_height > tip {
            return Err(err("invalid_height", "checkpoint is above the scanned tip"));
        }
        let orchard = read_anchor(request, "orchard_anchor")?;
        let ironwood = request
            .get("ironwood_anchor")
            .map(|_| read_anchor(request, "ironwood_anchor"))
            .transpose()?;
        let spends = request["orchard_spends"]
            .as_array()
            .filter(|v| !v.is_empty() && v.len() <= PREP_TX_ACTIONS)
            .ok_or_else(invalid_witness)?;
        let mut witnesses = BTreeMap::new();
        for spend in spends {
            let nf = read_hex_32(spend, "nullifier", "invalid_witness")?;
            let bytes = hex::decode(spend["witness"].as_str().ok_or_else(invalid_witness)?)
                .map_err(|_| invalid_witness())?;
            let mut reader = &bytes[..];
            let witness = read_incremental_witness::<MerkleHashOrchard, _, 32>(&mut reader)
                .map_err(|_| invalid_witness())?;
            if !reader.is_empty()
                || witness.root().to_bytes() != orchard.to_bytes()
                || (spend.get("anchor").is_some() && read_anchor(spend, "anchor")? != orchard)
            {
                return Err(err(
                    "witness_anchor_mismatch",
                    "expected the Orchard checkpoint root",
                ));
            }
            let path = witness.path().ok_or_else(invalid_witness)?;
            if witnesses.insert(nf, path.into()).is_some() {
                return Err(invalid_witness());
            }
        }
        Ok(Self {
            height: anchor_height,
            orchard,
            ironwood,
            witnesses,
        })
    }

    fn prove(
        &mut self,
        pczt: Pczt,
        height: BlockHeight,
        transfer: bool,
    ) -> Result<Pczt, BuildError> {
        if height != self.height {
            return Err(err(
                "anchor_mismatch",
                "witnesses are for another checkpoint",
            ));
        }
        let shape = if transfer {
            (CROSSING_SOURCE_ACTIONS, CROSSING_DESTINATION_ACTIONS)
        } else {
            (PREP_TX_ACTIONS, 0)
        };
        if pczt.has_data_in_pool(PoolType::TRANSPARENT)
            || pczt.has_data_in_pool(PoolType::SAPLING)
            || (
                pczt.orchard().actions().len(),
                pczt.ironwood().actions().len(),
            ) != shape
            || transfer != self.ironwood.is_some()
        {
            return Err(invalid_pczt());
        }
        let spends = real_spend_nullifiers(&pczt).map_err(|_| invalid_pczt())?;
        if spends.len() != self.witnesses.len() || (transfer && spends.len() != 1) {
            return Err(invalid_witness());
        }
        let mut paths = Vec::with_capacity(spends.len());
        for (index, nf) in spends {
            let path = self
                .witnesses
                .remove(&nf.to_bytes())
                .ok_or_else(invalid_witness)?;
            paths.push((index, path));
        }
        // The updater checks each path against its actual PCZT note and anchor.
        let mut updater = Updater::new(pczt)
            .map_err(|_| invalid_pczt())?
            .set_orchard_anchor(self.orchard)
            .map_err(|_| invalid_pczt())?
            .set_orchard_spend_witnesses(paths)
            .map_err(|_| invalid_witness())?;
        if let Some(anchor) = self.ironwood {
            updater = updater
                .set_ironwood_anchor(anchor)
                .map_err(|_| invalid_pczt())?;
        }

        let key = cached_orchard_proving_key(OrchardCircuitVersion::PostNu6_3);
        let mut rng = BuildRng::os();
        let mut prover = Prover::new(updater.finish())
            .map_err(|_| invalid_pczt())?
            .create_orchard_proof(&mut rng, key)
            .map_err(|_| err("proof_failed", "Orchard proof failed"))?;
        if transfer {
            prover = prover
                .create_ironwood_proof(&mut rng, key)
                .map_err(|_| err("proof_failed", "Ironwood proof failed"))?;
        }
        Ok(prover.finish())
    }
}

impl MigrationProver for RequestProver {
    type Error = BuildError;
    type Crossing = OrchardToIronwood;

    fn prove_transfer(
        &mut self,
        pczt: Pczt,
        anchor: BlockHeight,
    ) -> Result<Pczt, ProveFailure<Self::Error>> {
        self.prove(pczt, anchor, true).map_err(ProveFailure::Other)
    }

    fn prove_preparation(
        &mut self,
        pczt: Pczt,
        anchor: BlockHeight,
    ) -> Result<Pczt, ProveFailure<Self::Error>> {
        self.prove(pczt, anchor, false).map_err(ProveFailure::Other)
    }

    fn anchor_bucket_interval(&self) -> AnchorBucketInterval {
        SchedulingParams::ZIP_318.anchor_bucket_interval()
    }

    fn lock_spent_notes(
        &mut self,
        _: &Pczt,
        _: BlockHeight,
    ) -> Result<Option<MigrationLockOwner>, Self::Error> {
        // Stack owns the pending-note reservations across this stateless call.
        Ok(None)
    }
}

pub(crate) fn extract(proven: &[u8]) -> Result<Transaction, BuildError> {
    let pczt = Pczt::parse(proven).map_err(|_| invalid_pczt())?;
    TransactionExtractor::new(pczt)
        .extract(BuildRng::os())
        .map_err(|_| {
            err(
                "extraction_failed",
                "ZIP 318 transaction verification failed",
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use incrementalmerkletree::witness::IncrementalWitness;
    use serde_json::json;
    use zcash_primitives::merkle_tree::{read_commitment_tree, write_incremental_witness};

    #[test]
    fn checkpoint_requires_distinct_witnesses_at_the_scanned_root() {
        let mut tree = read_commitment_tree::<MerkleHashOrchard, _, 32>(&[0u8, 0, 0][..]).unwrap();
        tree.append(MerkleHashOrchard::from_bytes(&[1; 32]).unwrap())
            .unwrap();
        let witness = IncrementalWitness::from_tree(tree).unwrap();
        let mut bytes = Vec::new();
        write_incremental_witness(&witness, &mut bytes).unwrap();
        let spend = json!({"nullifier": "01".repeat(32), "witness": hex::encode(bytes)});
        let mut request = json!({
            "orchard_anchor": hex::encode(witness.root().to_bytes()),
            "orchard_spends": [spend],
        });
        let at =
            |request: &Value, height: u32| RequestProver::new(request, height.into(), 100.into());
        at(&request, 100).unwrap();
        assert!(at(&request, 101).is_err());
        request["orchard_spends"] = json!([spend, spend]);
        assert!(at(&request, 100).is_err());
        request["orchard_spends"] = json!([spend]);
        request["orchard_anchor"] = json!("00".repeat(32));
        assert!(at(&request, 100).is_err());
    }
}
