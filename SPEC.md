# Spécification de Ahiora (version 0.1, brouillon)

Ahiora (anciennement Uturoa, nom de code). Unité : le **AHIO**.

Ce document fixe les règles du protocole. Tant qu'une règle est marquée
**à trancher**, elle n'est pas définitive.

## 1. Principe

Une monnaie, une fonction : envoyer de la valeur, vite et presque gratuitement.

- Pas de jetons, de contrats, de noms ni de séquestres.
- Aucune prévente, aucune part fondateur. La genèse contient zéro unité.
- Toute unité naît soit par la **frappe** (phase 1), soit par la **forge**
  (phase 2).
- Plafond absolu : 1 000 000 000 pièces.

## 2. Primitives cryptographiques

| Élément | Choix |
|---|---|
| Hachage | BLAKE3-256 |
| Signature | ed25519, clé publique typée (octet d'algorithme puis clé) |
| Adresse | 20 octets : `H("ahi/address" ‖ clé typée)[0..20]` |
| Affichage | Bech32m, préfixe `ahi`, donc `ahi1…`. Casse mixte refusée |
| Séparation de domaines | Tout hachage et tout message signé est préfixé par `longueur ‖ étiquette`, étiquettes en `ahi/…` |

Étiquettes en vigueur : `ahi/address`, `ahi/state`, `ahi/tx`, `ahi/txid`,
`ahi/block`, `ahi/vote`, `ahi/proposal`, `ahi/merkle/leaf`,
`ahi/merkle/node`, `ahi/merkle/empty`, `ahi/smt/leaf`, `ahi/smt/node`,
`ahi/validators`, `ahi/tx/approval`, `ahi/table/key`, `ahi/mint` (parts de
frappe), `ahi/commit` (certificat du bloc précédent).

## 3. Unités

- 1 pièce = 10^9 unités (9 décimales).
- `PLAFOND` = 10^9 pièces = 10^18 unités (tient dans un `u64`, marge d'environ
  18 fois). Les calculs au prorata se font en 128 bits.
- **Réserve minimale** : 0,01 pièce. Un compte neuf doit recevoir au moins la
  réserve ; le solde d'un compte est soit nul, soit au moins égal à la
  réserve. Un compte n'est jamais supprimé, même à zéro : son nonce est
  conservé, ce qui empêche de rejouer ses anciennes transactions.
- Toute arithmétique sur les montants est vérifiée (`checked_*`). Un
  dépassement est une erreur, jamais un bouclage.

## 4. Consensus

- BFT de type Tendermint, finalité immédiate, `n = 3f + 1`.
- Bloc visé : 12 secondes, soit 2 628 000 blocs par an (365 jours).
- **Toute l'émission est comptée en blocs.** Changer la durée d'un bloc exige
  une version de protocole qui ajuste en même temps la durée de la frappe, la
  frappe par bloc et le diviseur de forge, sinon le calendrier d'émission
  change.
- Chaque bloc porte le certificat du bloc précédent (`last_commit`), avec
  toutes les signatures reçues : un nœud continue d'ajouter au certificat
  stocké les précommits valides arrivés après la décision, jusqu'à la
  construction du bloc suivant (comme Tendermint). Il sert à mesurer la présence des validateurs.
  Son empreinte `H("ahi/commit" ‖ certificat)` est dans l'en-tête
  (`last_commit_hash`, zéros au premier bloc).
- Contenu d'un bloc : l'en-tête, `last_commit`, les transactions, les parts
  de frappe, puis les signatures de présence. `tx_root` est la racine de
  Merkle des identifiants des transactions, puis des parts, puis des
  présences (`H("ahi/presence" ‖ présence)`), dans l'ordre du bloc.

### 4.1 Vote pondéré par le stake (ADR 0005)

Chaque validateur actif a un **poids de vote** :

- phase 1 : 1 pour chaque validateur d'amorçage ;
- phase 2 : son stake total (propre et délégué) en pièces entières, au moins
  1. Le poids est figé quand l'ensemble est calculé (à chaque fin d'époque,
  ou plus tôt si un validateur sort de l'ensemble).
- **plafond** (ADR 0010) : aucun poids ne dépasse 15 % du total après
  plafonnement (les plus gros reçoivent tous le même poids
  `x = 15 × reste / (100 − 15·k)`) ; avec moins de 7 validateurs, poids
  égaux. Les récompenses restent au prorata du stake réel.

Règles du moteur, toutes comptées **en poids** :

- **quorum** : strictement plus des 2/3 du poids total ;
- **saut de round** (règle L55) : strictement plus d'un tiers du poids ;
- **proposeur** du round `r` à la hauteur `h` : on tire
  `x = ((h + r) × φ mod 2⁶⁴) × poids total / 2⁶⁴`, avec
  `φ = 0x9E3779B97F4A7C15`, et on prend le validateur dont l'intervalle de
  poids cumulé contient `x`. La suite est équirépartie : chacun propose en
  proportion de son poids, sans état ni aléa manipulable.

L'ensemble engagé dans l'en-tête (`validators_hash`) contient les clés **et**
les poids. Un certificat est valide si ses signataires distincts pèsent
strictement plus des 2/3 du poids de l'ensemble de sa hauteur.

Grâce au plafond, la panne de deux validateurs au plafond (30 %) laisse le
quorum atteignable.

Tout changement d'ensemble décidé au bloc `h` prend effet au bloc `h + 2`.

### 4.2 Phase 1 : preuve d'autorité

- 4 à 7 validateurs d'amorçage, fixés dans la genèse.
- Ils ne reçoivent aucune unité en plus de la frappe accessible à tous.
- Pas de mise à l'écart pour absence pendant la phase 1.
- Inscriptions et délégations sont déjà possibles, pour préparer la bascule.

### 4.3 Bascule

**Présence des candidats** (ADR 0009) : chaque candidat inscrit hors
amorçage signe chaque bloc validé `h` comme observateur :
`"ahi/presence" ‖ borsh((chaîne, h, empreinte))`. Le proposeur du bloc
`h + 1` inclut ces signatures (au plus 256, triées par clé, sans doublon,
toutes de candidats et valides, sinon le bloc est refusé). Elles ne comptent
pas dans le quorum. L'état compte, par candidat et par époque, les blocs
signés et attendus ; un candidat est **prêt** s'il a signé au moins 97 % des
blocs des 3 dernières époques closes.

**Bascule conditionnée** : la frappe s'arrête à la fin de la phase 1 quoi
qu'il arrive. Ensuite, à chaque fin d'époque, la bascule **démarre** si au
moins **7 candidats** hors amorçage sont prêts (stake propre d'au moins
10 000 pièces et présence prête). Sinon, l'ensemble d'amorçage continue seul
et la condition est revérifiée à l'époque suivante. Pendant ce report, la
forge n'est versée à personne (les validateurs d'amorçage n'ont pas de stake)
et retourne au réservoir. Si 7 candidats n'arrivent jamais, la chaîne reste
en preuve d'autorité, sans émission.

**Transition progressive** (30 étapes, une par époque au plus) :

- étape `k` (1 à 29) : l'ensemble est l'union des validateurs d'amorçage et
  des validateurs à stake retenus (§4.4). Le poids total de l'amorçage vaut
  `S × (30 − k) / k`, `S` étant le poids des validateurs à stake (plafonné,
  §4.1), partagé à parts égales : l'amorçage pèse donc `(30 − k) / 30` du
  total ;
- à chaque fin d'époque, l'étape avance si les validateurs à stake de
  l'ensemble en vigueur présents (au moins 97 % de signatures sur l'époque)
  pèsent plus des 2/3 du poids à stake ; sinon elle attend, sans retour en
  arrière ;
- après l'étape 29, la transition est **terminée** : l'ensemble ne contient
  plus que les validateurs à stake. S'il en reste moins de 4, l'ensemble
  d'amorçage revient.
- Les validateurs d'amorçage ne sont jamais mis à l'écart pour absence.

En cas d'échec total, la procédure d'urgence (redémarrage coordonné) est
décrite dans `docs/BASCULE-URGENCE.md`.

### 4.4 Phase 2 : preuve d'enjeu

**Sélection** : à chaque fin d'époque (et après une sortie de l'ensemble),
les candidats dont le stake propre atteint **10 000 pièces** sont classés par
stake total (propre + délégué) ; les **21** premiers (paramètre, jusqu'à 100)
forment l'ensemble actif.

**Validateurs** :
- inscription (`RegisterValidator`) : engage aussitôt **10 000 pièces** de
  stake propre (délégation du compte à lui-même) ; clé de consensus unique, fiche
  (nom de 1 à 64 octets, site et contact de 128 octets au plus), commission,
  et **plafond de commission déclaré, définitif** (100 % au plus) ;
- **commission** : 10 % proposés par défaut par les portefeuilles ; jamais
  au-delà du plafond déclaré ; une hausse est d'1 point au plus et une fois
  par époque ; une baisse est toujours permise ;
- **départ** (`Leave`) : définitif ; tout le stake délégué au validateur part
  en restitution.

**Délégation** : n'importe qui délègue à un validateur inscrit (`Delegate`),
**1 pièce au moins**, vers **32 validateurs au plus** par compte.
`Undelegate` met le montant en **restitution pendant 21 jours** (151 200
blocs) ; il est crédité automatiquement à l'échéance. Un retrait partiel doit
laisser au moins 1 pièce. Les récompenses : voir §6.

**Présence** : un validateur n'est **attendu** que pour les blocs où il fait
partie de l'ensemble actif. Chaque bloc `h` porte le certificat du bloc
`h − 1`, vérifié contre l'ensemble de `h − 1` (quorum et signatures) ; chaque
validateur de cet ensemble est compté attendu, et signataire s'il figure dans
le certificat.

**Mise à l'écart** : 1 000 blocs attendus d'affilée sans signature, en
phase 2 : le validateur est mis à l'écart (retiré à `h + 2`), sauf si
l'ensemble tomberait sous 4 validateurs. `Unjail` est possible après une
époque, avec un stake propre d'au moins 10 000 pièces.

**Double signature** (`ReportEquivocation`, preuve vérifiée par la clé seule,
contre l'ensemble de la hauteur de la faute, jusqu'à 21 jours après) :
- stake propre confisqué à 100 %, y compris ce qui est en restitution ;
- **1 % des délégations** en cours vers ce validateur, pour inciter à bien
  choisir ;
- 10 % du total confisqué à celui qui apporte la preuve, 90 % fondus ;
- exclusion définitive ; les délégations restantes partent en restitution ;
- une même preuve n'est sanctionnée qu'une fois.

**Mise à jour du protocole** : à chaque fin d'époque, si les validateurs de
l'ensemble en vigueur qui ont signalé (`SignalUpgrade`) la version suivante
pèsent plus des 2/3 du poids, elle est **adoptée**. Elle entre en vigueur au
premier bloc dont l'horodatage dépasse celui de l'adoption de **14 jours**
(ADR 0006). Une seule mise à jour peut être en attente à la fois.

## 5. Phase 1 : la frappe

- Algorithme : RandomX. Les validateurs vérifient en mode léger (256 Mo) ;
  coût mesuré de l'ordre de 25 ms par part sur un serveur modeste.
- Les mineurs ne produisent pas de blocs. Ils soumettent des **parts de
  frappe** (`MintShare`), incluses dans les blocs à côté des transactions.
- Une part **n'est pas une transaction** : elle n'a ni émetteur, ni nonce, ni
  frais, pour qu'un mineur sans aucune pièce puisse frapper. Le bénéficiaire
  fait partie des données hachées : copier une part en changeant le
  bénéficiaire la rend invalide.
- Une part contient : l'identifiant de chaîne, l'adresse du bénéficiaire, la
  hauteur et l'empreinte d'un bloc d'ancrage, et un nonce.
- **Validité** d'une part incluse dans le bloc `h` :
  - même identifiant de chaîne ;
  - bloc d'ancrage de hauteur `a` avec `h − 64 ≤ a < h`, et empreinte égale à
    celle de ce bloc ;
  - jamais acceptée auparavant (identifiant `H("ahi/mint" ‖ part)`) ;
  - empreinte RandomX de `"ahi/mint" ‖ part`, avec la clé du bloc `h`, sous la
    cible : ses 8 premiers octets, en grand-boutiste, valent au plus
    `u64::MAX / difficulté`.
- **Clé RandomX** du bloc `h` : l'empreinte du bloc de hauteur
  `⌊(h − 64) / 2048⌋ × 2048` (0 si négatif). Elle change toutes les
  2 048 blocs (environ 6 h 50), avec 64 blocs de préavis.
- Au plus 100 parts par bloc (chacune coûte une vérification RandomX).
- **Temps compté** (ADR 0003) : chaque bloc compte l'écart entre son
  horodatage et celui du bloc précédent, borné à 60 s (rien n'est émis pour
  une panne) ; le bloc 1 ne compte rien. Les horodatages sont vérifiés par le
  consensus : croissants, jamais en avance de plus de la dérive tolérée.
- **Quantité frappée** : 150 000 000 pièces **au plus**, linéairement sur
  365 jours de temps compté (environ 410 959 pièces par jour, 57 par bloc de
  12 s). La frappe d'un bloc est la différence du cumul
  `150 M × min(t, 365 j) / 365 j` : les arrondis ne s'accumulent pas. Elle est
  versée au pot de frappe.
- **Partage** : tous les 50 blocs (10 minutes), le pot est réparti entre les
  bénéficiaires des parts de la période, au prorata du nombre de parts. Le
  reste de la division reste au pot. **Sans aucune part, le pot retourne au
  réservoir** : personne ne rafle la frappe d'une panne.
  Un paiement de frappe peut créer un compte sous la réserve minimale : il
  rémunère un travail, pas un envoi.
- **Difficulté** : à chaque fin de période, `difficulté × parts reçues /
  2 000`, bornée entre le quart et le quadruple de la précédente, jamais
  sous 1. Difficulté initiale : 1 000.
- **Fin de la phase** : au premier bloc `h` où le temps compté atteint
  365 jours, le dernier bloc de la phase est fixé à `h + 1` (un bloc de
  préavis pour l'ensemble de validateurs). À ce bloc, ce qui reste au pot
  retourne au réservoir. Les parts sont ensuite refusées.

## 6. Phase 2 : melt & forge

Pour chaque bloc, `Δt` étant le temps compté (§5) :

```
réservoir = PLAFOND − offre en circulation
forge     = min( réservoir × Δt / 18 262 j ,  offre × 8 % × Δt / 365,25 j )
melt      = 80 % des frais + unités confisquées → retour au réservoir
proposeur = 20 % des frais
```

- 18 262 jours (50 ans) : durée de vie moyenne du réservoir. Le plafond de
  8 % par an évite un choc d'inflation à la bascule.
- L'émission ne dépend pas de la durée d'un bloc.
- La forge s'accumule pendant une **époque** (7 200 blocs, un jour). À la fin
  de l'époque, elle est partagée entre les validateurs **éligibles** :
  candidats, jamais mis à l'écart pendant l'époque, stake propre d'au moins
  10 000 pièces, et **au moins 97 % de signatures** sur les blocs où ils
  étaient attendus.
- Part d'un validateur : au prorata de son stake total. Sa commission lui
  est versée aussitôt ; le reste est **attribué** à ses délégations (la
  sienne comprise) au prorata, par un index cumulé : l'index du validateur
  augmente de `reste × 10¹⁸ / stake total` (arrondi vers le bas).
- Une délégation reçoit `montant × (index actuel − index au dernier
  règlement) / 10¹⁸`. Elle est **réglée** (versée au délégant) par
  `ClaimRewards`, et d'office à chaque `Delegate` ou `Undelegate` vers ce
  validateur, à son départ (`Leave`) et avant une sanction. En cas de double
  signature, ce qui est dû au stake propre du fautif est fondu.
- Ce qui n'est pas versé ni attribué (arrondis compris) retourne au
  réservoir. Les récompenses attribuées non réglées comptent dans l'offre.
- Les propositions de blocs ne sont pas rémunérées à part : le proposeur
  reçoit déjà 20 % des frais du bloc.
- Le plafond ne peut jamais être dépassé : la forge est toujours inférieure au
  réservoir.

Ordres de grandeur (150 M en circulation à la bascule, sans usage) :

| Années après la bascule | Inflation annuelle |
|---|---|
| 1 à 3 | 8 % (plafond) |
| 5 | environ 7,0 % |
| 10 | environ 4,8 % |
| 20 | environ 2,7 % |
| 50 | environ 0,9 % |

Avec de l'usage, le melt recharge le réservoir. L'offre se stabilise là où la
forge égale le melt : plus la monnaie est utilisée, plus l'offre d'équilibre
est basse.

## 7. Frais

- **Frais minimaux** d'une transaction = `frais de base par octet × taille de
  la transaction signée`. Un envoi simple (environ 200 octets) coûte environ
  0,0001 pièce quand le réseau est calme.
- **Frais de base** : identique pour toutes les transactions d'un bloc. Après
  chaque bloc :
  - cible = la moitié de la taille maximale d'un bloc ;
  - au-dessus de la cible, il monte de `base × écart / cible / 8` (au moins
    une unité) ; en dessous, il baisse d'autant ; soit 12,5 % au plus par
    bloc ;
  - plancher : 500 unités par octet.
- **Priorité** : on peut payer plus que les frais minimaux.
- **Répartition** de la totalité des frais : 80 % fondus (retour au
  réservoir), 20 % au proposeur, l'arrondi allant au proposeur.

## 8. Transactions (liste fermée)

| Transaction | Rôle |
|---|---|
| `Transfer` (0x01) | Envoyer, avec un mémo optionnel de 64 octets au plus. Montant non nul, pas d'envoi à soi-même |
| `BatchTransfer` (0x02) | Payer de 1 à 100 destinataires |
| `ConfigureMultisig` (0x03) | Rendre un compte multisignature (`m` sur `n`, 10 signataires au plus), changer ou retirer la règle |
| `Delegate` (0x04), `Undelegate` (0x05) | Déléguer son stake à un validateur |
| `RegisterValidator` (0x06), `UpdateValidatorInfo` (0x07), `Unjail` (0x08), `Leave` (0x09) | Cycle de vie d'un validateur |
| `ReportEquivocation` (0x0A) | Preuve de double signature |
| `SignalUpgrade` (0x0B) | Signalement d'une version de protocole |
| `ClaimRewards` (0x0C) | Verse les récompenses dues de toutes les délégations de l'émetteur |

Autorisation d'une transaction :

- compte ordinaire : signature ed25519 de `"ahi/tx" ‖ transaction`, la clé
  publique étant jointe tant que l'état ne la connaît pas ;
- compte multisignature : approbations de `"ahi/tx/approval" ‖ transaction`
  par au moins `m` signataires, indices strictement croissants.

Toute évolution des règles passe par une nouvelle version de protocole,
activée quand plus des 2/3 du pouvoir de vote l'ont signalée. Il n'existe
aucune clé d'administration.

## 9. Stockage

- Nœud normal : l'état complet et les blocs des 30 derniers jours.
- Démarrage d'un nœud : par instantané d'état, vérifié par les signatures des
  validateurs.
- Nœud archive : facultatif, garde tout l'historique.
- **Racine d'état** (`state_root`) : `H("ahi/state" ‖ encode(variables
  globales, racine des comptes))`. La racine des comptes est un arbre de
  Merkle creux sur les 160 bits de l'adresse, de poids fort en tête (bit 0 à
  gauche) : sous-arbre vide = 32 octets nuls ; sous-arbre d'un seul compte =
  `H("ahi/smt/leaf" ‖ encode(adresse, compte))` ; sinon
  `H("ahi/smt/node" ‖ gauche ‖ droite)`. Elle ne dépend que de l'ensemble des
  comptes et se met à jour en au plus 160 empreintes par compte modifié.
- Le staking entre dans les variables globales par sa propre racine :
  `H("ahi/state" ‖ encode(racine des fiches, racine des délégations, racine
  des restitutions, autres variables))`. Fiches (chemin : adresse),
  délégations (clé `(délégant, opérateur)`) et restitutions (clé `(hauteur,
  bénéficiaire)`) sont des arbres de Merkle creux de même définition ; pour
  une clé composée, le chemin est `H("ahi/table/key" ‖ encode(clé))` sur
  256 bits.

## 10. Questions encore ouvertes

1. Nom définitif et nom de l'unité.
2. Nombre et identité des validateurs d'amorçage.
3. Réglage de la difficulté initiale et de la cible de parts après un testnet.
