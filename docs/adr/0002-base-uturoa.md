# ADR 0002 : Uturoa comme base, VinX en pause

## Contexte

Deux bases existent. VinX Ledger offre de nombreuses fonctions natives
(jetons, noms, séquestres…) et une administration par multisig. Uturoa est
une monnaie minimaliste, sans clé d'administration, avec une émission
équitable. L'identité retenue (ADR 0001) correspond à Uturoa.

## Décision

- On **consolide Uturoa** plutôt que de repartir de zéro.
- VinX est mis en pause. Son code reste une source d'idées et de code
  éprouvé (garde anti-double signature, tests multi-nœuds…), sans fusion de
  fonctions.
- `Uturoa` reste un nom de code ; le nom définitif est choisi avant le
  réseau principal.

## Conséquences

- On garde l'acquis : nœud, réseau, frappe, staking, portefeuille de bureau.
- Les décisions 0003 à 0007 modifient `SPEC.md` ; la spécification est mise
  à jour en même temps que le code, lot par lot.
