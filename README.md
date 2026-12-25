# Rustral Studio

![Langage](https://img.shields.io/badge/langage-Rust-orange?logo=rust)
![Version](https://img.shields.io/badge/version-v1.0.0--rc.1-blue)
![Licence](https://img.shields.io/badge/licence-MIT-green)
[![Tests](https://github.com/astral-php/rustral-studio/actions/workflows/ci.yml/badge.svg)](https://github.com/astral-php/rustral-studio/actions/workflows/ci.yml)

## Présentation

**Rustral Studio** (anciennement « astral-dev ») est un environnement de développement local pour Windows, écrit en **Rust + Tauri 2** : un « Laragon personnel » conçu pour l'écosystème **Astral PHP**.

- **Rôle :** démarrer et surveiller le serveur web (Apache et/ou Caddy), PHP, MySQL, Redis et Mailpit, créer des projets et les exposer en `.test` avec HTTPS local, et donner accès à leur base de données.
- **Objectif :** offrir aux projets Astral PHP (starter, blog, forum, shop…) un environnement prêt à l'emploi, sans configuration manuelle, qui installe lui-même ses composants avec vérification d'intégrité.
- **État :** version candidate (`1.0.0-rc.1`). L'installeur n'est pas signé par un certificat de code Windows : SmartScreen peut afficher un avertissement (« Informations complémentaires » puis « Exécuter quand même »).

## Fonctionnalités disponibles

**Services et infrastructure**

- [x] Démarrage, arrêt et surveillance de MySQL, Redis, Mailpit, du serveur web et de PHP, sans processus orphelin
- [x] Journaux par service, ports de repli, alerte si un port est occupé par un autre programme
- [x] Fichier `hosts` modifié par un bloc balisé, avec une seule élévation UAC par lot
- [x] Serveur web au choix : Apache, Caddy, ou Caddy en façade d'Apache (`.htaccess`), avec un serveur par projet dans ce dernier mode et rechargement à chaud avec Caddy
- [x] PHP NTS en FastCGI : pool de 1 à 8 processus par version, une version de PHP par projet
- [x] HTTPS local par projet (mkcert), mêmes certificats pour Apache et Caddy
- [x] Installation de composants : catalogue, liste blanche de domaines, SHA-256 vérifié, installation atomique ; Apache à jour (dernier build, somme officielle) ; un échec n'arrête pas les autres composants (repli sur Caddy si Apache est indisponible) ; import depuis Laragon
- [x] Mode autonome (sans Laragon) et cohabitation avec Laragon

**Projets et outils**

- [x] Création de projets (Composer) ou projet PHP vide ; activation en `.test` ; retrait
- [x] Fiche projet : adresse, serveur, version de PHP, HTTPS, cache, console Astral, dossier
- [x] Console Astral (commandes autorisées : migrations, cache, génération de modèles, DAO, contrôleurs et migrations, aide de chaque commande) avec les couleurs du terminal
- [x] Cache des projets (astral-cache) : installation complète (provider et `.env`, pilote fichiers par défaut), choix du pilote dans la fiche (fichiers, mémoire, Redis), test du cache
- [x] Explorateur Redis (statistiques, clés, console en lecture seule par défaut)
- [x] Mailpit en un clic (navigateur ou fenêtre dédiée) ; tableau de bord avec la topologie réelle
- [x] Courrier : le courrier d'un projet peut être envoyé vers Mailpit en un clic (`.env`), message de test et retour à l'ancien réglage ; conseil HTTPS dans la fiche
- [x] Bases de données : section dédiée de la fiche projet (SQLite ou MySQL)
- [x] Adminer (thème rmsoft) ouvert sur la base du projet, sans mot de passe à saisir (jeton à usage unique, boucle locale seulement)
- [x] Création d'une base MySQL portant le nom du projet (utilisateur dédié, `.env` mis à jour), retour à SQLite, retour à MySQL, suppression de la base

**Application**

- [x] Thèmes clair et sombre, navigation au clavier, messages typés (info, succès, avertissement, erreur)
- [x] Mise à jour automatique signée (vérification, arrêt propre des services, relance)
- [x] Installeur par utilisateur (sans droits administrateur), icône de zone de notification, instance unique
- [x] Dossier de données réservé à votre compte (restriction automatique à la création, bouton dans Réglages pour une installation existante) ; MySQL à mémoire réduite

## Installation et configuration

### Installation

1. Télécharger `Rustral Studio_<version>_x64-setup.exe` (*Releases*) et le lancer : installation par utilisateur, sans droits administrateur. Si une ancienne installation « astral-dev » existe, l'installeur propose de la désinstaller (projets et données conservés).
2. Au premier lancement : **« Installer les composants (téléchargement) »** (ou « Importer depuis Laragon »). Les binaires sont installés dans le dossier `bin` du dossier de données.
3. **Tout démarrer**, puis **Projets → Nouveau projet** et **Activer** (Windows demande une autorisation administrateur pour le fichier `hosts`).
4. Pour une adresse en `https://`, installer **mkcert** depuis la page Composants puis approuver l'autorité locale sur demande.

Guide complet (premiers pas, HTTPS, sauvegarde et restauration des données, désinstallation, dépannage) : [`docs/GUIDE.md`](docs/GUIDE.md).

### Données et configuration

- **Dossier de données :** une nouvelle installation utilise `C:\rustral-studio` ; une installation existante continue d'utiliser `C:\astral-dev`, sans déplacement. Il contient `bin/`, `www/` (les projets), `data/` (MySQL, Redis, journaux, sites) et le fichier de configuration.
- **Fichier de configuration :** `rustral-studio.toml` (ou l'ancien `astral-dev.toml`), cherché dans cet ordre : variables `RUSTRAL_STUDIO_HOME` et `ASTRAL_DEV_HOME`, dossier courant et parents, `C:\rustral-studio`, `C:\astral-dev`. La page **Réglages** modifie les valeurs courantes (redémarrage de l'application pour les appliquer).

```toml
mode = "standalone"

[paths]
root = "C:/rustral-studio"
www  = "C:/rustral-studio/www"
data = "C:/rustral-studio/data"

[web]
mode = "apache"        # apache | caddy | caddy+apache
port = 80
tld  = "test"

[php]
version = "8.3"
workers = 2            # 1 à 8 processus par version

[mysql]
port = 3306
low_memory = true      # mémoire réduite ; false = réglages MySQL par défaut

[mailpit]
smtp = 1025
http = 8025

[adminer]
port = 8090            # service local, lancé à la demande
```

Aucun secret n'est stocké dans ce fichier (le mot de passe Redis est généré dans `data/secrets`). Les ports sont décalés automatiquement si un port standard est déjà pris (Laragon actif, par exemple).

- **Base de données d'un projet :** SQLite par défaut ; « Créer une base MySQL » crée la base et un utilisateur au nom du projet (mot de passe aléatoire écrit uniquement dans le `.env` du projet, sauvegarde `.env.astral-dev.bak`).
- **Sécurité du dossier de données :** il est réservé à votre compte, à SYSTEM et aux administrateurs ; pour une installation existante, **Réglages → Restreindre l'accès à mon compte**.
- **MySQL :** mémoire réduite par défaut (`low_memory = true` dans `[mysql]` : sans schéma de performance, tampon InnoDB de 64 Mo) ; `false` rétablit les réglages MySQL par défaut.
- **Mises à jour :** **Réglages → Vérifier les mises à jour**.
- **Désinstallation :** *Paramètres Windows → Applications*. Les projets, les données et le bloc `# astral-dev begin … end` du fichier `hosts` sont conservés volontairement.

### Depuis les sources

Prérequis : Rust (rustup, toolchain MSVC), Visual Studio Build Tools (charge C++), Node.js, WebView2.

```bash
npm install
npm run dev                                                    # tauri dev
cd src-tauri && cargo test --lib                               # tests
npx tauri build --config src-tauri/tauri.ci.conf.json          # installeur sans artefacts de mise à jour
```

Un installeur avec artefacts de mise à jour exige la clé de signature (jamais dans le dépôt) : `scripts/release-update.ps1 -KeyPath <clé>` construit, signe et prépare `latest.json` (publication manuelle assistée).

## Feuille de route

- [ ] Vérification de non-régression rapide de la dernière phase livrée
- [ ] Publication : clé de signature réelle des mises à jour, dépôt public `rustral-studio`, Releases
- [ ] Stabilisation : régression complète sur machine propre et avec Laragon, performances, revue de sécurité, documentation finale
- [ ] Gel des fonctionnalités, versions candidates `1.0.0-rc.N`, puis `1.0.0`
- [ ] Après la 1.0.0 : accès distant (ngrok), système de workers, installation de projets Laravel et Symfony, signature de code Windows, intégration continue complète, import de l'autorité mkcert dans Firefox, outils supplémentaires (Memcached, Node, Git, Python, Go), interface en anglais, gestion du `php.ini` par version

## Licence

[MIT](LICENSE) © 2026 astral-php
