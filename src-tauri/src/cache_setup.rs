//! « Utiliser Redis pour ce projet » (SPEC F-047/F-048, REDIS.md §3). Aucune écriture PHP : seulement le .env.
use crate::envfile;
use crate::error::AppError;
use crate::probe;
use crate::projects::env_value;
use serde::Serialize;
use std::path::Path;
use std::process::{Command, Stdio};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

const BACKUP: &str = ".env.astral-dev.bak";

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct CacheStatus {
    pub astral: bool,
    pub has_env: bool,
    pub driver: Option<String>,
    /// "astral-cache" (dépendance Composer) | "integre" (cache propre au projet, ex. shop) | "absent"
    pub support: &'static str,
    /// CacheServiceProvider listé dans config/dependencies.php
    pub provider_registered: bool,
    pub ext_redis: bool,
    pub redis_up: bool,
    pub redis_port: u16,
    pub has_backup: bool,
    /// astral-cache est installé mais pas terminé : provider non enregistré ou `CACHE_DRIVER` absent du `.env`.
    pub needs_setup: bool,
    /// Pilotes proposés dans la fiche (projets astral-cache) : disponibilité et raison.
    pub drivers: Vec<DriverInfo>,
}

/// Un pilote d'astral-cache tel que la fiche le présente.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct DriverInfo {
    pub id: &'static str,
    pub label: &'static str,
    pub available: bool,
    /// Pourquoi il est indisponible, ou mise en garde s'il est disponible.
    pub note: Option<String>,
}

/// Pilotes que Rustral Studio sait configurer. `core` (migration) est masqué et `database` n'existe pas dans le paquet.
pub const SETTABLE_DRIVERS: [&str; 3] = ["file", "array", "redis"];

fn driver_list(ext_redis: bool, redis_up: bool, redis_port: u16) -> Vec<DriverInfo> {
    let redis_note = if !ext_redis {
        Some("l'extension PHP redis (ext-redis) est absente du PHP de ce projet".to_string())
    } else if !redis_up {
        Some(format!("Redis ne répond pas sur 127.0.0.1:{redis_port} : démarrez-le"))
    } else {
        None
    };
    vec![
        DriverInfo { id: "file", label: "Fichiers (défaut)", available: true, note: None },
        DriverInfo { id: "array", label: "Mémoire (array)", available: true, note: Some("sans persistance entre les requêtes : pour les tests".into()) },
        DriverInfo { id: "redis", label: "Redis", available: redis_note.is_none(), note: redis_note },
        DriverInfo { id: "memcache", label: "Memcache", available: false, note: Some("Memcached n'est pas fourni par Rustral Studio".into()) },
    ]
}

pub fn php_has_ext_redis(php: &Path) -> bool {
    let mut c = Command::new(php);
    c.arg("-m").stdin(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    c.creation_flags(0x0800_0000);
    c.output()
        .map(|o| String::from_utf8_lossy(&o.stdout).lines().any(|l| l.trim().eq_ignore_ascii_case("redis")))
        .unwrap_or(false)
}

pub fn detect_support(dir: &Path) -> &'static str {
    let dep = std::fs::read_to_string(dir.join("composer.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .map(|c| c.get("require").and_then(|r| r.get("astral-php/astral-cache")).is_some())
        .unwrap_or(false);
    if dep {
        "astral-cache"
    } else if dir.join("app").join("Cache").join("RedisCacheStore.php").is_file() {
        "integre"
    } else {
        "absent"
    }
}

pub fn status(dir: &Path, php: Option<&Path>, redis_port: u16) -> CacheStatus {
    let env = std::fs::read_to_string(dir.join(".env")).ok();
    let driver = env.as_deref().and_then(|t| env_value(t, "CACHE_DRIVER"));
    let support = detect_support(dir);
    let provider_registered = std::fs::read_to_string(dir.join("config").join("dependencies.php"))
        .map(|t| t.contains("CacheServiceProvider"))
        .unwrap_or(false);
    let ext_redis = php.map(php_has_ext_redis).unwrap_or(false);
    let redis_up = probe::redis_ping(redis_port);
    CacheStatus {
        astral: dir.join("bin").join("console").is_file(),
        has_env: env.is_some(),
        needs_setup: support == "astral-cache" && (!provider_registered || driver.as_deref().map_or(true, str::is_empty)),
        drivers: driver_list(ext_redis, redis_up, redis_port),
        driver,
        support,
        provider_registered,
        ext_redis,
        redis_up,
        redis_port,
        has_backup: dir.join(BACKUP).is_file(),
    }
}

fn refuse(msg: &str) -> Result<(), AppError> {
    Err(AppError::NotStartable(msg.into()))
}

/// Écrit CACHE_DRIVER=redis + REDIS_* (noms confirmés dans astral-cache). Sauvegarde le .env d'origine une seule fois.
/// `password` : mot de passe Redis (vide si Redis n'en demande pas) — il n'est jamais journalisé.
pub fn enable(dir: &Path, s: &CacheStatus, password: &str) -> Result<(), AppError> {
    if !s.astral {
        return refuse("ce dossier n'est pas un projet Astral (bin/console absent)");
    }
    if !s.has_env {
        return refuse(".env introuvable : copiez .env.example en .env d'abord");
    }
    if s.support == "absent" {
        return refuse("aucun cache compatible : installez astral-php/astral-cache (puis enregistrez CacheServiceProvider)");
    }
    if !s.ext_redis {
        return refuse("l'extension PHP redis (ext-redis) est absente du PHP actif");
    }
    if !s.redis_up {
        return refuse(&format!("Redis ne répond pas sur 127.0.0.1:{} — démarrez-le", s.redis_port));
    }
    let path = dir.join(".env");
    let text = std::fs::read_to_string(&path)?;
    let backup = dir.join(BACKUP);
    if !backup.exists() {
        std::fs::write(&backup, &text)?;
    }
    // astral-cache : enregistre le provider (config/dependencies.php, sauvegarde unique) s'il manque.
    if s.support == "astral-cache" && !s.provider_registered {
        register_provider(dir)?;
    }
    let port = s.redis_port.to_string();
    let out = envfile::set_keys(
        &text,
        &[
            ("CACHE_DRIVER", "redis"),
            ("REDIS_HOST", "127.0.0.1"),
            ("REDIS_PORT", &port),
            ("REDIS_PASSWORD", password),
            ("REDIS_DB", "0"),
        ],
    );
    std::fs::write(&path, out)?;
    Ok(())
}

/// Valeurs par défaut fusionnées dans le `.env` à l'installation (stub officiel du paquet) : jamais d'écrasement.
const CACHE_DEFAULTS: [(&str, &str); 3] = [("CACHE_DRIVER", "file"), ("CACHE_PREFIX", "astral:"), ("CACHE_TTL", "3600")];

/// Résumé de `prepare` pour l'interface.
#[derive(Serialize, Debug, Clone, PartialEq, Default)]
pub struct PrepareReport {
    pub provider_registered: bool,
    pub keys_added: Vec<String>,
}

/// Termine l'installation d'astral-cache (idempotent) : sauvegarde unique du `.env`, enregistrement du provider,
/// fusion SANS écrasement de `CACHE_DRIVER=file`, `CACHE_PREFIX`, `CACHE_TTL`. Refuse sans rien écrire si une condition manque.
pub fn prepare(dir: &Path, s: &CacheStatus) -> Result<PrepareReport, AppError> {
    if !s.astral {
        return refuse("ce dossier n'est pas un projet Astral (bin/console absent)").map(|_| PrepareReport::default());
    }
    if !s.has_env {
        return refuse(".env introuvable : copiez .env.example en .env d'abord").map(|_| PrepareReport::default());
    }
    if s.support != "astral-cache" {
        return refuse("astral-cache n'est pas installé dans ce projet").map(|_| PrepareReport::default());
    }
    let path = dir.join(".env");
    let text = std::fs::read_to_string(&path)?;
    // le fichier de dépendances est contrôlé AVANT toute écriture : rien n'est modifié s'il est inattendu
    let deps_path = dir.join("config").join("dependencies.php");
    let mut report = PrepareReport { provider_registered: false, keys_added: vec![] };
    if !s.provider_registered {
        let deps = std::fs::read_to_string(&deps_path).map_err(|_| AppError::NotStartable("config/dependencies.php introuvable".into()))?;
        if register_provider_text(&deps).is_none() {
            return refuse("config/dependencies.php n'a pas la forme attendue : ajoutez Astral\\Cache\\CacheServiceProvider::class à la main").map(|_| PrepareReport::default());
        }
    }
    let (new_env, added) = envfile::ensure_keys(&text, &CACHE_DEFAULTS);
    let backup = dir.join(BACKUP);
    if !backup.exists() {
        std::fs::write(&backup, &text)?;
    }
    if !s.provider_registered {
        register_provider(dir)?;
        report.provider_registered = true;
    }
    if !added.is_empty() {
        std::fs::write(&path, new_env)?;
    }
    report.keys_added = added;
    Ok(report)
}

/// Change le pilote d'un projet astral-cache : `file`, `array` ou `redis` (autres refusés). Termine l'installation si besoin.
/// Redis : contrôles `ext-redis` et serveur démarré, écrit `REDIS_*`. `password` : mot de passe Redis (jamais journalisé).
pub fn set_driver(dir: &Path, s: &CacheStatus, driver: &str, password: &str) -> Result<(), AppError> {
    if !SETTABLE_DRIVERS.contains(&driver) {
        return refuse(&format!("pilote « {driver} » non pris en charge (file, array ou redis)"));
    }
    if s.support != "astral-cache" {
        return refuse("le choix du pilote concerne les projets avec astral-cache (installez-le d'abord)");
    }
    if driver == "redis" {
        enable(dir, s, password)?; // contrôles Redis, provider et .env (sauvegarde unique)
        // préfixe et TTL par défaut, sans écraser l'existant
        let path = dir.join(".env");
        let text = std::fs::read_to_string(&path)?;
        let (merged, added) = envfile::ensure_keys(&text, &CACHE_DEFAULTS);
        if !added.is_empty() {
            std::fs::write(&path, merged)?;
        }
        return Ok(());
    }
    prepare(dir, s)?;
    let path = dir.join(".env");
    let text = std::fs::read_to_string(&path)?;
    std::fs::write(&path, envfile::set_keys(&text, &[("CACHE_DRIVER", driver)]))?;
    Ok(())
}

const PROVIDER_USE: &str = "use Astral\\Cache\\CacheServiceProvider;";
const DEPS_BACKUP: &str = "dependencies.php.astral-dev.bak";

/// Ajoute `use …CacheServiceProvider;` et `CacheServiceProvider::class,` à `config/dependencies.php`.
/// `None` si le fichier n'a pas la forme attendue (`return [ … ];`) : on ne devine pas.
pub fn register_provider_text(text: &str) -> Option<String> {
    if text.contains("CacheServiceProvider") {
        return None;
    }
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let ret = lines.iter().position(|l| l.trim_start().starts_with("return ["))?;
    let end = lines.iter().rposition(|l| l.trim() == "];")?;
    if end <= ret {
        return None;
    }
    let last_use = lines[..ret].iter().rposition(|l| l.trim_start().starts_with("use "));
    let decl = lines.iter().position(|l| l.contains("declare(strict_types"))?;
    let mut out: Vec<String> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if i == end {
            // avant `];` : provider en dernier de la liste
            out.push(format!("    CacheServiceProvider::class,{nl}"));
        }
        out.push((*l).to_string());
        match last_use {
            Some(u) if i == u => out.push(format!("{PROVIDER_USE}{nl}")),
            None if i == decl => out.push(format!("{nl}{PROVIDER_USE}{nl}")),
            _ => {}
        }
    }
    Some(out.concat())
}

/// Écrit la modification dans le projet (sauvegarde `config/dependencies.php.astral-dev.bak` une seule fois).
pub fn register_provider(dir: &Path) -> Result<(), AppError> {
    let path = dir.join("config").join("dependencies.php");
    let text = std::fs::read_to_string(&path)
        .map_err(|_| AppError::NotStartable("config/dependencies.php introuvable".into()))?;
    let new = register_provider_text(&text).ok_or_else(|| {
        AppError::NotStartable(
            "config/dependencies.php n'a pas la forme attendue : ajoutez Astral\\Cache\\CacheServiceProvider::class à la main".into(),
        )
    })?;
    let backup = dir.join("config").join(DEPS_BACKUP);
    if !backup.exists() {
        std::fs::write(&backup, &text)?;
    }
    std::fs::write(&path, new)?;
    Ok(())
}

/// Retour arrière : remet le driver d'origine (celui de la sauvegarde, jamais « redis » → « file »).
/// Les clés REDIS_* restent en place (inoffensives hors CACHE_DRIVER=redis).
pub fn disable(dir: &Path) -> Result<String, AppError> {
    let path = dir.join(".env");
    let text = std::fs::read_to_string(&path).map_err(|_| AppError::NotStartable(".env introuvable".into()))?;
    let previous = std::fs::read_to_string(dir.join(BACKUP))
        .ok()
        .and_then(|b| env_value(&b, "CACHE_DRIVER"))
        .filter(|d| !d.is_empty() && !d.eq_ignore_ascii_case("redis"))
        .unwrap_or_else(|| "file".into());
    std::fs::write(&path, envfile::set_keys(&text, &[("CACHE_DRIVER", &previous)]))?;
    Ok(previous)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok_status() -> CacheStatus {
        CacheStatus {
            astral: true, has_env: true, driver: Some("file".into()), support: "astral-cache",
            provider_registered: true, ext_redis: true, redis_up: true, redis_port: 6379, has_backup: false,
            needs_setup: false, drivers: vec![],
        }
    }

    fn project(tag: &str, env: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("astral-dev-cache-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(d.join("bin")).unwrap();
        std::fs::write(d.join("bin/console"), "").unwrap();
        std::fs::write(d.join(".env"), env).unwrap();
        d
    }

    #[test]
    fn enable_writes_keys_backs_up_once_and_disable_restores_driver() {
        let d = project("cycle", "APP_NAME=x\nCACHE_DRIVER=array\n");
        enable(&d, &ok_status(), "").unwrap();
        let env = std::fs::read_to_string(d.join(".env")).unwrap();
        assert!(env.contains("CACHE_DRIVER=redis\n") && env.contains("REDIS_HOST=127.0.0.1\n") && env.contains("REDIS_PORT=6379\n"));
        assert!(env.contains("REDIS_DB=0") && env.starts_with("APP_NAME=x\n"));
        enable(&d, &ok_status(), "").unwrap(); // idempotent, sauvegarde d'origine conservée
        assert_eq!(std::fs::read_to_string(d.join(BACKUP)).unwrap(), "APP_NAME=x\nCACHE_DRIVER=array\n");
        assert_eq!(disable(&d).unwrap(), "array");
        assert!(env_value(&std::fs::read_to_string(d.join(".env")).unwrap(), "CACHE_DRIVER").as_deref() == Some("array"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    const DEPS: &str = "<?php\n\ndeclare(strict_types=1);\n\nuse App\\Providers\\AppServiceProvider;\nuse Core\\Providers\\FrameworkServiceProvider;\n\nreturn [\n    FrameworkServiceProvider::class,\n    AppServiceProvider::class,\n];\n";

    #[test]
    fn registers_the_provider_in_dependencies_php() {
        let out = register_provider_text(DEPS).unwrap();
        assert!(out.contains("use Astral\\Cache\\CacheServiceProvider;\n"));
        assert!(out.contains("    AppServiceProvider::class,\n    CacheServiceProvider::class,\n];"));
        assert!(out.find("use Astral").unwrap() > out.find("use Core").unwrap());
        assert!(register_provider_text(&out).is_none(), "idempotent");
        // fins de ligne Windows conservées
        let crlf = DEPS.replace('\n', "\r\n");
        let o = register_provider_text(&crlf).unwrap();
        assert!(o.contains("CacheServiceProvider::class,\r\n") && !o.contains("\n\n\r\n"));
        // forme inattendue : on ne devine pas
        assert!(register_provider_text("<?php\nreturn foo();\n").is_none());
    }

    #[test]
    fn enable_registers_provider_with_single_backup() {
        let d = project("prov", "CACHE_DRIVER=file\n");
        std::fs::create_dir_all(d.join("config")).unwrap();
        std::fs::write(d.join("config/dependencies.php"), DEPS).unwrap();
        let mut s = ok_status();
        s.provider_registered = false;
        enable(&d, &s, "").unwrap();
        let deps = std::fs::read_to_string(d.join("config/dependencies.php")).unwrap();
        assert!(deps.contains("CacheServiceProvider::class,"));
        assert_eq!(std::fs::read_to_string(d.join("config").join(DEPS_BACKUP)).unwrap(), DEPS);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn enable_writes_the_redis_password_when_given() {
        let d = project("pw", "CACHE_DRIVER=file\n");
        enable(&d, &ok_status(), "abc123").unwrap();
        let env = std::fs::read_to_string(d.join(".env")).unwrap();
        assert_eq!(env_value(&env, "REDIS_PASSWORD").as_deref(), Some("abc123"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn disable_never_returns_redis_and_defaults_to_file() {
        let d = project("dis", "CACHE_DRIVER=redis\n");
        assert_eq!(disable(&d).unwrap(), "file");
        std::fs::write(d.join(BACKUP), "CACHE_DRIVER=redis\n").unwrap();
        assert_eq!(disable(&d).unwrap(), "file");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn preconditions_block_any_write() {
        let d = project("pre", "CACHE_DRIVER=file\n");
        for mutate in [
            |s: &mut CacheStatus| s.astral = false,
            |s: &mut CacheStatus| s.has_env = false,
            |s: &mut CacheStatus| s.support = "absent",
            |s: &mut CacheStatus| s.ext_redis = false,
            |s: &mut CacheStatus| s.redis_up = false,
        ] {
            let mut s = ok_status();
            mutate(&mut s);
            assert!(enable(&d, &s, "").is_err());
        }
        assert_eq!(std::fs::read_to_string(d.join(".env")).unwrap(), "CACHE_DRIVER=file\n");
        assert!(!d.join(BACKUP).exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Réel : Redis (16381) + php.exe + phpredis lisent les valeurs écrites dans le .env. `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn enable_then_real_phpredis_uses_the_env() {
        use crate::{config::Config, paths::AppPaths, redis_client, services, supervisor::Supervisor};
        let mut cfg = Config::default();
        cfg.redis.port = 16381;
        cfg.paths.data = std::env::temp_dir().join(format!("astral-dev-c4-{}", std::process::id())).to_string_lossy().to_string();
        let paths = AppPaths::from_config(&cfg);
        let sup = Supervisor::new(services::build(&cfg, &paths), paths.logs());
        sup.start("redis").unwrap();

        let d = project("real", "APP_NAME=x\nCACHE_DRIVER=file\n");
        std::fs::write(d.join("composer.json"), r#"{"require":{"astral-php/astral-cache":"^1.0"}}"#).unwrap();
        let php = paths.php_exe().expect("php.exe");
        let st = status(&d, Some(&php), 16381);
        assert!(st.ext_redis && st.redis_up && st.support == "astral-cache", "{st:?}");
        enable(&d, &st, "").unwrap();

        let script = "$e=parse_ini_file('.env'); $r=new Redis(); \
            $r->connect($e['REDIS_HOST'],(int)$e['REDIS_PORT']); \
            if($e['REDIS_PASSWORD']!==''){$r->auth($e['REDIS_PASSWORD']);} $r->select((int)$e['REDIS_DB']); \
            $r->set('astral:cache:probe','ok'); echo $e['CACHE_DRIVER'];";
        let mut out = vec![];
        let code = crate::console::run(&php, &["-r".into(), script.into()], &d, None, |_, l| out.push(l)).unwrap();
        assert_eq!((code, out.join("")), (0, "redis".to_string()));
        let t = redis_client::Target::new(16381);
        assert_eq!(redis_client::get(&t, "astral:cache:probe").unwrap().value, serde_json::json!("ok"));
        assert_eq!(redis_client::flush_prefix(&t, "astral:cache:").unwrap(), 1);

        assert_eq!(disable(&d).unwrap(), "file");
        sup.stop("redis").unwrap();
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn detects_cache_support() {
        let d = project("sup", "");
        assert_eq!(detect_support(&d), "absent");
        std::fs::create_dir_all(d.join("app/Cache")).unwrap();
        std::fs::write(d.join("app/Cache/RedisCacheStore.php"), "").unwrap();
        assert_eq!(detect_support(&d), "integre");
        std::fs::write(d.join("composer.json"), r#"{"require":{"astral-php/astral-cache":"^1.0"}}"#).unwrap();
        assert_eq!(detect_support(&d), "astral-cache");
        std::fs::remove_dir_all(&d).unwrap();
    }

    fn astral_project(tag: &str, env: &str, with_deps: bool) -> std::path::PathBuf {
        let d = project(tag, env);
        std::fs::write(d.join("composer.json"), r#"{"require":{"astral-php/astral-cache":"^2.0"}}"#).unwrap();
        if with_deps {
            std::fs::create_dir_all(d.join("config")).unwrap();
            std::fs::write(d.join("config/dependencies.php"), DEPS).unwrap();
        }
        d
    }

    fn status_of(d: &std::path::Path) -> CacheStatus {
        let mut s = status(d, None, 1); // pas de PHP ni de Redis : seuls les fichiers comptent
        s.ext_redis = true;
        s.redis_up = true;
        s
    }

    #[test]
    fn prepare_registers_the_provider_and_merges_file_defaults_without_overwriting() {
        let d = astral_project("prep", "APP_NAME=x\nCACHE_TTL=120\n", true);
        let s = status_of(&d);
        assert!(s.needs_setup && !s.provider_registered && s.driver.is_none());
        let r = prepare(&d, &s).unwrap();
        assert!(r.provider_registered);
        assert_eq!(r.keys_added, ["CACHE_DRIVER", "CACHE_PREFIX"], "CACHE_TTL déjà présent : conservé");
        let env = std::fs::read_to_string(d.join(".env")).unwrap();
        assert!(env.contains("CACHE_TTL=120\n") && env.contains("CACHE_DRIVER=file\n") && env.contains("CACHE_PREFIX=astral:\n") && env.starts_with("APP_NAME=x\n"));
        assert!(std::fs::read_to_string(d.join("config/dependencies.php")).unwrap().contains("CacheServiceProvider::class,"));
        assert_eq!(std::fs::read_to_string(d.join(BACKUP)).unwrap(), "APP_NAME=x\nCACHE_TTL=120\n", "sauvegarde du .env d'origine");
        // idempotent : plus rien à faire, sauvegardes inchangées
        let s2 = status_of(&d);
        assert!(!s2.needs_setup);
        let again = prepare(&d, &s2).unwrap();
        assert_eq!((again.provider_registered, again.keys_added.len()), (false, 0));
        assert_eq!(std::fs::read_to_string(d.join("config").join(DEPS_BACKUP)).unwrap(), DEPS);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn prepare_refuses_without_writing_anything() {
        // dependencies.php inattendu : ni .env, ni sauvegarde, ni provider ne sont touchés
        let d = astral_project("prep-bad", "APP_NAME=x\n", false);
        std::fs::create_dir_all(d.join("config")).unwrap();
        std::fs::write(d.join("config/dependencies.php"), "<?php\nreturn foo();\n").unwrap();
        assert!(prepare(&d, &status_of(&d)).unwrap_err().to_string().contains("forme attendue"));
        assert_eq!(std::fs::read_to_string(d.join(".env")).unwrap(), "APP_NAME=x\n");
        assert!(!d.join(BACKUP).exists());
        // paquet absent
        let none = project("prep-none", "APP_NAME=x\n");
        assert!(prepare(&none, &status_of(&none)).unwrap_err().to_string().contains("n'est pas installé"));
        for x in [d, none] {
            std::fs::remove_dir_all(x).unwrap();
        }
    }

    #[test]
    fn set_driver_accepts_file_array_redis_only() {
        let d = astral_project("drv", "APP_NAME=x\n", true);
        let s = status_of(&d);
        set_driver(&d, &s, "array", "").unwrap();
        assert_eq!(env_value(&std::fs::read_to_string(d.join(".env")).unwrap(), "CACHE_DRIVER").as_deref(), Some("array"));
        let s = status_of(&d);
        assert!(s.provider_registered, "le changement de pilote termine l'installation");
        set_driver(&d, &s, "file", "").unwrap();
        assert_eq!(env_value(&std::fs::read_to_string(d.join(".env")).unwrap(), "CACHE_DRIVER").as_deref(), Some("file"));
        set_driver(&d, &status_of(&d), "redis", "pw1").unwrap();
        let env = std::fs::read_to_string(d.join(".env")).unwrap();
        assert!(env.contains("CACHE_DRIVER=redis\n") && env.contains("REDIS_PASSWORD=pw1\n") && env.contains("CACHE_PREFIX=astral:\n") && env.contains("CACHE_TTL=3600\n"));
        for bad in ["core", "memcache", "database", "FILE", "file;rm", ""] {
            assert!(set_driver(&d, &status_of(&d), bad, "").is_err(), "{bad:?} doit être refusé");
        }
        // redis sans serveur : refus et .env intact
        let before = std::fs::read_to_string(d.join(".env")).unwrap();
        let mut down = status_of(&d);
        down.redis_up = false;
        assert!(set_driver(&d, &down, "redis", "").is_err());
        assert_eq!(std::fs::read_to_string(d.join(".env")).unwrap(), before);
        // projet sans astral-cache : refus
        let none = project("drv-none", "APP_NAME=x\n");
        assert!(set_driver(&none, &status_of(&none), "file", "").is_err());
        for x in [d, none] {
            std::fs::remove_dir_all(x).unwrap();
        }
    }

    #[test]
    fn driver_list_explains_what_is_unavailable() {
        let l = driver_list(true, true, 6379);
        let get = |id: &str| l.iter().find(|d| d.id == id).unwrap();
        assert!(get("file").available && get("array").available && get("redis").available);
        assert!(get("array").note.as_deref().unwrap().contains("sans persistance"));
        assert!(!get("memcache").available && get("memcache").note.as_deref().unwrap().contains("Memcached"));
        assert!(l.iter().all(|d| d.id != "core" && d.id != "database"), "core masqué, database inexistant");
        assert!(driver_list(false, true, 6379).iter().find(|d| d.id == "redis").unwrap().note.as_deref().unwrap().contains("ext-redis"));
        assert!(driver_list(true, false, 6380).iter().find(|d| d.id == "redis").unwrap().note.as_deref().unwrap().contains("6380"));
    }

    /// Réel (ignoré par défaut) : le script de test de l'application, exécuté avec php.exe contre le VRAI astral-cache
    /// (dépôt `components-astral/astral-cache`, `vendor/` installé), pour les pilotes `file` et `array`.
    #[test]
    #[ignore]
    fn real_astral_cache_file_and_array_drivers() {
        let php = std::env::var("ASTRAL_TEST_PHP").unwrap_or_else(|_| {
            let d = std::fs::read_dir("C:/astral-dev/bin/php").unwrap().flatten().map(|e| e.path()).filter(|p| p.join("php.exe").is_file() && p.to_string_lossy().contains("8.3")).last().unwrap();
            d.join("php.exe").to_string_lossy().to_string()
        });
        let repo = std::env::var("ASTRAL_TEST_CACHE_REPO").unwrap_or_else(|_| "D:/laragon/www/components-astral/astral-cache".into());
        let tmp = std::env::temp_dir().join(format!("rs-cache-real-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        for driver in ["file", "array"] {
            let mut c = Command::new(&php);
            c.arg("-r").arg(crate::commands::cache::TEST_SCRIPT).current_dir(&repo)
                .env("RS_DRIVER", driver).env("RS_PREFIX", "astral:").env("RS_PATH", tmp.to_string_lossy().replace('\\', "/"))
                .env("RH", "127.0.0.1").env("RP", "6379").env("RPW", "").env("RDB", "0");
            #[cfg(windows)]
            c.creation_flags(0x0800_0000);
            let out = c.output().unwrap();
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            assert_eq!(text, "OK", "{driver} : {text} {}", String::from_utf8_lossy(&out.stderr));
        }
        std::fs::remove_dir_all(&tmp).unwrap();
    }
}
