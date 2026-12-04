//! Racine d'état et encodage d'un état fixe, figés ici. Si ce test échoue,
//! c'est une règle de consensus (racine) ou le format des instantanés
//! (encodage) qui change : nouvelle version de protocole. Valeurs de la
//! version 0.3.0 (comptes, fiches, délégations et restitutions en arbres de
//! Merkle creux).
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
        "ab70281c7595982773ec9886c8694e330af42b21e10f84bd15358f88ef02db0a"
    );
    let bytes = encode(&s);
    assert_eq!(
        hex(&leyomi_crypto::hash_tagged(
            leyomi_crypto::Domain::State,
            &bytes
        )),
        "ab6faf986897ea2e789d8beb8280ef75827b4d7ff43e45a5273a8788be4a29dc"
    );
    let back: State = decode_canonical(&bytes).unwrap();
    assert_eq!(back, s);
    assert_eq!(back.state_root(), s.state_root());
}
