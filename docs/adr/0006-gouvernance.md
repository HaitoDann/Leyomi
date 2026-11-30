# ADR 0006 : gouvernance sans clé d'administration

## Contexte

L'émission par frappe ouverte supprime le besoin d'une clé
d'administration. Le protocole doit tout de même pouvoir évoluer.

## Décision

- **Aucune clé d'administration**, ni pendant la phase 1 ni après.
- Mise à jour du protocole par **signal des validateurs pondéré par le
  stake** : la version suivante est adoptée si plus des 2/3 du stake la
  signalent pendant une époque complète ; elle entre en vigueur après un
  **délai fixe** (proposition : 14 jours), pour laisser les opérateurs mettre
  à jour.
- Les délégants gardent leur pouvoir en retirant leur délégation.
- Pas de trésorerie votée sur la chaîne.
- Changer une règle exige une nouvelle version ; on ne touche jamais au
  plafond ni à la formule de forge.

## Conséquences

- Remplace le signal actuel, compté par validateur.
- En phase 1, les validateurs PoA sont aussi ceux qui signalent : leur
  nombre et leur indépendance doivent être publics.
