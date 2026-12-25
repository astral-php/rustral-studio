# Guide d'utilisation de Rustral Studio

Ce guide complète le [README](../README.md) : installation pas à pas, premiers pas, sauvegarde des données, désinstallation et dépannage.

## 1. Installation

1. Téléchargez `Rustral.Studio_<version>_x64-setup.exe` (page *Releases* du dépôt).
2. Lancez-le. L'installation se fait **pour votre compte**, sans droits administrateur, dans `%LOCALAPPDATA%\Rustral Studio`.
3. **Windows SmartScreen** peut afficher « Windows a protégé votre ordinateur » : l'installeur n'est pas signé par un certificat de code Windows (la signature est prévue après la 1.0). Cliquez sur **Informations complémentaires**, puis **Exécuter quand même**. L'intégrité des mises à jour est, elle, vérifiée par une signature propre à l'application.
4. Si l'ancien produit **astral-dev** est installé, l'installeur propose de le désinstaller : acceptez, vos projets et données sont conservés et réutilisés.

## 2. Premier lancement

1. **Installer les composants** (ou « Importer depuis Laragon ») : Apache, PHP, MySQL, Redis, Mailpit, Composer, mkcert, Caddy, Adminer… Chaque fichier est téléchargé depuis sa source officielle, **sa somme SHA-256 est vérifiée** avant l'installation (environ 1 minute sur une bonne connexion).
2. **Tout démarrer.** Le premier démarrage initialise MySQL (une trentaine de secondes) ; les suivants prennent une dizaine de secondes.
3. **Projets → Nouveau projet** (modèle `starter`, `blog`, `forum`, `shop` ou *vide*), puis **Activer** : Windows demande une autorisation administrateur pour ajouter le site au fichier `hosts` (une seule fois par lot de sites).
4. **Fiche → Ouvrir le site** : `http://<nom>.test/`.

### HTTPS sans avertissement

Un site en `http://` est signalé « Non sécurisé » par le navigateur. Pour obtenir `https://` :

1. **Composants → mkcert** (installé avec le jeu recommandé) puis **Approuver l'autorité locale** (Windows demande une confirmation, sans droits administrateur).
2. **Fiche du projet → HTTPS**.

L'autorité locale n'est valable que sur votre compte ; ne partagez jamais son dossier (`rootCA-key.pem`).

## 3. Au quotidien

| Besoin | Où |
|---|---|
| Choisir Apache, Caddy ou Caddy en façade d'Apache | Réglages → Serveur web |
| Une version de PHP par projet | Fiche → Version de PHP |
| Cache (fichiers, mémoire, Redis) | Fiche → Cache (installe `astral-cache` si besoin) |
| Base SQLite ou MySQL, Adminer | Fiche → Base de données |
| Courrier de l'application vers Mailpit | Fiche → Courrier |
| Commandes Astral (`migrate`, `make:model`, aide…) | Fiche → Console |
| Mises à jour | Réglages → Vérifier les mises à jour |

**Ports.** Sur une machine sans Laragon, les ports standards sont utilisés (80, 3306, 6379, 8025, 1025). Avec Laragon installé, des ports de repli sont choisis d'office (8080, 3307, 6380, 8026, 1026) pour que les deux environnements cohabitent ; les adresses des sites portent alors le port (`http://projet.test:8080/`). Les ports sont écrits dans le fichier de configuration et modifiables dans Réglages.

## 4. Sauvegarde et restauration des données

Tout ce qui vous appartient se trouve dans le **dossier de données** : `C:\rustral-studio` (ou `C:\astral-dev` pour une installation plus ancienne).

| Élément | Chemin | À savoir |
|---|---|---|
| Projets | `www\` | le plus important : copiez-le |
| Configuration | `rustral-studio.toml` (ou `astral-dev.toml`) | ports, version de PHP… |
| Sites | `data\sites.toml` | liste des sites activés |
| Bases MySQL | `data\mysql\` | **arrêtez les services** avant de copier ce dossier |
| Redis, secrets | `data\redis\`, `data\secrets\` | le mot de passe Redis est dans `secrets` |
| Journaux | `data\logs\` | utiles en cas de problème |

**Sauvegarder :** « Tout arrêter », puis copiez le dossier `www`, le fichier de configuration et le dossier `data`. Les programmes (`bin\`) se réinstallent depuis la page Composants : inutile de les sauvegarder.
**Restaurer :** installez Rustral Studio, recopiez les éléments au même endroit, relancez ; réinstallez les composants si `bin\` manque.
Pour une base MySQL précise, un export depuis **Adminer** (Fiche → Base de données → Ouvrir Adminer) est plus simple qu'une copie du dossier.

**Droits.** Le dossier de données est réservé à votre compte (Réglages → Sécurité du dossier de données). Une installation créée par une version antérieure peut être restreinte d'un clic.

## 5. Désinstallation

*Paramètres Windows → Applications → Rustral Studio → Désinstaller.*

- **Conservés volontairement :** le dossier de données (projets, bases) et le bloc `# astral-dev begin … # astral-dev end` du fichier `hosts` (les sites `.test` restent résolus).
- **Pour tout supprimer :** supprimez ensuite le dossier de données, et retirez le bloc balisé du fichier `hosts` (`C:\Windows\System32\drivers\etc\hosts`, éditeur lancé en administrateur). L'autorité mkcert se retire depuis la page Composants avant la désinstallation (« Retirer l'autorité locale »).

## 6. Dépannage

| Symptôme | Piste |
|---|---|
| « Port occupé » sur une carte | un autre programme tient le port : **Choisir un port libre** (bouton de la carte du tableau de bord), ou arrêtez-le |
| Un site ne s'ouvre pas | le projet est-il **activé** (fiche) ? les services sont-ils « En cours » ? le port est-il dans l'adresse ? |
| L'autorisation administrateur (UAC) n'apparaît pas ou est refusée | l'activation ajoute une ligne au fichier `hosts` : relancez **Activer** et acceptez ; sur un poste géré, un antivirus ou une stratégie peut la bloquer |
| Un composant n'a pas pu être installé (SHA-256, source indisponible) | l'installation continue avec les autres composants ; réessayez depuis la page **Composants**. Si Apache est indisponible, l'application passe d'elle-même en mode **Caddy** (modifiable dans Réglages) |
| Des lignes restent dans `hosts` après avoir supprimé un dossier de projet à la main | Projets → ↻ puis « Nettoyer » sur le bandeau orange (autorisation administrateur) |
| MySQL ne démarre pas | page **Logs** → `mysql.log` ; un autre MySQL (Laragon) tient-il le port ? |
| Courrier absent de Mailpit | Fiche → Courrier : « Envoyer le courrier vers Mailpit », puis « Envoyer un message de test » |
| Après un arrêt brutal | relancez : les services d'une session précédente sont reconnus ; **Tout arrêter** les arrête |

Les journaux sont dans `data\logs\` (un fichier par service, `restart.log` pour les relances, `update.log` pour les mises à jour).

## 7. Sécurité en bref

- Tous les services n'écoutent que sur `127.0.0.1`.
- Aucun secret dans le fichier de configuration ; le mot de passe de Redis est généré.
- Téléchargements : liste de domaines autorisés, somme SHA-256 vérifiée, extraction sécurisée.
- Adminer s'ouvre sans formulaire de connexion (jeton à usage unique) et uniquement sur la base du projet.
- Mises à jour : signature vérifiée avant toute installation.
