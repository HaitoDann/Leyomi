# ADR 0009 : bascule progressive et conditionnée vers la preuve d'enjeu

## Contexte

Si, au moment de la bascule, le nouvel ensemble de validateurs n'est pas en
ligne, la chaîne s'arrête. Un BFT arrêté ne peut pas décider seul de revenir
en arrière : il faudrait un quorum pour le décider.

## Décision

1. **Inscription pendant la phase 1** : les candidats s'inscrivent, mettent
   en stake des pièces minées et font tourner leur nœud plusieurs semaines à
   l'avance.
2. **Preuve de présence** : les candidats signent les blocs en
   **observateurs** (sans compter dans le quorum). Seuil : 97 %, comme pour
   les récompenses.
3. **Bascule conditionnée** : à la fin des 12 mois, elle n'a lieu que si au
   moins **7 candidats** sont éligibles (stake propre d'au moins 10 000
   pièces, présence d'au moins 97 %) et si leur poids total est suffisant.
   Sinon, elle est reportée d'une époque, sans frappe supplémentaire.
4. **Transition progressive sur 30 jours** : le poids des validateurs PoA
   baisse de 100 % à 0 % pendant que celui des validateurs PoS monte. Chaque
   étape n'est franchie que si le quorum reste atteignable avec les
   validateurs réellement présents (certificat du bloc précédent) ; sinon,
   elle attend.
5. **Répétition et secours** : répétition sur 8 nœuds (`bascule.rs`), puis
   sur le testnet ouvert avec pannes ; procédure d'urgence documentée
   (redémarrage coordonné avec un ensemble de validateurs écrit à une
   hauteur donnée), en dernier recours.

## Conséquences

- La chaîne ne s'arrête jamais à cause d'une bascule ratée : au pire, elle
  est reportée.
- Les signatures d'observateurs et la pondération progressive modifient le
  moteur de consensus et le format du certificat.
- Les validateurs PoA ne quittent l'ensemble qu'à la fin de la transition.
