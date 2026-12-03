//! Comptes de l'état : table persistante à copie en O(1) et arbre de Merkle
//! creux (SMT) indexé par les 160 bits de l'adresse, tenu à jour à chaque
//! écriture en O(160) empreintes au plus.
//!
//! Définition de la racine des comptes (SPEC §3.1) :
//! - feuille d'un compte : `H("ley/smt/leaf" ‖ encode(adresse, compte))` ;
//! - sous-arbre vide : 32 octets nuls ;
//! - sous-arbre d'un seul compte : la feuille de ce compte (elle engage
//!   l'adresse, il n'est donc pas nécessaire de descendre jusqu'à 160) ;
//! - sous-arbre d'au moins deux comptes : `H("ley/smt/node" ‖ gauche ‖ droite)`,
//!   gauche pour le bit 0, en lisant les bits de l'adresse de poids fort en
//!   tête.
//!
//! La racine ne dépend que de l'ensemble des comptes, jamais de l'ordre des
//! écritures. Seuls les sous-arbres d'au moins deux comptes sont gardés en
//! cache (environ 2 par compte).

use leyomi_core::{Account, Address, Amount, Hash, encode};
use leyomi_crypto::{Domain, hash_tagged, hash_tagged_parts};
use std::collections::BTreeMap;

/// Nombre de bits d'une adresse, profondeur maximale de l'arbre.
const DEPTH: usize = 160;
const EMPTY: Hash = [0; 32];

/// Sous-arbre : profondeur (bits fixés) et préfixe (bits suivants à zéro).
type NodeKey = (u8, Address);

#[derive(Clone, Default)]
pub struct Accounts {
    map: imbl::OrdMap<Address, Account>,
    /// Feuille de chaque compte.
    leaves: imbl::OrdMap<Address, Hash>,
    /// Empreinte des sous-arbres d'au moins deux comptes.
    nodes: imbl::OrdMap<NodeKey, Hash>,
}

fn leaf(address: &Address, account: &Account) -> Hash {
    hash_tagged(Domain::SmtLeaf, &encode(&(address, account)))
}

fn node(left: &Hash, right: &Hash) -> Hash {
    hash_tagged_parts(Domain::SmtNode, &[left, right])
}

fn bit(address: &Address, i: usize) -> bool {
    let byte = address.as_bytes().get(i / 8).copied().unwrap_or(0);
    byte & (0x80 >> (i % 8)) != 0
}

/// Les `depth` premiers bits de `address`, les suivants à `fill`.
fn prefix(address: &Address, depth: usize, fill: bool) -> Address {
    let mut bytes = *address.as_bytes();
    for (i, b) in bytes.iter_mut().enumerate() {
        let start = i.saturating_mul(8);
        // Bits gardés dans cet octet : 0 à 8.
        let keep = depth.saturating_sub(start).min(8);
        let mask = u8::try_from(0xFF00u16 >> keep & 0xFF).unwrap_or(0);
        *b = if fill { *b | !mask } else { *b & mask };
    }
    Address::from_bytes(bytes)
}

/// Fils `right` du sous-arbre `(depth, p)`.
fn child(p: &Address, depth: usize, right: bool) -> Address {
    let mut bytes = *p.as_bytes();
    if right {
        if let Some(b) = bytes.get_mut(depth / 8) {
            *b |= 0x80 >> (depth % 8);
        }
    }
    Address::from_bytes(bytes)
}

/// Nombre de bits de tête communs à deux adresses.
fn common_prefix(a: &Address, b: &Address) -> usize {
    let mut n = 0usize;
    for (x, y) in a.as_bytes().iter().zip(b.as_bytes()) {
        let d = x ^ y;
        if d != 0 {
            return n.saturating_add(usize::try_from(d.leading_zeros()).unwrap_or(0));
        }
        n = n.saturating_add(8);
    }
    n
}

fn depth_u8(depth: usize) -> u8 {
    u8::try_from(depth).unwrap_or(u8::MAX)
}

impl Accounts {
    pub fn get(&self, address: &Address) -> Option<&Account> {
        self.map.get(address)
    }

    pub fn contains_key(&self, address: &Address) -> bool {
        self.map.contains_key(address)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&Address, &Account)> {
        self.map.iter()
    }

    pub fn values(&self) -> impl Iterator<Item = &Account> {
        self.map.values()
    }

    /// Écrit un compte et met à jour son chemin dans l'arbre.
    pub fn insert(&mut self, address: Address, account: Account) {
        self.leaves.insert(address, leaf(&address, &account));
        self.map.insert(address, account);
        self.update_path(&address);
    }

    /// Ajoute `amount` au solde (compte créé s'il n'existe pas). `None` en
    /// cas de dépassement, sans rien écrire.
    pub fn credit(&mut self, address: &Address, amount: Amount) -> Option<()> {
        let mut account = self.map.get(address).cloned().unwrap_or_default();
        account.balance = account.balance.checked_add(amount)?;
        self.insert(*address, account);
        Some(())
    }

    /// Racine de l'arbre des comptes.
    pub fn root(&self) -> Hash {
        self.subtree(0, &Address::from_bytes([0; 20])).0
    }

    /// Empreinte d'un sous-arbre, et s'il compte au moins deux comptes.
    fn subtree(&self, depth: usize, p: &Address) -> (Hash, bool) {
        if let Some(h) = self.nodes.get(&(depth_u8(depth), *p)) {
            return (*h, true);
        }
        // Au plus un compte : on le cherche dans l'intervalle du préfixe.
        let high = prefix(p, depth, true);
        match self.leaves.range(*p..=high).next() {
            Some((_, h)) => (*h, false),
            None => (EMPTY, false),
        }
    }

    /// Recalcule les sous-arbres du chemin de `address`, du bas vers le haut.
    /// Sous le préfixe commun le plus long avec ses voisins, le compte est
    /// seul dans son sous-arbre : rien n'y est gardé, on commence au-dessus.
    /// (Aucun compte n'est jamais retiré de l'état.)
    fn update_path(&mut self, address: &Address) {
        let before = self.leaves.range(..*address).next_back().map(|(a, _)| *a);
        let after = self.leaves.range(*address..).nth(1).map(|(a, _)| *a);
        let start = [before, after]
            .iter()
            .flatten()
            .map(|n| common_prefix(address, n))
            .max()
            .unwrap_or(0)
            .min(DEPTH.saturating_sub(1));
        for depth in (0..=start).rev() {
            let p = prefix(address, depth, false);
            let (left, l_many) = self.subtree(depth.saturating_add(1), &child(&p, depth, false));
            let (right, r_many) = self.subtree(depth.saturating_add(1), &child(&p, depth, true));
            let key = (depth_u8(depth), p);
            let many = (left != EMPTY && right != EMPTY) || l_many || r_many;
            if many {
                self.nodes.insert(key, node(&left, &right));
            } else {
                self.nodes.remove(&key);
            }
        }
    }

    /// Construit l'arbre d'un coup à partir de comptes triés (instantané).
    fn build(&mut self, depth: usize, p: Address, items: &[(Address, Hash)]) -> Hash {
        match items {
            [] => EMPTY,
            [(_, h)] => *h,
            _ => {
                let split = items.partition_point(|(a, _)| !bit(a, depth));
                let (l, r) = items.split_at(split);
                let next = depth.saturating_add(1);
                let left = self.build(next, child(&p, depth, false), l);
                let right = self.build(next, child(&p, depth, true), r);
                let h = node(&left, &right);
                self.nodes.insert((depth_u8(depth), p), h);
                h
            }
        }
    }
}

impl PartialEq for Accounts {
    fn eq(&self, other: &Self) -> bool {
        self.map == other.map
    }
}

impl Eq for Accounts {}

impl std::fmt::Debug for Accounts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_map().entries(self.map.iter()).finish()
    }
}

impl FromIterator<(Address, Account)> for Accounts {
    fn from_iter<I: IntoIterator<Item = (Address, Account)>>(iter: I) -> Self {
        let sorted: BTreeMap<Address, Account> = iter.into_iter().collect();
        let items: Vec<(Address, Hash)> = sorted.iter().map(|(a, c)| (*a, leaf(a, c))).collect();
        let mut accounts = Self {
            map: sorted.into_iter().collect(),
            leaves: items.iter().copied().collect(),
            nodes: imbl::OrdMap::new(),
        };
        accounts.build(0, Address::from_bytes([0; 20]), &items);
        accounts
    }
}

impl borsh::BorshSerialize for Accounts {
    fn serialize<W: std::io::Write>(&self, writer: &mut W) -> std::io::Result<()> {
        // Mêmes octets qu'une `BTreeMap` : longueur u32 puis paires triées.
        let len =
            u32::try_from(self.map.len()).map_err(|_| std::io::Error::other("trop de comptes"))?;
        borsh::BorshSerialize::serialize(&len, writer)?;
        for pair in self.map.iter() {
            borsh::BorshSerialize::serialize(&pair, writer)?;
        }
        Ok(())
    }
}

impl borsh::BorshDeserialize for Accounts {
    fn deserialize_reader<R: std::io::Read>(reader: &mut R) -> std::io::Result<Self> {
        let map = BTreeMap::<Address, Account>::deserialize_reader(reader)?;
        Ok(map.into_iter().collect())
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    fn addr(seed: u64) -> Address {
        let h = hash_tagged(Domain::Address, &seed.to_le_bytes());
        let mut b = [0u8; 20];
        b.copy_from_slice(&h[..20]);
        Address::from_bytes(b)
    }

    fn acct(balance: u64) -> Account {
        Account {
            balance,
            ..Account::default()
        }
    }

    /// Définition directe, récursive, sans cache.
    fn reference(depth: usize, items: &[(Address, Hash)]) -> Hash {
        match items {
            [] => EMPTY,
            [(_, h)] => *h,
            _ => {
                let split = items.partition_point(|(a, _)| !bit(a, depth));
                let (l, r) = items.split_at(split);
                node(&reference(depth + 1, l), &reference(depth + 1, r))
            }
        }
    }

    fn reference_root(acc: &Accounts) -> Hash {
        let items: Vec<_> = acc.iter().map(|(a, c)| (*a, leaf(a, c))).collect();
        reference(0, &items)
    }

    #[test]
    fn empty_and_single() {
        let mut a = Accounts::default();
        assert_eq!(a.root(), EMPTY);
        a.insert(addr(1), acct(5));
        assert_eq!(a.root(), leaf(&addr(1), &acct(5)));
    }

    #[test]
    fn incremental_matches_reference_and_bulk() {
        let mut a = Accounts::default();
        for i in 0..300u64 {
            a.insert(addr(i), acct(i));
            if i % 37 == 0 {
                assert_eq!(a.root(), reference_root(&a));
            }
        }
        // Mises à jour de comptes existants.
        for i in (0..300u64).step_by(7) {
            a.credit(&addr(i), 1).unwrap();
        }
        assert_eq!(a.root(), reference_root(&a));
        let bulk: Accounts = a.iter().map(|(k, v)| (*k, v.clone())).collect();
        assert_eq!(bulk.root(), a.root());
        assert_eq!(bulk.nodes.len(), a.nodes.len());
    }

    #[test]
    fn order_of_writes_does_not_matter() {
        let mut x = Accounts::default();
        let mut y = Accounts::default();
        for i in 0..100u64 {
            x.insert(addr(i), acct(i));
            y.insert(addr(99 - i), acct(99 - i));
        }
        assert_eq!(x.root(), y.root());
    }

    #[test]
    fn adjacent_addresses() {
        // Adresses qui ne diffèrent que par le dernier bit.
        let mut a = Accounts::default();
        a.insert(Address::from_bytes([0; 20]), acct(1));
        let mut b = [0u8; 20];
        b[19] = 1;
        a.insert(Address::from_bytes(b), acct(2));
        b[0] = 0x80;
        a.insert(Address::from_bytes(b), acct(3));
        assert_eq!(a.root(), reference_root(&a));
    }
}
