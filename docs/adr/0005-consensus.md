# ADR 0005 : consensus Tendermint fait maison, vote pondéré par le stake

## Contexte

Le moteur actuel est un BFT de type Tendermint (algorithme publié, pas une
invention maison) qui compte les validateurs à poids égal. Avec une sélection
par stake, un attaquant n'a alors besoin que d'un tiers des **sièges**, pas
d'un tiers du stake. Le projet n'a pas de budget d'audit.

## Décision

- On garde un moteur **écrit par le projet**, pur et sans entrées-sorties.
- Le vote est **pondéré par le stake** : quorum à plus des 2/3 du poids.
- En phase 1, les validateurs PoA ont un poids égal.
- En compensation de l'absence d'audit, quatre exigences avant le réseau
  principal :
  1. spécification formelle du moteur (Quint ou TLA+) et tests qui comparent
     l'implémentation au modèle ;
  2. simulation déterministe (réseau, pannes, partitions, nœuds byzantins)
     sur des milliers de scénarios ;
  3. moteur volontairement petit ;
  4. testnet ouvert et incitatif d'au moins 6 mois, avec prime aux bugs.

## Conséquences

- Modifie le moteur de consensus et la sélection des validateurs.
- Un plafond de poids par validateur reste à étudier pour limiter la
  concentration.
