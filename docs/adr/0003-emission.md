# ADR 0003 : frappe RandomX de 150 M au plus, puis melt & forge comptés en temps

## Contexte

La première distribution est le problème principal d'une nouvelle monnaie
sans prévente. La frappe RandomX (CPU, éprouvée par Monero et Nerva) la
résout de façon ouverte. La spécification actuelle compte toute l'émission
**en blocs**, ce qui oblige à tout recalibrer si la durée d'un bloc change.

## Décision

### Phase 1 : la frappe

- Preuve d'autorité et frappe RandomX par parts, **150 M de pièces au plus**
  (15 % du plafond), sur **12 mois**, à **rythme constant** (environ
  410 700 pièces par jour). Pas de décroissance pendant la phase : elle
  favoriserait les premiers arrivés.
- **La frappe d'une période sans aucune part retourne au réservoir.** Elle
  n'est pas reportée : personne ne rafle la frappe accumulée pendant une
  panne. 150 M est donc un maximum, pas une garantie.
- La difficulté continue de baisser d'elle-même quand peu de parts arrivent.
- À la fin de la phase, le PoW est coupé définitivement.

Pourquoi 150 M plutôt que 100 M : l'énergie dépend de la durée et de la
puissance de minage, pas de la quantité frappée ; et le minage distribue des
pièces à des nouveaux venus, quand le staking récompense ceux qui possèdent
déjà.

### Phase 2 : melt & forge

À chaque époque (un jour) :

```
réservoir = 10^9 pièces − offre en circulation
forge     = min( réservoir / 18 262 ,  offre × 8 % / 365,25 )
melt      = 80 % des frais + unités confisquées → retour au réservoir
proposeur = 20 % des frais
```

- 18 262 jours (50 ans) : durée de vie moyenne du réservoir.
- Le plafond de 8 % par an évite un choc d'inflation à la bascule.
- Le plafond d'un milliard de pièces (9 décimales) ne peut jamais être
  dépassé et ne change jamais.

Inflation simulée sans melt, avec 150 M frappés : 8 % les premières années,
7,0 % à 5 ans, 4,8 % à 10 ans, 2,7 % à 20 ans, 0,9 % à 50 ans.

### Le temps comme mesure

Toute l'émission (frappe et forge) est comptée en **époques de temps**,
mesurées par l'horodatage BFT des blocs. La durée d'un bloc devient un
simple paramètre : partir de 12 s et la réduire n'a aucun effet sur
l'économie.

## À préciser dans la spécification

- Règles de l'horodatage BFT (médiane des votes, bornes) pour qu'un
  proposeur ne puisse pas accélérer l'émission.
- Durée d'une période de partage de la frappe.

## Conséquences

- La frappe reste sans frais : un mineur sans pièce peut participer.
- Le melt n'a qu'un effet symbolique au début (par exemple 100 000
  transactions par jour à 0,1 centime fondent environ 80 € par jour) ; il ne
  pèse qu'avec un usage massif. La communication ne doit pas promettre
  d'effet déflationniste à court terme.
- Rendement d'un staker au départ : environ 16 % par an si la moitié de
  l'offre est stakée (8 % / 50 %).
