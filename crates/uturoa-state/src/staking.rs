//! Validateurs, délégation, présence, sanctions, récompenses et bascule
//! (SPEC §4).
//!
//! Le moteur de consensus compte les votes à poids égal : chaque validateur
//! actif pèse `1 / n`. Le stake sert à **sélectionner** les validateurs (les
//! mieux classés) et à **partager** les récompenses. Avec au moins 10
//! validateurs actifs, aucun ne pèse plus de 10 % du vote.

use crate::state::{State, TxError};
use borsh::{BorshDeserialize, BorshSerialize};
use std::collections::{BTreeMap, BTreeSet};
use uturoa_consensus::Evidence;
use uturoa_core::{
    Address, Amount, CommitCertificate, Hash, MAX_BLOCK_PRESENCE, Presence, PublicKey,
    UNITS_PER_COIN, ValidatorInfo, ValidatorSet, decode,
};

/// Stake propre minimal d'un validateur : 10 000 pièces.
pub const MIN_VALIDATOR_STAKE: Amount = 10_000 * UNITS_PER_COIN;
/// Commission proposée par défaut par les portefeuilles : 10 %.
pub const DEFAULT_COMMISSION_BPS: u16 = 1_000;
/// Plafond absolu d'une commission : 100 %.
pub const COMMISSION_LIMIT_BPS: u16 = 10_000;
/// Hausse maximale de la commission par époque : 1 point.
pub const MAX_COMMISSION_RAISE_BPS: u16 = 100;
/// Part des délégations confisquée en cas de double signature : 1 %.
pub const DELEGATOR_SLASH_PERCENT: u128 = 1;
/// Époque : un jour de blocs de 12 s.
pub const EPOCH_BLOCKS: u64 = 7_200;
/// Présence minimale pour toucher sa part : 97 %.
pub const MIN_AVAILABILITY_BPS: u64 = 9_700;
/// Absences consécutives avant la mise à l'écart.
pub const ABSENCE_JAIL_BLOCKS: u64 = 1_000;
/// Durée minimale d'une mise à l'écart : une époque.
pub const JAIL_MIN_BLOCKS: u64 = EPOCH_BLOCKS;
/// Délai de restitution du stake : 21 jours.
pub const UNBONDING_BLOCKS: u64 = 21 * EPOCH_BLOCKS;
/// En dessous, on ne retire plus de validateur actif pour absence.
pub const MIN_ACTIVE_VALIDATORS: usize = 4;
/// Époques de présence prises en compte pour la bascule (ADR 0009).
pub const PRESENCE_EPOCHS: usize = 3;
/// Candidats prêts exigés pour démarrer la bascule (ADR 0009).
pub const MIN_READY_CANDIDATES: usize = 7;
/// Étapes de la transition progressive, une par époque au plus (ADR 0009).
pub const TRANSITION_STEPS: u32 = 30;

/// Avancement de la bascule vers la preuve d'enjeu (ADR 0009).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
#[borsh(use_discriminant = true)]
#[repr(u8)]
pub enum Transition {
    /// Ensemble d'amorçage seul : phase 1, ou bascule reportée faute de
    /// candidats prêts.
    #[default]
    Waiting = 0,
    /// Étape `k` (1 à 29) : ensemble mixte, les validateurs d'amorçage pèsent
    /// `(30 − k) / 30` du poids total.
    Step(u32) = 1,
    /// Ensemble à stake seul.
    Done = 2,
}
/// Part de la caution confisquée versée à celui qui prouve la faute.
pub const REPORTER_REWARD_PERCENT: u128 = 10;

const MAX_NAME: usize = 64;
const MAX_SITE: usize = 128;
const MAX_CONTACT: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
#[borsh(use_discriminant = true)]
#[repr(u8)]
pub enum ValidatorStatus {
    /// Peut être sélectionné.
    Candidate = 0,
    /// Mis à l'écart pour absence depuis la hauteur `since`.
    Jailed { since: u64 } = 1,
    /// A quitté l'ensemble ; son stake est en restitution.
    Left = 2,
    /// Exclu définitivement pour double signature.
    Banned = 3,
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ValidatorRecord {
    pub key: PublicKey,
    pub info: ValidatorInfo,
    pub commission_bps: u16,
    /// Plafond déclaré à l'inscription, définitif.
    pub max_commission_bps: u16,
    /// Époque du dernier changement de commission.
    pub commission_epoch: u64,
    pub status: ValidatorStatus,
    /// Validateur d'amorçage de la phase 1.
    pub bootstrap: bool,
    /// Stake délégué par l'opérateur lui-même.
    pub self_stake: Amount,
    /// Stake délégué par les autres.
    pub delegated: Amount,
    pub joined_at: u64,
    /// Blocs consécutifs sans signature, quand il était attendu.
    pub missed_streak: u64,
    /// Signatures et blocs attendus sur l'époque en cours.
    pub epoch_signed: u64,
    pub epoch_expected: u64,
    /// Mis à l'écart pendant l'époque en cours.
    pub jailed_this_epoch: bool,
    /// Dernière version de protocole signalée.
    pub signaled_version: u32,
    /// Présence comme observateur (signatures de présence) sur l'époque en
    /// cours : blocs signés et blocs attendus (ADR 0009).
    pub presence_signed: u64,
    pub presence_expected: u64,
    /// `(signés, attendus)` des dernières époques closes, la plus récente en
    /// dernier ; au plus [`PRESENCE_EPOCHS`].
    pub presence_history: Vec<(u64, u64)>,
}

impl ValidatorRecord {
    pub fn total_stake(&self) -> Amount {
        self.self_stake.saturating_add(self.delegated)
    }

    /// Prêt pour la bascule : présent comme observateur sur au moins 97 %
    /// des blocs des [`PRESENCE_EPOCHS`] dernières époques closes.
    pub fn presence_ready(&self) -> bool {
        if self.presence_history.len() < PRESENCE_EPOCHS {
            return false;
        }
        let (signed, expected) =
            self.presence_history
                .iter()
                .fold((0u128, 0u128), |(s, e), (a, b)| {
                    (
                        s.saturating_add(u128::from(*a)),
                        e.saturating_add(u128::from(*b)),
                    )
                });
        expected > 0
            && signed.saturating_mul(10_000)
                >= expected.saturating_mul(u128::from(MIN_AVAILABILITY_BPS))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct Staking {
    pub(crate) validators: BTreeMap<Address, ValidatorRecord>,
    pub(crate) keys: BTreeMap<PublicKey, Address>,
    /// `(délégant, opérateur) → montant`.
    pub(crate) delegations: BTreeMap<(Address, Address), Amount>,
    /// `(hauteur de restitution, bénéficiaire) → montant`.
    pub(crate) unbonding: BTreeMap<(u64, Address), Amount>,
    /// Opérateurs actifs pour le prochain bloc, triés par adresse.
    pub(crate) active: Vec<Address>,
    /// Ensemble calculé pour le bloc d'après (délai de 2 blocs), avec les poids.
    pub(crate) staged: Option<Vec<(Address, u64)>>,
    /// Ensembles (clés et poids) par hauteur de début, sur le délai de restitution.
    pub(crate) set_history: BTreeMap<u64, ValidatorSet>,
    /// Preuves d'équivoque déjà sanctionnées.
    pub(crate) evidence_seen: BTreeSet<Hash>,
    /// Un retrait de validateur actif impose de recalculer l'ensemble.
    pub(crate) dirty: bool,
    /// Avancement de la bascule.
    pub(crate) transition: Transition,
    /// Réseaux d'essai : bascule immédiate à la fin de la phase, sans
    /// condition ni transition. Jamais utilisé par le protocole.
    pub(crate) instant_switch: bool,
}

/// Poids de vote maximal d'un validateur, en pourcentage du poids total
/// (ADR 0005) : la panne de deux validateurs au plafond (30 %) laisse le
/// quorum atteignable.
pub const MAX_POWER_PERCENT: u64 = 15;

/// Plafonne les poids à [`MAX_POWER_PERCENT`] du total **après** plafonnement
/// (remplissage par le haut) : les `k` plus gros reçoivent tous le même poids
/// `x = 15 % × (k·x + reste)`, soit `x = 15 · reste / (100 − 15·k)`.
/// Avec moins de 7 validateurs le plafond est inatteignable : poids égaux.
pub(crate) fn cap_powers(set: &mut [(Address, u64)]) {
    let cap = u128::from(MAX_POWER_PERCENT);
    let n = u128::try_from(set.len()).unwrap_or(u128::MAX);
    if n.saturating_mul(cap) < 100 {
        for (_, p) in set.iter_mut() {
            *p = 1;
        }
        return;
    }
    let mut sorted: Vec<u128> = set.iter().map(|(_, p)| u128::from(*p)).collect();
    sorted.sort_unstable_by(|a, b| b.cmp(a));
    let total: u128 = sorted.iter().sum();
    let mut capped_sum = 0u128;
    for k in 0..sorted.len() {
        let rest = total.saturating_sub(capped_sum);
        let k128 = u128::try_from(k).unwrap_or(u128::MAX);
        let den = 100u128.saturating_sub(cap.saturating_mul(k128));
        if den == 0 {
            break;
        }
        let x = cap.saturating_mul(rest).checked_div(den).unwrap_or(0);
        let next = sorted.get(k).copied().unwrap_or(0);
        if next <= x {
            if k > 0 {
                let x = u64::try_from(x).unwrap_or(u64::MAX).max(1);
                for (_, p) in set.iter_mut() {
                    if u128::from(*p) > u128::from(x) {
                        *p = x;
                    }
                }
            }
            return;
        }
        capped_sum = capped_sum.saturating_add(next);
    }
}

fn info_is_valid(info: &ValidatorInfo) -> bool {
    !info.name.is_empty()
        && info.name.len() <= MAX_NAME
        && info.site.len() <= MAX_SITE
        && info.contact.len() <= MAX_CONTACT
}

fn epoch_of(height: u64) -> u64 {
    height.checked_div(EPOCH_BLOCKS).unwrap_or(0)
}

/// `amount × num / den` en 128 bits, arrondi vers le bas.
fn pro_rata(amount: Amount, num: u128, den: u128) -> Amount {
    let v = u128::from(amount)
        .saturating_mul(num)
        .checked_div(den)
        .unwrap_or(0);
    Amount::try_from(v).unwrap_or(0)
}

impl Staking {
    /// Ensemble (clés et poids) en vigueur à la hauteur `height`.
    pub fn set_at(&self, height: u64) -> ValidatorSet {
        self.set_history
            .range(..=height)
            .next_back()
            .map(|(_, set)| set.clone())
            .unwrap_or_default()
    }

    /// Dernier ensemble enregistré.
    fn latest_set(&self) -> ValidatorSet {
        self.set_history
            .values()
            .next_back()
            .cloned()
            .unwrap_or_default()
    }

    pub fn validator(&self, operator: &Address) -> Option<&ValidatorRecord> {
        self.validators.get(operator)
    }

    pub fn delegation(&self, delegator: &Address, operator: &Address) -> Amount {
        self.delegations
            .get(&(*delegator, *operator))
            .copied()
            .unwrap_or(0)
    }

    /// Opérateur d'une clé de consensus.
    pub fn operator_of(&self, key: &PublicKey) -> Option<Address> {
        self.keys.get(key).copied()
    }

    /// Toutes les fiches de validateurs, par adresse d'opérateur.
    pub fn records(&self) -> impl Iterator<Item = (&Address, &ValidatorRecord)> {
        self.validators.iter()
    }

    /// Avancement de la bascule vers la preuve d'enjeu.
    pub fn transition(&self) -> Transition {
        self.transition
    }

    pub fn active(&self) -> &[Address] {
        &self.active
    }

    fn set_of(&self, operators: &[(Address, u64)]) -> ValidatorSet {
        ValidatorSet {
            members: operators
                .iter()
                .filter_map(|(o, p)| self.validators.get(o).map(|v| (v.key.clone(), *p)))
                .collect(),
        }
    }

    /// Validateurs à stake retenus : candidats hors amorçage, stake propre
    /// suffisant, les mieux classés ; poids = stake total en pièces,
    /// plafonné (ADR 0005, 0010), triés par adresse.
    fn staked_set(&self, max_active: u64) -> Vec<(Address, u64)> {
        let mut ranked: Vec<(&Address, &ValidatorRecord)> = self
            .validators
            .iter()
            .filter(|(_, v)| {
                v.status == ValidatorStatus::Candidate
                    && !v.bootstrap
                    && v.self_stake >= MIN_VALIDATOR_STAKE
            })
            .collect();
        ranked.sort_by(|a, b| b.1.total_stake().cmp(&a.1.total_stake()).then(a.0.cmp(b.0)));
        let max = usize::try_from(max_active).unwrap_or(usize::MAX);
        let mut chosen: Vec<(Address, u64)> = ranked
            .into_iter()
            .take(max)
            .map(|(a, v)| {
                let power = v
                    .total_stake()
                    .checked_div(UNITS_PER_COIN)
                    .unwrap_or(0)
                    .max(1);
                (*a, power)
            })
            .collect();
        cap_powers(&mut chosen);
        chosen.sort();
        chosen
    }

    /// Ensemble actif selon l'avancement de la bascule, avec le poids de
    /// vote de chacun, figé jusqu'au prochain calcul.
    pub(crate) fn compute_set(&self, max_active: u64) -> Vec<(Address, u64)> {
        let bootstrap: Vec<(Address, u64)> = self
            .validators
            .iter()
            .filter(|(_, v)| v.bootstrap && v.status == ValidatorStatus::Candidate)
            .map(|(a, _)| (*a, 1))
            .collect();
        match self.transition {
            Transition::Waiting => bootstrap,
            Transition::Done => {
                let staked = self.staked_set(max_active);
                if staked.len() < MIN_ACTIVE_VALIDATORS {
                    // Plus assez de validateurs à stake : l'amorçage revient.
                    return bootstrap;
                }
                staked
            }
            Transition::Step(k) => {
                let staked = self.staked_set(max_active);
                if staked.is_empty() || bootstrap.is_empty() {
                    return if staked.is_empty() { bootstrap } else { staked };
                }
                // Poids total de l'amorçage : S × (30 − k) / k, partagé.
                let total: u128 = staked.iter().map(|(_, p)| u128::from(*p)).sum();
                let remaining = TRANSITION_STEPS.saturating_sub(k);
                let poa_total = total
                    .saturating_mul(u128::from(remaining))
                    .checked_div(u128::from(k.max(1)))
                    .unwrap_or(0);
                let n = u128::try_from(bootstrap.len()).unwrap_or(u128::MAX);
                let each = u64::try_from(poa_total.checked_div(n).unwrap_or(0))
                    .unwrap_or(u64::MAX)
                    .max(1);
                let mut set: Vec<(Address, u64)> =
                    bootstrap.into_iter().map(|(a, _)| (a, each)).collect();
                set.extend(staked);
                set.sort();
                set
            }
        }
    }

    /// Fait avancer l'ensemble à la fin du bloc `height` : celui calculé il y
    /// a un bloc entre en vigueur au bloc `height + 1`.
    pub(crate) fn rotate(
        &mut self,
        height: u64,
        phase_end: u64,
        max_active: u64,
        epoch_blocks: u64,
    ) {
        if let Some(next) = self.staged.take() {
            let set = self.set_of(&next);
            if set != self.latest_set() {
                self.set_history.insert(height.saturating_add(1), set);
            }
            self.active = next.into_iter().map(|(a, _)| a).collect();
        }
        let target = height.saturating_add(2);
        let switch = self.instant_switch && target == phase_end.saturating_add(1);
        if switch {
            self.transition = Transition::Done;
        }
        let epoch_end = height.checked_rem(epoch_blocks) == Some(0);
        if self.dirty || switch || epoch_end {
            let set = self.compute_set(max_active);
            if self.set_of(&set) != self.latest_set() {
                self.staged = Some(set);
            }
            self.dirty = false;
        }
        // Historique limité au délai de restitution.
        let horizon = height.saturating_sub(UNBONDING_BLOCKS);
        while self.set_history.len() > 1 {
            let mut it = self.set_history.keys();
            let (Some(&first), Some(&second)) = (it.next(), it.next()) else {
                break;
            };
            if second <= horizon {
                self.set_history.remove(&first);
            } else {
                break;
            }
        }
    }

    /// Met en restitution toutes les délégations vers `operator`.
    fn unbond_all(&mut self, operator: &Address, release: u64) -> Result<(), TxError> {
        let entries: Vec<((Address, Address), Amount)> = self
            .delegations
            .iter()
            .filter(|((_, o), _)| o == operator)
            .map(|(k, v)| (*k, *v))
            .collect();
        for ((delegator, op), amount) in entries {
            self.delegations.remove(&(delegator, op));
            let slot = self.unbonding.entry((release, delegator)).or_insert(0);
            *slot = slot.checked_add(amount).ok_or(TxError::Overflow)?;
        }
        if let Some(v) = self.validators.get_mut(operator) {
            v.self_stake = 0;
            v.delegated = 0;
        }
        Ok(())
    }

    fn is_active(&self, operator: &Address) -> bool {
        self.active.binary_search(operator).is_ok()
    }
}

/// Effet d'une transaction de validation sur le solde de l'émetteur.
pub(crate) enum StakeDebit {
    None,
    Amount(Amount),
}

impl State {
    /// Validateurs d'amorçage de la genèse, à poids égal, actifs dès le bloc 1.
    pub(crate) fn add_bootstrap(&mut self, validators: Vec<(Address, PublicKey, ValidatorInfo)>) {
        for (operator, key, info) in validators {
            self.staking.keys.insert(key.clone(), operator);
            self.staking.validators.insert(
                operator,
                ValidatorRecord {
                    key,
                    info,
                    commission_bps: 0,
                    max_commission_bps: 0,
                    commission_epoch: 0,
                    status: ValidatorStatus::Candidate,
                    bootstrap: true,
                    self_stake: 0,
                    delegated: 0,
                    joined_at: 0,
                    missed_streak: 0,
                    epoch_signed: 0,
                    epoch_expected: 0,
                    jailed_this_epoch: false,
                    signaled_version: 0,
                    presence_signed: 0,
                    presence_expected: 0,
                    presence_history: Vec::new(),
                },
            );
        }
        let set = self.staking.compute_set(self.params.max_active_validators);
        let keys = self.staking.set_of(&set);
        self.staking.active = set.into_iter().map(|(a, _)| a).collect();
        self.staking.set_history.insert(1, keys);
    }

    /// Vérifie le certificat du bloc `height - 1` et compte la présence de
    /// chaque validateur **attendu**, c'est-à-dire actif à cette hauteur.
    pub(crate) fn record_commit(
        &mut self,
        height: u64,
        parent_hash: &Hash,
        commit: Option<&CommitCertificate>,
    ) -> Result<(), &'static str> {
        let prev = height.saturating_sub(1);
        let keys = self.staking.set_at(prev);
        if keys.is_empty() || prev == 0 {
            // Pas de validateurs (réseau d'essai) ou premier bloc : rien à vérifier.
            return Ok(());
        }
        let commit = commit.ok_or("certificat du bloc précédent manquant")?;
        if commit.height != prev || commit.block_hash != *parent_hash {
            return Err("certificat d'un autre bloc");
        }
        commit
            .verify(&self.chain_id, &keys)
            .map_err(|_| "certificat invalide")?;
        let signers: BTreeSet<u16> = commit.signatures.iter().map(|(i, _)| *i).collect();
        for (index, (key, _)) in keys.members.iter().enumerate() {
            let Some(operator) = self.staking.keys.get(key).copied() else {
                continue;
            };
            let signed = u16::try_from(index).is_ok_and(|i| signers.contains(&i));
            if let Some(v) = self.staking.validators.get_mut(&operator) {
                v.epoch_expected = v.epoch_expected.saturating_add(1);
                if signed {
                    v.epoch_signed = v.epoch_signed.saturating_add(1);
                    v.missed_streak = 0;
                } else {
                    v.missed_streak = v.missed_streak.saturating_add(1);
                }
            }
        }
        Ok(())
    }

    /// Vérifie les signatures de présence du bloc `height` (elles portent sur
    /// le bloc `height − 1`) et compte la présence de chaque candidat non
    /// d'amorçage. Signatures triées par clé, sans doublon, toutes de
    /// candidats inscrits et valides : sinon le bloc est refusé.
    pub(crate) fn record_presence(
        &mut self,
        height: u64,
        parent_hash: &Hash,
        presence: &[Presence],
    ) -> Result<(), &'static str> {
        if presence.len() > MAX_BLOCK_PRESENCE {
            return Err("trop de signatures de présence");
        }
        let prev = height.saturating_sub(1);
        if prev == 0 && !presence.is_empty() {
            return Err("présence sur la genèse");
        }
        let mut signers: BTreeSet<Address> = BTreeSet::new();
        let mut last: Option<&PublicKey> = None;
        for p in presence {
            if last.is_some_and(|l| *l >= p.key) {
                return Err("présences non triées ou en double");
            }
            last = Some(&p.key);
            let operator = *self
                .staking
                .keys
                .get(&p.key)
                .ok_or("présence d'une clé inconnue")?;
            let candidate = self
                .staking
                .validators
                .get(&operator)
                .is_some_and(|v| v.status == ValidatorStatus::Candidate && !v.bootstrap);
            if !candidate {
                return Err("présence d'un non-candidat");
            }
            if !p.verify(&self.chain_id, prev, parent_hash) {
                return Err("signature de présence invalide");
            }
            signers.insert(operator);
        }
        if prev == 0 {
            return Ok(());
        }
        for (operator, v) in self.staking.validators.iter_mut() {
            if v.status != ValidatorStatus::Candidate || v.bootstrap {
                continue;
            }
            v.presence_expected = v.presence_expected.saturating_add(1);
            if signers.contains(operator) {
                v.presence_signed = v.presence_signed.saturating_add(1);
            }
        }
        Ok(())
    }

    /// Les validateurs à stake de l'ensemble en vigueur présents sur
    /// l'époque (au moins 97 % de signatures) pèsent-ils plus des 2/3 du
    /// poids à stake ?
    fn staked_present_quorum(&self, height: u64) -> bool {
        let set = self.staking.set_at(height);
        let (mut present, mut total) = (0u128, 0u128);
        for (key, power) in &set.members {
            let Some(v) = self
                .staking
                .keys
                .get(key)
                .and_then(|o| self.staking.validators.get(o))
            else {
                continue;
            };
            if v.bootstrap {
                continue;
            }
            total = total.saturating_add(u128::from(*power));
            let ok = v.epoch_expected > 0
                && u128::from(v.epoch_signed).saturating_mul(10_000)
                    >= u128::from(v.epoch_expected)
                        .saturating_mul(u128::from(MIN_AVAILABILITY_BPS));
            if ok {
                present = present.saturating_add(u128::from(*power));
            }
        }
        total > 0 && present.saturating_mul(3) > total.saturating_mul(2)
    }

    /// Fin d'époque après la phase 1 : démarre la bascule s'il y a assez de
    /// candidats prêts, ou avance d'une étape si les validateurs à stake ont
    /// été présents. Sinon, rien ne change (report).
    fn advance_transition(&mut self, staked_ready: bool) {
        let next = match self.staking.transition {
            Transition::Waiting => {
                let ready = self
                    .staking
                    .validators
                    .values()
                    .filter(|v| {
                        v.status == ValidatorStatus::Candidate
                            && !v.bootstrap
                            && v.self_stake >= MIN_VALIDATOR_STAKE
                            && v.presence_ready()
                    })
                    .count();
                (ready >= MIN_READY_CANDIDATES).then_some(Transition::Step(1))
            }
            Transition::Step(k) if staked_ready => {
                let k = k.saturating_add(1);
                Some(if k >= TRANSITION_STEPS {
                    Transition::Done
                } else {
                    Transition::Step(k)
                })
            }
            Transition::Step(_) | Transition::Done => None,
        };
        if let Some(t) = next {
            self.staking.transition = t;
            self.staking.dirty = true;
        }
    }

    /// Met à l'écart les validateurs absents trop longtemps (phase 2 seulement).
    pub(crate) fn jail_absent(&mut self, height: u64) {
        if height <= self.phase_end {
            return;
        }
        let absent: Vec<Address> = self
            .staking
            .active
            .iter()
            .filter(|o| {
                self.staking.validators.get(o).is_some_and(|v| {
                    v.missed_streak >= ABSENCE_JAIL_BLOCKS
                        && v.status == ValidatorStatus::Candidate
                        && !v.bootstrap
                })
            })
            .copied()
            .collect();
        let mut remaining = self.staking.active.len();
        for operator in absent {
            if remaining <= MIN_ACTIVE_VALIDATORS {
                break;
            }
            if let Some(v) = self.staking.validators.get_mut(&operator) {
                v.status = ValidatorStatus::Jailed { since: height };
                v.jailed_this_epoch = true;
                remaining = remaining.saturating_sub(1);
                self.staking.dirty = true;
            }
        }
    }

    /// Restitue le stake arrivé à échéance.
    pub(crate) fn release_unbonding(&mut self, height: u64) -> Result<(), &'static str> {
        let due: Vec<(u64, Address)> = self
            .staking
            .unbonding
            .range(..=(height, Address::from_bytes([0xFF; 20])))
            .map(|(k, _)| *k)
            .collect();
        for key in due {
            let amount = self.staking.unbonding.remove(&key).unwrap_or(0);
            let a = self.accounts.entry(key.1).or_default();
            a.balance = a.balance.checked_add(amount).ok_or("dépassement")?;
        }
        Ok(())
    }

    /// Fin d'époque en phase 2 : partage de la forge et signal de mise à jour.
    pub(crate) fn close_epoch(&mut self, height: u64) -> Result<(), &'static str> {
        let pot = self.pending_rewards;
        self.pending_rewards = 0;
        let eligible: Vec<Address> = if height > self.phase_end {
            self.staking
                .validators
                .iter()
                .filter(|(_, v)| {
                    v.status == ValidatorStatus::Candidate
                        && !v.jailed_this_epoch
                        && v.self_stake >= MIN_VALIDATOR_STAKE
                        && v.epoch_expected > 0
                        && u128::from(v.epoch_signed).saturating_mul(10_000)
                            >= u128::from(v.epoch_expected)
                                .saturating_mul(u128::from(MIN_AVAILABILITY_BPS))
                })
                .map(|(a, _)| *a)
                .collect()
        } else {
            Vec::new()
        };
        let total: u128 = eligible
            .iter()
            .filter_map(|a| self.staking.validators.get(a))
            .map(|v| u128::from(v.total_stake()))
            .sum();
        let mut paid: Amount = 0;
        if total > 0 {
            let mut by_operator: BTreeMap<Address, Vec<(Address, Amount)>> = BTreeMap::new();
            for ((delegator, operator), amount) in &self.staking.delegations {
                by_operator
                    .entry(*operator)
                    .or_default()
                    .push((*delegator, *amount));
            }
            let mut credits: Vec<(Address, Amount)> = Vec::new();
            for operator in &eligible {
                let Some(v) = self.staking.validators.get(operator) else {
                    continue;
                };
                let stake = v.total_stake();
                let share = pro_rata(pot, u128::from(stake), total);
                let commission = pro_rata(share, u128::from(v.commission_bps), 10_000);
                credits.push((*operator, commission));
                let rest = share.saturating_sub(commission);
                for (delegator, amount) in by_operator.get(operator).into_iter().flatten() {
                    credits.push((
                        *delegator,
                        pro_rata(rest, u128::from(*amount), u128::from(stake)),
                    ));
                }
            }
            for (address, amount) in credits {
                if amount == 0 {
                    continue;
                }
                let a = self.accounts.entry(address).or_default();
                a.balance = a.balance.checked_add(amount).ok_or("dépassement")?;
                paid = paid.checked_add(amount).ok_or("dépassement")?;
            }
        }
        // Ce qui n'est pas versé retourne au réservoir.
        let unpaid = pot.checked_sub(paid).ok_or("partage supérieur au pot")?;
        self.supply = self.supply.checked_sub(unpaid).ok_or("dépassement")?;

        // Mise à jour du protocole : adoptée quand plus des 2/3 du poids de
        // l'ensemble en vigueur sont prêts pour la suivante (ADR 0006).
        let set = self.staking.set_at(height);
        let wanted = self.protocol_version.saturating_add(1);
        let ready: u128 = set
            .members
            .iter()
            .filter(|(key, _)| {
                self.staking
                    .keys
                    .get(key)
                    .and_then(|o| self.staking.validators.get(o))
                    .is_some_and(|v| v.signaled_version >= wanted)
            })
            .map(|(_, p)| u128::from(*p))
            .sum();
        if self.pending_upgrade.is_none() && !set.is_empty() && set.is_quorum(ready) {
            // Adoptée : elle entre en vigueur après le délai (ADR 0006).
            let at = self
                .last_time_ms
                .saturating_add(crate::state::UPGRADE_DELAY_MS);
            self.pending_upgrade = Some((wanted, at));
        }

        // Bascule (ADR 0009) : présence des validateurs à stake de l'ensemble
        // en vigueur, mesurée avant la remise à zéro des compteurs.
        let staked_ready = self.staked_present_quorum(height);

        for v in self.staking.validators.values_mut() {
            v.epoch_signed = 0;
            v.epoch_expected = 0;
            v.jailed_this_epoch = false;
            if !v.bootstrap {
                v.presence_history
                    .push((v.presence_signed, v.presence_expected));
                if v.presence_history.len() > PRESENCE_EPOCHS {
                    v.presence_history.remove(0);
                }
                v.presence_signed = 0;
                v.presence_expected = 0;
            }
        }
        if height > self.phase_end && !self.staking.instant_switch {
            self.advance_transition(staked_ready);
        }
        Ok(())
    }

    /// Applique une transaction de validation pour `sender`, à la hauteur
    /// `height`. Les vérifications communes (autorisation, nonce, frais) sont
    /// déjà faites. Renvoie le montant à débiter en plus des frais.
    pub(crate) fn staking_tx(
        &mut self,
        sender: &Address,
        height: u64,
        body: &uturoa_core::TxBody,
    ) -> Result<StakeDebit, TxError> {
        use uturoa_core::TxBody;
        let release = height.saturating_add(UNBONDING_BLOCKS);
        match body {
            TxBody::RegisterValidator {
                key,
                info,
                commission_bps,
                max_commission_bps,
            } => {
                if self.staking.validators.contains_key(sender) {
                    return Err(TxError::Malformed("validateur déjà inscrit"));
                }
                if self.staking.keys.contains_key(key) {
                    return Err(TxError::Malformed("clé de consensus déjà utilisée"));
                }
                if *max_commission_bps > COMMISSION_LIMIT_BPS
                    || *commission_bps > *max_commission_bps
                    || !info_is_valid(info)
                {
                    return Err(TxError::Malformed("fiche ou commission invalide"));
                }
                self.staking.keys.insert(key.clone(), *sender);
                self.staking.validators.insert(
                    *sender,
                    ValidatorRecord {
                        key: key.clone(),
                        info: info.clone(),
                        commission_bps: *commission_bps,
                        max_commission_bps: *max_commission_bps,
                        commission_epoch: epoch_of(height),
                        status: ValidatorStatus::Candidate,
                        bootstrap: false,
                        self_stake: 0,
                        delegated: 0,
                        joined_at: height,
                        missed_streak: 0,
                        epoch_signed: 0,
                        epoch_expected: 0,
                        jailed_this_epoch: false,
                        signaled_version: 0,
                        presence_signed: 0,
                        presence_expected: 0,
                        presence_history: Vec::new(),
                    },
                );
                Ok(StakeDebit::None)
            }
            TxBody::UpdateValidatorInfo {
                info,
                commission_bps,
            } => {
                let epoch = epoch_of(height);
                let v = self
                    .staking
                    .validators
                    .get_mut(sender)
                    .ok_or(TxError::Malformed("pas de validateur à ce nom"))?;
                if v.status == ValidatorStatus::Banned || !info_is_valid(info) {
                    return Err(TxError::Malformed("fiche invalide ou validateur exclu"));
                }
                if *commission_bps > v.max_commission_bps {
                    return Err(TxError::Malformed("commission au-delà du plafond déclaré"));
                }
                if *commission_bps > v.commission_bps {
                    // Hausse : 1 point au plus, une fois par époque.
                    let raise = commission_bps.saturating_sub(v.commission_bps);
                    if raise > MAX_COMMISSION_RAISE_BPS || v.commission_epoch == epoch {
                        return Err(TxError::Malformed(
                            "commission : hausse d'1 point par jour au plus",
                        ));
                    }
                }
                if *commission_bps != v.commission_bps {
                    // Une baisse est toujours permise ; elle compte comme le
                    // changement du jour.
                    v.commission_bps = *commission_bps;
                    v.commission_epoch = epoch;
                }
                v.info = info.clone();
                Ok(StakeDebit::None)
            }
            TxBody::Delegate { validator, amount } => {
                if *amount == 0 {
                    return Err(TxError::Malformed("montant nul"));
                }
                let operator = *self
                    .staking
                    .keys
                    .get(validator)
                    .ok_or(TxError::Malformed("validateur inconnu"))?;
                let v = self
                    .staking
                    .validators
                    .get_mut(&operator)
                    .ok_or(TxError::Malformed("validateur inconnu"))?;
                if matches!(v.status, ValidatorStatus::Left | ValidatorStatus::Banned) {
                    return Err(TxError::Malformed("validateur parti ou exclu"));
                }
                if operator == *sender {
                    v.self_stake = v.self_stake.checked_add(*amount).ok_or(TxError::Overflow)?;
                } else {
                    v.delegated = v.delegated.checked_add(*amount).ok_or(TxError::Overflow)?;
                }
                let slot = self
                    .staking
                    .delegations
                    .entry((*sender, operator))
                    .or_insert(0);
                *slot = slot.checked_add(*amount).ok_or(TxError::Overflow)?;
                Ok(StakeDebit::Amount(*amount))
            }
            TxBody::Undelegate { validator, amount } => {
                if *amount == 0 {
                    return Err(TxError::Malformed("montant nul"));
                }
                let operator = *self
                    .staking
                    .keys
                    .get(validator)
                    .ok_or(TxError::Malformed("validateur inconnu"))?;
                let current = self.staking.delegation(sender, &operator);
                let left = current
                    .checked_sub(*amount)
                    .ok_or(TxError::Malformed("délégation insuffisante"))?;
                if left == 0 {
                    self.staking.delegations.remove(&(*sender, operator));
                } else {
                    self.staking.delegations.insert((*sender, operator), left);
                }
                if let Some(v) = self.staking.validators.get_mut(&operator) {
                    if operator == *sender {
                        v.self_stake = v.self_stake.saturating_sub(*amount);
                    } else {
                        v.delegated = v.delegated.saturating_sub(*amount);
                    }
                }
                let slot = self
                    .staking
                    .unbonding
                    .entry((release, *sender))
                    .or_insert(0);
                *slot = slot.checked_add(*amount).ok_or(TxError::Overflow)?;
                if self.staking.is_active(&operator) {
                    self.staking.dirty = true;
                }
                Ok(StakeDebit::None)
            }
            TxBody::Unjail => {
                let v = self
                    .staking
                    .validators
                    .get_mut(sender)
                    .ok_or(TxError::Malformed("pas de validateur à ce nom"))?;
                let ValidatorStatus::Jailed { since } = v.status else {
                    return Err(TxError::Malformed("validateur non mis à l'écart"));
                };
                if height < since.saturating_add(JAIL_MIN_BLOCKS) {
                    return Err(TxError::Malformed("mise à l'écart pas encore terminée"));
                }
                if v.self_stake < MIN_VALIDATOR_STAKE {
                    return Err(TxError::Malformed("stake propre insuffisant"));
                }
                v.status = ValidatorStatus::Candidate;
                v.missed_streak = 0;
                Ok(StakeDebit::None)
            }
            TxBody::Leave => {
                let v = self
                    .staking
                    .validators
                    .get_mut(sender)
                    .ok_or(TxError::Malformed("pas de validateur à ce nom"))?;
                if matches!(v.status, ValidatorStatus::Left | ValidatorStatus::Banned) {
                    return Err(TxError::Malformed("validateur déjà parti ou exclu"));
                }
                v.status = ValidatorStatus::Left;
                self.staking.unbond_all(sender, release)?;
                self.staking.dirty = true;
                Ok(StakeDebit::None)
            }
            TxBody::SignalUpgrade { version } => {
                let v = self
                    .staking
                    .validators
                    .get_mut(sender)
                    .ok_or(TxError::Malformed("pas de validateur à ce nom"))?;
                v.signaled_version = *version;
                Ok(StakeDebit::None)
            }
            TxBody::ReportEquivocation { evidence } => {
                self.punish_equivocation(sender, height, evidence)?;
                Ok(StakeDebit::None)
            }
            TxBody::Transfer { .. }
            | TxBody::BatchTransfer { .. }
            | TxBody::ConfigureMultisig { .. } => {
                Err(TxError::Malformed("pas une transaction de validation"))
            }
        }
    }

    /// Double signature prouvée : stake propre confisqué (y compris en
    /// restitution) et 1 % des délégations ; 10 % à celui qui prouve, le
    /// reste fondu ; exclusion définitive ; les délégations restantes sont
    /// mises en restitution.
    fn punish_equivocation(
        &mut self,
        reporter: &Address,
        height: u64,
        bytes: &[u8],
    ) -> Result<(), TxError> {
        let evidence: Evidence =
            decode(bytes).map_err(|_| TxError::Malformed("preuve illisible"))?;
        let id = evidence.id();
        if self.staking.evidence_seen.contains(&id) {
            return Err(TxError::Malformed("faute déjà sanctionnée"));
        }
        let at = evidence.height();
        if at >= height || at < height.saturating_sub(UNBONDING_BLOCKS) {
            return Err(TxError::Malformed("preuve trop ancienne ou future"));
        }
        let keys = self.staking.set_at(at);
        evidence
            .verify(&self.chain_id, &keys)
            .map_err(|_| TxError::Malformed("preuve invalide"))?;
        let index = evidence
            .validator(&keys)
            .ok_or(TxError::Malformed("preuve invalide"))?;
        let key = keys
            .key(index)
            .ok_or(TxError::Malformed("preuve invalide"))?;
        let operator = *self
            .staking
            .keys
            .get(key)
            .ok_or(TxError::Malformed("validateur inconnu"))?;

        // Stake propre, délégué ou en restitution.
        let mut slashed = self.staking.delegation(&operator, &operator);
        self.staking.delegations.remove(&(operator, operator));
        let pending: Vec<(u64, Address)> = self
            .staking
            .unbonding
            .keys()
            .filter(|(_, a)| *a == operator)
            .copied()
            .collect();
        for k in pending {
            let amount = self.staking.unbonding.remove(&k).unwrap_or(0);
            slashed = slashed.checked_add(amount).ok_or(TxError::Overflow)?;
        }
        // Délégants : 1 % de leur délégation, pour inciter à bien choisir.
        let delegations: Vec<(Address, Amount)> = self
            .staking
            .delegations
            .iter()
            .filter(|((_, o), _)| *o == operator)
            .map(|((d, _), a)| (*d, *a))
            .collect();
        for (delegator, amount) in delegations {
            let cut = pro_rata(amount, DELEGATOR_SLASH_PERCENT, 100);
            self.staking
                .delegations
                .insert((delegator, operator), amount.saturating_sub(cut));
            slashed = slashed.checked_add(cut).ok_or(TxError::Overflow)?;
        }
        self.staking
            .unbond_all(&operator, height.saturating_add(UNBONDING_BLOCKS))?;
        if let Some(v) = self.staking.validators.get_mut(&operator) {
            v.status = ValidatorStatus::Banned;
        }
        self.staking.evidence_seen.insert(id);
        self.staking.dirty = true;

        let reward = pro_rata(slashed, REPORTER_REWARD_PERCENT, 100);
        let melted = slashed.saturating_sub(reward);
        let a = self.accounts.entry(*reporter).or_default();
        a.balance = a.balance.checked_add(reward).ok_or(TxError::Overflow)?;
        self.supply = self.supply.checked_sub(melted).ok_or(TxError::Overflow)?;
        Ok(())
    }

    /// Stake total bloqué : délégations et restitutions en cours.
    pub(crate) fn locked_stake(&self) -> Option<Amount> {
        self.staking
            .delegations
            .values()
            .chain(self.staking.unbonding.values())
            .try_fold(0u64, |acc, v| acc.checked_add(*v))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn powers(p: &[u64]) -> Vec<u64> {
        let mut set: Vec<(Address, u64)> = p
            .iter()
            .enumerate()
            .map(|(i, p)| (Address::from_bytes([i as u8; 20]), *p))
            .collect();
        cap_powers(&mut set);
        set.into_iter().map(|(_, p)| p).collect()
    }

    fn max_share(p: &[u64]) -> f64 {
        let total: u64 = p.iter().sum();
        *p.iter().max().unwrap() as f64 / total as f64
    }

    #[test]
    fn small_sets_get_equal_power() {
        assert_eq!(powers(&[900, 50, 30, 20]), [1, 1, 1, 1]);
        assert_eq!(powers(&[5, 4, 3, 2, 1, 1]), [1; 6]);
    }

    #[test]
    fn balanced_sets_are_unchanged() {
        let p = [10_000; 10];
        assert_eq!(powers(&p), p);
    }

    #[test]
    fn whales_are_capped_at_fifteen_percent() {
        let cases: [&[u64]; 4] = [
            &[1_000_000, 10_000, 10_000, 10_000, 10_000, 10_000, 10_000],
            &[
                500_000, 400_000, 20_000, 20_000, 20_000, 20_000, 20_000, 20_000,
            ],
            &[
                90, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
            ],
            &[
                30_000, 25_000, 20_000, 15_000, 10_000, 10_000, 10_000, 10_000, 10_000,
            ],
        ];
        for c in cases {
            let p = powers(c);
            assert!(max_share(&p) <= 0.15 + 1e-9, "{c:?} -> {p:?}");
            // L'ordre est conservé et les petits ne bougent pas.
            for (a, b) in c.iter().zip(&p) {
                assert!(b <= a);
            }
        }
        // Deux validateurs au plafond qui tombent laissent plus des 2/3.
        let p = powers(&[
            500_000, 400_000, 20_000, 20_000, 20_000, 20_000, 20_000, 20_000,
        ]);
        let total: u64 = p.iter().sum();
        assert!((total - p[0] - p[1]) * 3 > total * 2, "{p:?}");
    }
}
