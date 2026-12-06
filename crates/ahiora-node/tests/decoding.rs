#![allow(
    clippy::unwrap_used,
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::cast_possible_truncation
)]

//! Fuzzing rapide, rejoué à chaque modification : des milliers de mutations
//! aléatoires de messages réels (bloc, transaction, part de frappe, état
//! complet) ne font jamais planter le décodage, et seul l'encodage canonique
//! est accepté. Le fuzzing long (cargo-fuzz) tourne chaque nuit.

use ahiora_core::{
    Address, Block, BlockHeader, CommitCertificate, MintShare, Params, Transaction, TxBody,
    UNITS_PER_COIN, encode,
};
use ahiora_crypto::KeyPair;
use ahiora_node::network::{NetMessage, SyncRequest, SyncResponse};
use ahiora_state::State;
use borsh::{BorshDeserialize, BorshSerialize};

/// Générateur pseudo-aléatoire déterministe (xorshift64).
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

fn canonical<T: BorshDeserialize + BorshSerialize>(bytes: &[u8]) {
    if let Ok(v) = borsh::from_slice::<T>(bytes) {
        assert_eq!(
            borsh::to_vec(&v).unwrap(),
            bytes,
            "encodage non canonique accepté"
        );
    }
}

fn check_all(bytes: &[u8]) {
    canonical::<NetMessage>(bytes);
    canonical::<SyncRequest>(bytes);
    canonical::<SyncResponse>(bytes);
    canonical::<Block>(bytes);
    canonical::<CommitCertificate>(bytes);
    canonical::<MintShare>(bytes);
    canonical::<ahiora_core::PresenceVote>(bytes);
    if let Ok(s) = ahiora_core::decode_canonical::<State>(bytes) {
        assert_eq!(borsh::to_vec(&s).unwrap(), bytes);
    }
}

fn mutate(rng: &mut Rng, seed: &[u8]) -> Vec<u8> {
    let mut b = seed.to_vec();
    for _ in 0..=rng.below(4) {
        match rng.below(4) {
            0 if !b.is_empty() => {
                let i = rng.below(b.len());
                b[i] ^= 1 << rng.below(8);
            }
            1 if !b.is_empty() => {
                let i = rng.below(b.len());
                b[i] = rng.next() as u8;
            }
            2 => {
                let i = rng.below(b.len() + 1);
                b.insert(i, rng.next() as u8);
            }
            _ if !b.is_empty() => {
                b.truncate(rng.below(b.len()));
            }
            _ => {}
        }
    }
    b
}

fn seeds() -> Vec<Vec<u8>> {
    let kp = KeyPair::generate();
    let tx = Transaction {
        chain_id: "ahiora-test".into(),
        sender: Address::from_public_key(&kp.public_key()),
        nonce: 1,
        fee: 1_000,
        body: TxBody::Transfer {
            to: Address::from_bytes([1; 20]),
            amount: UNITS_PER_COIN,
            memo: Some(b"facture".to_vec()),
        },
    }
    .sign(&kp, true);
    let share = MintShare {
        chain_id: "ahiora-test".into(),
        beneficiary: Address::from_bytes([2; 20]),
        anchor_height: 7,
        anchor_hash: [3; 32],
        nonce: 42,
    };
    let block = Block {
        header: BlockHeader {
            protocol_version: 1,
            chain_id: "ahiora-test".into(),
            height: 8,
            timestamp: 1_700_000_000_000,
            prev_hash: [4; 32],
            tx_root: [5; 32],
            last_commit_hash: [6; 32],
            state_root: [7; 32],
            validators_hash: [8; 32],
            proposer: 0,
        },
        last_commit: Some(CommitCertificate {
            height: 7,
            round: 0,
            block_hash: [9; 32],
            signatures: vec![(0, kp.sign(b"vote"))],
        }),
        txs: vec![tx.clone()],
        mint_shares: vec![share.clone()],
        presence: vec![ahiora_core::Presence::sign(&kp, "ahiora-test", 7, &[9; 32])],
    };
    let mut state = State::genesis_with_validators(
        "ahiora-test",
        Params::default(),
        1,
        vec![(
            Address::from_public_key(&kp.public_key()),
            kp.public_key(),
            ahiora_core::ValidatorInfo {
                name: "v".into(),
                site: String::new(),
                contact: String::new(),
            },
        )],
    );
    state.credit_for_tests(&Address::from_bytes([1; 20]), UNITS_PER_COIN);
    vec![
        encode(&NetMessage::Txs(vec![tx])),
        encode(&NetMessage::Shares(vec![share])),
        encode(&NetMessage::Presence(ahiora_core::PresenceVote {
            height: 7,
            block_hash: [9; 32],
            presence: ahiora_core::Presence::sign(&kp, "ahiora-test", 7, &[9; 32]),
        })),
        encode(&block),
        encode(&SyncResponse::Blocks(vec![])),
        encode(&state),
    ]
}

/// Un état dont une table est encodée dans le désordre est refusé (cas
/// trouvé par le fuzzing).
#[test]
fn non_canonical_state_is_refused() {
    // Deux comptes de même forme ; on inverse leurs entrées dans l'encodage.
    let mut state = State::genesis("ahiora-test", Params::default());
    let (a, b) = (
        Address::from_bytes([0xA1; 20]),
        Address::from_bytes([0xB2; 20]),
    );
    state.credit_for_tests(&a, UNITS_PER_COIN);
    state.credit_for_tests(&b, UNITS_PER_COIN);
    let mut bytes = encode(&state);
    assert!(ahiora_core::decode_canonical::<State>(&bytes).is_ok());
    let find = |needle: &[u8]| bytes.windows(20).position(|w| w == needle).unwrap();
    let (pa, pb) = (find(&[0xA1; 20]), find(&[0xB2; 20]));
    let len = pb - pa;
    let (first, second) = (bytes[pa..pb].to_vec(), bytes[pb..pb + len].to_vec());
    bytes[pa..pa + len].copy_from_slice(&second);
    bytes[pb..pb + len].copy_from_slice(&first);
    assert!(borsh::from_slice::<State>(&bytes).is_ok());
    assert!(ahiora_core::decode_canonical::<State>(&bytes).is_err());
}

#[test]
fn mutated_messages_never_crash_and_only_canonical_is_accepted() {
    let seeds = seeds();
    for s in &seeds {
        check_all(s);
    }
    let mut rng = Rng(0x5eed_0000_0000_0001);
    for _ in 0..20_000 {
        let seed = &seeds[rng.below(seeds.len())];
        check_all(&mutate(&mut rng, seed));
    }
}
