#![allow(
    clippy::unwrap_used,
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing
)]

//! Chaîne locale : construction, vérification, stockage et redémarrage.

use leyomi_core::{
    Address, Block, CommitCertificate, Hash, MIN_RESERVE, MintShare, Transaction, TxBody,
    UNITS_PER_COIN, Vote, VoteKind,
};
use leyomi_crypto::{Domain, KeyPair, hash_tagged_parts};
use leyomi_node::chain::Chain;
use leyomi_node::genesis_file::{GenesisFile, validator_entry};
use leyomi_state::{PowHasher, meets_target};

/// Preuve de travail factice, pour des tests rapides.
struct FakePow;
impl PowHasher for FakePow {
    fn hash(&self, seed: &Hash, input: &[u8]) -> Hash {
        hash_tagged_parts(Domain::MintShare, &[seed, input])
    }
}

fn setup(n: usize) -> (GenesisFile, Vec<KeyPair>) {
    let kps: Vec<KeyPair> = (0..n).map(|_| KeyPair::generate()).collect();
    let genesis = GenesisFile {
        chain_id: "leyomi-test".into(),
        genesis_time_ms: 1_000,
        mint_difficulty: 1,
        validators: kps
            .iter()
            .enumerate()
            .map(|(i, k)| validator_entry(&k.public_key(), &format!("v{i}")))
            .collect(),
        block_interval_ms: None,
        mint_phase_blocks: None,
        issuance_speedup: None,
        epoch_blocks: None,
    };
    (genesis, kps)
}

/// Certificat signé par tous les validateurs du prochain bloc.
fn certify(chain: &Chain, block: &Block, kps: &[KeyPair]) -> CommitCertificate {
    let vote = Vote {
        chain_id: "leyomi-test".into(),
        kind: VoteKind::Precommit,
        height: block.header.height,
        round: 0,
        block_hash: Some(block.hash()),
    };
    let set = chain.next_validators();
    let signatures = set
        .keys()
        .iter()
        .enumerate()
        .map(|(i, key)| {
            let kp = kps.iter().find(|k| k.public_key() == *key).unwrap();
            (i as u16, vote.sign(kp))
        })
        .collect();
    CommitCertificate {
        height: block.header.height,
        round: 0,
        block_hash: block.hash(),
        signatures,
    }
}

fn advance(chain: &mut Chain, kps: &[KeyPair], blocks: u64, miner: Address) {
    for _ in 0..blocks {
        let h = chain.height() + 1;
        // Une part de frappe par bloc, ancrée sur le bloc précédent.
        let shares = if h >= 2 {
            let mut share = MintShare {
                chain_id: "leyomi-test".into(),
                beneficiary: miner,
                anchor_height: h - 1,
                anchor_hash: chain.tip_hash(),
                nonce: 0,
            };
            let seed = chain.state().mint().seed_for(h).unwrap();
            while !meets_target(&FakePow.hash(&seed, &share.pow_input()), 1) {
                share.nonce += 1;
            }
            vec![share]
        } else {
            vec![]
        };
        let block = chain
            .build_block(0, vec![], shares, vec![], 1_000 + h * 12_000)
            .unwrap();
        let commit = certify(chain, &block, kps);
        chain.commit_block(block, commit).unwrap();
    }
}

#[test]
fn blocks_are_built_verified_committed_and_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (genesis, kps) = setup(4);
    let miner = Address::from_bytes([7; 20]);
    let root = {
        let mut chain = Chain::open(dir.path(), &genesis, Box::new(FakePow)).unwrap();
        advance(&mut chain, &kps, 120, miner);
        assert_eq!(chain.height(), 120);
        // Deux périodes de frappe partagées au mineur.
        assert!(chain.state().balance(&miner) > 0);
        chain.state().state_root()
    };
    // Redémarrage sans instantané : tout est rejoué depuis la genèse.
    let chain = Chain::open(dir.path(), &genesis, Box::new(FakePow)).unwrap();
    assert_eq!(chain.height(), 120);
    assert_eq!(chain.state().state_root(), root);
}

#[test]
fn restart_from_a_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let (genesis, kps) = setup(4);
    let miner = Address::from_bytes([7; 20]);
    let root = {
        let mut chain = Chain::open(dir.path(), &genesis, Box::new(FakePow)).unwrap();
        chain.set_snapshot_interval(25);
        advance(&mut chain, &kps, 60, miner);
        chain.state().state_root()
    };
    let chain = Chain::open(dir.path(), &genesis, Box::new(FakePow)).unwrap();
    assert!(chain.store().latest_snapshot().unwrap().unwrap().height == 50);
    assert_eq!(chain.height(), 60);
    assert_eq!(chain.state().state_root(), root);
}

#[test]
fn tampered_blocks_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let (genesis, kps) = setup(4);
    let mut chain = Chain::open(dir.path(), &genesis, Box::new(FakePow)).unwrap();
    advance(&mut chain, &kps, 3, Address::from_bytes([7; 20]));
    let good = chain
        .build_block(0, vec![], vec![], vec![], 100_000)
        .unwrap();

    let mut bad_root = good.clone();
    bad_root.header.state_root = [9; 32];
    assert!(chain.verify(&bad_root, u64::MAX).is_err());

    let mut bad_prev = good.clone();
    bad_prev.header.prev_hash = [9; 32];
    assert!(chain.verify(&bad_prev, u64::MAX).is_err());

    let mut no_commit = good.clone();
    no_commit.last_commit = None;
    no_commit.header.last_commit_hash = no_commit.compute_last_commit_hash();
    assert!(chain.verify(&no_commit, u64::MAX).is_err());

    // Transaction ajoutée sans mettre à jour la racine.
    let kp = KeyPair::generate();
    let mut extra = good.clone();
    extra.txs.push(
        Transaction {
            chain_id: "leyomi-test".into(),
            sender: Address::from_public_key(&kp.public_key()),
            nonce: 1,
            fee: UNITS_PER_COIN,
            body: TxBody::Transfer {
                to: Address::from_bytes([1; 20]),
                amount: MIN_RESERVE,
                memo: None,
            },
        }
        .sign(&kp, true),
    );
    assert!(chain.verify(&extra, u64::MAX).is_err());

    // Horodatage trop loin dans le futur.
    assert!(chain.verify(&good, 1_000).is_err());
    // Le bon bloc passe, mais pas avec un certificat sans quorum.
    assert!(chain.verify(&good, u64::MAX).is_ok());
    let mut weak = certify(&chain, &good, &kps);
    weak.signatures.truncate(2);
    assert!(chain.commit_block(good, weak).is_err());
}

#[test]
fn snapshot_is_installed_by_a_fresh_node_and_tampering_is_refused() {
    let (genesis, kps) = setup(4);
    let miner = Address::from_bytes([7; 20]);
    let src = tempfile::tempdir().unwrap();
    let mut a = Chain::open(src.path(), &genesis, Box::new(FakePow)).unwrap();
    a.set_snapshot_interval(30);
    advance(&mut a, &kps, 65, miner);
    let (block, commit, bytes) = a.snapshot().unwrap().unwrap();
    assert_eq!(block.header.height, 60);

    // État falsifié : refusé (la racine ne correspond plus).
    let dst = tempfile::tempdir().unwrap();
    let mut b = Chain::open(dst.path(), &genesis, Box::new(FakePow)).unwrap();
    let mut forged: leyomi_state::State = leyomi_core::decode(&bytes).unwrap();
    forged.credit_for_tests(&Address::from_bytes([66; 20]), UNITS_PER_COIN);
    let forged = leyomi_core::encode(&forged);
    assert!(
        b.install_snapshot(block.clone(), commit.clone(), &forged, None)
            .is_err()
    );
    // Certificat sans quorum : refusé.
    let mut weak = commit.clone();
    weak.signatures.truncate(2);
    assert!(
        b.install_snapshot(block.clone(), weak, &bytes, None)
            .is_err()
    );
    // Le vrai instantané : installé, puis la chaîne repart de là.
    b.install_snapshot(block, commit, &bytes, None).unwrap();
    assert_eq!(b.height(), 60);
    for h in 61..=65 {
        let blk = a.store().block(h).unwrap().unwrap();
        let c = a.store().commit(h).unwrap().unwrap();
        b.commit_block(blk, c).unwrap();
    }
    assert_eq!(b.state().state_root(), a.state().state_root());
    // Et après redémarrage.
    drop(b);
    let b = Chain::open(dst.path(), &genesis, Box::new(FakePow)).unwrap();
    assert_eq!(b.height(), 65);
}

/// Un précommit arrivé après la décision complète le certificat stocké, qui
/// part dans le bloc suivant ; un précommit invalide ou en double est ignoré.
#[test]
fn late_precommits_complete_the_stored_certificate() {
    use leyomi_consensus::SignedVote;
    let dir = tempfile::tempdir().unwrap();
    let (genesis, kps) = setup(4);
    let mut chain = Chain::open(dir.path(), &genesis, Box::new(FakePow)).unwrap();
    advance(&mut chain, &kps, 2, Address::from_bytes([7; 20]));
    let block = chain
        .build_block(0, vec![], vec![], vec![], 1_000 + 3 * 12_000)
        .unwrap();
    let mut cert = certify(&chain, &block, &kps);
    let late = cert.signatures.remove(1);
    chain.commit_block(block.clone(), cert).unwrap();
    let h = chain.height();
    let vote = Vote {
        chain_id: "leyomi-test".into(),
        kind: VoteKind::Precommit,
        height: h,
        round: 0,
        block_hash: Some(block.hash()),
    };
    let set = chain.state().staking().set_at(h);
    let kp_of = |i: u16| {
        let key = set.key(i).unwrap();
        kps.iter().find(|k| k.public_key() == *key).unwrap()
    };
    // Autre bloc, autre round, mauvaise clé : ignorés.
    let mut other = vote.clone();
    other.block_hash = Some([1; 32]);
    assert!(
        !chain
            .add_late_precommit(&SignedVote::new(other, late.0, kp_of(late.0)))
            .unwrap()
    );
    let mut round = vote.clone();
    round.round = 1;
    assert!(
        !chain
            .add_late_precommit(&SignedVote::new(round, late.0, kp_of(late.0)))
            .unwrap()
    );
    let wrong = SignedVote::new(vote.clone(), late.0, &KeyPair::generate());
    assert!(!chain.add_late_precommit(&wrong).unwrap());
    // Le bon : ajouté, à sa place ; une seconde fois : ignoré.
    let good = SignedVote::new(vote, late.0, kp_of(late.0));
    assert!(chain.add_late_precommit(&good).unwrap());
    assert!(!chain.add_late_precommit(&good).unwrap());
    let stored = chain.store().commit(h).unwrap().unwrap();
    assert_eq!(stored.signatures.len(), 4);
    let indices: Vec<u16> = stored.signatures.iter().map(|(i, _)| *i).collect();
    assert_eq!(indices, [0, 1, 2, 3]);
    // Le bloc suivant porte le certificat complet et reste valide.
    let next = chain
        .build_block(0, vec![], vec![], vec![], 1_000 + 4 * 12_000)
        .unwrap();
    assert_eq!(next.last_commit.as_ref().unwrap().signatures.len(), 4);
    assert!(chain.verify(&next, u64::MAX).is_ok());
}

/// L'historique par adresse : la frappe partagée en fin de période, puis un
/// envoi vu des deux côtés ; la somme des effets égale le solde.
#[test]
fn history_records_mint_and_transfers() {
    use leyomi_node::history::HistoryKind;
    let dir = tempfile::tempdir().unwrap();
    let (genesis, kps) = setup(4);
    let mut chain = Chain::open(dir.path(), &genesis, Box::new(FakePow)).unwrap();
    let miner_kp = KeyPair::generate();
    let miner = Address::from_public_key(&miner_kp.public_key());
    advance(&mut chain, &kps, 50, miner);
    let lines = chain.store().history(&miner, u64::MAX, 10).unwrap();
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].kind, HistoryKind::Mint);
    assert_eq!(lines[0].height, 50);
    assert_eq!(lines[0].amount, chain.state().balance(&miner));

    let bob = Address::from_bytes([0xB0; 20]);
    let mut tx = Transaction {
        chain_id: "leyomi-test".into(),
        sender: miner,
        nonce: 1,
        fee: 0,
        body: TxBody::Transfer {
            to: bob,
            amount: 3 * UNITS_PER_COIN,
            memo: Some(b"merci".to_vec()),
        },
    };
    tx.fee = chain
        .state()
        .required_fee(&tx.clone().sign(&miner_kp, true))
        * 2;
    let stx = tx.sign(&miner_kp, true);
    let h = chain.height() + 1;
    let block = chain
        .build_block(0, vec![stx], vec![], vec![], 1_000 + h * 12_000)
        .unwrap();
    let commit = certify(&chain, &block, &kps);
    chain.commit_block(block, commit).unwrap();

    let sent = chain.store().history(&miner, u64::MAX, 10).unwrap();
    assert_eq!(sent[0].kind, HistoryKind::Sent);
    assert_eq!(sent[0].counterparty, Some(bob));
    assert_eq!(sent[0].memo.as_deref(), Some(&b"merci"[..]));
    let total: i128 = sent.iter().map(|l| l.delta()).sum();
    assert_eq!(total, i128::from(chain.state().balance(&miner)));
    let got = chain.store().history(&bob, u64::MAX, 10).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].kind, HistoryKind::Received);
    assert_eq!(got[0].amount, 3 * UNITS_PER_COIN);
    // Pagination : rien avant le bloc de l'envoi pour Bob.
    assert!(
        chain
            .store()
            .history(&bob, got[0].height, 10)
            .unwrap()
            .is_empty()
    ); // Index des transactions : l'envoi est retrouvé à sa hauteur.
    let txid = got[0].txid.unwrap();
    assert_eq!(chain.store().tx_height(&txid).unwrap(), Some(got[0].height));
    assert_eq!(chain.store().tx_height(&[7u8; 32]).unwrap(), None);
}
