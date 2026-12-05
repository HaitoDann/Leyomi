//! Comptes de l'état : table engagée par l'arbre de Merkle creux (`smt`),
//! chemin = les 160 bits de l'adresse.

use crate::smt::SmtMap;
use leyomi_core::{Account, Address, Amount};

pub type Accounts = SmtMap<Address, Account>;

impl SmtMap<Address, Account> {
    /// Ajoute `amount` au solde (compte créé s'il n'existe pas). `None` en
    /// cas de dépassement, sans rien écrire.
    pub fn credit(&mut self, address: &Address, amount: Amount) -> Option<()> {
        let mut account = self.get(address).cloned().unwrap_or_default();
        account.balance = account.balance.checked_add(amount)?;
        self.insert(*address, account);
        Some(())
    }
}
