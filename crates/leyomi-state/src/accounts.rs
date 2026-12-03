//! Comptes de l'état : table persistante à copie en O(1) et empreintes des
//! feuilles tenues à jour à chaque écriture.
//!
//! - La copie de l'état (bloc candidat, essai d'une transaction par la
//!   mempool) partage la structure au lieu de recopier tous les comptes.
//! - La feuille d'un compte, `H("ley/state" ‖ encode(adresse, compte))`, est
//!   recalculée seulement quand il change : la racine ne rehache plus tous
//!   les comptes.
//! - L'encodage est celui d'une `BTreeMap<Address, Account>` : instantanés et
//!   racine sont identiques à ceux d'avant (aucune règle ne change).

use leyomi_core::{Account, Address, Amount, Hash, encode};
use leyomi_crypto::{Domain, hash_tagged, merkle_leaf, merkle_root_of_leaves};
use std::collections::BTreeMap;

#[derive(Clone, Default)]
pub struct Accounts {
    map: imbl::OrdMap<Address, Account>,
    leaves: imbl::OrdMap<Address, Hash>,
}

/// Feuille de l'arbre : `merkle_leaf(H("ley/state" ‖ encode(adresse, compte)))`.
fn leaf(address: &Address, account: &Account) -> Hash {
    merkle_leaf(&hash_tagged(Domain::State, &encode(&(address, account))))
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

    /// Écrit un compte et met sa feuille à jour.
    pub fn insert(&mut self, address: Address, account: Account) {
        self.leaves.insert(address, leaf(&address, &account));
        self.map.insert(address, account);
    }

    /// Ajoute `amount` au solde (compte créé s'il n'existe pas). `None` en
    /// cas de dépassement, sans rien écrire.
    pub fn credit(&mut self, address: &Address, amount: Amount) -> Option<()> {
        let mut account = self.map.get(address).cloned().unwrap_or_default();
        account.balance = account.balance.checked_add(amount)?;
        self.insert(*address, account);
        Some(())
    }

    /// Racine de Merkle des feuilles, triées par adresse.
    pub fn root(&self) -> Hash {
        merkle_root_of_leaves(self.leaves.values().copied().collect())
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
        let mut accounts = Self::default();
        for (address, account) in iter {
            accounts.insert(address, account);
        }
        accounts
    }
}

impl borsh::BorshSerialize for Accounts {
    fn serialize<W: std::io::Write>(&self, writer: &mut W) -> std::io::Result<()> {
        // Même octets qu'une `BTreeMap` : longueur u32 puis paires triées.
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
