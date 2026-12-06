#![allow(
    clippy::unwrap_used,
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::expect_used
)]

//! Preuve d'enjeu : présence, bascule, récompenses, commission, mise à
//! l'écart, restitution, double signature, signal de mise à jour.

use ahiora_consensus::{Evidence, SignedVote};
use ahiora_core::{
    Address, CommitCertificate, Hash, Params, Presence, PublicKey, SignedTransaction, Transaction,
    TxBody, UNITS_PER_COIN, ValidatorInfo, Vote, VoteKind, encode,
};
use ahiora_crypto::{Domain, KeyPair, hash_tagged_parts};
use ahiora_state::staking::{
    ABSENCE_JAIL_BLOCKS, EPOCH_BLOCKS, JAIL_MIN_BLOCKS, MAX_DELEGATIONS_PER_ACCOUNT,
    MIN_VALIDATOR_STAKE, UNBONDING_BLOCKS,
};
use ahiora_state::{BlockError, BlockInput, PowHasher, State, TxError, ValidatorStatus};
use std::collections::{BTreeMap, BTreeSet};

const CHAIN: &str = "ahiora-test";

struct NoPow;
impl PowHasher for NoPow {
    fn hash(&self, _: &Hash, _: &[u8]) -> Hash {
        [0xFF; 32]
    }
}

fn info(name: &str) -> ValidatorInfo {
    ValidatorInfo {
        name: name.into(),
        site: "Tahaa".into(),
        contact: String::new(),
    }
}

thread_local! {
    /// Bascule immédiate (par défaut) ou réelle, pour `Net::new`.
    static INSTANT: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

/// Réseau d'essai avec la vraie bascule et des époques de `epoch` blocs.
fn real_net(boot: usize, phase_end: u64, epoch: u64) -> (Net, Vec<KeyPair>) {
    INSTANT.with(|i| i.set(false));
    let (mut net, kps) = Net::new(boot, phase_end);
    INSTANT.with(|i| i.set(true));
    net.s.set_epoch_blocks_for_tests(epoch);
    (net, kps)
}

/// Un réseau d'essai : l'état, les clés connues et les absents.
struct Net {
    s: State,
    keys: BTreeMap<PublicKey, KeyPair>,
    nonces: BTreeMap<Address, u64>,
    known: BTreeSet<Address>,
    absent: BTreeSet<PublicKey>,
    parent: Hash,
    /// Fait signer un autre bloc que le parent (certificat incohérent).
    commit_hash_override: Option<Hash>,
    /// Candidats qui signent la présence à chaque bloc.
    observers: BTreeSet<PublicKey>,
    /// Présences imposées pour le prochain bloc (cas invalides).
    presence_override: Option<Vec<Presence>>,
}

impl Net {
    fn new(bootstrap: usize, phase_end: u64) -> (Self, Vec<KeyPair>) {
        let kps: Vec<KeyPair> = (0..bootstrap).map(|_| KeyPair::generate()).collect();
        let boot = kps
            .iter()
            .enumerate()
            .map(|(i, k)| {
                (
                    Address::from_public_key(&k.public_key()),
                    k.public_key(),
                    info(&format!("amorce-{i}")),
                )
            })
            .collect();
        let mut s = State::genesis_with_validators(CHAIN, Params::default(), 1, boot);
        s.set_phase_end_for_tests(phase_end);
        // Bascule immédiate : ces tests portent sur la preuve d'enjeu elle-même.
        // La bascule conditionnée et progressive a ses propres tests.
        if INSTANT.with(|i| i.get()) {
            s.set_instant_switch_for_tests();
        }
        let mut net = Net {
            s,
            keys: BTreeMap::new(),
            nonces: BTreeMap::new(),
            known: BTreeSet::new(),
            absent: BTreeSet::new(),
            parent: [0; 32],
            commit_hash_override: None,
            observers: BTreeSet::new(),
            presence_override: None,
        };
        for k in &kps {
            net.keys.insert(k.public_key(), k.clone());
        }
        (net, kps)
    }

    fn addr(k: &KeyPair) -> Address {
        Address::from_public_key(&k.public_key())
    }

    fn tx(&mut self, k: &KeyPair, body: TxBody) -> SignedTransaction {
        let addr = Self::addr(k);
        let first =
            self.s.account(&addr).is_none_or(|a| a.key.is_none()) && self.known.insert(addr);
        let n = self.nonces.entry(addr).or_insert(0);
        *n += 1;
        let mut tx = Transaction {
            chain_id: CHAIN.into(),
            sender: addr,
            nonce: *n,
            fee: 0,
            body,
        };
        tx.fee = self.s.required_fee(&tx.clone().sign(k, first)) * 2;
        tx.sign(k, first)
    }

    /// Annule le dernier nonce pris pour `k` (transaction refusée).
    fn nonce_back(&mut self, k: &KeyPair) {
        let addr = Self::addr(k);
        *self.nonces.get_mut(&addr).unwrap() -= 1;
        if self.s.account(&addr).is_none_or(|a| a.key.is_none()) {
            self.known.remove(&addr);
        }
    }

    /// Applique le bloc suivant, avec un certificat signé par les présents.
    fn step(&mut self, txs: &[SignedTransaction]) -> Result<(), BlockError> {
        let h = self.s.height + 1;
        let commit = (h >= 2).then(|| {
            let set = self.s.staking().set_at(h - 1);
            let signed = self.commit_hash_override.unwrap_or(self.parent);
            let vote = Vote {
                chain_id: CHAIN.into(),
                kind: VoteKind::Precommit,
                height: h - 1,
                round: 0,
                block_hash: Some(signed),
            };
            let signatures = set
                .keys()
                .iter()
                .enumerate()
                .filter(|(_, k)| !self.absent.contains(*k))
                .filter_map(|(i, k)| self.keys.get(k).map(|kp| (i as u16, vote.sign(kp))))
                .collect();
            CommitCertificate {
                height: h - 1,
                round: 0,
                block_hash: signed,
                signatures,
            }
        });
        let presence: Vec<Presence> = match self.presence_override.take() {
            Some(p) => p,
            None if h >= 2 => self
                .observers
                .iter()
                .map(|k| Presence::sign(&self.keys[k], CHAIN, h - 1, &self.parent))
                .collect(),
            None => Vec::new(),
        };
        let proposer = Address::from_bytes([0xEE; 20]);
        self.s.apply_block(
            &BlockInput {
                height: h,
                parent_hash: self.parent,
                txs,
                shares: &[],
                proposer: &proposer,
                last_commit: commit.as_ref(),
                block_bytes: 0,
                timestamp_ms: h * ahiora_core::TARGET_BLOCK_MS,
                presence: &presence,
            },
            &NoPow,
        )?;
        self.parent = hash_tagged_parts(Domain::Block, &[&h.to_le_bytes()]);
        Ok(())
    }

    fn run_to(&mut self, height: u64) {
        while self.s.height < height {
            self.step(&[]).unwrap();
        }
    }

    /// Inscrit un validateur doté de `coins` pièces, avec un stake propre
    /// final de `stake` pièces (l'inscription en engage déjà 10 000).
    fn join(&mut self, name: &str, coins: u64, stake: u64) -> KeyPair {
        let k = KeyPair::generate();
        self.keys.insert(k.public_key(), k.clone());
        self.s
            .credit_for_tests(&Self::addr(&k), coins * UNITS_PER_COIN);
        let reg = self.tx(
            &k,
            TxBody::RegisterValidator {
                key: k.public_key(),
                info: info(name),
                commission_bps: 500,
                max_commission_bps: 2_000,
            },
        );
        let min = MIN_VALIDATOR_STAKE / UNITS_PER_COIN;
        let mut txs = vec![reg];
        if stake > min {
            txs.push(self.tx(
                &k,
                TxBody::Delegate {
                    validator: k.public_key(),
                    amount: (stake - min) * UNITS_PER_COIN,
                },
            ));
        } else if stake < min {
            txs.push(self.tx(
                &k,
                TxBody::Undelegate {
                    validator: k.public_key(),
                    amount: (min - stake) * UNITS_PER_COIN,
                },
            ));
        }
        self.step(&txs).unwrap();
        k
    }
}

#[test]
fn presence_is_counted_only_when_expected() {
    let (mut net, boot) = Net::new(4, 1_000);
    let newcomer = net.join("nouveau", 20_000, 10_000);
    net.absent.insert(boot[3].public_key());
    net.run_to(20);
    let st = net.s.staking();
    // Le nouveau n'est pas dans l'ensemble pendant la phase 1 : jamais attendu.
    let v = st.validator(&Net::addr(&newcomer)).unwrap();
    assert_eq!(v.epoch_expected, 0);
    assert_eq!(v.missed_streak, 0);
    // Les validateurs d'amorçage sont attendus à chaque bloc (sauf le premier).
    let b0 = st.validator(&Net::addr(&boot[0])).unwrap();
    assert_eq!(b0.epoch_expected, 19);
    assert_eq!(b0.epoch_signed, 19);
    let b3 = st.validator(&Net::addr(&boot[3])).unwrap();
    assert_eq!(b3.epoch_signed, 0);
    // Absent, mais pas mis à l'écart pendant la phase 1.
    assert_eq!(b3.status, ValidatorStatus::Candidate);
}

#[test]
fn commit_must_reach_quorum_and_match_parent() {
    let (mut net, boot) = Net::new(4, 1_000);
    net.run_to(3);
    // 2 absents sur 4 : pas de quorum (3 requis).
    net.absent.insert(boot[0].public_key());
    net.absent.insert(boot[1].public_key());
    let r = net.step(&[]);
    assert!(matches!(r, Err(BlockError::BadCommit(_))), "{r:?}");
    net.absent.clear();
    // Certificat d'un autre bloc que le parent.
    net.commit_hash_override = Some([1; 32]);
    assert!(matches!(net.step(&[]), Err(BlockError::BadCommit(_))));
    net.commit_hash_override = None;
    net.step(&[]).unwrap();
}

#[test]
fn switch_to_proof_of_stake_at_phase_end() {
    let phase_end = 30;
    let (mut net, boot) = Net::new(4, phase_end);
    let stakers: Vec<KeyPair> = (0..5)
        .map(|i| net.join(&format!("v{i}"), 20_000 + i, 10_000 + i))
        .collect();
    // Un candidat sous le stake minimal n'est jamais sélectionné.
    let small = net.join("petit", 20_000, 9_999);
    net.run_to(phase_end - 1);
    let boot_keys: BTreeSet<PublicKey> = boot.iter().map(KeyPair::public_key).collect();
    assert_eq!(
        net.s
            .next_validators()
            .keys()
            .into_iter()
            .collect::<BTreeSet<_>>(),
        boot_keys
    );
    net.step(&[]).unwrap();
    let pos: BTreeSet<PublicKey> = net
        .s
        .staking()
        .set_at(phase_end + 1)
        .keys()
        .into_iter()
        .collect();
    let expected: BTreeSet<PublicKey> = stakers.iter().map(KeyPair::public_key).collect();
    assert_eq!(pos, expected);
    assert!(!pos.contains(&small.public_key()));
    // Phase 1 : poids égaux. Après la bascule, avec 5 validateurs, le
    // plafond de 15 % est inatteignable : poids égaux aussi.
    for (_, p) in &net.s.staking().set_at(phase_end).members {
        assert_eq!(*p, 1);
    }
    for (_, p) in &net.s.staking().set_at(phase_end + 1).members {
        assert_eq!(*p, 1);
    }
    // Les blocs suivants sont signés par le nouvel ensemble.
    net.run_to(phase_end + 10);
}

#[test]
fn voting_power_follows_stake_under_the_cap() {
    let phase_end = 30;
    let (mut net, _) = Net::new(4, phase_end);
    // Une baleine (200 000 pièces) et 7 validateurs de 10 000 à 10 006.
    let whale = net.join("baleine", 210_000, 200_000);
    let small: Vec<KeyPair> = (0..7)
        .map(|i| net.join(&format!("v{i}"), 20_000 + i, 10_000 + i))
        .collect();
    net.run_to(phase_end + 1);
    let set = net.s.staking().set_at(phase_end + 1);
    assert_eq!(set.len(), 8);
    let total = set.total_power();
    let whale_power = set.power(set.index_of(&whale.public_key()).unwrap());
    // Plafonnée à 15 % du total, mais toujours la plus lourde.
    assert!(u128::from(whale_power) * 100 <= total * 15);
    for k in &small {
        let p = set.power(set.index_of(&k.public_key()).unwrap());
        assert!(p >= 10_000 && p < whale_power, "{p}");
    }
    net.run_to(phase_end + 10);
}

#[test]
fn too_few_stakers_keeps_the_bootstrap_set() {
    let phase_end = 20;
    let (mut net, boot) = Net::new(4, phase_end);
    for i in 0..3 {
        net.join(&format!("v{i}"), 20_000, 10_000);
    }
    net.run_to(phase_end + 5);
    let set: BTreeSet<PublicKey> = net.s.next_validators().keys().into_iter().collect();
    assert_eq!(set, boot.iter().map(KeyPair::public_key).collect());
}

#[test]
fn forge_is_shared_at_epoch_end_with_commission_and_availability() {
    let phase_end = 10;
    let (mut net, _) = Net::new(4, phase_end);
    let vals: Vec<KeyPair> = (0..5)
        .map(|i| net.join(&format!("v{i}"), 20_000, 10_000))
        .collect();
    // Un délégant confie 10 000 pièces à v0.
    let alice = KeyPair::generate();
    net.s
        .credit_for_tests(&Net::addr(&alice), 20_000 * UNITS_PER_COIN);
    let d = net.tx(
        &alice,
        TxBody::Delegate {
            validator: vals[0].public_key(),
            amount: 10_000 * UNITS_PER_COIN,
        },
    );
    net.step(&[d]).unwrap();
    // v4 est absent toute l'époque : moins de 97 % de présence.
    net.absent.insert(vals[4].public_key());
    // Deux validateurs signalent la version 2 : pas assez (plus des 2/3 requis).
    for v in &vals[..2] {
        let sig = net.tx(v, TxBody::SignalUpgrade { version: 2 });
        net.step(&[sig]).unwrap();
    }
    let before: Vec<u64> = vals.iter().map(|v| net.s.balance(&Net::addr(v))).collect();
    let alice_before = net.s.balance(&Net::addr(&alice));
    let supply_before_epoch = net.s.supply();
    net.run_to(EPOCH_BLOCKS);

    // Commission versée tout de suite ; part des délégations (y compris le
    // stake propre) attribuée, à réclamer.
    let gain = |i: usize, n: &Net| {
        let a = Net::addr(&vals[i]);
        n.s.balance(&a) - before[i] + n.s.staking().pending_reward(&a, &a)
    };
    let alice_gain = net.s.balance(&Net::addr(&alice)) - alice_before
        + net
            .s
            .staking()
            .pending_reward(&Net::addr(&alice), &Net::addr(&vals[0]));
    // v0 : stake 20 000 (10 000 propres + 10 000 d'Alice), commission 5 %.
    // v1 : stake 10 000. v0 reçoit donc environ le double de v1 en tout.
    assert!(gain(1, &net) > 0);
    let v0_total = gain(0, &net) + alice_gain;
    let ratio = v0_total as f64 / gain(1, &net) as f64;
    assert!((ratio - 2.0).abs() < 0.001, "{ratio}");
    // Alice touche la moitié du reste après commission de v0.
    let v0_share = v0_total as f64;
    let expected_alice = v0_share * 0.95 / 2.0;
    assert!((alice_gain as f64 - expected_alice).abs() / expected_alice < 0.001);
    // L'absent ne touche rien ; sa part retourne au réservoir.
    assert_eq!(gain(4, &net), 0);
    assert!(net.s.pending_rewards() == 0);
    let _ = supply_before_epoch;
    // Alice réclame : elle reçoit exactement sa part, moins les frais.
    let due = net
        .s
        .staking()
        .pending_reward(&Net::addr(&alice), &Net::addr(&vals[0]));
    assert!(due > 0);
    let owed = net.s.staking().owed();
    let balance = net.s.balance(&Net::addr(&alice));
    let claim = net.tx(&alice, TxBody::ClaimRewards);
    let fee = claim.tx.fee;
    net.step(&[claim]).unwrap();
    assert_eq!(net.s.balance(&Net::addr(&alice)), balance + due - fee);
    assert_eq!(net.s.staking().owed(), owed - due);
    assert_eq!(
        net.s
            .staking()
            .pending_reward(&Net::addr(&alice), &Net::addr(&vals[0])),
        0
    );
    // Rien de plus à réclamer : refusé.
    let again = net.tx(&alice, TxBody::ClaimRewards);
    assert!(net.step(&[again]).is_err());
    net.nonce_back(&alice);
    // v4 a été mis à l'écart après 1 000 absences : 2 sur 4 actifs, pas assez.
    assert!(matches!(
        net.s
            .staking()
            .validator(&Net::addr(&vals[4]))
            .unwrap()
            .status,
        ValidatorStatus::Jailed { .. }
    ));
    assert_eq!(net.s.protocol_version, 1);
}

#[test]
fn upgrade_activates_when_more_than_two_thirds_signal() {
    let (mut net, boot) = Net::new(4, 1_000_000);
    for b in &boot[..3] {
        net.s.credit_for_tests(&Net::addr(b), UNITS_PER_COIN);
        let sig = net.tx(b, TxBody::SignalUpgrade { version: 2 });
        net.step(&[sig]).unwrap();
    }
    net.run_to(EPOCH_BLOCKS);
    // Adoptée en fin d'époque, active 14 jours plus tard (blocs de 12 s).
    assert_eq!(net.s.protocol_version, 1);
    let delay_blocks = 14 * 7_200;
    assert_eq!(
        net.s.pending_upgrade(),
        Some((
            2,
            (EPOCH_BLOCKS + delay_blocks) * ahiora_core::TARGET_BLOCK_MS
        ))
    );
    net.run_to(EPOCH_BLOCKS + delay_blocks - 1);
    assert_eq!(net.s.protocol_version, 1);
    net.step(&[]).unwrap();
    assert_eq!(net.s.protocol_version, 2);
    assert_eq!(net.s.pending_upgrade(), None);
}

#[test]
fn commission_rules() {
    let (mut net, _) = Net::new(4, 1_000);
    let v = net.join("v", 20_000, 10_000);
    let upd = |net: &mut Net, bps: u16| {
        let t = net.tx(
            &v,
            TxBody::UpdateValidatorInfo {
                info: info("v"),
                commission_bps: bps,
            },
        );
        let r = net.s.apply_tx(&t, &Address::from_bytes([0xEE; 20]));
        if r.is_err() {
            *net.nonces.get_mut(&Net::addr(&v)).unwrap() -= 1;
        }
        r
    };
    // Même époque que l'inscription : pas de changement.
    assert!(upd(&mut net, 600).is_err());
    net.run_to(EPOCH_BLOCKS);
    assert!(upd(&mut net, 700).is_err()); // +2 points
    assert!(upd(&mut net, 600).is_ok()); // +1 point
    assert!(upd(&mut net, 700).is_err()); // déjà changé aujourd'hui
    assert!(upd(&mut net, 100).is_ok()); // une baisse est toujours permise
    // Au-delà du plafond déclaré (20 %), jamais, même un point à la fois.
    for day in 2..=21u64 {
        net.run_to(day * EPOCH_BLOCKS);
        let current = net
            .s
            .staking()
            .validator(&Net::addr(&v))
            .unwrap()
            .commission_bps;
        let r = upd(&mut net, current + 100);
        assert_eq!(r.is_ok(), current + 100 <= 2_000, "jour {day}");
    }
}

#[test]
fn long_absence_jails_after_the_switch_then_unjail() {
    let phase_end = 10;
    let (mut net, _) = Net::new(4, phase_end);
    let vals: Vec<KeyPair> = (0..5)
        .map(|i| net.join(&format!("v{i}"), 20_000, 10_000))
        .collect();
    net.run_to(phase_end + 2);
    net.absent.insert(vals[0].public_key());
    let start = net.s.height;
    net.run_to(start + ABSENCE_JAIL_BLOCKS + 1);
    let v0 = net.s.staking().validator(&Net::addr(&vals[0])).unwrap();
    assert!(matches!(v0.status, ValidatorStatus::Jailed { .. }));
    let since = match v0.status {
        ValidatorStatus::Jailed { since } => since,
        _ => unreachable!(),
    };
    // Retiré de l'ensemble deux blocs plus tard.
    net.run_to(since + 2);
    assert!(
        !net.s
            .next_validators()
            .keys()
            .contains(&vals[0].public_key())
    );
    // Trop tôt pour revenir.
    let early = net.tx(&vals[0], TxBody::Unjail);
    assert!(
        net.s
            .apply_tx(&early, &Address::from_bytes([0xEE; 20]))
            .is_err()
    );
    *net.nonces.get_mut(&Net::addr(&vals[0])).unwrap() -= 1;
    net.run_to(since + JAIL_MIN_BLOCKS);
    net.absent.clear();
    let back = net.tx(&vals[0], TxBody::Unjail);
    net.step(&[back]).unwrap();
    assert_eq!(
        net.s
            .staking()
            .validator(&Net::addr(&vals[0]))
            .unwrap()
            .status,
        ValidatorStatus::Candidate
    );
}

#[test]
fn never_jail_below_four_active_validators() {
    let phase_end = 10;
    let (mut net, _) = Net::new(4, phase_end);
    let vals: Vec<KeyPair> = (0..4)
        .map(|i| net.join(&format!("v{i}"), 20_000, 10_000))
        .collect();
    net.run_to(phase_end + 2);
    net.absent.insert(vals[0].public_key());
    let start = net.s.height;
    net.run_to(start + ABSENCE_JAIL_BLOCKS + 5);
    assert_eq!(
        net.s
            .staking()
            .validator(&Net::addr(&vals[0]))
            .unwrap()
            .status,
        ValidatorStatus::Candidate
    );
}

#[test]
fn undelegated_stake_is_returned_after_21_days() {
    // Sans validateurs d'amorçage : pas de certificat à fournir, blocs rapides.
    let (mut net, _) = Net::new(0, 1_000_000_000);
    let v = net.join("v", 20_000, 12_000);
    let addr = Net::addr(&v);
    let before = net.s.balance(&addr);
    let und = net.tx(
        &v,
        TxBody::Undelegate {
            validator: v.public_key(),
            amount: 2_000 * UNITS_PER_COIN,
        },
    );
    net.step(&[und]).unwrap();
    let fee_paid = before - net.s.balance(&addr);
    let release = net.s.height + UNBONDING_BLOCKS;
    net.run_to(release - 1);
    assert_eq!(net.s.balance(&addr), before - fee_paid);
    net.step(&[]).unwrap();
    assert_eq!(
        net.s.balance(&addr),
        before - fee_paid + 2_000 * UNITS_PER_COIN
    );
    assert_eq!(
        net.s.staking().validator(&addr).unwrap().self_stake,
        10_000 * UNITS_PER_COIN
    );
}

#[test]
fn double_signing_is_punished_once() {
    let phase_end = 10;
    let (mut net, _) = Net::new(4, phase_end);
    let vals: Vec<KeyPair> = (0..5)
        .map(|i| net.join(&format!("v{i}"), 20_000, 10_000))
        .collect();
    net.run_to(phase_end + 5);
    let h = net.s.height;
    let set = net.s.staking().set_at(h);
    let cheater = &vals[2];
    let idx = set
        .keys()
        .iter()
        .position(|k| *k == cheater.public_key())
        .unwrap() as u16;
    let vote = |hash: Hash| Vote {
        chain_id: CHAIN.into(),
        kind: VoteKind::Prevote,
        height: h,
        round: 0,
        block_hash: Some(hash),
    };
    let ev = Evidence::Votes(
        SignedVote::new(vote([1; 32]), idx, cheater),
        SignedVote::new(vote([2; 32]), idx, cheater),
    );
    let reporter = KeyPair::generate();
    net.s
        .credit_for_tests(&Net::addr(&reporter), UNITS_PER_COIN);
    let supply_before = net.s.supply();
    let rep = net.tx(
        &reporter,
        TxBody::ReportEquivocation {
            evidence: encode(&ev),
        },
    );
    let fee = rep.tx.fee;
    let before = net.s.balance(&Net::addr(&reporter));
    net.step(&[rep]).unwrap();

    let v = net.s.staking().validator(&Net::addr(cheater)).unwrap();
    assert_eq!(v.status, ValidatorStatus::Banned);
    assert_eq!(v.self_stake, 0);
    // Pas d'autre délégant ici : seule la caution propre est confisquée.
    let reward = MIN_VALIDATOR_STAKE / 10;
    assert_eq!(net.s.balance(&Net::addr(&reporter)), before - fee + reward);
    // 90 % fondus : l'offre baisse d'environ 9 000 pièces (la forge du bloc
    // en rajoute quelques-unes).
    let drop = supply_before - net.s.supply();
    assert!(
        drop > MIN_VALIDATOR_STAKE - reward - 20 * UNITS_PER_COIN,
        "{drop}"
    );
    assert!(drop <= MIN_VALIDATOR_STAKE - reward + fee);

    // Une seconde fois : refusé.
    let again = net.tx(
        &reporter,
        TxBody::ReportEquivocation {
            evidence: encode(&ev),
        },
    );
    assert!(matches!(
        net.s.apply_tx(&again, &Address::from_bytes([0xEE; 20])),
        Err(TxError::Malformed(_))
    ));
    // Le tricheur sort de l'ensemble deux blocs plus tard.
    net.run_to(h + 3);
    assert!(
        !net.s
            .next_validators()
            .keys()
            .contains(&cheater.public_key())
    );
}

#[test]
fn registration_rules() {
    let (mut net, boot) = Net::new(4, 1_000);
    let k = KeyPair::generate();
    net.s.credit_for_tests(&Net::addr(&k), UNITS_PER_COIN);
    // Clé de consensus déjà prise par un validateur d'amorçage.
    let dup = net.tx(
        &k,
        TxBody::RegisterValidator {
            key: boot[0].public_key(),
            info: info("x"),
            commission_bps: 0,
            max_commission_bps: 1_000,
        },
    );
    assert!(
        net.s
            .apply_tx(&dup, &Address::from_bytes([0xEE; 20]))
            .is_err()
    );
    *net.nonces.get_mut(&Net::addr(&k)).unwrap() -= 1;
    // Commission au-delà du plafond déclaré.
    let high = net.tx(
        &k,
        TxBody::RegisterValidator {
            key: k.public_key(),
            info: info("x"),
            commission_bps: 1_001,
            max_commission_bps: 1_000,
        },
    );
    assert!(
        net.s
            .apply_tx(&high, &Address::from_bytes([0xEE; 20]))
            .is_err()
    );
}

#[test]
fn delegators_of_a_double_signer_lose_one_percent() {
    let phase_end = 10;
    let (mut net, _) = Net::new(4, phase_end);
    let vals: Vec<KeyPair> = (0..5)
        .map(|i| net.join(&format!("v{i}"), 20_000, 10_000))
        .collect();
    let alice = KeyPair::generate();
    net.s
        .credit_for_tests(&Net::addr(&alice), 2_000 * UNITS_PER_COIN);
    let d = net.tx(
        &alice,
        TxBody::Delegate {
            validator: vals[2].public_key(),
            amount: 1_000 * UNITS_PER_COIN,
        },
    );
    net.step(&[d]).unwrap();
    net.run_to(phase_end + 5);
    let h = net.s.height;
    let set = net.s.staking().set_at(h);
    let idx = set
        .keys()
        .iter()
        .position(|k| *k == vals[2].public_key())
        .unwrap() as u16;
    let vote = |hash: Hash| Vote {
        chain_id: CHAIN.into(),
        kind: VoteKind::Precommit,
        height: h,
        round: 0,
        block_hash: Some(hash),
    };
    let ev = Evidence::Votes(
        SignedVote::new(vote([1; 32]), idx, &vals[2]),
        SignedVote::new(vote([2; 32]), idx, &vals[2]),
    );
    let reporter = KeyPair::generate();
    net.s
        .credit_for_tests(&Net::addr(&reporter), UNITS_PER_COIN);
    let rep = net.tx(
        &reporter,
        TxBody::ReportEquivocation {
            evidence: encode(&ev),
        },
    );
    let fee = rep.tx.fee;
    net.step(&[rep]).unwrap();
    // La délégation d'Alice (99 % restants) est partie en restitution.
    assert_eq!(
        net.s
            .staking()
            .delegation(&Net::addr(&alice), &Net::addr(&vals[2])),
        0
    );
    // Le rapporteur touche 10 % de la caution et du 1 % d'Alice.
    let slashed = MIN_VALIDATOR_STAKE + 10 * UNITS_PER_COIN;
    assert_eq!(
        net.s.balance(&Net::addr(&reporter)),
        UNITS_PER_COIN - fee + slashed / 10
    );
}

#[test]
fn presence_makes_candidates_ready_after_three_epochs() {
    let (mut net, _) = Net::new(4, u64::MAX);
    let always = net.join("toujours", 20_000, 10_000);
    let mostly = net.join("presque", 20_000, 10_000);
    let often = net.join("souvent", 20_000, 10_000);
    let never = net.join("jamais", 20_000, 10_000);
    for k in [&always, &mostly, &often] {
        net.observers.insert(k.public_key());
    }
    let start = net.s.height;
    let end = 4 * EPOCH_BLOCKS;
    while net.s.height < end {
        let h = net.s.height + 1;
        // « presque » manque 2 % des blocs, « souvent » 4 %.
        let rel = h - start;
        let toggle = |k: &KeyPair, on: bool, net: &mut Net| {
            if on {
                net.observers.insert(k.public_key());
            } else {
                net.observers.remove(&k.public_key());
            }
        };
        toggle(&mostly, rel % 50 != 0, &mut net);
        toggle(&often, rel % 25 != 0, &mut net);
        net.step(&[]).unwrap();
    }
    let ready = |k: &KeyPair, net: &Net| {
        net.s
            .staking()
            .validator(&Net::addr(k))
            .unwrap()
            .presence_ready()
    };
    assert!(ready(&always, &net));
    assert!(ready(&mostly, &net));
    assert!(!ready(&often, &net));
    assert!(!ready(&never, &net));
    let v = net.s.staking().validator(&Net::addr(&always)).unwrap();
    assert_eq!(v.presence_history.len(), 3);
}

#[test]
fn invalid_presence_is_refused() {
    let (mut net, boot) = Net::new(4, u64::MAX);
    let a = net.join("a", 20_000, 10_000);
    let b = net.join("b", 20_000, 10_000);
    net.run_to(5);
    let h = net.s.height;
    let parent = net.parent;
    let sign = |k: &KeyPair, height: u64| Presence::sign(k, CHAIN, height, &parent);
    let mut sorted = vec![sign(&a, h), sign(&b, h)];
    sorted.sort_by(|x, y| x.key.cmp(&y.key));
    let reversed: Vec<Presence> = sorted.iter().rev().cloned().collect();
    let cases: Vec<Vec<Presence>> = vec![
        // Non triées.
        reversed,
        // En double.
        vec![sign(&a, h), sign(&a, h)],
        // Validateur d'amorçage : pas un candidat observateur.
        vec![sign(&boot[0], h)],
        // Clé inconnue.
        vec![sign(&KeyPair::generate(), h)],
        // Signature d'une autre hauteur.
        vec![sign(&a, h - 1)],
    ];
    for case in cases {
        let before = net.s.clone();
        net.presence_override = Some(case);
        assert!(matches!(net.step(&[]), Err(BlockError::BadPresence(_))));
        assert_eq!(net.s, before);
    }
    net.presence_override = Some(sorted);
    net.step(&[]).unwrap();
}

/// Fait entrer `n` candidats observateurs (présents à chaque bloc).
fn ready_candidates(net: &mut Net, n: usize) -> Vec<KeyPair> {
    (0..n)
        .map(|i| {
            let k = net.join(&format!("c{i}"), 20_000, 10_000 + i as u64);
            net.observers.insert(k.public_key());
            k
        })
        .collect()
}

fn poa_share_bps(net: &Net, boot: &[KeyPair]) -> u128 {
    let set = net.s.next_validators();
    let poa: u128 = boot
        .iter()
        .filter_map(|k| set.index_of(&k.public_key()))
        .map(|i| u128::from(set.power(i)))
        .sum();
    poa * 10_000 / set.total_power()
}

#[test]
fn switch_is_postponed_without_seven_ready_candidates() {
    use ahiora_state::staking::Transition;
    let epoch = 20;
    let (mut net, boot) = real_net(4, 40, epoch);
    let six = ready_candidates(&mut net, 6);
    // Un septième, inscrit mais jamais présent.
    let _absent = net.join("absent", 20_000, 10_000);
    net.run_to(10 * epoch);
    assert_eq!(net.s.staking().transition(), Transition::Waiting);
    for k in &six {
        assert!(
            net.s
                .staking()
                .validator(&Net::addr(k))
                .unwrap()
                .presence_ready()
        );
    }
    // Toujours l'ensemble d'amorçage seul.
    let keys: BTreeSet<PublicKey> = net.s.next_validators().keys().into_iter().collect();
    let boot_keys: BTreeSet<PublicKey> = boot.iter().map(KeyPair::public_key).collect();
    assert_eq!(keys, boot_keys);
    // Pas d'émission pendant le report : la forge retourne au réservoir.
    let supply = net.s.supply();
    net.run_to(12 * epoch);
    assert_eq!(net.s.supply(), supply);
    assert_eq!(net.s.pending_rewards(), 0);
}

#[test]
fn progressive_transition_reaches_proof_of_stake() {
    use ahiora_state::staking::{TRANSITION_STEPS, Transition};
    let epoch = 20;
    let (mut net, boot) = real_net(4, 40, epoch);
    let stakers = ready_candidates(&mut net, 7);
    // Présence de 3 époques après la phase : bascule au plus tard à 5 × 20.
    let mut h = 0;
    while net.s.staking().transition() == Transition::Waiting {
        net.step(&[]).unwrap();
        h += 1;
        assert!(h < 10 * epoch, "la bascule n'a pas démarré");
    }
    assert_eq!(net.s.staking().transition(), Transition::Step(1));
    net.step(&[]).unwrap();
    net.step(&[]).unwrap();
    // Étape 1 : l'amorçage pèse 29/30 du poids.
    let share = poa_share_bps(&net, &boot);
    assert!((9_600..=9_700).contains(&share), "{share}");
    let mut last_share = share;
    loop {
        let t = net.s.staking().transition();
        let target = net.s.height + epoch;
        net.run_to(target);
        net.run_to(net.s.height + 2);
        if t == Transition::Done {
            break;
        }
        let share = poa_share_bps(&net, &boot);
        assert!(share <= last_share, "la part de l'amorçage doit décroître");
        last_share = share;
        assert!(
            net.s.height < 40 * epoch + 40 * epoch,
            "transition trop longue"
        );
    }
    // Fin : les validateurs à stake seuls.
    let keys: BTreeSet<PublicKey> = net.s.next_validators().keys().into_iter().collect();
    let expected: BTreeSet<PublicKey> = stakers.iter().map(KeyPair::public_key).collect();
    assert_eq!(keys, expected);
    assert_eq!(poa_share_bps(&net, &boot), 0);
    let _ = TRANSITION_STEPS;
}

#[test]
fn transition_waits_while_stakers_are_absent() {
    use ahiora_state::staking::Transition;
    let epoch = 20;
    let (mut net, _boot) = real_net(4, 40, epoch);
    let stakers = ready_candidates(&mut net, 7);
    while net.s.staking().transition() == Transition::Waiting {
        net.step(&[]).unwrap();
    }
    // Trois validateurs à stake sur sept tombent : la chaîne continue
    // (l'amorçage pèse encore l'essentiel), mais l'étape n'avance plus.
    for k in &stakers[..3] {
        net.absent.insert(k.public_key());
    }
    net.run_to(net.s.height + 5 * epoch);
    assert_eq!(net.s.staking().transition(), Transition::Step(1));
    // Ils reviennent : la transition reprend.
    net.absent.clear();
    net.run_to(net.s.height + 3 * epoch);
    assert!(matches!(
        net.s.staking().transition(),
        Transition::Step(k) if k >= 2
    ));
}

#[test]
fn registration_locks_the_minimum_self_stake() {
    let (mut net, _) = Net::new(4, 1_000);
    // 9 000 pièces : pas de quoi engager 10 000.
    let poor = KeyPair::generate();
    net.keys.insert(poor.public_key(), poor.clone());
    net.s
        .credit_for_tests(&Net::addr(&poor), 9_000 * UNITS_PER_COIN);
    let reg = net.tx(
        &poor,
        TxBody::RegisterValidator {
            key: poor.public_key(),
            info: info("pauvre"),
            commission_bps: 500,
            max_commission_bps: 2_000,
        },
    );
    assert!(matches!(
        net.step(&[reg]),
        Err(BlockError::InvalidTx {
            error: TxError::InsufficientBalance,
            ..
        })
    ));
    net.nonce_back(&poor);
    // 20 000 pièces : 10 000 engagées d'office.
    let k = KeyPair::generate();
    net.keys.insert(k.public_key(), k.clone());
    let a = Net::addr(&k);
    net.s.credit_for_tests(&a, 20_000 * UNITS_PER_COIN);
    let reg = net.tx(
        &k,
        TxBody::RegisterValidator {
            key: k.public_key(),
            info: info("v"),
            commission_bps: 500,
            max_commission_bps: 2_000,
        },
    );
    let fee = reg.tx.fee;
    net.step(&[reg]).unwrap();
    assert_eq!(
        net.s.balance(&a),
        20_000 * UNITS_PER_COIN - MIN_VALIDATOR_STAKE - fee
    );
    let v = net.s.staking().validator(&a).unwrap();
    assert_eq!(v.self_stake, MIN_VALIDATOR_STAKE);
    assert_eq!(net.s.staking().delegation(&a, &a), MIN_VALIDATOR_STAKE);
    assert!(net.s.check_invariant());
}

#[test]
fn delegation_minimum_and_per_account_limit() {
    let (mut net, _) = Net::new(4, 1_000);
    let vals: Vec<KeyPair> = (0..=MAX_DELEGATIONS_PER_ACCOUNT)
        .map(|i| net.join(&format!("v{i}"), 20_000, 10_000))
        .collect();
    let alice = KeyPair::generate();
    net.s
        .credit_for_tests(&Net::addr(&alice), 1_000 * UNITS_PER_COIN);
    // Moins d'1 pièce : refusé.
    let dust = net.tx(
        &alice,
        TxBody::Delegate {
            validator: vals[0].public_key(),
            amount: UNITS_PER_COIN / 2,
        },
    );
    assert!(net.step(&[dust]).is_err());
    net.nonce_back(&alice);
    // 32 validateurs différents : accepté ; le 33e : refusé.
    for v in &vals[..MAX_DELEGATIONS_PER_ACCOUNT] {
        let d = net.tx(
            &alice,
            TxBody::Delegate {
                validator: v.public_key(),
                amount: UNITS_PER_COIN,
            },
        );
        net.step(&[d]).unwrap();
    }
    let extra = net.tx(
        &alice,
        TxBody::Delegate {
            validator: vals[MAX_DELEGATIONS_PER_ACCOUNT].public_key(),
            amount: UNITS_PER_COIN,
        },
    );
    assert!(net.step(&[extra]).is_err());
    net.nonce_back(&alice);
    // Ajouter à une délégation existante reste permis.
    let more = net.tx(
        &alice,
        TxBody::Delegate {
            validator: vals[0].public_key(),
            amount: UNITS_PER_COIN,
        },
    );
    net.step(&[more]).unwrap();
    // Un retrait qui laisserait moins d'1 pièce est refusé ; tout retirer, non.
    let partial = net.tx(
        &alice,
        TxBody::Undelegate {
            validator: vals[0].public_key(),
            amount: UNITS_PER_COIN + UNITS_PER_COIN / 2,
        },
    );
    assert!(net.step(&[partial]).is_err());
    net.nonce_back(&alice);
    let all = net.tx(
        &alice,
        TxBody::Undelegate {
            validator: vals[0].public_key(),
            amount: 2 * UNITS_PER_COIN,
        },
    );
    net.step(&[all]).unwrap();
    assert_eq!(net.s.staking().delegators_of(&Net::addr(&vals[0])).len(), 1);
}

#[test]
fn rewards_are_settled_when_the_validator_leaves() {
    let phase_end = 10;
    let (mut net, _) = Net::new(4, phase_end);
    let vals: Vec<KeyPair> = (0..5)
        .map(|i| net.join(&format!("v{i}"), 20_000, 10_000))
        .collect();
    let alice = KeyPair::generate();
    let a = Net::addr(&alice);
    net.s.credit_for_tests(&a, 20_000 * UNITS_PER_COIN);
    let d = net.tx(
        &alice,
        TxBody::Delegate {
            validator: vals[0].public_key(),
            amount: 10_000 * UNITS_PER_COIN,
        },
    );
    net.step(&[d]).unwrap();
    net.run_to(EPOCH_BLOCKS);
    let op = Net::addr(&vals[0]);
    let due = net.s.staking().pending_reward(&a, &op);
    assert!(due > 0);
    let before = net.s.balance(&a);
    // v0 part : la récompense d'Alice lui est versée d'office, sa délégation
    // passe en restitution.
    let leave = net.tx(&vals[0], TxBody::Leave);
    net.step(&[leave]).unwrap();
    assert_eq!(net.s.balance(&a), before + due);
    assert_eq!(net.s.staking().delegation(&a, &op), 0);
    assert!(net.s.staking().delegators_of(&op).is_empty());
    assert!(net.s.check_invariant());
    net.run_to(EPOCH_BLOCKS + 2 + UNBONDING_BLOCKS);
    assert_eq!(net.s.balance(&a), before + due + 10_000 * UNITS_PER_COIN);
}

#[test]
fn snapshot_rebuilds_the_derived_indexes() {
    let (mut net, _) = Net::new(4, 1_000);
    let vals: Vec<KeyPair> = (0..3)
        .map(|i| net.join(&format!("v{i}"), 20_000, 10_000))
        .collect();
    let alice = KeyPair::generate();
    net.s
        .credit_for_tests(&Net::addr(&alice), 100 * UNITS_PER_COIN);
    let d = net.tx(
        &alice,
        TxBody::Delegate {
            validator: vals[1].public_key(),
            amount: 5 * UNITS_PER_COIN,
        },
    );
    net.step(&[d]).unwrap();
    let back: State = ahiora_core::decode_canonical(&encode(&net.s)).unwrap();
    assert_eq!(back, net.s);
    assert_eq!(back.state_root(), net.s.state_root());
    let op = Net::addr(&vals[1]);
    assert_eq!(back.staking().delegators_of(&op).len(), 2);
    assert_eq!(
        back.staking().operator_of(&vals[2].public_key()),
        Some(Net::addr(&vals[2]))
    );
}
