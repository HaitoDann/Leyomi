//! Table persistante engagée par un arbre de Merkle creux (SMT).
//!
//! - Copie en O(1) (structure partagée, crate `imbl`) : l'état peut être
//!   copié pour un bloc candidat ou un essai de transaction sans coût.
//! - Racine tenue à jour à chaque écriture, en au plus `DEPTH` empreintes.
//!
//! Définition de la racine (SPEC §9) : chaque entrée a un chemin de `DEPTH`
//! bits (de poids fort en tête, bit 0 à gauche) ;
//! - sous-arbre vide : 32 octets nuls ;
//! - sous-arbre d'une seule entrée : `H("ley/smt/leaf" ‖ encode(clé, valeur))`
//!   (la feuille engage la clé, il n'est pas utile de descendre plus bas) ;
//! - sous-arbre d'au moins deux entrées : `H("ley/smt/node" ‖ gauche ‖ droite)`.
//!
//! La racine ne dépend que du contenu, jamais de l'ordre des écritures.
//! L'encodage est celui d'une `BTreeMap<K, V>`.

use borsh::{BorshDeserialize, BorshSerialize};
use leyomi_core::{Address, Hash, encode};
use leyomi_crypto::{Domain, hash_tagged, hash_tagged_parts};
use std::collections::BTreeMap;
use std::ops::RangeBounds;

/// Chemin d'une entrée dans l'arbre (les `DEPTH` premiers bits comptent).
pub type Path = [u8; 32];

const EMPTY: Hash = [0; 32];

/// Clé d'une table engagée : sa position dans l'arbre.
pub trait SmtKey: Ord + Clone + BorshSerialize {
    /// Nombre de bits du chemin (au plus 256).
    const DEPTH: usize;
    fn path(&self) -> Path;
}

/// Une adresse est déjà une empreinte : ses 160 bits servent de chemin.
impl SmtKey for Address {
    const DEPTH: usize = 160;
    fn path(&self) -> Path {
        let mut p = [0u8; 32];
        for (d, s) in p.iter_mut().zip(self.as_bytes()) {
            *d = *s;
        }
        p
    }
}

/// Chemin d'une clé composée : `H("ley/table/key" ‖ encode(clé))`.
fn hashed_path<K: BorshSerialize>(key: &K) -> Path {
    hash_tagged(Domain::TableKey, &encode(key))
}

/// `(délégant, opérateur)`.
impl SmtKey for (Address, Address) {
    const DEPTH: usize = 256;
    fn path(&self) -> Path {
        hashed_path(self)
    }
}

/// `(hauteur de restitution, bénéficiaire)`.
impl SmtKey for (u64, Address) {
    const DEPTH: usize = 256;
    fn path(&self) -> Path {
        hashed_path(self)
    }
}

fn node(left: &Hash, right: &Hash) -> Hash {
    hash_tagged_parts(Domain::SmtNode, &[left, right])
}

fn bit(p: &Path, i: usize) -> bool {
    let byte = p.get(i / 8).copied().unwrap_or(0);
    byte & (0x80 >> (i % 8)) != 0
}

/// Les `depth` premiers bits de `p`, les suivants à `fill`.
fn prefix(p: &Path, depth: usize, fill: bool) -> Path {
    let mut out = *p;
    for (i, b) in out.iter_mut().enumerate() {
        let start = i.saturating_mul(8);
        // Bits gardés dans cet octet : 0 à 8.
        let keep = depth.saturating_sub(start).min(8);
        let mask = u8::try_from(0xFF00u16 >> keep & 0xFF).unwrap_or(0);
        *b = if fill { *b | !mask } else { *b & mask };
    }
    out
}

/// Fils `right` du sous-arbre de préfixe `p` à la profondeur `depth`.
fn child(p: &Path, depth: usize, right: bool) -> Path {
    let mut out = *p;
    if right {
        if let Some(b) = out.get_mut(depth / 8) {
            *b |= 0x80 >> (depth % 8);
        }
    }
    out
}

/// Nombre de bits de tête communs à deux chemins.
fn common_prefix(a: &Path, b: &Path) -> usize {
    let mut n = 0usize;
    for (x, y) in a.iter().zip(b) {
        let d = x ^ y;
        if d != 0 {
            return n.saturating_add(usize::try_from(d.leading_zeros()).unwrap_or(0));
        }
        n = n.saturating_add(8);
    }
    n
}

fn depth_key(depth: usize) -> u16 {
    u16::try_from(depth).unwrap_or(u16::MAX)
}

#[derive(Clone)]
pub struct SmtMap<K: SmtKey, V: Clone> {
    map: imbl::OrdMap<K, V>,
    /// Feuille de chaque entrée, par chemin.
    leaves: imbl::OrdMap<Path, Hash>,
    /// Empreinte des sous-arbres d'au moins deux entrées.
    nodes: imbl::OrdMap<(u16, Path), Hash>,
}

impl<K: SmtKey, V: Clone> Default for SmtMap<K, V> {
    fn default() -> Self {
        Self {
            map: imbl::OrdMap::new(),
            leaves: imbl::OrdMap::new(),
            nodes: imbl::OrdMap::new(),
        }
    }
}

impl<K: SmtKey, V: Clone + BorshSerialize> SmtMap<K, V> {
    fn leaf(key: &K, value: &V) -> Hash {
        hash_tagged(Domain::SmtLeaf, &encode(&(key, value)))
    }

    pub fn get(&self, key: &K) -> Option<&V> {
        self.map.get(key)
    }

    pub fn contains_key(&self, key: &K) -> bool {
        self.map.contains_key(key)
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = (&K, &V)> {
        self.map.iter()
    }

    pub fn keys(&self) -> impl DoubleEndedIterator<Item = &K> {
        self.map.keys()
    }

    pub fn values(&self) -> impl DoubleEndedIterator<Item = &V> {
        self.map.values()
    }

    pub fn range<R: RangeBounds<K>>(&self, range: R) -> impl DoubleEndedIterator<Item = (&K, &V)> {
        self.map.range(range)
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Écrit une entrée et met à jour son chemin.
    pub fn insert(&mut self, key: K, value: V) {
        let path = key.path();
        let start = self.start_depth(&path);
        self.leaves.insert(path, Self::leaf(&key, &value));
        self.map.insert(key, value);
        self.update_path(&path, start);
    }

    /// Retire une entrée ; renvoie sa valeur.
    pub fn remove(&mut self, key: &K) -> Option<V> {
        let value = self.map.remove(key)?;
        let path = key.path();
        let start = self.start_depth(&path);
        self.leaves.remove(&path);
        self.update_path(&path, start);
        Some(value)
    }

    /// Modifie une entrée existante (ou crée `V::default()`), puis l'écrit.
    pub fn update<T>(&mut self, key: K, f: impl FnOnce(&mut V) -> T) -> T
    where
        V: Default,
    {
        let mut value = self.map.get(&key).cloned().unwrap_or_default();
        let out = f(&mut value);
        self.insert(key, value);
        out
    }

    /// Modifie une entrée seulement si elle existe.
    pub fn update_existing<T>(&mut self, key: &K, f: impl FnOnce(&mut V) -> T) -> Option<T> {
        let mut value = self.map.get(key).cloned()?;
        let out = f(&mut value);
        self.insert(key.clone(), value);
        Some(out)
    }

    /// Clés ajoutées, modifiées ou retirées entre `before` et `self`. Les
    /// parties partagées des deux tables ne sont pas parcourues : le coût suit
    /// le nombre de changements quand `self` dérive de `before`.
    pub fn changed_keys(&self, before: &Self) -> Vec<K>
    where
        V: PartialEq,
    {
        before
            .map
            .diff(&self.map)
            .map(|d| match d {
                imbl::ordmap::DiffItem::Add(k, _) | imbl::ordmap::DiffItem::Remove(k, _) => {
                    k.clone()
                }
                imbl::ordmap::DiffItem::Update { new: (k, _), .. } => k.clone(),
            })
            .collect()
    }

    /// Racine de l'arbre.
    pub fn root(&self) -> Hash {
        self.subtree(0, &[0; 32]).0
    }

    /// Profondeur la plus basse où `path` peut partager un sous-arbre : le
    /// préfixe commun le plus long avec ses voisins (hors lui-même). Plus
    /// bas, l'entrée est seule : aucun nœud n'y est gardé.
    fn start_depth(&self, path: &Path) -> usize {
        let before = self.leaves.range(..*path).next_back().map(|(p, _)| *p);
        let after = self
            .leaves
            .range(*path..)
            .find(|(p, _)| *p != path)
            .map(|(p, _)| *p);
        [before, after]
            .iter()
            .flatten()
            .map(|n| common_prefix(path, n))
            .max()
            .unwrap_or(0)
            .min(K::DEPTH.saturating_sub(1))
    }

    /// Empreinte d'un sous-arbre, et s'il compte au moins deux entrées.
    fn subtree(&self, depth: usize, p: &Path) -> (Hash, bool) {
        if let Some(h) = self.nodes.get(&(depth_key(depth), *p)) {
            return (*h, true);
        }
        // Au plus une entrée : on la cherche dans l'intervalle du préfixe.
        let high = prefix(p, depth, true);
        match self.leaves.range(*p..=high).next() {
            Some((_, h)) => (*h, false),
            None => (EMPTY, false),
        }
    }

    /// Recalcule les sous-arbres du chemin, de `start` jusqu'à la racine.
    fn update_path(&mut self, path: &Path, start: usize) {
        for depth in (0..=start).rev() {
            let p = prefix(path, depth, false);
            let next = depth.saturating_add(1);
            let (left, l_many) = self.subtree(next, &child(&p, depth, false));
            let (right, r_many) = self.subtree(next, &child(&p, depth, true));
            let key = (depth_key(depth), p);
            if (left != EMPTY && right != EMPTY) || l_many || r_many {
                self.nodes.insert(key, node(&left, &right));
            } else {
                self.nodes.remove(&key);
            }
        }
    }

    /// Construit l'arbre d'un coup à partir de feuilles triées par chemin.
    fn build(&mut self, depth: usize, p: Path, items: &[(Path, Hash)]) -> Hash {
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
                self.nodes.insert((depth_key(depth), p), h);
                h
            }
        }
    }
}

impl<K: SmtKey, V: Clone + PartialEq> PartialEq for SmtMap<K, V> {
    fn eq(&self, other: &Self) -> bool {
        self.map == other.map
    }
}

impl<K: SmtKey, V: Clone + Eq> Eq for SmtMap<K, V> {}

impl<K: SmtKey + std::fmt::Debug, V: Clone + std::fmt::Debug> std::fmt::Debug for SmtMap<K, V> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_map().entries(self.map.iter()).finish()
    }
}

impl<K: SmtKey, V: Clone + BorshSerialize> FromIterator<(K, V)> for SmtMap<K, V> {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        let sorted: BTreeMap<K, V> = iter.into_iter().collect();
        let mut items: Vec<(Path, Hash)> = sorted
            .iter()
            .map(|(k, v)| (k.path(), Self::leaf(k, v)))
            .collect();
        items.sort_unstable_by_key(|a| a.0);
        let mut out = Self {
            map: sorted.into_iter().collect(),
            leaves: items.iter().copied().collect(),
            nodes: imbl::OrdMap::new(),
        };
        out.build(0, [0; 32], &items);
        out
    }
}

impl<K: SmtKey, V: Clone + BorshSerialize> BorshSerialize for SmtMap<K, V> {
    fn serialize<W: std::io::Write>(&self, writer: &mut W) -> std::io::Result<()> {
        // Mêmes octets qu'une `BTreeMap` : longueur u32 puis paires triées.
        let len = u32::try_from(self.map.len())
            .map_err(|_| std::io::Error::other("table trop grande"))?;
        BorshSerialize::serialize(&len, writer)?;
        for pair in self.map.iter() {
            BorshSerialize::serialize(&pair, writer)?;
        }
        Ok(())
    }
}

impl<K: SmtKey + BorshDeserialize, V: Clone + BorshSerialize + BorshDeserialize> BorshDeserialize
    for SmtMap<K, V>
{
    fn deserialize_reader<R: std::io::Read>(reader: &mut R) -> std::io::Result<Self> {
        let map = BTreeMap::<K, V>::deserialize_reader(reader)?;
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

    /// Définition directe, récursive, sans cache.
    fn reference(depth: usize, items: &[(Path, Hash)]) -> Hash {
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

    fn reference_root<K: SmtKey, V: Clone + BorshSerialize>(t: &SmtMap<K, V>) -> Hash {
        let mut items: Vec<_> = t
            .iter()
            .map(|(k, v)| (k.path(), SmtMap::<K, V>::leaf(k, v)))
            .collect();
        items.sort_by_key(|a| a.0);
        reference(0, &items)
    }

    #[test]
    fn empty_and_single() {
        let mut t: SmtMap<Address, u64> = SmtMap::default();
        assert_eq!(t.root(), EMPTY);
        t.insert(addr(1), 5);
        assert_eq!(t.root(), SmtMap::<Address, u64>::leaf(&addr(1), &5));
    }

    #[test]
    fn incremental_matches_reference_and_bulk() {
        let mut t: SmtMap<Address, u64> = SmtMap::default();
        for i in 0..300u64 {
            t.insert(addr(i), i);
            if i % 37 == 0 {
                assert_eq!(t.root(), reference_root(&t));
            }
        }
        for i in (0..300u64).step_by(7) {
            t.update(addr(i), |v| *v += 1);
        }
        assert_eq!(t.root(), reference_root(&t));
        let bulk: SmtMap<Address, u64> = t.iter().map(|(k, v)| (*k, *v)).collect();
        assert_eq!(bulk.root(), t.root());
        assert_eq!(bulk.nodes.len(), t.nodes.len());
    }

    #[test]
    fn removal_restores_the_previous_root() {
        let mut t: SmtMap<(Address, Address), u64> = SmtMap::default();
        for i in 0..100u64 {
            t.insert((addr(i), addr(i % 7)), i);
        }
        let before = t.root();
        let nodes = t.nodes.len();
        for i in 100..160u64 {
            t.insert((addr(i), addr(i % 7)), i);
        }
        for i in 100..160u64 {
            assert_eq!(t.remove(&(addr(i), addr(i % 7))), Some(i));
        }
        assert_eq!(t.root(), before);
        assert_eq!(t.nodes.len(), nodes);
        for i in 0..100u64 {
            t.remove(&(addr(i), addr(i % 7)));
            if i % 13 == 0 {
                assert_eq!(t.root(), reference_root(&t));
            }
        }
        assert_eq!(t.root(), EMPTY);
        assert!(t.nodes.is_empty());
    }

    #[test]
    fn order_of_writes_does_not_matter() {
        let mut x: SmtMap<(u64, Address), u64> = SmtMap::default();
        let mut y: SmtMap<(u64, Address), u64> = SmtMap::default();
        for i in 0..100u64 {
            x.insert((i, addr(i)), i);
            y.insert((99 - i, addr(99 - i)), 99 - i);
        }
        assert_eq!(x.root(), y.root());
    }

    #[test]
    fn adjacent_paths() {
        let mut t: SmtMap<Address, u64> = SmtMap::default();
        t.insert(Address::from_bytes([0; 20]), 1);
        let mut b = [0u8; 20];
        b[19] = 1;
        t.insert(Address::from_bytes(b), 2);
        b[0] = 0x80;
        t.insert(Address::from_bytes(b), 3);
        assert_eq!(t.root(), reference_root(&t));
        t.remove(&Address::from_bytes([0; 20]));
        assert_eq!(t.root(), reference_root(&t));
    }

    #[test]
    fn changed_keys_lists_only_what_changed() {
        let mut a: SmtMap<Address, u64> = SmtMap::default();
        for i in 0..1_000u64 {
            a.insert(addr(i), i);
        }
        let mut b = a.clone();
        b.update(addr(3), |v| *v += 1);
        b.insert(addr(5_000), 1);
        b.remove(&addr(7));
        let mut got = b.changed_keys(&a);
        got.sort();
        let mut want = vec![addr(3), addr(5_000), addr(7)];
        want.sort();
        assert_eq!(got, want);
    }

    #[test]
    fn encoding_is_a_btreemap() {
        let mut t: SmtMap<Address, u64> = SmtMap::default();
        let mut m = BTreeMap::new();
        for i in 0..20u64 {
            t.insert(addr(i), i);
            m.insert(addr(i), i);
        }
        assert_eq!(encode(&t), encode(&m));
        let back: SmtMap<Address, u64> = leyomi_core::decode(&encode(&t)).unwrap();
        assert_eq!(back.root(), t.root());
    }
}
