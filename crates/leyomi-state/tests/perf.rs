//! Mesures de coût de l'état selon le nombre de comptes (lancées à la main) :
//! `cargo test -q --release -p leyomi-state --test perf -- --ignored --nocapture`
#![allow(
    clippy::unwrap_used,
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing
)]

use leyomi_core::{
    Address, Params, SignedTransaction, TARGET_BLOCK_MS, Transaction, TxBody, UNITS_PER_COIN,
};
use leyomi_crypto::KeyPair;
use leyomi_state::{BlockInput, PowHasher, State};
use std::time::Instant;

const CHAIN: &str = "leyomi-perf";

struct FakePow;
impl PowHasher for FakePow {
    fn hash(&self, seed: &leyomi_core::Hash, input: &[u8]) -> leyomi_core::Hash {
        leyomi_crypto::hash_tagged_parts(leyomi_crypto::Domain::MintShare, &[seed, input])
    }
}

fn tx(state: &State, kp: &KeyPair, nonce: u64, to: Address) -> SignedTransaction {
    let sender = Address::from_public_key(&kp.public_key());
    let mut t = Transaction {
        chain_id: CHAIN.into(),
        sender,
        nonce,
        fee: 0,
        body: TxBody::Transfer {
            to,
            amount: UNITS_PER_COIN,
            memo: None,
        },
    };
    for _ in 0..3 {
        t.fee = state.required_fee(&t.clone().sign(kp, nonce == 1));
    }
    t.sign(kp, nonce == 1)
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

#[test]
#[ignore]
fn cost_by_account_count() {
    for n in [1_000u64, 100_000, 1_000_000] {
        let mut s = State::genesis(CHAIN, Params::default());
        for i in 0..n {
            let mut b = [0u8; 20];
            b[..8].copy_from_slice(&i.to_be_bytes());
            s.credit_for_tests(&Address::from_bytes(b), 10 * UNITS_PER_COIN);
        }
        let senders: Vec<KeyPair> = (0..100).map(|_| KeyPair::generate()).collect();
        for kp in &senders {
            s.credit_for_tests(
                &Address::from_public_key(&kp.public_key()),
                1000 * UNITS_PER_COIN,
            );
        }
        let to = Address::from_bytes([7; 20]);

        let t = Instant::now();
        let _c = s.clone();
        let clone = ms(t);

        let t = Instant::now();
        let _r = s.state_root();
        let root = ms(t);

        let one = tx(&s, &senders[0], 1, to);
        let t = Instant::now();
        let mut probe = s.clone();
        probe.apply_tx(&one, &to).unwrap();
        let mempool = ms(t);

        let txs: Vec<_> = senders.iter().map(|kp| tx(&s, kp, 1, to)).collect();
        let t = Instant::now();
        let mut next = s.clone();
        next.apply_block(
            &BlockInput {
                height: 1,
                parent_hash: [1; 32],
                txs: &txs,
                shares: &[],
                proposer: &to,
                last_commit: None,
                block_bytes: 10_000,
                timestamp_ms: TARGET_BLOCK_MS,
                presence: &[],
            },
            &FakePow,
        )
        .unwrap();
        let _ = next.state_root();
        let block = ms(t);
        println!(
            "{n:>9} comptes : copie {clone:8.2} ms | racine {root:8.2} ms | 1 tx mempool {mempool:8.2} ms | bloc de 100 tx + racine {block:8.2} ms"
        );
    }
}

fn signed(state: &State, kp: &KeyPair, nonce: u64, body: TxBody) -> SignedTransaction {
    let mut t = Transaction {
        chain_id: CHAIN.into(),
        sender: Address::from_public_key(&kp.public_key()),
        nonce,
        fee: 0,
        body,
    };
    for _ in 0..3 {
        t.fee = state.required_fee(&t.clone().sign(kp, nonce == 1)) * 2;
    }
    t.sign(kp, nonce == 1)
}

#[test]
#[ignore]
fn staking_cost_by_delegator_count() {
    let proposer = Address::from_bytes([7; 20]);
    let mut s = State::genesis(CHAIN, Params::default());
    let vals: Vec<KeyPair> = (0..21).map(|_| KeyPair::generate()).collect();
    for (i, kp) in vals.iter().enumerate() {
        s.credit_for_tests(
            &Address::from_public_key(&kp.public_key()),
            20_000 * UNITS_PER_COIN,
        );
        let reg = signed(
            &s,
            kp,
            1,
            TxBody::RegisterValidator {
                key: kp.public_key(),
                info: leyomi_core::ValidatorInfo {
                    name: format!("v{i}"),
                    site: String::new(),
                    contact: String::new(),
                },
                commission_bps: 500,
                max_commission_bps: 2_000,
            },
        );
        s.apply_tx(&reg, &proposer).unwrap();
    }
    let mut done = 0u64;
    for target in [1_000u64, 10_000, 100_000] {
        while done < target {
            let kp = KeyPair::generate();
            s.credit_for_tests(
                &Address::from_public_key(&kp.public_key()),
                10 * UNITS_PER_COIN,
            );
            let d = signed(
                &s,
                &kp,
                1,
                TxBody::Delegate {
                    validator: vals[(done % 21) as usize].public_key(),
                    amount: UNITS_PER_COIN,
                },
            );
            s.apply_tx(&d, &proposer).unwrap();
            done += 1;
        }
        let t = Instant::now();
        let _c = s.clone();
        let clone = ms(t);
        let t = Instant::now();
        let _r = s.state_root();
        let root = ms(t);
        let kp = KeyPair::generate();
        s.credit_for_tests(
            &Address::from_public_key(&kp.public_key()),
            10 * UNITS_PER_COIN,
        );
        let d = signed(
            &s,
            &kp,
            1,
            TxBody::Delegate {
                validator: vals[3].public_key(),
                amount: UNITS_PER_COIN,
            },
        );
        let t = Instant::now();
        let mut probe = s.clone();
        probe.apply_tx(&d, &proposer).unwrap();
        let _ = probe.state_root();
        let one = ms(t);
        println!(
            "{target:>7} délégants : copie {clone:7.2} ms | racine {root:7.2} ms | 1 délégation + racine {one:7.2} ms"
        );
    }
}
