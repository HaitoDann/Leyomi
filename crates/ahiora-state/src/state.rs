//! État, application des transactions et des blocs.

use crate::accounts::Accounts;
use crate::fees::{next_base_fee, split_fee};
use crate::mint::{INITIAL_MINT_DIFFICULTY, MINT_PERIOD, MintState, PowHasher, ShareError};
use crate::staking::{EPOCH_BLOCKS, StakeDebit, Staking};
use ahiora_core::{
    Account, Address, Amount, Authorization, CommitCertificate, CoreError, Hash,
    MAX_BATCH_PAYMENTS, MAX_ISSUANCE_GAP_MS, MAX_SUPPLY, MIN_BASE_FEE_PER_BYTE, MIN_RESERVE,
    MINT_PHASE_MS, MintShare, Params, PublicKey, SignedTransaction, TxBody, ValidatorInfo,
    ValidatorSet, encode, forge_amount, mint_amount,
};
use ahiora_crypto::{Domain, hash_tagged};
use std::collections::BTreeMap;
use thiserror::Error;

/// Raison du refus d'une transaction.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum TxError {
    #[error("identifiant de chaîne incorrect")]
    WrongChain,
    #[error("nonce attendu {expected}, reçu {got}")]
    BadNonce { expected: u64, got: u64 },
    #[error("autorisation invalide : {0}")]
    Unauthorized(&'static str),
    #[error("frais insuffisants : {required} unités requises, {offered} offertes")]
    FeeTooLow { required: Amount, offered: Amount },
    #[error("solde insuffisant")]
    InsufficientBalance,
    #[error("le solde restant doit être nul ou d'au moins la réserve minimale")]
    BelowReserve,
    #[error("un nouveau compte doit recevoir au moins la réserve minimale")]
    NewAccountBelowReserve,
    #[error("transaction mal formée : {0}")]
    Malformed(&'static str),
    #[error("dépassement arithmétique")]
    Overflow,
}

/// Raison du refus d'un bloc.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum BlockError {
    #[error("hauteur attendue {expected}, reçue {got}")]
    BadHeight { expected: u64, got: u64 },
    #[error("transaction {index} invalide : {error}")]
    InvalidTx { index: usize, error: TxError },
    #[error("part de frappe {index} invalide : {error}")]
    InvalidShare { index: usize, error: ShareError },
    #[error("certificat du bloc précédent : {0}")]
    BadCommit(&'static str),
    #[error("présence : {0}")]
    BadPresence(&'static str),
    #[error("erreur interne : {0}")]
    Internal(&'static str),
    #[error("invariant de l'offre violé")]
    Invariant,
}

/// Contenu d'un bloc, tel que l'état l'applique.
pub struct BlockInput<'a> {
    pub height: u64,
    /// Empreinte du bloc `height - 1` (le bloc de genèse pour le bloc 1).
    pub parent_hash: Hash,
    pub txs: &'a [SignedTransaction],
    pub shares: &'a [MintShare],
    pub proposer: &'a Address,
    /// Certificat du bloc `height - 1` (absent au bloc 1).
    pub last_commit: Option<&'a CommitCertificate>,
    /// Taille encodée du bloc, pour le frais de base suivant.
    pub block_bytes: u64,
    /// Horodatage du bloc (ms), vérifié par le consensus : croissant et
    /// jamais en avance de plus de la dérive tolérée sur l'horloge des
    /// validateurs. L'émission est comptée sur ce temps (ADR 0003).
    pub timestamp_ms: u64,
    /// Signatures de présence des candidats sur le bloc `height − 1`.
    pub presence: &'a [ahiora_core::Presence],
}

impl From<CoreError> for TxError {
    fn from(e: CoreError) -> Self {
        match e {
            CoreError::InvalidApprovals(m) => TxError::Unauthorized(m),
            _ => TxError::Unauthorized("signature invalide"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct State {
    pub chain_id: String,
    pub protocol_version: u32,
    /// Hauteur du dernier bloc appliqué (0 : genèse).
    pub height: u64,
    pub params: Params,
    pub(crate) accounts: Accounts,
    /// Offre en circulation : émise moins fondue. Jamais plus que `MAX_SUPPLY`.
    pub(crate) supply: Amount,
    /// Unités forgées, partagées à chaque fin d'époque.
    pub(crate) pending_rewards: Amount,
    /// Frappe de la phase 1.
    pub(crate) mint: MintState,
    /// Validateurs et délégations.
    pub(crate) staking: Staking,
    /// Dernier bloc de la phase 1 ; la preuve d'enjeu commence au suivant.
    /// `u64::MAX` tant que la durée de la phase n'est pas écoulée.
    pub(crate) phase_end: u64,
    /// Horodatage du dernier bloc appliqué (0 : genèse).
    pub(crate) last_time_ms: u64,
    /// Temps de fonctionnement compté pour la frappe (ms).
    pub(crate) mint_elapsed_ms: u64,
    /// Accélération du temps compté : 1 sur tout vrai réseau ; plus sur un
    /// réseau d'essai à blocs rapides, pour répéter la bascule.
    pub(crate) issuance_speedup: u64,
    /// Frais de base par octet pour le prochain bloc.
    pub(crate) base_fee_per_byte: Amount,
    /// Mise à jour adoptée, en attente d'activation : `(version, horodatage
    /// à partir duquel elle s'applique)` (ADR 0006).
    pub(crate) pending_upgrade: Option<(u32, u64)>,
    /// Durée d'une époque en blocs : `EPOCH_BLOCKS`, sauf réseaux d'essai.
    pub(crate) epoch_blocks: u64,
}

/// Délai entre l'adoption d'une version et son entrée en vigueur : 14 jours,
/// pour laisser les opérateurs mettre à jour leurs nœuds (ADR 0006).
pub const UPGRADE_DELAY_MS: u64 = 14 * ahiora_core::MS_PER_DAY;

/// Temps compté pour un bloc : l'écart avec le bloc précédent, borné par
/// [`MAX_ISSUANCE_GAP_MS`]. Le premier bloc ne compte rien.
pub fn counted_ms(last_time_ms: u64, timestamp_ms: u64) -> u64 {
    if last_time_ms == 0 {
        return 0;
    }
    timestamp_ms
        .saturating_sub(last_time_ms)
        .min(MAX_ISSUANCE_GAP_MS)
}

impl State {
    /// État de genèse : aucun compte, aucune unité.
    pub fn genesis(chain_id: impl Into<String>, params: Params) -> Self {
        Self::genesis_with_mint_difficulty(chain_id, params, INITIAL_MINT_DIFFICULTY)
    }

    /// Genèse avec une difficulté de frappe initiale choisie (réseaux d'essai).
    pub fn genesis_with_mint_difficulty(
        chain_id: impl Into<String>,
        params: Params,
        difficulty: u64,
    ) -> Self {
        Self::genesis_with_validators(chain_id, params, difficulty, Vec::new())
    }

    /// Genèse complète : difficulté de frappe et validateurs d'amorçage.
    pub fn genesis_with_validators(
        chain_id: impl Into<String>,
        params: Params,
        difficulty: u64,
        bootstrap: Vec<(Address, PublicKey, ValidatorInfo)>,
    ) -> Self {
        let mut state = Self {
            chain_id: chain_id.into(),
            protocol_version: 1,
            height: 0,
            params,
            accounts: Accounts::default(),
            supply: 0,
            pending_rewards: 0,
            mint: MintState::new(difficulty),
            staking: Staking::default(),
            phase_end: u64::MAX,
            last_time_ms: 0,
            mint_elapsed_ms: 0,
            issuance_speedup: 1,
            base_fee_per_byte: MIN_BASE_FEE_PER_BYTE,
            pending_upgrade: None,
            epoch_blocks: EPOCH_BLOCKS,
        };
        state.add_bootstrap(bootstrap);
        state
    }

    /// Fixe le dernier bloc de la phase 1, pour tester la bascule sans un an
    /// de blocs.
    /// Jamais utilisé par le protocole.
    #[doc(hidden)]
    pub fn set_phase_end_for_tests(&mut self, phase_end: u64) {
        self.phase_end = phase_end;
    }

    /// Accélère le temps compté pour l'émission (réseaux d'essai seulement).
    /// Jamais utilisé par le protocole.
    #[doc(hidden)]
    pub fn set_issuance_speedup_for_tests(&mut self, speedup: u64) {
        self.issuance_speedup = speedup.max(1);
    }

    /// Bascule immédiate à la fin de la phase, sans condition ni transition
    /// (réseaux d'essai seulement). Jamais utilisé par le protocole.
    #[doc(hidden)]
    pub fn set_instant_switch_for_tests(&mut self) {
        self.staking.instant_switch = true;
    }

    /// Époques plus courtes, pour répéter la bascule (réseaux d'essai
    /// seulement). Jamais utilisé par le protocole.
    #[doc(hidden)]
    pub fn set_epoch_blocks_for_tests(&mut self, blocks: u64) {
        self.epoch_blocks = blocks.max(1);
    }

    pub fn epoch_blocks(&self) -> u64 {
        self.epoch_blocks
    }

    /// Dernier bloc de la phase 1 (`u64::MAX` tant qu'il n'est pas connu).
    pub fn phase_end(&self) -> u64 {
        self.phase_end
    }

    pub fn staking(&self) -> &Staking {
        &self.staking
    }

    /// Clés des validateurs du prochain bloc, dans l'ordre du consensus.
    pub fn next_validators(&self) -> ValidatorSet {
        self.staking.set_at(self.height.saturating_add(1))
    }

    /// Temps de fonctionnement compté pour la frappe (ms).
    pub fn mint_elapsed_ms(&self) -> u64 {
        self.mint_elapsed_ms
    }

    /// Tous les comptes, par adresse.
    pub fn accounts(&self) -> impl Iterator<Item = (&Address, &Account)> {
        self.accounts.iter()
    }

    /// Comptes modifiés depuis `before` (en O(changements) quand `self`
    /// dérive de `before`, ce qui est le cas d'un bloc appliqué).
    pub fn changed_accounts(&self, before: &State) -> Vec<Address> {
        self.accounts.changed_keys(&before.accounts)
    }

    pub fn account(&self, address: &Address) -> Option<&Account> {
        self.accounts.get(address)
    }

    pub fn balance(&self, address: &Address) -> Amount {
        self.accounts.get(address).map_or(0, |a| a.balance)
    }

    pub fn supply(&self) -> Amount {
        self.supply
    }

    pub fn pending_rewards(&self) -> Amount {
        self.pending_rewards
    }

    pub fn mint(&self) -> &MintState {
        &self.mint
    }

    /// Mise à jour adoptée en attente : `(version, horodatage d'activation)`.
    pub fn pending_upgrade(&self) -> Option<(u32, u64)> {
        self.pending_upgrade
    }

    pub fn base_fee_per_byte(&self) -> Amount {
        self.base_fee_per_byte
    }

    /// Frais minimaux d'une transaction signée : frais de base × taille.
    pub fn required_fee(&self, stx: &SignedTransaction) -> Amount {
        let len = Amount::try_from(encode(stx).len()).unwrap_or(Amount::MAX);
        self.base_fee_per_byte.saturating_mul(len)
    }

    /// Somme des soldes et des récompenses en attente égale à l'offre, sous le plafond.
    pub fn check_invariant(&self) -> bool {
        let balances = self
            .accounts
            .values()
            .try_fold(0u64, |acc, a| acc.checked_add(a.balance));
        balances
            .and_then(|b| b.checked_add(self.pending_rewards))
            .and_then(|b| b.checked_add(self.mint.pot))
            .and_then(|b| b.checked_add(self.locked_stake()?))
            == Some(self.supply)
            && self.supply <= MAX_SUPPLY
    }

    /// Racine d'état : comptes triés par adresse, puis variables globales.
    pub fn state_root(&self) -> Hash {
        let globals = (
            &self.chain_id,
            self.protocol_version,
            self.height,
            &self.params,
            self.supply,
            self.pending_rewards,
            self.base_fee_per_byte,
            &self.mint,
            self.staking.root(),
            self.phase_end,
            self.last_time_ms,
            self.mint_elapsed_ms,
            self.issuance_speedup,
            self.pending_upgrade,
            self.epoch_blocks,
            self.accounts.root(),
        );
        hash_tagged(Domain::State, &encode(&globals))
    }

    /// Applique un bloc de façon atomique : en cas d'erreur, l'état ne change pas.
    pub fn apply_block(
        &mut self,
        block: &BlockInput,
        pow: &dyn PowHasher,
    ) -> Result<(), BlockError> {
        let height = block.height;
        let expected = self.height.saturating_add(1);
        if height != expected {
            return Err(BlockError::BadHeight {
                expected,
                got: height,
            });
        }
        let mut next = self.clone();
        next.mint.record_parent(height, block.parent_hash);
        next.record_commit(height, &block.parent_hash, block.last_commit)
            .map_err(BlockError::BadCommit)?;
        next.record_presence(height, &block.parent_hash, block.presence)
            .map_err(BlockError::BadPresence)?;
        for (index, stx) in block.txs.iter().enumerate() {
            next.apply_tx_unchecked(stx, block.proposer)
                .map_err(|error| BlockError::InvalidTx { index, error })?;
        }
        next.apply_shares(height, block.shares, pow)?;

        // Émission comptée en temps : frappe (au pot) pendant la phase 1,
        // forge ensuite.
        let delta =
            counted_ms(next.last_time_ms, block.timestamp_ms).saturating_mul(next.issuance_speedup);
        next.last_time_ms = next.last_time_ms.max(block.timestamp_ms);
        let room = MAX_SUPPLY.saturating_sub(next.supply);
        if height <= next.phase_end {
            let issued = mint_amount(next.mint_elapsed_ms, delta).min(room);
            next.mint_elapsed_ms = next.mint_elapsed_ms.saturating_add(delta);
            next.supply = next
                .supply
                .checked_add(issued)
                .ok_or(BlockError::Invariant)?;
            next.mint.pot = next
                .mint
                .pot
                .checked_add(issued)
                .ok_or(BlockError::Invariant)?;
            if height.checked_rem(MINT_PERIOD) == Some(0) {
                let (credits, returned) = next.mint.close_period();
                // Période sans part : la frappe retourne au réservoir.
                next.supply = next
                    .supply
                    .checked_sub(returned)
                    .ok_or(BlockError::Invariant)?;
                for (address, amount) in credits {
                    next.accounts
                        .credit(&address, amount)
                        .ok_or(BlockError::Invariant)?;
                }
            }
            if height == next.phase_end {
                // Ce qui n'a pas été partagé retourne au réservoir.
                next.supply = next
                    .supply
                    .checked_sub(next.mint.pot)
                    .ok_or(BlockError::Invariant)?;
                next.mint.pot = 0;
            } else if next.phase_end == u64::MAX && next.mint_elapsed_ms >= MINT_PHASE_MS {
                // Durée écoulée : le bloc suivant est le dernier de la phase,
                // ce qui laisse un bloc d'avance pour préparer l'ensemble.
                next.phase_end = height.saturating_add(1);
            }
        } else {
            let issued = forge_amount(next.supply, delta).min(room);
            next.supply = next
                .supply
                .checked_add(issued)
                .ok_or(BlockError::Invariant)?;
            next.pending_rewards = next
                .pending_rewards
                .checked_add(issued)
                .ok_or(BlockError::Invariant)?;
        }

        // Preuve d'enjeu : restitutions, absences, époque, ensemble suivant.
        next.release_unbonding(height)
            .map_err(BlockError::Internal)?;
        next.jail_absent(height);
        if height.checked_rem(next.epoch_blocks) == Some(0) {
            next.close_epoch(height).map_err(BlockError::Internal)?;
        }
        if let Some((version, at)) = next.pending_upgrade {
            if next.last_time_ms >= at {
                next.protocol_version = version;
                next.pending_upgrade = None;
            }
        }
        let (phase_end, max_active, epoch) = (
            next.phase_end,
            next.params.max_active_validators,
            next.epoch_blocks,
        );
        next.staking.rotate(height, phase_end, max_active, epoch);

        next.base_fee_per_byte = next_base_fee(
            next.base_fee_per_byte,
            block.block_bytes,
            next.params.max_block_bytes,
        );
        next.height = height;
        if !next.check_invariant() {
            return Err(BlockError::Invariant);
        }
        *self = next;
        Ok(())
    }

    fn apply_shares(
        &mut self,
        height: u64,
        shares: &[MintShare],
        pow: &dyn PowHasher,
    ) -> Result<(), BlockError> {
        if shares.is_empty() {
            return Ok(());
        }
        let refuse = |error| Err(BlockError::InvalidShare { index: 0, error });
        if height > self.phase_end {
            return refuse(ShareError::PhaseOver);
        }
        if u64::try_from(shares.len()).unwrap_or(u64::MAX) > self.params.max_block_shares {
            return refuse(ShareError::TooMany);
        }
        for (index, share) in shares.iter().enumerate() {
            self.mint
                .accept(&self.chain_id, height, share, pow)
                .map_err(|error| BlockError::InvalidShare { index, error })?;
        }
        Ok(())
    }

    /// Applique une transaction, comme dans le prochain bloc. En cas
    /// d'erreur, l'état ne change pas.
    pub fn apply_tx(&mut self, stx: &SignedTransaction, proposer: &Address) -> Result<(), TxError> {
        let mut next = self.clone();
        next.apply_tx_unchecked(stx, proposer)?;
        *self = next;
        Ok(())
    }

    /// Applique une transaction sans garantie d'atomicité : réservé à
    /// `apply_block`, qui abandonne tout l'état en cas d'erreur.
    fn apply_tx_unchecked(
        &mut self,
        stx: &SignedTransaction,
        proposer: &Address,
    ) -> Result<(), TxError> {
        let height = self.height.saturating_add(1);
        let tx = &stx.tx;
        if tx.chain_id != self.chain_id {
            return Err(TxError::WrongChain);
        }
        let mut sender = self.accounts.get(&tx.sender).cloned().unwrap_or_default();

        // Autorisation.
        let new_key = self.authorize(stx, &sender)?;

        // Nonce.
        let expected = sender.nonce.checked_add(1).ok_or(TxError::Overflow)?;
        if tx.nonce != expected {
            return Err(TxError::BadNonce {
                expected,
                got: tx.nonce,
            });
        }

        // Frais.
        let required = self.required_fee(stx);
        if tx.fee < required {
            return Err(TxError::FeeTooLow {
                required,
                offered: tx.fee,
            });
        }

        // Effets du corps, calculés avant toute écriture.
        let mut credits: BTreeMap<Address, Amount> = BTreeMap::new();
        let mut debit = tx.fee;
        match &tx.body {
            TxBody::Transfer { to, amount, .. } => {
                if !tx.body.memos_fit() {
                    return Err(TxError::Malformed("mémo trop long"));
                }
                add_credit(&mut credits, &tx.sender, to, *amount)?;
                debit = debit.checked_add(*amount).ok_or(TxError::Overflow)?;
            }
            TxBody::BatchTransfer { payments } => {
                if payments.is_empty() || payments.len() > MAX_BATCH_PAYMENTS {
                    return Err(TxError::Malformed("nombre de paiements invalide"));
                }
                if !tx.body.memos_fit() {
                    return Err(TxError::Malformed("mémo trop long"));
                }
                for p in payments {
                    add_credit(&mut credits, &tx.sender, &p.to, p.amount)?;
                    debit = debit.checked_add(p.amount).ok_or(TxError::Overflow)?;
                }
            }
            TxBody::ConfigureMultisig { multisig } => {
                if multisig.as_ref().is_some_and(|m| !m.is_valid()) {
                    return Err(TxError::Malformed("règle multisignature invalide"));
                }
            }
            TxBody::Delegate { .. }
            | TxBody::Undelegate { .. }
            | TxBody::RegisterValidator { .. }
            | TxBody::UpdateValidatorInfo { .. }
            | TxBody::Unjail
            | TxBody::Leave
            | TxBody::ReportEquivocation { .. }
            | TxBody::SignalUpgrade { .. }
            | TxBody::ClaimRewards => {
                if let StakeDebit::Amount(a) = self.staking_tx(&tx.sender, height, &tx.body)? {
                    debit = debit.checked_add(a).ok_or(TxError::Overflow)?;
                }
            }
        }

        // Solde de l'émetteur.
        let remaining = sender
            .balance
            .checked_sub(debit)
            .ok_or(TxError::InsufficientBalance)?;
        if remaining != 0 && remaining < MIN_RESERVE {
            return Err(TxError::BelowReserve);
        }

        // Destinataires : un compte neuf doit recevoir au moins la réserve.
        let mut updated: Vec<(Address, Account)> = Vec::with_capacity(credits.len());
        for (to, amount) in &credits {
            let mut account = self.accounts.get(to).cloned().unwrap_or_default();
            if !self.accounts.contains_key(to) && *amount < MIN_RESERVE {
                return Err(TxError::NewAccountBelowReserve);
            }
            account.balance = account
                .balance
                .checked_add(*amount)
                .ok_or(TxError::Overflow)?;
            updated.push((*to, account));
        }

        // Frais : melt et part du proposeur.
        let (melt, to_proposer) = split_fee(tx.fee);
        let supply = self.supply.checked_sub(melt).ok_or(TxError::Overflow)?;

        // Écriture. Une transaction de validation a pu créditer l'émetteur
        // (récompense de preuve) : on repart de son compte à jour.
        if let Some(current) = self.accounts.get(&tx.sender) {
            let gained = current.balance.saturating_sub(sender.balance);
            sender.balance = remaining.checked_add(gained).ok_or(TxError::Overflow)?;
        } else {
            sender.balance = remaining;
        }
        sender.nonce = expected;
        if let Some(key) = new_key {
            sender.key = Some(key);
        }
        if let TxBody::ConfigureMultisig { multisig } = &tx.body {
            sender.multisig = multisig.clone();
        }
        self.accounts.insert(tx.sender, sender);
        for (address, account) in updated {
            self.accounts.insert(address, account);
        }
        if to_proposer > 0 {
            self.accounts
                .credit(proposer, to_proposer)
                .ok_or(TxError::Overflow)?;
        }
        self.supply = supply;
        Ok(())
    }

    /// Vérifie l'autorisation. Renvoie la clé à enregistrer lors d'une première
    /// dépense.
    fn authorize(
        &self,
        stx: &SignedTransaction,
        sender: &Account,
    ) -> Result<Option<ahiora_core::PublicKey>, TxError> {
        if let Some(multisig) = &sender.multisig {
            stx.verify_multisig(multisig)?;
            return Ok(None);
        }
        match (&stx.auth, &sender.key) {
            (
                Authorization::Single {
                    public_key: None, ..
                },
                Some(key),
            ) => {
                stx.verify_single(key)?;
                Ok(None)
            }
            (
                Authorization::Single {
                    public_key: Some(_),
                    ..
                },
                Some(_),
            ) => Err(TxError::Unauthorized("clé déjà connue : ne pas la joindre")),
            (
                Authorization::Single {
                    public_key: Some(key),
                    ..
                },
                None,
            ) => {
                if Address::from_public_key(key) != stx.tx.sender {
                    return Err(TxError::Unauthorized(
                        "la clé ne correspond pas à l'adresse",
                    ));
                }
                stx.verify_single(key)?;
                Ok(Some(key.clone()))
            }
            (
                Authorization::Single {
                    public_key: None, ..
                },
                None,
            ) => Err(TxError::Unauthorized(
                "première dépense : clé publique requise",
            )),
            (Authorization::Multi { .. }, _) => {
                Err(TxError::Unauthorized("compte sans multisignature"))
            }
        }
    }

    /// Crédite directement un compte, en ajoutant à l'offre. Réservé aux tests
    /// et à la construction d'états d'essai, jamais au protocole.
    #[doc(hidden)]
    pub fn credit_for_tests(&mut self, address: &Address, amount: Amount) {
        let mut a = self.accounts.get(address).cloned().unwrap_or_default();
        a.balance = a.balance.saturating_add(amount);
        self.accounts.insert(*address, a);
        self.supply = self.supply.saturating_add(amount);
    }
}

fn add_credit(
    credits: &mut BTreeMap<Address, Amount>,
    sender: &Address,
    to: &Address,
    amount: Amount,
) -> Result<(), TxError> {
    if amount == 0 {
        return Err(TxError::Malformed("montant nul"));
    }
    if to == sender {
        return Err(TxError::Malformed("envoi à soi-même"));
    }
    let slot = credits.entry(*to).or_insert(0);
    *slot = slot.checked_add(amount).ok_or(TxError::Overflow)?;
    Ok(())
}
