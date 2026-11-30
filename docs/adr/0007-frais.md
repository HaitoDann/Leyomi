# ADR 0007 : frais minimum ajusté par les validateurs, et congestion

## Contexte

Les frais doivent rester bas mais non négligeables (environ 0,1 centime
d'euro) : ils alimentent le melt et protègent du spam. Le protocole ne connaît
pas l'euro ; suivre un prix exigerait un oracle, contraire au principe
« personne ne contrôle ».

## Décision

- **Frais minimum** par octet, en unités, ajustable par signal des
  validateurs dans des bornes strictes (proposition : ±25 % par mois au
  plus). Les validateurs visent un ordre de grandeur de 0,1 centime.
- **Au-dessus**, les frais dynamiques actuels selon la congestion (12,5 %
  au plus par bloc).
- Répartition inchangée : 80 % fondus, 20 % au proposeur.
- Les frais sont toujours connus avant l'envoi.

## Conséquences

- Pas d'oracle de prix.
- Le portefeuille affiche les frais en pièces et, à titre indicatif, en
  euros si un prix est disponible.
