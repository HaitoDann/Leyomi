# CLAUDE.md : contexte de travail sur Ahiora

À lire en début de session. Les règles du protocole sont dans `SPEC.md`.

## 1. Règles de travail avec le propriétaire (Haito)

- **Tout en français**, avec un guidage pas à pas et des commandes prêtes à
  copier.
- **Demander confirmation avant de pousser** quoi que ce soit, et avant de
  lancer toute action visible de l'extérieur.
- **Être objectif**, sans complaisance : dire ce qui ne va pas, ce qui est
  risqué, ce qui n'est pas prouvé.
- Ne jamais présenter un résultat non vérifié comme acquis.
- Pour l'instant, on travaille directement sur `main`. Des branches viendront
  plus tard.

## 2. Le projet

Monnaie minimaliste en Rust : une seule fonction, envoyer de la valeur.

- Vision et décisions fondatrices : `VISION.md` et `docs/adr/`.
- Blocs de 12 s. **Toute l'émission est comptée en temps** (horodatage des
  blocs, écart borné à 60 s) : la durée d'un bloc ne change pas le
  calendrier (ADR 0003).
- Phase 1 (365 jours de temps compté) : preuve d'autorité et frappe RandomX
  par parts (`MintShare`), 150 M de pièces au plus, partagées tous les
  50 blocs ; une période sans part rend sa frappe au réservoir.
- Bascule vers la preuve d'enjeu **conditionnée et progressive** (ADR 0009) :
  au moins 7 candidats prêts (présence d'observateur à 97 % sur 3 époques),
  puis 30 étapes d'une époque où le poids de l'amorçage décroît ; une étape
  n'avance que si les validateurs à stake sont présents.
- Phase 2 : preuve d'enjeu avec délégation. Vote **pondéré par le stake**
  (quorum et proposeur en poids, ADR 0005) entre les 21 validateurs les
  mieux classés par stake (10 000 pièces de stake propre au minimum) ;
  commission sous un plafond déclaré à l'inscription (hausse d'1 point par
  jour au plus) ; forge partagée chaque jour ;
  économie « melt & forge » (`forge = min(réservoir × Δt / 50 ans,
  offre × 8 % × Δt / an)`, frais 80 % fondus et 20 % au proposeur).
- Consensus BFT de type **Tendermint**. Ce n'est pas un algorithme maison :
  ne jamais le présenter comme tel.
- Aucune prévente, aucune part fondateur, aucune clé d'administration.

## 3. Arborescence

| Crate | Rôle |
|---|---|
| `ahiora-crypto` | Clés ed25519 typées, adresses `ahi1…`, BLAKE3, Merkle, étiquettes de domaine `ahi/…` |
| `ahiora-core` | Montants et constantes d'émission, comptes et multisignatures, transactions, parts de frappe, blocs, votes, paramètres |
| `ahiora-consensus` | Moteur Tendermint (machine à états pure), garde anti-double signature, preuves d'équivoque |
| `ahiora-state` | Machine d'état : comptes, réserve, envois, multisignatures, frais dynamiques, melt, frappe (parts, partage, difficulté ; RandomX abstrait par `PowHasher`), forge (partagée par `staking`) |
| `ahiora-state::staking` | Validateurs, délégation, présence (certificat du bloc précédent), mise à l'écart, restitution, double signature, récompenses par époque, signal de mise à jour, bascule |
| `ahiora-pow` | RandomX (crate `randomx-rs`, C++ : il faut CMake et un compilateur C++) : vérification en mode léger et minage |
| `ahiora-node` | Nœud : genèse JSON, stockage redb (blocs, certificats, instantanés, garde et verrou de consensus), chaîne, mempool, réseau libp2p **ouvert** (gossip, rattrapage, instantané), boucle de consensus, soumission automatique des preuves d'équivoque, API HTTP et explorateur (`--api`), client de test ; commandes `devnet`, `run`, `info`, `new-key`, `mine`, `send` |
| `ahiora-wallet` | Portefeuille de bureau : page locale sur 127.0.0.1 (jeton aléatoire), phrase de 12 mots chiffrée, comptes dérivés, envoi avec aperçu, mineur RandomX multicœur, délégation |
| `wallet-app/` | Application de bureau Tauri 2 (hors workspace, son propre `Cargo.lock`) : fenêtre autour du serveur de `ahiora-wallet`, navigation limitée à 127.0.0.1, aucune commande Tauri exposée. Installeurs par `.github/workflows/wallet.yml` |
| `ahiora-keystore` | Fichiers de clés chiffrés ; mot de passe par `AHIORA_KEY_PASSWORD` ou fichier |

## 4. Commandes

```bash
cargo fmt --all                                         # toujours avant un commit
cargo clippy -q --workspace --all-targets -- -D warnings
cargo test -q --workspace
cargo deny check                                        # failles et licences
cargo test -q --release -p ahiora-state --test mint -- --ignored   # parcourt toute la phase de frappe
cargo test -q --release -p ahiora-node --test bascule -- --ignored # 11 nœuds : frappe, inscription, transition (~10 min)
cd fuzz && cargo +nightly fuzz run --target x86_64-unknown-linux-gnu net_message -- -max_total_time=60

# Réseau local
export AHIORA_KEY_PASSWORD=pw
ahiora-node devnet --dir net --block-interval-ms 1000   # affiche les 4 commandes run
ahiora-node devnet --dir testnet --chain-id ahiora-testnet-1 --hosts IP1,IP2,IP3,IP4 --names A,B,C,D --base-port 26656   # services systemd
ahiora-node run --genesis net/genesis.json --key net/validator-1.json --data-dir net/d1 --listen /ip4/127.0.0.1/tcp/30333 --peer …
ahiora-node info --genesis net/genesis.json --data-dir net/d1
# avec --api 127.0.0.1:8545 sur un nœud : explorateur sur http://127.0.0.1:8545/
ahiora-node new-key --out alice.json
ahiora-node mine --api 127.0.0.1:8545 --address ahi1…
ahiora-node send --api 127.0.0.1:8545 --key alice.json --to ahi1… --amount 12,5
ahiora-node register-validator --api 127.0.0.1:8545 --key validateur.json --name Nom   # inscription (engage 10 000 pièces)
ahiora-node claim --api 127.0.0.1:8545 --key alice.json   # réclame les récompenses de délégation
ahiora-node load --api 127.0.0.1:8545 --key charge.json --accounts 200 --tps 50 --duration 120   # test de charge
ahiora-wallet                       # portefeuille : ouvre le navigateur (--dir, --port, --no-browser)
cd wallet-app && cargo tauri build  # application de bureau (Linux : libwebkit2gtk-4.1-dev)
```

## 5. Conventions

- **Publication** : le workflow `release.yml` construit les binaires Linux,
  Windows et macOS et les joint à une release GitHub (GitHub, Releases,
  Draft, tag `vX.Y.Z` sur `main`, Publish). La version est dans `Cargo.toml`.
- Guides : `docs/TESTNET-LOCAL.md` (en local), `docs/TESTNET-AMIS.md`
  (testnet ouvert, bascule en ≈ 9 jours, test de charge), `docs/DEPLOYER-PROXMOX.md`
  (remplace VinX sur les mêmes conteneurs et **les mêmes ports** : 26656
  pour le réseau, 127.0.0.1:8545 pour l'API ; service `ahiora`),
  `docs/EXERCICES-DE-PANNE.md`.
- **Lints stricts** : pas d'`unwrap`, pas d'`expect`, pas de `panic`, pas
  d'arithmétique non vérifiée (`checked_*` ou `saturating_*`), pas
  d'indexation directe dans le code de production. Les tests en sont
  dispensés (`clippy.toml`).
- **Changer une règle = nouvelle version de protocole**, gardée par la
  version. On ne touche jamais au plafond ni à la formule de forge.
- Toute nouvelle étiquette de domaine s'ajoute à `Domain` et au test
  `tags_are_short_and_distinct`.

## 6. Points d'attention connus

- Comptes : `Accounts` (`ahiora-state/src/accounts.rs`), table persistante
  `imbl` à copie en O(1) et arbre de Merkle creux (SPEC §9) mis à jour à
  chaque écriture : racine en O(1), écriture en O(log n). Depuis 0.3.0 ;
  les réseaux antérieurs sont incompatibles (nouvelle genèse).
  `tests/root_compat.rs` fige racine et encodage. Mesures : `cargo test -q
  --release -p ahiora-state --test perf -- --ignored --nocapture`.
- Staking (même mécanisme, `smt.rs`) : fiches, délégations et restitutions
  en `SmtMap` ; index dérivés jamais encodés (`keys`, `by_operator`),
  reconstruits au décodage. Récompenses par **index cumulé**
  (`reward_index`, échelle 10¹⁸) : la fin d'époque est en O(validateurs) ;
  une délégation se règle par `settle` (`ClaimRewards`, `Delegate`,
  `Undelegate`, `Leave`, sanction). `owed` (attribué, non réglé) entre dans
  l'invariant. Toute écriture d'une fiche passe par `insert` /
  `update_existing` (jamais de `get_mut`) pour tenir la racine à jour.
- Inscription : engage d'office 10 000 pièces ; délégation ≥ 1 pièce ;
  32 délégations au plus par compte ; présence comptée seulement tant que
  la bascule n'a pas démarré.
- Le vote est pondéré : `ValidatorSet` (clés et poids) dans `ahiora-core`.
  Phase 1 : poids 1 ; phase 2 : stake total en pièces, figé à chaque calcul
  de l'ensemble, plafonné à 15 % du total (poids égaux sous 7 validateurs,
  ADR 0010). Une mise à jour adoptée entre en vigueur 14 jours après.
- `Leave` est définitif : un opérateur parti ne peut pas se réinscrire avec
  la même adresse.
- Pour répéter la bascule sans un an de blocs : `mint_phase_blocks`,
  `issuance_speedup` et `epoch_blocks` dans la genèse (ou
  `devnet --mint-phase-blocks`), **réseaux d'essai seulement**. Les tests
  d'état de la preuve d'enjeu utilisent une bascule immédiate
  (`set_instant_switch_for_tests`) ; la vraie bascule a ses propres tests.
- Un instantané reçu d'un pair est décodé par `decode_canonical` : le
  fuzzing a montré qu'un état aux tables désordonnées était sinon accepté.
- RandomX ne peut pas changer de fil d'exécution : `RandomXHasher` le fait
  tourner dans un fil dédié et lui envoie les calculs par message (pas de
  code `unsafe`).
- Instantané d'un pair : accepté s'il est signé par l'ensemble de validateurs
  qu'on connaît déjà, ou si l'opérateur fournit l'empreinte du bloc
  (`--trusted-block`). Après la bascule, un nouveau nœud a donc besoin d'une
  empreinte de confiance.
- Une part est vérifiée par RandomX à son arrivée ; `CachedPow` mémoïse les
  empreintes, et `Chain` garde l'état résultant du dernier bloc vérifié (clé :
  empreinte du bloc **entier**, jamais de l'en-tête seul).
- `mine`, `send`, `new-key`, `register-validator`, `claim` et `load` restent des
  outils de test en ligne de commande ; le portefeuille est `ahiora-wallet`
  (navigateur) ou `wallet-app` (fenêtre). Le portefeuille joint un nœud en
  `hôte:port` (HTTP) ou `https://…` (ureq, rustls).
- Charge mesurée (devnet local, 4 validateurs sur 4 cœurs, blocs d'1 s) :
  1 000 tx/s incluses sans refus. Pas de latence réseau : plafond optimiste.
- `bascule.rs` dépend du temps réel : il échoue sur une machine saturée
  (vu pendant une compilation parallèle). Le lancer seul.
- Portefeuille : comptes dérivés par `BLAKE3-derive_key("Ahiora portefeuille
  v1 compte ed25519", graine BIP-39 ‖ i)` ; ne jamais changer cette chaîne,
  sinon les mêmes 12 mots ne redonnent plus les mêmes comptes.
- Un nœud vérifie chaque part reçue avec RandomX (environ 25 ms) : un mineur
  sur la même machine que le nœud ralentit les blocs.
- Si RandomX échoue localement, `RandomXHasher` renvoie une empreinte qui ne
  satisfait aucune cible : le nœud refuse la part (risque de blocage, jamais
  d'acceptation à tort).

## 7. Feuille de route

| Lot | Contenu | État |
|---|---|---|
| 0 | Socle : espace de travail, crypto, keystore, CI, `SPEC.md` | fait |
| 1 | `ahiora-core` : blocs, votes, paramètres, transactions de la liste fermée ; moteur de consensus | fait |
| 2 | État : comptes, envoi, multisignatures, frais, melt & forge | fait |
| 3 | Frappe RandomX : `MintShare`, partage par période, difficulté | fait |
| 4 | Preuve d'enjeu : délégation, sélection, plafond de vote, sanctions, bascule | fait |
| 5a | Nœud : genèse, stockage, chaîne, `devnet` | fait |
| 5b | Nœud : réseau libp2p, boucle de consensus, mempool, preuves d'équivoque soumises d'office | fait |
| 5c | Nœud : API, synchronisation par instantané, explorateur, outils de test (`mine`, `send`) | fait |
| 6a | Portefeuille de bureau avec mineur intégré | fait |
| 6b | Portefeuille mobile | à faire |
| 7a | Déploiement Proxmox, exercices de panne (guide et test automatique `faults.rs`) | fait |
| 7b | Fuzzing (nuit et rapide), répétition de la bascule sur 11 nœuds (`bascule.rs` : frappe, 7 candidats, transition progressive) | fait |
