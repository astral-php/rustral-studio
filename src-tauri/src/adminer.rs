//! Adminer (ADR-021, SPEC F-170 à F-172) : service géré `php -S 127.0.0.1:<port>` démarré à la demande, dossier de
//! travail propre (`<data>/adminer`), connexion par jeton à usage unique : aucun formulaire ni mot de passe exposé.
//!
//! Disposition de `<data>/adminer` :
//! - `docroot/`        routeur (`index.php`), plugin, `adminer.php`, `adminer.css` : régénérés à chaque démarrage ;
//! - `tokens/`         jetons à usage unique (60 s) écrits par `write_token` ;
//! - `sessions/`       sessions Rustral (cookie `rs_sid`), supprimées à chaque démarrage et à l'expiration ;
//! - `php-sessions/`   sessions PHP d'Adminer.
use crate::config::Config;
use crate::error::AppError;
use crate::paths::{slash, AppPaths};
use crate::projects;
use crate::services::{Cleanup, Launch, Preflight, ServiceRole, ServiceSpec, Stop};
use std::path::{Path, PathBuf};

const INDEX_PHP: &str = include_str!("../adminer/index.php");
const COMMON_PHP: &str = include_str!("../adminer/rs-common.php");
const PLUGIN_PHP: &str = include_str!("../adminer/rustral-login.php");

/// Durée de vie d'un jeton d'ouverture (secondes).
pub const TOKEN_TTL_SECS: u64 = 60;

pub fn dir(paths: &AppPaths) -> PathBuf {
    paths.data.join("adminer")
}

pub fn docroot(paths: &AppPaths) -> PathBuf {
    dir(paths).join("docroot")
}

/// Cible d'une ouverture d'Adminer, calculée à partir du projet (jamais d'une valeur fournie par l'interface).
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    Sqlite { file: String },
    Mysql { port: u16, db: String, user: String, password: String },
}

impl Target {
    /// Champs du jeton : (pilote Adminer, serveur, utilisateur, mot de passe, base ou fichier).
    fn fields(&self) -> (&'static str, String, String, String, String) {
        match self {
            Target::Sqlite { file } => ("sqlite", String::new(), String::new(), String::new(), file.clone()),
            Target::Mysql { port, db, user, password } => ("server", format!("127.0.0.1:{port}"), user.clone(), password.clone(), db.clone()),
        }
    }
}

fn io(e: std::io::Error) -> AppError {
    AppError::Io(e.to_string())
}

/// Adresse d'ouverture : le jeton est un identifiant opaque d'un fichier local, jamais un mot de passe.
pub fn open_url(port: u16, token: &str) -> String {
    format!("http://127.0.0.1:{port}/?rs={token}")
}

/// Arguments de `php.exe` pour le service (partagés avec les tests réels).
pub fn php_args(cfg: &Config, paths: &AppPaths) -> Vec<String> {
    let root = docroot(paths);
    vec![
        "-d".into(),
        format!("session.save_path={}", slash(&dir(paths).join("php-sessions"))),
        "-S".into(),
        format!("127.0.0.1:{}", cfg.adminer.port),
        "-t".into(),
        slash(&root),
        slash(&root.join("index.php")),
    ]
}

fn write_if_changed(path: &Path, content: &[u8]) -> Result<(), AppError> {
    if std::fs::read(path).map_or(false, |cur| cur == content) {
        return Ok(());
    }
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(io)?;
    }
    std::fs::write(path, content).map_err(io)
}

fn purge(dir: &Path) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            if e.path().is_file() {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

/// Prépare le dossier de travail avant le lancement : refuse si Adminer n'est pas installé ; régénère le routeur, le
/// plugin et les copies d'`adminer.php` / `adminer.css` ; supprime les jetons et sessions d'une exécution précédente.
pub fn prepare(paths: &AppPaths) -> Result<(), String> {
    let bin = paths.root.join("bin").join("adminer");
    let script = bin.join("adminer.php");
    if !script.is_file() {
        return Err("Adminer n'est pas installé : installez-le depuis la page Composants (Adminer).".into());
    }
    let (base, root) = (dir(paths), docroot(paths));
    for d in [root.join("adminer-plugins"), base.join("tokens"), base.join("sessions"), base.join("php-sessions")] {
        std::fs::create_dir_all(&d).map_err(|e| format!("{} : {e}", d.display()))?;
    }
    let run = || -> Result<(), AppError> {
        write_if_changed(&root.join("index.php"), INDEX_PHP.as_bytes())?;
        write_if_changed(&root.join("rs-common.php"), COMMON_PHP.as_bytes())?;
        write_if_changed(&root.join("adminer-plugins").join("rustral-login.php"), PLUGIN_PHP.as_bytes())?;
        write_if_changed(&root.join("adminer.php"), &std::fs::read(&script).map_err(io)?)?;
        let css = bin.join("adminer.css");
        if css.is_file() {
            write_if_changed(&root.join("adminer.css"), &std::fs::read(&css).map_err(io)?)?;
        } else {
            let _ = std::fs::remove_file(root.join("adminer.css"));
        }
        Ok(())
    };
    run().map_err(|e| e.to_string())?;
    for d in ["tokens", "sessions", "php-sessions"] {
        purge(&base.join(d));
    }
    Ok(())
}

/// Spécification du service (rôle `OnDemand` : jamais lancé par « Tout démarrer »).
pub fn spec(cfg: &Config, paths: &AppPaths) -> ServiceSpec {
    let php = paths
        .active_php()
        .map(|d| d.join("php.exe"))
        .filter(|p| p.is_file())
        .ok_or_else(|| "PHP introuvable : installez une version de PHP (page Composants)".to_string());
    let launch = php.map(|program| Launch {
        program,
        args: php_args(cfg, paths),
        cwd: docroot(paths),
        write_files: vec![],
        init: None,
        env: vec![("RS_PORT".into(), cfg.adminer.port.to_string())],
    });
    let p = paths.clone();
    let preflight: Preflight = std::sync::Arc::new(move || prepare(&p));
    // à l'arrêt : plus aucun jeton ni session (la session contient le mot de passe MySQL du projet)
    let base = dir(paths);
    let cleanup: Cleanup = std::sync::Arc::new(move || {
        for d in ["tokens", "sessions", "php-sessions"] {
            purge(&base.join(d));
        }
    });
    ServiceSpec {
        id: "adminer",
        name: "Adminer",
        port: Some(cfg.adminer.port),
        meta: format!("port {} · à la demande", cfg.adminer.port),
        enabled: paths.standalone,
        start_timeout_secs: 15,
        runtime: false,
        extra_ports: vec![],
        role: ServiceRole::OnDemand,
        pool: None,
        preflight: Some(preflight),
        launch,
        stop: Stop::KillAndClean(cleanup),
    }
}

/// Dernier segment de chemin (Windows : retire le préfixe verbatim `\\?\` de `canonicalize`, barres obliques).
fn plain_path(p: &Path) -> String {
    let s = p.to_string_lossy().to_string();
    s.strip_prefix(r"\\?\").unwrap_or(&s).replace('\\', "/")
}

/// Fichier SQLite du projet : relatif à la racine du projet (comme le starter), sans `..`, existant, **sous** le projet.
fn resolve_sqlite(project_dir: &Path, rel: &str) -> Result<Target, AppError> {
    let rel = rel.trim_start_matches(['/', '\\']);
    if rel.is_empty() || rel.replace('\\', "/").split('/').any(|c| c == ".." || c.contains(':')) {
        return Err(AppError::Config(format!("DB_DATABASE invalide : {rel}")));
    }
    let file = project_dir.join(rel);
    if !file.is_file() {
        return Err(AppError::NotStartable(format!("fichier SQLite absent ({rel}) : il est créé par « migrate » (fiche du projet)")));
    }
    let canon = std::fs::canonicalize(&file).map_err(io)?;
    let base = std::fs::canonicalize(project_dir).map_err(io)?;
    if !canon.starts_with(&base) {
        return Err(AppError::Config("le fichier SQLite doit se trouver dans le dossier du projet".into()));
    }
    Ok(Target::Sqlite { file: plain_path(&canon) })
}

/// Cible d'Adminer d'après le `.env` du projet. Seuls SQLite (fichier du projet) et le MySQL **local** sont pris en charge.
pub fn target_from_env(project_dir: &Path, env: &str) -> Result<Target, AppError> {
    let get = |k: &str| projects::env_value(env, k).filter(|v| !v.is_empty());
    let driver = get("DB_DRIVER").unwrap_or_else(|| "sqlite".into()).to_lowercase();
    match driver.as_str() {
        "sqlite" => {
            let rel = get("DB_DATABASE").ok_or_else(|| AppError::Config("DB_DATABASE absent du .env".into()))?;
            resolve_sqlite(project_dir, &rel)
        }
        "mysql" | "mariadb" => {
            let host = get("DB_HOST").unwrap_or_else(|| "127.0.0.1".into());
            if !["127.0.0.1", "localhost"].contains(&host.as_str()) {
                return Err(AppError::NotStartable(format!("Adminer n'ouvre que le MySQL local (DB_HOST = {host})")));
            }
            let port = match get("DB_PORT") {
                Some(p) => p.parse::<u16>().map_err(|_| AppError::Config(format!("DB_PORT invalide : {p}")))?,
                None => 3306,
            };
            let db = get("DB_DATABASE").ok_or_else(|| AppError::Config("DB_DATABASE absent du .env".into()))?;
            if db.len() > 64 || !db.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '$') {
                return Err(AppError::Config(format!("nom de base invalide : {db}")));
            }
            let user = get("DB_USERNAME").unwrap_or_else(|| "root".into());
            let password = projects::env_value(env, "DB_PASSWORD").unwrap_or_default();
            Ok(Target::Mysql { port, db, user, password })
        }
        other => Err(AppError::NotStartable(format!("pilote « {other} » non pris en charge par Adminer ici (SQLite ou MySQL)"))),
    }
}

/// Écrit un jeton à usage unique (256 bits aléatoires) et le renvoie. Valable `TOKEN_TTL_SECS` secondes.
pub fn write_token(paths: &AppPaths, target: &Target) -> Result<String, AppError> {
    let mut buf = [0u8; 32];
    getrandom::fill(&mut buf).map_err(|e| AppError::Io(format!("générateur aléatoire indisponible : {e}")))?;
    let token: String = buf.iter().map(|b| format!("{b:02x}")).collect();
    let (driver, server, user, password, db) = target.fields();
    let expires = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| AppError::Io(e.to_string()))?
        .as_secs()
        + TOKEN_TTL_SECS;
    let json = serde_json::json!({ "driver": driver, "server": server, "user": user, "password": password, "db": db, "expires": expires });
    let dir = dir(paths).join("tokens");
    std::fs::create_dir_all(&dir).map_err(io)?;
    std::fs::write(dir.join(format!("{token}.json")), json.to_string()).map_err(io)?;
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rs-adminer-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn paths_in(root: &Path) -> (Config, AppPaths) {
        let cfg = Config::standalone(&root.to_string_lossy().replace('\\', "/"), false, |_| false);
        let p = AppPaths::from_config(&cfg);
        (cfg, p)
    }

    #[test]
    fn sqlite_target_is_resolved_under_the_project_only() {
        let t = tmp("sqlite");
        let project = t.join("demo");
        std::fs::create_dir_all(project.join("database")).unwrap();
        std::fs::write(project.join("database/demo.sqlite"), b"x").unwrap();
        std::fs::write(t.join("secret.sqlite"), b"x").unwrap();
        let ok = target_from_env(&project, "DB_DRIVER=sqlite\nDB_DATABASE=database/demo.sqlite\n").unwrap();
        match ok {
            Target::Sqlite { file } => assert!(file.ends_with("demo/database/demo.sqlite") && !file.contains('\\') && !file.starts_with("//?/")),
            other => panic!("{other:?}"),
        }
        // pilote par défaut : sqlite ; barre oblique initiale retirée comme le fait le starter
        assert!(target_from_env(&project, "DB_DATABASE=/database/demo.sqlite").is_ok());
        for bad in ["../secret.sqlite", "database/../../secret.sqlite", "C:/Windows/win.ini", "database\\..\\..\\secret.sqlite"] {
            assert!(target_from_env(&project, &format!("DB_DRIVER=sqlite\nDB_DATABASE={bad}\n")).is_err(), "{bad}");
        }
        assert!(matches!(target_from_env(&project, "DB_DATABASE=database/absent.sqlite"), Err(AppError::NotStartable(_))), "fichier absent");
        assert!(target_from_env(&project, "DB_DRIVER=sqlite\n").is_err(), "DB_DATABASE manquant");
        std::fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn mysql_target_is_local_only_and_validated() {
        let p = Path::new("C:/inexistant");
        let env = "DB_DRIVER=mysql\nDB_HOST=127.0.0.1\nDB_PORT=3307\nDB_DATABASE=demo_app\nDB_USERNAME=demo_app\nDB_PASSWORD=\"s3cret\"\n";
        assert_eq!(
            target_from_env(p, env).unwrap(),
            Target::Mysql { port: 3307, db: "demo_app".into(), user: "demo_app".into(), password: "s3cret".into() }
        );
        // valeurs par défaut du starter : root sans mot de passe sur 3306
        assert_eq!(
            target_from_env(p, "DB_DRIVER=mysql\nDB_DATABASE=x\n").unwrap(),
            Target::Mysql { port: 3306, db: "x".into(), user: "root".into(), password: String::new() }
        );
        assert!(matches!(target_from_env(p, "DB_DRIVER=mysql\nDB_HOST=db.exemple.com\nDB_DATABASE=x\n"), Err(AppError::NotStartable(_))), "hôte distant refusé");
        assert!(target_from_env(p, "DB_DRIVER=mysql\nDB_DATABASE=x;drop\n").is_err(), "nom de base invalide");
        assert!(target_from_env(p, "DB_DRIVER=mysql\nDB_PORT=abc\nDB_DATABASE=x\n").is_err());
        assert!(matches!(target_from_env(p, "DB_DRIVER=pgsql\nDB_DATABASE=x\n"), Err(AppError::NotStartable(_))));
    }

    #[test]
    fn token_is_random_single_file_and_carries_the_target_without_the_url() {
        let t = tmp("token");
        let (cfg, paths) = paths_in(&t);
        let target = Target::Mysql { port: 3307, db: "demo".into(), user: "demo".into(), password: "pw".into() };
        let a = write_token(&paths, &target).unwrap();
        let b = write_token(&paths, &target).unwrap();
        assert_ne!(a, b);
        assert!(a.len() == 64 && a.chars().all(|c| c.is_ascii_hexdigit()));
        let f = dir(&paths).join("tokens").join(format!("{a}.json"));
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(f).unwrap()).unwrap();
        assert_eq!((v["driver"].as_str(), v["server"].as_str(), v["db"].as_str()), (Some("server"), Some("127.0.0.1:3307"), Some("demo")));
        assert!(v["expires"].as_u64().unwrap() > 0);
        let url = open_url(cfg.adminer.port, &a);
        assert_eq!(url, format!("http://127.0.0.1:8090/?rs={a}"));
        assert!(!url.contains("pw"), "le mot de passe n'est jamais dans l'adresse");
        std::fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn prepare_refuses_without_adminer_then_generates_the_workdir_and_purges_secrets() {
        let t = tmp("prepare");
        let (cfg, paths) = paths_in(&t);
        assert!(prepare(&paths).unwrap_err().contains("n'est pas installé"));
        let bin = paths.root.join("bin").join("adminer");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("adminer.php"), "<?php // adminer").unwrap();
        std::fs::write(bin.join("adminer.css"), "/* css */").unwrap();
        // jeton et session d'une exécution précédente
        let stale = write_token(&paths, &Target::Sqlite { file: "C:/x.sqlite".into() }).unwrap();
        std::fs::create_dir_all(dir(&paths).join("sessions")).unwrap();
        std::fs::write(dir(&paths).join("sessions").join("old.json"), "{}").unwrap();
        prepare(&paths).unwrap();
        let root = docroot(&paths);
        for f in ["index.php", "rs-common.php", "adminer.php", "adminer.css", "adminer-plugins/rustral-login.php"] {
            assert!(root.join(f).is_file(), "{f}");
        }
        assert!(!dir(&paths).join("tokens").join(format!("{stale}.json")).exists(), "jeton purgé");
        assert!(!dir(&paths).join("sessions").join("old.json").exists(), "session purgée");
        // les fichiers livrés portent les protections (contrôle de l'hôte, cible imposée, jeton à usage unique)
        let idx = std::fs::read_to_string(root.join("index.php")).unwrap();
        assert!(idx.contains("Hôte refusé") && idx.contains("@unlink($f)") && idx.contains("Cible non autorisée"));
        let args = php_args(&cfg, &paths);
        assert!(args.contains(&"127.0.0.1:8090".to_string()), "boucle locale seulement : {args:?}");
        assert!(!args.iter().any(|a| a.contains("0.0.0.0")));
        std::fs::remove_dir_all(&t).unwrap();
    }

    /// Test réel (ignoré par défaut) : service géré par le superviseur, parcours complet par jeton avec `curl`, arrêt propre.
    /// Prérequis : `C:/astral-dev-test-p7` avec `bin/adminer` installé (test `real_adminer_install_…`) et une jonction
    /// `bin/php` vers des versions de PHP installées (lecture seule).
    #[test]
    #[ignore]
    fn real_adminer_service_token_flow() {
        use crate::supervisor::Supervisor;
        let root = std::env::var("ASTRAL_TEST_ROOT").unwrap_or_else(|_| "C:/astral-dev-test-p7".into());
        let mut cfg = Config::standalone(&root, false, |_| false);
        cfg.adminer.port = 18092;
        let paths = AppPaths::from_config(&cfg);
        let port = cfg.adminer.port;
        let project = paths.www.join("demo");
        std::fs::create_dir_all(project.join("database")).unwrap();
        let php = paths.active_php().expect("PHP").join("php.exe");
        let db = project.join("database").join("demo.sqlite");
        let _ = std::fs::remove_file(&db);
        let out = std::process::Command::new(&php)
            .args(["-r", &format!("$p=new PDO('sqlite:{}');$p->exec('CREATE TABLE users(id INTEGER PRIMARY KEY,name TEXT)');", slash(&db))])
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        std::fs::write(project.join(".env"), "DB_DRIVER=sqlite\nDB_DATABASE=database/demo.sqlite\n").unwrap();

        let curl = |args: &[&str]| -> (u16, String) {
            let mut a = vec!["-s", "--max-time", "20", "-o", "-", "-w", "\n%{http_code}"];
            a.extend_from_slice(args);
            let o = std::process::Command::new("curl").args(&a).output().expect("curl");
            let text = String::from_utf8_lossy(&o.stdout).to_string();
            let (body, code) = text.rsplit_once('\n').unwrap_or((&text, "0"));
            (code.trim().parse().unwrap_or(0), body.to_string())
        };
        let jar = std::env::temp_dir().join(format!("rs-jar-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&jar);
        let jar_s = jar.to_string_lossy().to_string();
        let base = format!("http://127.0.0.1:{port}");

        let sup = Supervisor::new(crate::services::build(&cfg, &paths), paths.logs());
        std::fs::create_dir_all(paths.logs()).unwrap();
        sup.start("adminer").unwrap_or_else(|e| panic!("démarrage : {e}"));
        assert!(crate::probe::port_open(port), "le service écoute");

        // refus : sans session, hôte étranger, jeton invalide
        assert_eq!(curl(&[&format!("{base}/adminer.php")]).0, 403, "sans session");
        assert_eq!(curl(&["-H", "Host: evil.test", &format!("{base}/")]).0, 403, "hôte étranger");
        assert_eq!(curl(&[&format!("{base}/?rs=zz")]).0, 403, "jeton invalide");

        // ouverture par jeton (cible calculée d'après le .env), usage unique
        let target = target_from_env(&project, &std::fs::read_to_string(project.join(".env")).unwrap()).unwrap();
        let token = write_token(&paths, &target).unwrap();
        let (code, form) = curl(&["-c", &jar_s, "-b", &jar_s, &format!("{base}/?rs={token}")]);
        assert_eq!(code, 200, "{form}");
        assert!(form.contains("auth[driver]") && !form.contains("password\" value=\"s"), "{form}");
        assert_eq!(curl(&[&format!("{base}/?rs={token}")]).0, 403, "jeton rejoué");
        let dbp = match &target { Target::Sqlite { file } => file.clone(), _ => unreachable!() };
        let (code, _) = curl(&["-c", &jar_s, "-b", &jar_s, "-X", "POST", &format!("{base}/adminer.php"), "-d", "auth[driver]=sqlite", "-d", "auth[server]=", "-d", "auth[username]=", "-d", "auth[password]=x", "-d", &format!("auth[db]={dbp}")]);
        assert_eq!(code, 303, "connexion automatique");
        let (code, page) = curl(&["-c", &jar_s, "-b", &jar_s, &format!("{base}/adminer.php?sqlite=&username=&db={dbp}")]);
        assert_eq!(code, 200);
        assert!(page.contains("table=users") && page.contains("adminer.css"), "tables listées, thème chargé");
        assert_eq!(curl(&["-c", &jar_s, "-b", &jar_s, &format!("{base}/adminer.php?sqlite=&username=&db=C:/Windows/win.ini")]).0, 403, "autre fichier refusé");

        // arrêt propre : le port est libéré
        sup.stop("adminer").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(800));
        assert!(!crate::probe::port_open(port), "port libéré après l'arrêt");
        let left = |d: &str| std::fs::read_dir(dir(&paths).join(d)).map(|r| r.count()).unwrap_or(0);
        assert_eq!((left("sessions"), left("tokens")), (0, 0), "sessions et jetons supprimés à l'arrêt");
        let _ = std::fs::remove_file(&jar);
    }

    #[test]
    fn spec_is_on_demand_and_listens_on_loopback() {
        let t = tmp("spec");
        let (cfg, paths) = paths_in(&t);
        let s = spec(&cfg, &paths);
        assert!(s.role == ServiceRole::OnDemand && s.id == "adminer" && s.port == Some(8090) && s.enabled && s.preflight.is_some());
        assert!(s.launch.is_err(), "sans PHP installé : message d'erreur explicite");
        std::fs::remove_dir_all(&t).unwrap();
    }
}
