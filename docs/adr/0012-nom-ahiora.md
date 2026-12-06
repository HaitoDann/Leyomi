# ADR 0012 : le projet s'appelle Ahiora (anciennement Leyomi)

## Décision

- Le protocole et le projet s'appellent **Ahiora**. Unité : **AHIO**.
- Programmes et crates : `ahiora-node`, `ahiora-wallet`, `ahiora-*`.
- Adresses : préfixe Bech32m **`ahi`** (`ahi1…`) ; étiquettes de domaine
  `ahi/…` ; variable `AHIORA_KEY_PASSWORD`.
- **Exception** : la chaîne de dérivation du portefeuille reste
  « Leyomi portefeuille v1 compte ed25519 », pour que les 12 mots déjà
  notés redonnent les mêmes comptes.

## Conséquences

Préfixe et étiquettes changent toutes les empreintes et signatures : les
réseaux Leyomi sont incompatibles, il faut une nouvelle genèse.
L'ADR 0011 reste comme trace historique.
