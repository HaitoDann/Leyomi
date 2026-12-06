# Ahiora

Une monnaie, une fonction : envoyer de la valeur, vite et presque gratuitement.

- Aucune prévente, aucune part fondateur : toutes les pièces sont frappées par
  la communauté, puis forgées par les validateurs.
- Consensus BFT de type Tendermint, blocs de 12 secondes, finalité immédiate.
- Plafond de 1 milliard de pièces, émission « melt & forge ».

Ahiora (anciennement Uturoa, nom de code), unité **AHIO**. Les règles du protocole sont dans [`SPEC.md`](SPEC.md).

## État

Pré-alpha. Le dépôt contient pour l'instant :

| Crate | Rôle |
|---|---|
| `ahiora-crypto` | BLAKE3, signatures ed25519 typées, adresses `ahi1…`, arbre de Merkle |
| `ahiora-core` | Types du protocole : transactions, parts de frappe, blocs, votes, constantes d'émission |
| `ahiora-consensus` | Moteur de consensus BFT de type Tendermint |
| `ahiora-state` | Machine d'état : comptes, envois, multisignatures, frais dynamiques, frappe, melt & forge |
| `ahiora-pow` | Preuve de travail RandomX : vérification et minage des parts de frappe |
| `ahiora-node` | Nœud : genèse, stockage, chaîne ; `ahiora-node devnet` crée un réseau local |
| `ahiora-wallet` | Portefeuille de bureau (page locale) : comptes, envois, frappe intégrée, délégation |
| `ahiora-keystore` | Fichiers de clés chiffrés (Argon2 et ChaCha20-Poly1305) |

Rien n'est déployé. Aucune pièce n'existe.

## Essayer en local

```bash
cargo build --release -p ahiora-node
export AHIORA_KEY_PASSWORD=motdepasse
./target/release/ahiora-node devnet --dir net --block-interval-ms 1000
# lancer les 4 commandes « run » affichées, chacune dans un terminal,
# en ajoutant --api 127.0.0.1:8545 à la première
./target/release/ahiora-node new-key --out alice.json
./target/release/ahiora-node mine --api 127.0.0.1:8545 --address ahi1…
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
