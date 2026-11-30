# ADR 0001 : une monnaie, et seulement une monnaie

## Contexte

Deux identités étaient possibles : une **monnaie** (qu'on garde et qu'on
dépense, comme Monero ou Bitcoin) ou une **plateforme** (un carburant pour
des applications et des jetons, comme ETH ou SOL). Elles ne vont pas
ensemble : ajouter des jetons transforme la pièce en frais de gas et brouille
le message.

## Décision

- Le projet est une **monnaie**. Sa seule fonction : envoyer de la valeur.
- Transactions en **liste fermée** : envoi, envoi groupé, multisignature,
  plus ce qu'exigent la frappe et le staking. Seul ajout prévu :
  les paiements verrouillés par condition (ADR 0008).
- **Jamais** de jetons, de contrats intelligents, de machine virtuelle, de
  noms ni de séquestres sur la chaîne.
- D'autres projets (par exemple un stockage décentralisé) peuvent
  **accepter** la monnaie ; ils ne vivent pas **sur** la chaîne.

## Conséquences

- Message clair, protocole petit, donc plus sûr sans audit externe.
- Le protocole peut être considéré « fini » : il évolue peu.
- On renonce à un écosystème de développeurs à la Solana.
