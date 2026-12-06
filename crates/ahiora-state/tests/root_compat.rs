//! Racine d'état et encodage d'un état fixe, figés ici. Si ce test échoue,
//! c'est une règle de consensus (racine) ou le format des instantanés
//! (encodage) qui change : nouvelle version de protocole. Valeurs de la
//! version 0.3.0 (comptes, fiches, délégations et restitutions en arbres de
//! Merkle creux).
#![allow(clippy::unwrap_used, clippy::arithmetic_side_effects)]

use ahiora_core::{Address, Params, UNITS_PER_COIN, decode_canonical, encode};
use ahiora_state::State;

fn fixed_state() -> State {
    let mut s = State::genesis("ahiora-root", Params::default());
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
        "e2e22cfb5af1f0cff8b0560dffc0266adc11e455b7fb894471c6b7fd5e9c70b9"
    );
    let bytes = encode(&s);
    assert_eq!(
        hex(&ahiora_crypto::hash_tagged(
            ahiora_crypto::Domain::State,
            &bytes
        )),
        "72a07ed97d53331e32582bd0caf1a415fc5130aa2a43526ec584ff563180df31"
    );
    let back: State = decode_canonical(&bytes).unwrap();
    assert_eq!(back, s);
    assert_eq!(back.state_root(), s.state_root());
}
