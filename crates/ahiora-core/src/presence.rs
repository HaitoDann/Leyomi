//! Signatures de présence des candidats validateurs (ADR 0009).
//!
//! Un candidat inscrit signe l'empreinte de chaque bloc validé, comme un
//! observateur : sa signature ne compte pas dans le quorum, mais prouve que
//! son nœud suit la chaîne. Le proposeur du bloc suivant les inclut.

use crate::encode;
use ahiora_crypto::{Domain, Hash, KeyPair, PublicKey, Signature, hash_tagged, tagged};
use borsh::{BorshDeserialize, BorshSerialize};

/// Nombre maximal de signatures de présence par bloc.
pub const MAX_BLOCK_PRESENCE: usize = 256;

/// Message signé : `"ahi/presence" ‖ borsh((chaîne, hauteur, empreinte))`.
pub fn presence_message(chain_id: &str, height: u64, block_hash: &Hash) -> Vec<u8> {
    tagged(Domain::Presence, &encode(&(chain_id, height, block_hash)))
}

/// Signature de présence d'un candidat, telle qu'elle figure dans un bloc :
/// elle porte sur le bloc précédent.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct Presence {
    pub key: PublicKey,
    pub signature: Signature,
}

impl Presence {
    pub fn sign(keypair: &KeyPair, chain_id: &str, height: u64, block_hash: &Hash) -> Self {
        Self {
            key: keypair.public_key(),
            signature: keypair.sign(&presence_message(chain_id, height, block_hash)),
        }
    }

    pub fn verify(&self, chain_id: &str, height: u64, block_hash: &Hash) -> bool {
        self.key
            .verify(
                &presence_message(chain_id, height, block_hash),
                &self.signature,
            )
            .is_ok()
    }

    /// Identifiant, engagé dans `tx_root`.
    pub fn id(&self) -> Hash {
        hash_tagged(Domain::Presence, &encode(self))
    }
}

/// Signature de présence diffusée sur le réseau, avec le bloc qu'elle vise.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct PresenceVote {
    pub height: u64,
    pub block_hash: Hash,
    pub presence: Presence,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presence_binds_chain_height_and_block() {
        let kp = KeyPair::generate();
        let p = Presence::sign(&kp, "ahiora-test", 7, &[1; 32]);
        assert!(p.verify("ahiora-test", 7, &[1; 32]));
        assert!(!p.verify("autre", 7, &[1; 32]));
        assert!(!p.verify("ahiora-test", 8, &[1; 32]));
        assert!(!p.verify("ahiora-test", 7, &[2; 32]));
        let other = KeyPair::generate();
        let forged = Presence {
            key: other.public_key(),
            signature: p.signature.clone(),
        };
        assert!(!forged.verify("ahiora-test", 7, &[1; 32]));
    }
}
