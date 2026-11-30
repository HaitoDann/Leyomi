# Vision

> Une monnaie, et seulement une monnaie. Équitable à la naissance, sobre
> ensuite, simple à utiliser, et capable d'être le moyen de paiement
> d'autres projets.

`Uturoa` est un nom de code ; le nom définitif sera choisi avant le réseau
principal.

## En une phrase

La monnaie équitable que personne ne contrôle : définitive en quelques
secondes, à frais faibles et prévisibles, et que personne ne peut geler.

## Ce qui nous distingue

1. **Finalité immédiate** : un paiement confirmé ne peut jamais être annulé
   (consensus BFT de type Tendermint, algorithme publié).
2. **Naissance équitable et vérifiable** : ni prévente, ni clé
   d'administration, ni part de fondation ; frappe ouverte à tout ordinateur
   (RandomX), 150 M de pièces au plus sur 12 mois.
3. **Économie lisible** : plafond fixe d'un milliard de pièces, melt & forge.
4. **Frais prévisibles** : de l'ordre de 0,1 centime, connus avant l'envoi.
5. **Personne ne peut geler les fonds.**
6. **Échanges atomiques** avec d'autres monnaies (après le lancement).
7. **Facile à utiliser** : portefeuille mobile simple, demande de paiement
   par QR code, minage en un clic au lancement.

## Ce que nous refusons

- Jetons, contrats intelligents, machine virtuelle, applications hébergées.
- Clé d'administration, gel de fonds, oracle de prix.
- Ponts intégrés au protocole.
- Mécanisme de stabilisation du prix.
- Confidentialité totale à la Monero.
- Course à la vitesse : quelques secondes suffisent.
- Toute promesse de valeur financière.

## Le chemin

1. **Consolider le protocole** : émission comptée en temps, vote pondéré par
   le stake, bascule progressive vers le PoS, frais, spécification formelle du consensus,
   simulations de pannes.
2. **Portefeuille mobile.**
3. **Ouverture publique** : code et documentation en français et en anglais.
4. **Testnet ouvert et incitatif** (au moins 6 mois), avec prime aux bugs.
5. **Réseau principal**, avec un livre blanc conforme à MiCA, puis la frappe.
6. **Après le lancement** : paiements verrouillés par condition (HTLC).

## Ce que nous ne garantissons pas

Que la monnaie ait une valeur, ni qu'elle soit adoptée. Nous garantissons
des règles écrites, publiques et identiques pour tous.

Les décisions détaillées sont dans [`docs/adr/`](docs/adr/README.md).
