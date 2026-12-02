# Leyomi

Une monnaie, une fonction : envoyer de la valeur, vite et presque gratuitement.

- Aucune prévente, aucune part fondateur : toutes les pièces sont frappées par
  la communauté, puis forgées par les validateurs.
- Consensus BFT de type Tendermint, blocs de 12 secondes, finalité immédiate.
- Plafond de 1 milliard de pièces, émission « melt & forge ».

Leyomi (anciennement Uturoa, nom de code), unité **LEYO**. Les règles du protocole sont dans [`SPEC.md`](SPEC.md).

## État

Pré-alpha. Le dépôt contient pour l'instant :

| Crate | Rôle |
|---|---|
| `leyomi-crypto` | BLAKE3, signatures ed25519 typées, adresses `ley1…`, arbre de Merkle |
| `leyomi-core` | Types du protocole : transactions, parts de frappe, blocs, votes, constantes d'émission |
| `leyomi-consensus` | Moteur de consensus BFT de type Tendermint |
| `leyomi-state` | Machine d'état : comptes, envois, multisignatures, frais dynamiques, frappe, melt & forge |
| `leyomi-pow` | Preuve de travail RandomX : vérification et minage des parts de frappe |
| `leyomi-node` | Nœud : genèse, stockage, chaîne ; `leyomi-node devnet` crée un réseau local |
| `leyomi-wallet` | Portefeuille de bureau (page locale) : comptes, envois, frappe intégrée, délégation |
| `leyomi-keystore` | Fichiers de clés chiffrés (Argon2 et ChaCha20-Poly1305) |

Rien n'est déployé. Aucune pièce n'existe.

## Essayer en local

```bash
cargo build --release -p leyomi-node
export LEYOMI_KEY_PASSWORD=motdepasse
./target/release/leyomi-node devnet --dir net --block-interval-ms 1000
# lancer les 4 commandes « run » affichées, chacune dans un terminal,
# en ajoutant --api 127.0.0.1:8545 à la première
./target/release/leyomi-node new-key --out alice.json
./target/release/leyomi-node mine --api 127.0.0.1:8545 --address ley1…
```

L'explorateur est sur http://127.0.0.1:8545/. Guide complet, y compris sur
plusieurs machines : [`docs/TESTNET-LOCAL.md`](docs/TESTNET-LOCAL.md).

## Compiler et tester

Il faut Rust, CMake et un compilateur C++ (pour RandomX).

```bash
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## Licence

Apache-2.0. Voir [`LICENSE`](LICENSE).
