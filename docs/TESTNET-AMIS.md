# Testnet entre amis : `ahiora-testnet-2`

But : faire essayer Ahiora à des amis, mesurer la charge et **vivre la
bascule vers la preuve d'enjeu** en une dizaine de jours au lieu d'un an.

Ce testnet n'a **aucune valeur**. Il sera effacé.

## Calendrier

| Étape | Durée | Ce qui se passe |
|---|---|---|
| Frappe (phase 1) | 7 jours (50 400 blocs de 12 s) | Tout le monde mine avec le portefeuille. L'émission d'un an est condensée en une semaine (`--issuance-speedup 52`). |
| Préparation | dès qu'il y a 7 candidats | Chaque candidat s'inscrit avec 10 000 pièces de stake et fait tourner un nœud présent à 97 % pendant 3 époques (3 h). |
| Transition | 30 époques d'une heure | Le poids de l'amorçage (tes 4 nœuds) décroît. Une étape n'avance que si les validateurs à stake sont présents. |
| Phase 2 | ensuite | Preuve d'enjeu. Les amis délèguent depuis le portefeuille. |

Une époque dure 300 blocs, soit une heure (`--epoch-blocks 300`).

## 1. Toi : préparer le réseau (une fois)

Version **0.3.0 au minimum** : la racine d'état a changé, les nœuds 0.2.x ne
peuvent pas suivre ce réseau.

Sur Copper, comme dans `DEPLOYER-PROXMOX.md` §2, mais avec les options du
testnet entre amis :

```bash
read -rs -p "Mot de passe des clés : " AHIORA_KEY_PASSWORD; echo; export AHIORA_KEY_PASSWORD
./ahiora-node devnet --dir testnet2 --chain-id ahiora-testnet-2 \
  --hosts 192.168.1.22,192.168.1.21,192.168.1.23,192.168.1.233 \
  --names Cinnamon,Amber,Obsidian,Pearl \
  --base-port 26656 \
  --mint-difficulty 1000 \
  --mint-phase-blocks 50400 --issuance-speedup 52 --epoch-blocks 300
```

Puis installer les 4 validateurs et le nœud public comme dans
`DEPLOYER-PROXMOX.md` §4 à §6 (arrêter et effacer l'ancien testnet avant,
§10).

`--mint-difficulty 1000` est un point de départ : la difficulté s'ajuste
ensuite toute seule au nombre de mineurs.

### Ouvrir le réseau aux amis

Deux redirections sur ta box, vers Copper :

| Port public | Vers | Pour |
|---|---|---|
| 443 | Caddy (déjà en place) | API et explorateur en HTTPS, pour le portefeuille |
| 26656 | Copper : 26656 | Les nœuds des amis qui veulent devenir validateurs |

Note l'identité réseau de Copper (la ligne `p2p/…` affichée au démarrage du
nœud, ou dans `journalctl -u ahiora`). L'adresse à donner aux amis est :

```text
/ip4/TON_IP_PUBLIQUE/tcp/26656/p2p/IDENTITÉ_DE_COPPER
```

Le réseau ne résout pas encore les noms de domaine dans les adresses des
pairs (`/dns4/…`) : il faut l'adresse IP. Si ton IP publique change, il faut
redonner l'adresse aux amis.

### Te garder des pièces pour le test de charge

Mine quelques heures avec le portefeuille, puis crée une clé de test et
envoie-lui des pièces (au moins 2 pièces par compte de charge, plus les
frais) :

```bash
./ahiora-node new-key --out charge.json
```

## 2. Les amis : installer le portefeuille

1. Aller sur la page des releases du dépôt GitHub et télécharger
   l'installeur de leur système :
   - Windows : `Ahiora_0.3.0_x64-setup.exe` (ou le `.msi`) ;
   - macOS : `Ahiora_0.3.0_aarch64.dmg` (Mac M1 à M4) ou
     `Ahiora_0.3.0_x64.dmg` (Mac Intel) ;
   - Linux : `.AppImage` (rendre exécutable puis double-clic) ou `.deb`.
2. **Les installeurs ne sont pas signés.** Au premier lancement :
   - Windows : « Windows a protégé votre ordinateur », puis **Informations
     complémentaires**, puis **Exécuter quand même** ;
   - macOS : clic droit sur l'application, puis **Ouvrir**, puis **Ouvrir**
     encore (ou Réglages, Confidentialité et sécurité, **Ouvrir quand
     même**).
3. Créer le portefeuille et **noter les 12 mots** sur papier.
4. **Réglages**, nœud : `https://ADRESSE_DE_TON_EXPLORATEUR` (le domaine
   servi par Caddy).
5. Onglet **Frapper** : choisir le nombre de cœurs, puis **Démarrer**. Les
   pièces arrivent toutes les 50 blocs, soit 10 minutes.

## 3. Les amis qui veulent devenir validateurs

Il faut une machine allumée en permanence (un vieux PC, un mini-PC, un
serveur loué à 5 €/mois), sous Linux de préférence, et **10 000 pièces**
minées pendant la semaine de frappe.

```bash
# 1. Programme (archive Linux de la release)
tar xzf ahiora-v0.3.0-linux-x86_64.tar.gz && cd ahiora-v0.3.0-linux-x86_64
# genesis.json : le fichier testnet2/genesis.json envoyé par Haito, à poser ici

# 2. Clé du validateur (garder le mot de passe)
read -rs -p "Mot de passe de la clé : " AHIORA_KEY_PASSWORD; echo; export AHIORA_KEY_PASSWORD
./ahiora-node new-key --out validateur.json     # affiche son adresse ahi1…

# 3. Lancer le nœud (le laisser tourner, de préférence en service systemd :
#    voir TESTNET-LOCAL.md §4)
./ahiora-node run --genesis genesis.json --key validateur.json --data-dir donnees \
  --listen /ip4/0.0.0.0/tcp/26656 --api 127.0.0.1:8545 \
  --peer /ip4/IP_PUBLIQUE_DE_HAITO/tcp/26656/p2p/IDENTITÉ_DE_COPPER
```

4. Depuis le portefeuille, envoyer **10 001 pièces** à l'adresse affichée par
   `new-key` (10 000 de stake et de quoi payer les frais).
5. S'inscrire, quand le nœud est synchronisé :

```bash
./ahiora-node register-validator --api 127.0.0.1:8545 --key validateur.json \
  --name "Nom public" --site "Ville" --commission 5 --max-commission 20
```

Le plafond de commission est **définitif**. La commission ne peut ensuite
monter que d'un point par jour au plus.

L'observatoire montre alors le candidat, puis « prêt » quand sa présence
atteint 97 % sur 3 époques. Il suffit de 7 candidats prêts pour que la
transition démarre.

L'inscription engage d'office les 10 000 pièces de stake propre (rendues
21 jours après un `Leave`).

Le portefeuille sert aussi à **déléguer** des pièces à un validateur, sans
faire tourner de nœud (1 pièce au moins, 32 validateurs au plus par compte).
Les récompenses s'accumulent à chaque fin d'époque et se réclament dans
l'onglet **Déléguer**, section « Mes délégations » (bouton **Réclamer**),
où l'on peut aussi **retirer** une délégation.

## 4. Test de charge

Depuis Copper (ou depuis un PC avec un tunnel SSH vers l'API) :

```bash
./ahiora-node load --api 127.0.0.1:8545 --key charge.json \
  --accounts 200 --fund 2 --tps 20 --duration 300
```

Le programme crée 200 comptes, les approvisionne, envoie 20 transactions par
seconde pendant 5 minutes, puis affiche un bilan : transactions acceptées
par le nœud, incluses dans les blocs, plus gros bloc et débit réellement
inclus.

Monter par paliers : 20, 50, 100, 200 tx/s. À chaque palier, noter le
débit inclus, la durée des blocs dans l'observatoire et la charge du
processeur des validateurs (`top`). Arrêter de monter dès que les blocs
dépassent nettement 12 s ou que des transactions sont refusées.

Ce que ce test **ne** mesure **pas** : un réseau mondial (tes validateurs
sont sur le même réseau local) et une mempool attaquée volontairement.

## 5. Ce qu'on veut apprendre de ce testnet

- L'installation est-elle faisable sans toi ? Noter chaque question des
  amis : ce sont les trous de la documentation et de l'interface.
- La difficulté de frappe s'ajuste-t-elle bien au nombre de mineurs ?
- La bascule se déroule-t-elle comme dans le test automatique `bascule.rs` ?
  En particulier : que se passe-t-il quand un candidat éteint son nœud
  pendant la transition ?
- Combien de transactions par seconde tiennent avec des blocs de 12 s ?

## Limites connues

- Installeurs non signés (voir §2).
- Pas de mise à jour automatique du portefeuille : il faut retélécharger.
- Le portefeuille vérifie le certificat HTTPS du nœud public. Il ne vérifie
  pas encore les réponses du nœud lui-même : un nœud malveillant pourrait
  mentir sur un solde, mais jamais signer à la place de l'utilisateur.
