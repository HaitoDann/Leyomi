//! Racine d'état et encodage d'un état fixe, figés ici. Si ce test échoue,
//! c'est une règle de consensus (racine) ou le format des instantanés
//! (encodage) qui change. Encodage inchangé depuis la `BTreeMap` ; racine
//! des comptes en arbre de Merkle creux depuis la version 0.3.0.
#![allow(clippy::unwrap_used, clippy::arithmetic_side_effects)]

use leyomi_core::{Address, Params, UNITS_PER_COIN, decode_canonical, encode};
use leyomi_state::State;

fn fixed_state() -> State {
    let mut s = State::genesis("leyomi-root", Params::default());
    for i in 0u64..257 {
        let mut b = [0u8; 20];
        b[..8].copy_from_slice(&(i.wrapping_mul(0x9E37_79B9_7F4A_7C15)).to_be_bytes());
        s.credit_for_tests(&Address::from_bytes(b), (i + 1) * UNITS_PER_COIN);
    }
    s
}

fn hex(h: &[u8]) -> String {
    h.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn state_root_and_encoding_are_unchanged() {
    let s = fixed_state();
    assert_eq!(
        hex(&s.state_root()),
        "806069fc3672958d0833a404c17988d1f52c4b995da60a7782a98ca70fad1fe4"
    );
    let bytes = encode(&s);
    assert_eq!(
        hex(&leyomi_crypto::hash_tagged(
            leyomi_crypto::Domain::State,
            &bytes
        )),
        "cdd9889b746bfe83ec5906e0852a9d3fa7b848cdf2ff84f3fe75e8a468fa5001"
    );
    let back: State = decode_canonical(&bytes).unwrap();
    assert_eq!(back, s);
    assert_eq!(back.state_root(), s.state_root());
}
