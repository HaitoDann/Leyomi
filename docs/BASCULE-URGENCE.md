# Procédure d'urgence : bascule bloquée

**Dernier recours.** La bascule est conçue pour ne jamais arrêter la chaîne
(ADR 0009) : faute de candidats prêts, elle est reportée ; faute de
validateurs à stake présents, l'étape attend. Cette procédure ne sert que si
la chaîne est **arrêtée** (plus aucun bloc) et ne peut pas repartir seule,
par exemple parce que plus d'un tiers du poids en vigueur est hors ligne
pour de bon.

Un BFT arrêté ne peut pas décider seul de changer d'ensemble : il faut un
accord humain, public, entre opérateurs. Rien dans cette procédure ne permet
de modifier un solde ou d'annuler un bloc validé.

## 1. Constater

Sur chaque nœud joignable :

```bash
ahiora-node info --genesis genesis.json --data-dir /var/lib/ahiora
journalctl -u ahiora -n 200 --no-pager
```

Noter la **dernière hauteur validée** `H` et son **empreinte**. Tous les
nœuds honnêtes doivent afficher la même ; sinon, s'arrêter là et chercher
la cause (aucun redémarrage ne doit réécrire un bloc validé).

## 2. Décider, publiquement

- Annonce publique (site, forum) : hauteur `H`, empreinte, cause, et
  ensemble de validateurs proposé pour repartir (clés et poids).
- Délai d'objection d'au moins 48 heures, sauf danger immédiat.
- L'ensemble proposé est, dans l'ordre de préférence :
  1. les validateurs à stake **présents** de l'ensemble en vigueur ;
  2. sinon, les validateurs d'amorçage encore en ligne.

## 3. Redémarrer

Une version de protocole publiée pour l'occasion inscrit, à la hauteur
`H + 1`, l'ensemble décidé. Chaque opérateur :

```bash
systemctl stop ahiora
# installer la version publiée (même procédure qu'une mise à jour)
systemctl start ahiora
```

Les nœuds repartent de la hauteur `H` avec leurs données : rien n'est
resynchronisé de zéro, rien n'est réécrit.

## 4. Après

- Rapport public : chronologie, cause, correctif.
- Test automatique reproduisant la panne ajouté à `bascule.rs` ou
  `faults.rs`.

À ce jour, cette version d'urgence n'est **pas encore écrite** : elle le
serait au moment voulu, à partir de cette procédure.
