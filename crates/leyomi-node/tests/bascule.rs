#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing
)]

//! Répétition complète, sur 11 nœuds réels : 4 validateurs d'amorçage, une
//! phase de frappe raccourcie (500 blocs), un mineur qui finance 7 nouveaux
//! validateurs, leur inscription avec 10 000 pièces de stake chacun, leur
//! présence comme observateurs, puis la bascule conditionnée et progressive
//! (ADR 0009) sur 30 époques raccourcies à 20 blocs : à la fin, ce sont eux
//! seuls qui valident, et la chaîne n'a jamais cessé d'avancer.
//!
//! Long (quelques minutes) : `cargo test -p leyomi-node --test bascule -- --ignored`.

use leyomi_core::{
    Address, Hash, MintShare, Payment, PublicKey, Transaction, TxBody, UNITS_PER_COIN,
    ValidatorInfo,
};
use leyomi_crypto::{Domain, KeyPair, hash_tagged_parts};
use leyomi_node::genesis_file::{GenesisFile, validator_entry};
use leyomi_node::mempool::seed_for;
use leyomi_node::network::NetMessage;
use leyomi_node::node::{SharedRef, lock};
use leyomi_node::service::{NodeConfig, RunningNode, launch, peer_id};
use leyomi_state::PowHasher;
use leyomi_state::staking::{MIN_VALIDATOR_STAKE, TRANSITION_STEPS, Transition};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const PHASE: u64 = 500;
/// Époques raccourcies : 30 étapes de transition en quelques minutes.
const EPOCH: u64 = 20;
/// Nouveaux validateurs : la bascule en exige au moins 7 prêts.
const FRESH: usize = 7;
const NODES: usize = 4 + FRESH;
const CHAIN: &str = "leyomi-bascule";

struct FakePow;
impl PowHasher for FakePow {
    fn hash(&self, seed: &Hash, input: &[u8]) -> Hash {
        hash_tagged_parts(Domain::MintShare, &[seed, input])
    }
}

fn height(n: &RunningNode) -> u64 {
    lock(&n.shared).chain.height()
}

async fn wait_until(what: &str, limit: Duration, mut ok: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ok() {
        assert!(start.elapsed() < limit, "délai dépassé : {what}");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Signe et soumet une transaction à un nœud (mempool et diffusion).
fn submit(shared: &SharedRef, key: &KeyPair, nonce: u64, body: TxBody) {
    let mut guard = lock(shared);
    let s = &mut *guard;
    let sender = Address::from_public_key(&key.public_key());
    let include_key = s
        .chain
        .state()
        .account(&sender)
        .is_none_or(|a| a.key.is_none())
        && nonce == 1;
    let mut tx = Transaction {
        chain_id: CHAIN.into(),
        sender,
        nonce,
        fee: 0,
        body,
    };
    tx.fee = s
        .chain
        .state()
        .required_fee(&tx.clone().sign(key, include_key))
        * 3;
    let stx = tx.sign(key, include_key);
    s.mempool.add(s.chain.state(), stx.clone()).unwrap();
    s.broadcast(NetMessage::Txs(vec![stx]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "long : répétition complète de la bascule"]
async fn mint_fund_register_and_switch_to_proof_of_stake() {
    let dir = tempfile::tempdir().unwrap();
    let boot: Vec<KeyPair> = (0..4).map(|_| KeyPair::generate()).collect();
    let fresh: Vec<KeyPair> = (0..FRESH).map(|_| KeyPair::generate()).collect();
    let all: Vec<KeyPair> = boot.iter().chain(fresh.iter()).cloned().collect();
    let genesis = GenesisFile {
        chain_id: CHAIN.into(),
        genesis_time_ms: leyomi_node::node::now_ms(),
        mint_difficulty: 1,
        validators: boot
            .iter()
            .enumerate()
            .map(|(i, k)| validator_entry(&k.public_key(), &format!("amorce-{i}")))
            .collect(),
        block_interval_ms: Some(200),
        mint_phase_blocks: Some(PHASE),
        // Blocs d'au moins 200 ms : le temps compté va 400 fois plus vite
        // (au moins 80 s par bloc, environ 380 pièces frappées par bloc).
        issuance_speedup: Some(400),
        epoch_blocks: Some(EPOCH),
    };
    let ports: Vec<u16> = (0..NODES)
        .map(|_| {
            std::net::TcpListener::bind("127.0.0.1:0")
                .unwrap()
                .local_addr()
                .unwrap()
                .port()
        })
        .collect();
    let dirs: Vec<PathBuf> = (0..NODES)
        .map(|i| dir.path().join(format!("d{i}")))
        .collect();
    let addrs: Vec<String> = (0..NODES)
        .map(|i| {
            format!(
                "/ip4/127.0.0.1/tcp/{}/p2p/{}",
                ports[i],
                peer_id(&dirs[i]).unwrap()
            )
        })
        .collect();
    let start = |i: usize| -> RunningNode {
        launch(
            NodeConfig {
                genesis: genesis.clone(),
                data_dir: dirs[i].clone(),
                key: Some(all[i].clone()),
                listen: format!("/ip4/127.0.0.1/tcp/{}", ports[i]).parse().unwrap(),
                peers: addrs
                    .iter()
                    .enumerate()
                    .filter(|(j, _)| *j != i)
                    .map(|(_, a)| a.parse().unwrap())
                    .collect(),
                trusted_block: None,
                api: None,
            },
            Box::new(FakePow),
        )
        .unwrap()
    };
    let mut nodes: Vec<RunningNode> = (0..4).map(start).collect();
    let n0 = nodes[0].shared.clone();

    // Un mineur soumet une part par bloc au nœud 0.
    let miner = KeyPair::generate();
    let miner_addr = Address::from_public_key(&miner.public_key());
    let mining = {
        let shared = n0.clone();
        tokio::spawn(async move {
            let mut last = u64::MAX;
            let mut nonce = 0u64;
            loop {
                {
                    let mut guard = lock(&shared);
                    let s = &mut *guard;
                    let h = s.chain.height();
                    if h != last && h < PHASE {
                        last = h;
                        let tip = s.chain.tip_hash();
                        if seed_for(s.chain.state(), h + 1, &tip).is_some() {
                            nonce += 1;
                            let share = MintShare {
                                chain_id: CHAIN.into(),
                                beneficiary: miner_addr,
                                anchor_height: h,
                                anchor_hash: tip,
                                nonce,
                            };
                            if s.mempool
                                .add_share(s.chain.state(), &tip, share.clone(), &FakePow)
                                .is_ok()
                            {
                                s.broadcast(NetMessage::Shares(vec![share]));
                            }
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
    };

    // Assez de pièces pour 7 validateurs (10 000 pièces chacun, plus les frais).
    let per_validator = MIN_VALIDATOR_STAKE + 10 * UNITS_PER_COIN;
    wait_until("frappe suffisante", Duration::from_secs(300), || {
        lock(&n0).chain.state().balance(&miner_addr)
            >= FRESH as u64 * per_validator + UNITS_PER_COIN
    })
    .await;
    assert!(
        height(&nodes[0]) < PHASE - 30,
        "frappe trop lente pour la répétition"
    );

    // Le mineur finance les 7 futurs validateurs.
    let payments = fresh
        .iter()
        .map(|k| Payment {
            to: Address::from_public_key(&k.public_key()),
            amount: per_validator,
            memo: None,
        })
        .collect();
    submit(&n0, &miner, 1, TxBody::BatchTransfer { payments });
    wait_until("financement inclus", Duration::from_secs(60), || {
        let s = lock(&n0);
        fresh.iter().all(|k| {
            s.chain
                .state()
                .balance(&Address::from_public_key(&k.public_key()))
                == per_validator
        })
    })
    .await;

    // Inscription et stake propre, puis démarrage de leurs nœuds.
    for (i, k) in fresh.iter().enumerate() {
        submit(
            &n0,
            k,
            1,
            TxBody::RegisterValidator {
                key: k.public_key(),
                info: ValidatorInfo {
                    name: format!("nouveau-{i}"),
                    site: "Tahaa".into(),
                    contact: String::new(),
                },
                commission_bps: 500,
                max_commission_bps: 2_000,
            },
        );
        submit(
            &n0,
            k,
            2,
            TxBody::Delegate {
                validator: k.public_key(),
                amount: MIN_VALIDATOR_STAKE,
            },
        );
    }
    for i in 4..NODES {
        nodes.push(start(i));
    }
    wait_until("stake inscrit", Duration::from_secs(60), || {
        let s = lock(&n0);
        fresh.iter().all(|k| {
            let op = Address::from_public_key(&k.public_key());
            s.chain
                .state()
                .staking()
                .validator(&op)
                .is_some_and(|v| v.self_stake == MIN_VALIDATOR_STAKE)
        })
    })
    .await;
    assert!(height(&nodes[0]) < PHASE - 2, "inscription trop tardive");

    // Les nouveaux nœuds signent leur présence comme observateurs, et les
    // proposeurs l'incluent dans les blocs (ADR 0009).
    wait_until("présence comptée", Duration::from_secs(60), || {
        let s = lock(&n0);
        fresh.iter().all(|k| {
            let op = Address::from_public_key(&k.public_key());
            s.chain
                .state()
                .staking()
                .validator(&op)
                .is_some_and(|v| v.presence_signed >= 5)
        })
    })
    .await;
    // Une fois les nœuds lancés, la présence suit : les 7 deviennent prêts
    // (au moins 97 % sur 3 époques closes).
    wait_until("candidats prêts", Duration::from_secs(300), || {
        let s = lock(&n0);
        fresh.iter().all(|k| {
            let op = Address::from_public_key(&k.public_key());
            s.chain
                .state()
                .staking()
                .validator(&op)
                .is_some_and(|v| v.presence_ready())
        })
    })
    .await;
    println!("candidats prêts au bloc {}", height(&nodes[0]));

    // Bascule : elle démarre quand les 7 sont prêts, puis avance d'une étape
    // par époque ; la chaîne avance tout du long.
    wait_until("début de la transition", Duration::from_secs(600), || {
        lock(&n0).chain.state().staking().transition() != Transition::Waiting
    })
    .await;
    println!("transition démarrée au bloc {}", height(&nodes[0]));
    // Panne en pleine transition : 3 des 7 nouveaux validateurs s'arrêtent.
    // La chaîne continue (l'amorçage pèse encore l'essentiel), mais l'étape
    // n'avance plus ; à leur retour, la transition reprend.
    let step_of = |n: &SharedRef| match lock(n).chain.state().staking().transition() {
        Transition::Step(k) => k,
        Transition::Done => TRANSITION_STEPS,
        Transition::Waiting => 0,
    };
    wait_until("étape 3", Duration::from_secs(300), || step_of(&n0) >= 3).await;
    let crashed: Vec<RunningNode> = nodes.drain(4..7).collect();
    for n in &crashed {
        let _ = n.shutdown.send(true);
    }
    let stalled_at = step_of(&n0);
    let h0 = height(&nodes[0]);
    println!("panne de 3 validateurs à l'étape {stalled_at}, bloc {h0}");
    wait_until("4 époques sans eux", Duration::from_secs(300), || {
        height(&nodes[0]) >= h0 + 4 * EPOCH
    })
    .await;
    let after = step_of(&n0);
    println!("étape {after} au bloc {}", height(&nodes[0]));
    assert!(
        after <= stalled_at + 1,
        "la transition ne doit pas avancer sans eux ({stalled_at} → {after})"
    );
    drop(crashed);
    tokio::time::sleep(Duration::from_secs(2)).await;
    for i in 4..7 {
        nodes.push(start(i));
    }
    println!("redémarrage des 3 validateurs");

    wait_until("fin de la transition", Duration::from_secs(900), || {
        nodes
            .iter()
            .all(|n| lock(&n.shared).chain.state().staking().transition() == Transition::Done)
    })
    .await;
    let done_at = height(&nodes[0]);
    println!("transition terminée au bloc {done_at}");
    wait_until("10 blocs de plus", Duration::from_secs(120), || {
        nodes.iter().all(|n| height(n) >= done_at + 10)
    })
    .await;
    let expected: BTreeSet<PublicKey> = fresh.iter().map(KeyPair::public_key).collect();
    for n in &nodes {
        let s = lock(&n.shared);
        let set: BTreeSet<PublicKey> = s.chain.next_validators().keys().into_iter().collect();
        assert_eq!(set, expected, "ensemble inattendu après la bascule");
        // Le dernier bloc a bien été signé par les nouveaux validateurs.
        let h = s.chain.height();
        let commit = s.chain.store().commit(h).unwrap().unwrap();
        assert!(commit.signatures.len() >= 5);
    }
    // Plus de frappe après la bascule.
    assert_eq!(lock(&n0).chain.state().mint().pot(), 0);

    mining.abort();
    for n in nodes {
        let _ = n.shutdown.send(true);
    }
}
