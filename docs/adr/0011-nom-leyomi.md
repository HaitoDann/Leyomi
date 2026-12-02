# ADR 0011 : le projet s'appelle Leyomi

## Contexte

« Uturoa » était un nom de code : c'est une vraie ville de Polynésie
française, sans lien avec le propriétaire, et un nom de lieu est difficile à
protéger et à trouver en ligne.

## Décision

- Le projet s'appelle **Leyomi** (disponibilité vérifiée par le
  propriétaire). En espagnol et dans le vocabulaire monétaire ancien, la
  « ley » d'une pièce est sa teneur en métal fin, l'équivalent de l'« aloi »
  français : une monnaie honnête. Slogan : « Une monnaie de bon aloi. »
- Unité : **LEYO**.
- Adresses : préfixe Bech32m **`ley`** (`ley1…`).
- Étiquettes de domaine : **`ley/…`** au lieu de `utu/…`.
- Dérivation des comptes du portefeuille : « Leyomi portefeuille v1 compte
  ed25519 ».
- Crates `leyomi-*`, programmes `leyomi-node` et `leyomi-wallet`, variable
  `LEYOMI_KEY_PASSWORD`, service `leyomi`.
- Identité graphique : univers de la forge (charbon, fonte, braise), symbole
  de deux anneaux dont l'intersection est en fusion.

## Conséquences

- Changer les étiquettes de domaine et le préfixe change toutes les
  empreintes, signatures et adresses : tout réseau existant repart d'une
  nouvelle genèse. Acceptable avant le réseau principal, plus jamais après.
- Les mêmes 12 mots donnent d'autres comptes qu'avec Uturoa : les
  portefeuilles de test sont à recréer.
- Les ADR 0001 à 0010 gardent l'ancien nom : ce sont des décisions datées.
