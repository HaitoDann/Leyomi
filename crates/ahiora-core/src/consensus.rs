//! Votes et certificats de commit.

use crate::{CoreError, encode};
use ahiora_crypto::{Domain, Hash, KeyPair, PublicKey, Signature, tagged};
use borsh::{BorshDeserialize, BorshSerialize};

/// Quorum pour `n` validateurs de même poids : `⌊2n/3⌋ + 1`.
pub fn quorum(n: usize) -> usize {
    (n.saturating_mul(2) / 3).saturating_add(1)
}

/// Ensemble de validateurs d'une hauteur : clés et poids de vote, dans l'ordre
/// du consensus (ADR 0005). Le poids vaut 1 pendant la phase 1, puis le stake
/// total en pièces entières.
#[derive(Clone, Debug, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ValidatorSet {
    pub members: Vec<(PublicKey, u64)>,
}

impl ValidatorSet {
    /// Ensemble à poids égaux (1 chacun).
    pub fn equal(keys: Vec<PublicKey>) -> Self {
        Self {
            members: keys.into_iter().map(|k| (k, 1)).collect(),
        }
    }

    pub fn len(&self) -> usize {
        self.members.len()
    }

    pub fn is_empty(&self) -> bool {
        self.members.is_empty()
    }

    pub fn keys(&self) -> Vec<PublicKey> {
        self.members.iter().map(|(k, _)| k.clone()).collect()
    }

    pub fn key(&self, index: u16) -> Option<&PublicKey> {
        self.members.get(usize::from(index)).map(|(k, _)| k)
    }

    /// Poids du validateur `index` (0 s'il n'existe pas).
    pub fn power(&self, index: u16) -> u64 {
        self.members.get(usize::from(index)).map_or(0, |(_, p)| *p)
    }

    pub fn index_of(&self, key: &PublicKey) -> Option<u16> {
        let i = self.members.iter().position(|(k, _)| k == key)?;
        u16::try_from(i).ok()
    }

    pub fn total_power(&self) -> u128 {
        self.members.iter().map(|(_, p)| u128::from(*p)).sum()
    }

    /// Poids cumulé d'un ensemble d'indices distincts.
    pub fn power_of<'a>(&self, indices: impl IntoIterator<Item = &'a u16>) -> u128 {
        indices
            .into_iter()
            .map(|i| u128::from(self.power(*i)))
            .fold(0u128, u128::saturating_add)
    }

    /// Quorum : strictement plus des 2/3 du poids total.
    pub fn is_quorum(&self, power: u128) -> bool {
        power.saturating_mul(3) > self.total_power().saturating_mul(2)
    }

    /// Strictement plus d'un tiers du poids total : au moins un honnête.
    pub fn is_one_third(&self, power: u128) -> bool {
        power.saturating_mul(3) > self.total_power()
    }

    /// Proposeur du round `round` à la hauteur `height`, tiré au prorata du
    /// poids : la suite `(height + round) × φ` (φ, le nombre d'or sur 64 bits)
    /// est équirépartie, donc chaque validateur propose en proportion de son
    /// poids, sans état et sans aléa manipulable.
    pub fn proposer(&self, height: u64, round: u32) -> Option<u16> {
        const PHI: u64 = 0x9E37_79B9_7F4A_7C15;
        let total = self.total_power();
        if total == 0 {
            return None;
        }
        let x = height.wrapping_add(u64::from(round)).wrapping_mul(PHI);
        let target = u128::from(x).saturating_mul(total) >> 64;
        let mut acc = 0u128;
        for (i, (_, p)) in self.members.iter().enumerate() {
            acc = acc.saturating_add(u128::from(*p));
            if target < acc {
                return u16::try_from(i).ok();
            }
        }
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
#[borsh(use_discriminant = true)]
#[repr(u8)]
pub enum VoteKind {
    Prevote = 0x01,
    Precommit = 0x02,
}

/// Vote de consensus. `block_hash = None` est un vote `nil`.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct Vote {
    pub chain_id: String,
    pub kind: VoteKind,
    pub height: u64,
    pub round: u32,
    pub block_hash: Option<Hash>,
}

impl Vote {
    /// Message signé : `"ahi/vote" ‖ borsh(vote)`.
    pub fn signing_message(&self) -> Vec<u8> {
        tagged(Domain::Vote, &encode(self))
    }

    pub fn sign(&self, keypair: &KeyPair) -> Signature {
        keypair.sign(&self.signing_message())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct CommitCertificate {
    pub height: u64,
    pub round: u32,
    pub block_hash: Hash,
    /// `(indice du validateur, signature du precommit)`, indices strictement croissants.
    pub signatures: Vec<(u16, Signature)>,
}

impl CommitCertificate {
    /// Vérifie que le certificat porte les precommits d'un quorum (en poids)
    /// de `validators` pour ce bloc.
    pub fn verify(&self, chain_id: &str, validators: &ValidatorSet) -> Result<(), CoreError> {
        let bad = CoreError::InvalidCertificate;
        let signers: Vec<u16> = self.signatures.iter().map(|(i, _)| *i).collect();
        if !validators.is_quorum(validators.power_of(&signers)) {
            return Err(bad("quorum non atteint"));
        }
        let message = Vote {
            chain_id: chain_id.to_owned(),
            kind: VoteKind::Precommit,
            height: self.height,
            round: self.round,
            block_hash: Some(self.block_hash),
        }
        .signing_message();
        let mut previous: Option<u16> = None;
        for (index, signature) in &self.signatures {
            if previous.is_some_and(|p| *index <= p) {
                return Err(bad("indices non strictement croissants"));
            }
            previous = Some(*index);
            let key = validators
                .key(*index)
                .ok_or(bad("indice de validateur inconnu"))?;
            key.verify(&message, signature)
                .map_err(|_| bad("signature invalide"))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quorum_values() {
        let q: Vec<usize> = (1..=7).map(quorum).collect();
        assert_eq!(q, [1, 2, 3, 3, 4, 5, 5]);
        assert_eq!(quorum(100), 67);
    }

    fn setup(n: usize) -> (Vec<KeyPair>, ValidatorSet) {
        let kps: Vec<KeyPair> = (0..n).map(|_| KeyPair::generate()).collect();
        let pks = ValidatorSet::equal(kps.iter().map(KeyPair::public_key).collect());
        (kps, pks)
    }

    fn cert(kps: &[KeyPair], signers: &[u16], kind: VoteKind, hash: Hash) -> CommitCertificate {
        let vote = Vote {
            chain_id: "ahiora-test".into(),
            kind,
            height: 10,
            round: 0,
            block_hash: Some(hash),
        };
        CommitCertificate {
            height: 10,
            round: 0,
            block_hash: [7; 32],
            signatures: signers
                .iter()
                .map(|&i| (i, vote.sign(&kps[usize::from(i)])))
                .collect(),
        }
    }

    #[test]
    fn valid_quorum_is_accepted() {
        let (kps, pks) = setup(4);
        let c = cert(&kps, &[0, 2, 3], VoteKind::Precommit, [7; 32]);
        assert_eq!(c.verify("ahiora-test", &pks), Ok(()));
    }

    #[test]
    fn invalid_certificates_are_rejected() {
        let (kps, pks) = setup(4);
        let p = VoteKind::Precommit;
        // Sous le quorum.
        assert!(
            cert(&kps, &[0, 1], p, [7; 32])
                .verify("ahiora-test", &pks)
                .is_err()
        );
        // Prevotes au lieu de precommits.
        assert!(
            cert(&kps, &[0, 1, 2], VoteKind::Prevote, [7; 32])
                .verify("ahiora-test", &pks)
                .is_err()
        );
        // Votes pour un autre bloc.
        assert!(
            cert(&kps, &[0, 1, 2], p, [8; 32])
                .verify("ahiora-test", &pks)
                .is_err()
        );
        // Autre chaîne.
        assert!(
            cert(&kps, &[0, 1, 2], p, [7; 32])
                .verify("autre", &pks)
                .is_err()
        );
        // Doublon pour gonfler le compte.
        let mut dup = cert(&kps, &[0, 1], p, [7; 32]);
        dup.signatures.push(dup.signatures[1].clone());
        assert!(dup.verify("ahiora-test", &pks).is_err());
        // Indice hors de l'ensemble.
        let mut out = cert(&kps, &[0, 1, 2], p, [7; 32]);
        out.signatures[2].0 = 4;
        assert!(out.verify("ahiora-test", &pks).is_err());
    }

    #[test]
    fn quorum_is_counted_in_power() {
        let (kps, mut set) = setup(4);
        // Poids 70, 10, 10, 10 : le premier seul fait un quorum (70 > 2/3 de
        // 100), les trois autres ensemble non (30).
        for (i, p) in [70, 10, 10, 10].into_iter().enumerate() {
            set.members[i].1 = p;
        }
        let p = VoteKind::Precommit;
        assert!(
            cert(&kps, &[0], p, [7; 32])
                .verify("ahiora-test", &set)
                .is_ok()
        );
        assert!(
            cert(&kps, &[1, 2, 3], p, [7; 32])
                .verify("ahiora-test", &set)
                .is_err()
        );
        assert!(set.is_one_third(40) && !set.is_one_third(33));
        assert!(set.is_quorum(67) && !set.is_quorum(66));
    }

    #[test]
    fn proposer_follows_power() {
        let (_, mut set) = setup(4);
        for (i, p) in [50, 30, 15, 5].into_iter().enumerate() {
            set.members[i].1 = p;
        }
        let mut seen = [0u32; 4];
        for h in 0..10_000u64 {
            let i = set.proposer(h, 0).unwrap();
            seen[usize::from(i)] += 1;
        }
        // Proportions à 1 % près.
        for (count, p) in seen.iter().zip([50u32, 30, 15, 5]) {
            assert!(count.abs_diff(p * 100) <= 100, "{seen:?}");
        }
        // Un nouveau round change de proposeur.
        assert_ne!(set.proposer(7, 0), set.proposer(7, 1));
        assert_eq!(ValidatorSet::default().proposer(1, 0), None);
    }
}
