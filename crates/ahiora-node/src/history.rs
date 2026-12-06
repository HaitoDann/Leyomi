//! Historique par adresse, tenu par le nœud seulement (hors protocole).
//!
//! Pour chaque bloc validé, les transactions donnent les envois, réceptions,
//! délégations et frais payés. Ce qui reste de la variation de solde d'un
//! compte (frappe partagée, récompense de forge, part des frais du
//! proposeur, restitution, récompense de dénonciation) est déduit en
//! comparant l'état avant et après le bloc. Rien de tout cela n'entre dans
//! l'état ni dans la racine : deux nœuds peuvent tenir des historiques
//! différents (par exemple l'un démarré d'un instantané) sans désaccord sur
//! la chaîne.

use ahiora_core::{Address, Amount, Block, Hash, TxBody};
use ahiora_state::State;
use ahiora_state::mint::MINT_PERIOD;
use borsh::{BorshDeserialize, BorshSerialize};
use std::collections::BTreeMap;

/// Nature d'une ligne d'historique.
#[derive(Clone, Copy, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
#[borsh(use_discriminant = true)]
#[repr(u8)]
pub enum HistoryKind {
    /// Envoi (montant sortant, frais à part).
    Sent = 1,
    /// Réception d'un envoi.
    Received = 2,
    /// Partage de la frappe (phase 1).
    Mint = 3,
    /// Crédit hors transaction : forge, part des frais du proposeur,
    /// dénonciation, ou restitution de stake.
    Reward = 4,
    /// Pièces placées en stake (délégation, stake propre).
    Staked = 5,
    /// Stake restitué après le délai.
    Released = 6,
    /// Autre opération (frais seuls : multisignature, fiche, signal…).
    Other = 7,
}

impl HistoryKind {
    pub fn as_str(self) -> &'static str {
        match self {
            HistoryKind::Sent => "envoi",
            HistoryKind::Received => "reception",
            HistoryKind::Mint => "frappe",
            HistoryKind::Reward => "recompense",
            HistoryKind::Staked => "stake",
            HistoryKind::Released => "restitution",
            HistoryKind::Other => "autre",
        }
    }
}

/// Une ligne d'historique d'une adresse.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct HistoryEntry {
    pub height: u64,
    pub time_ms: u64,
    pub kind: HistoryKind,
    /// Montant, toujours positif ; le sens dépend de `kind`.
    pub amount: Amount,
    /// Frais payés par ce compte pour cette ligne.
    pub fee: Amount,
    pub counterparty: Option<Address>,
    pub memo: Option<Vec<u8>>,
    pub txid: Option<Hash>,
}

impl HistoryEntry {
    /// Effet signé sur le solde disponible.
    pub fn delta(&self) -> i128 {
        let a = i128::from(self.amount);
        let f = i128::from(self.fee);
        match self.kind {
            HistoryKind::Sent | HistoryKind::Staked => a.saturating_neg().saturating_sub(f),
            HistoryKind::Other => f.saturating_neg(),
            _ => a,
        }
    }
}

fn balance(state: &State, address: &Address) -> i128 {
    i128::from(state.balance(address))
}

/// Lignes d'historique produites par `block`, appliqué à `before` pour
/// donner `after`.
pub fn entries_for_block(
    before: &State,
    after: &State,
    block: &Block,
) -> Vec<(Address, HistoryEntry)> {
    let height = block.header.height;
    let time_ms = block.header.timestamp;
    let mut out: Vec<(Address, HistoryEntry)> = Vec::new();
    let mut explained: BTreeMap<Address, i128> = BTreeMap::new();
    let mut push = |out: &mut Vec<(Address, HistoryEntry)>, who: Address, e: HistoryEntry| {
        let d = explained.entry(who).or_insert(0);
        *d = d.saturating_add(e.delta());
        out.push((who, e));
    };
    let line = |kind, amount, fee, counterparty, memo: Option<Vec<u8>>, txid| HistoryEntry {
        height,
        time_ms,
        kind,
        amount,
        fee,
        counterparty,
        memo,
        txid,
    };

    for stx in &block.txs {
        let tx = &stx.tx;
        let txid = Some(stx.id());
        let from = tx.sender;
        match &tx.body {
            TxBody::Transfer { to, amount, memo } => {
                push(
                    &mut out,
                    from,
                    line(
                        HistoryKind::Sent,
                        *amount,
                        tx.fee,
                        Some(*to),
                        memo.clone(),
                        txid,
                    ),
                );
                push(
                    &mut out,
                    *to,
                    line(
                        HistoryKind::Received,
                        *amount,
                        0,
                        Some(from),
                        memo.clone(),
                        txid,
                    ),
                );
            }
            TxBody::BatchTransfer { payments } => {
                for (i, p) in payments.iter().enumerate() {
                    let fee = if i == 0 { tx.fee } else { 0 };
                    push(
                        &mut out,
                        from,
                        line(
                            HistoryKind::Sent,
                            p.amount,
                            fee,
                            Some(p.to),
                            p.memo.clone(),
                            txid,
                        ),
                    );
                    push(
                        &mut out,
                        p.to,
                        line(
                            HistoryKind::Received,
                            p.amount,
                            0,
                            Some(from),
                            p.memo.clone(),
                            txid,
                        ),
                    );
                }
                if payments.is_empty() {
                    push(
                        &mut out,
                        from,
                        line(HistoryKind::Other, 0, tx.fee, None, None, txid),
                    );
                }
            }
            TxBody::Delegate { amount, .. } => {
                push(
                    &mut out,
                    from,
                    line(HistoryKind::Staked, *amount, tx.fee, None, None, txid),
                );
            }
            _ => {
                push(
                    &mut out,
                    from,
                    line(HistoryKind::Other, 0, tx.fee, None, None, txid),
                );
            }
        }
    }

    // Variations restantes : frappe, récompenses, restitutions.
    let mint_close = height <= after.phase_end() && height.checked_rem(MINT_PERIOD) == Some(0);
    // Seuls les comptes modifiés par le bloc (sans parcourir tous les comptes).
    let mut touched: Vec<Address> = after.changed_accounts(before);
    touched.extend(explained.keys().copied());
    touched.sort();
    touched.dedup();
    for who in touched {
        let change = balance(after, &who).saturating_sub(balance(before, &who));
        let rest = change.saturating_sub(explained.get(&who).copied().unwrap_or(0));
        if rest <= 0 {
            continue;
        }
        let amount = Amount::try_from(rest).unwrap_or(Amount::MAX);
        // En fin de période de frappe, un crédit inexpliqué est la frappe
        // partagée ; sinon une récompense (forge, frais du proposeur,
        // dénonciation) ou une restitution de stake.
        let kind = if mint_close {
            HistoryKind::Mint
        } else {
            HistoryKind::Reward
        };
        out.push((who, line(kind, amount, 0, None, None, None)));
    }
    out
}

/// Clé de rangement : adresse, hauteur (grand-boutiste) et rang dans le
/// bloc, pour lire l'historique d'une adresse dans l'ordre.
pub fn key(address: &Address, height: u64, seq: u32) -> Vec<u8> {
    let mut k = Vec::with_capacity(32);
    k.extend_from_slice(address.as_bytes());
    k.extend_from_slice(&height.to_be_bytes());
    k.extend_from_slice(&seq.to_be_bytes());
    k
}
