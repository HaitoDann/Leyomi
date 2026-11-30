# ADR 0010 : plafond de poids de vote à 15 % par validateur

## Contexte

Avec le vote pondéré par le stake (ADR 0005), un validateur qui dépasse un
tiers du poids peut bloquer la chaîne à lui seul, et au-delà des deux tiers
il la contrôle.

## Décision

- Le poids de vote d'un validateur est plafonné à **15 % du poids total**,
  calculé après plafonnement : les plus gros reçoivent tous le même poids
  `x`, solution de `x = 15 % × (k·x + reste)`.
- Avec **moins de 7 validateurs**, le plafond est inatteignable
  (7 × 15 % = 105 %) : tous les poids sont égaux.
- Le plafond ne s'applique qu'au vote. Les récompenses restent au prorata du
  stake réel.

## Conséquences

- La panne de deux validateurs au plafond (30 %) laisse le quorum (plus des
  2/3) atteignable.
- Il faut au moins 3 validateurs au plafond qui s'entendent pour bloquer la
  chaîne, et au moins 5 pour la contrôler.
- Un gros détenteur peut contourner le plafond en se répartissant sur
  plusieurs validateurs : c'est inévitable sans identité, mais cela lui coûte
  plusieurs machines et plusieurs stakes propres de 10 000 pièces.
