# ADR 0004 : pas de part de fondation, minage ouvert à tous

## Contexte

Une part de fondation déclarée a été envisagée pour financer le
développement. Le choix retenu est plus simple : comme Satoshi pour Bitcoin,
le créateur mine avec les mêmes règles que tout le monde.

La différence avec Bitcoin : pendant la phase 1, les validateurs PoA
choisissent les parts incluses dans les blocs. Si le créateur mine et valide
à la fois, l'équité doit pouvoir être vérifiée.

## Décision

- **Aucune part de fondation, aucune prévente.** La genèse contient zéro
  unité.
- Le créateur peut miner comme n'importe qui, aux conditions suivantes :
  - ses **adresses de minage sont publiques** ;
  - les **règles d'inclusion des parts sont vérifiables** : un proposeur qui
    écarte des parts valides doit être détectable ;
  - des validateurs PoA **indépendants** rejoignent l'ensemble dès que
    possible.

## Conséquences

- Au lancement, peu de gens mineront : le créateur obtiendra probablement
  une part importante des premières frappes, comme Satoshi (environ 5 % de la
  supply de Bitcoin). C'est assumé et visible.
- La prime aux bugs n'est pas financée par le protocole : dons, ou une
  partie de ce que mine le créateur.
- `SPEC.md` (« aucune part fondateur ») reste juste.
