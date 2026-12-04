//! Commandes Tauri : cache Redis par projet.
use crate::error::AppError;
use std::sync::Arc;
use tauri::{State};
use crate::cache_setup;
use crate::probe;
use crate::projects;
use crate::services;
use super::{Ctx, blocking, spawn_job};

#[tauri::command]
pub(crate) async fn cache_status(ctx: State<'_, Arc<Ctx>>, project: String) -> Result<cache_setup::CacheStatus, AppError> {
    let c = ctx.inner().clone();
    blocking(move || {
        let dir = projects::project_dir(&c.paths.www, &project)?;
        Ok(cache_setup::status(&dir, c.php_exe_for(&project).as_deref(), c.cfg.redis.port))
    })
    .await
}

/// F-047 : active Redis pour un projet (écrit le .env après contrôles). `cache:clear` est lancé ensuite par l'UI.
#[tauri::command]
pub(crate) async fn cache_enable(ctx: State<'_, Arc<Ctx>>, project: String) -> Result<(), AppError> {
    let c = ctx.inner().clone();
    blocking(move || {
        let dir = projects::project_dir(&c.paths.www, &project)?;
        let s = cache_setup::status(&dir, c.php_exe_for(&project).as_deref(), c.cfg.redis.port);
        let pw = services::redis_secret(&c.cfg, &c.paths).unwrap_or_default();
        cache_setup::enable(&dir, &s, &pw)
    })
    .await
}

/// Termine l'installation d'astral-cache (provider + valeurs par défaut du `.env`, sans écrasement) : idempotent.
#[tauri::command]
pub(crate) async fn cache_prepare(ctx: State<'_, Arc<Ctx>>, project: String) -> Result<cache_setup::PrepareReport, AppError> {
    let c = ctx.inner().clone();
    blocking(move || {
        let dir = projects::project_dir(&c.paths.www, &project)?;
        let s = cache_setup::status(&dir, c.php_exe_for(&project).as_deref(), c.cfg.redis.port);
        cache_setup::prepare(&dir, &s)
    })
    .await
}

/// Change le pilote du cache d'un projet astral-cache (`file`, `array` ou `redis` ; tout autre refusé). `cache:clear` est lancé ensuite par l'UI.
#[tauri::command]
pub(crate) async fn cache_set_driver(ctx: State<'_, Arc<Ctx>>, project: String, driver: String) -> Result<(), AppError> {
    let c = ctx.inner().clone();
    blocking(move || {
        let dir = projects::project_dir(&c.paths.www, &project)?;
        let s = cache_setup::status(&dir, c.php_exe_for(&project).as_deref(), c.cfg.redis.port);
        let pw = if driver == "redis" { services::redis_secret(&c.cfg, &c.paths).unwrap_or_default() } else { String::new() };
        cache_setup::set_driver(&dir, &s, &driver, &pw)
    })
    .await
}

#[tauri::command]
pub(crate) async fn cache_disable(ctx: State<'_, Arc<Ctx>>, project: String) -> Result<String, AppError> {
    let c = ctx.inner().clone();
    blocking(move || cache_setup::disable(&projects::project_dir(&c.paths.www, &project)?)).await
}

/// `composer require astral-php/astral-cache` (confirmation côté UI). L'enregistrement du provider reste manuel.
#[tauri::command]
pub(crate) fn add_cache_package(app: tauri::AppHandle, ctx: State<'_, Arc<Ctx>>, project: String) -> Result<u64, AppError> {
    let dir = projects::project_dir(&ctx.paths.www, &project)?;
    if !dir.join("composer.json").is_file() {
        return Err(AppError::NotStartable("composer.json introuvable".into()));
    }
    let php = ctx.php_exe_for(&project).ok_or_else(|| AppError::BinaryNotFound("php.exe".into()))?;
    let args = vec![
        ctx.paths.composer_phar().to_string_lossy().to_string(),
        "require".into(),
        "astral-php/astral-cache".into(),
        "--no-interaction".into(),
        "--no-progress".into(),
    ];
    Ok(spawn_job(app, ctx.inner(), php, args, dir))
}

/// Script PHP fixe du test : le VRAI `CacheManager` d'astral-cache, configuré comme le provider (valeurs passées par
/// variables d'environnement du processus), écrit, relit puis supprime une clé.
pub(crate) const TEST_SCRIPT: &str = "require getcwd().'/vendor/autoload.php';try{$cfg=['default'=>getenv('RS_DRIVER'),'prefix'=>getenv('RS_PREFIX'),'ttl'=>3600,'stores'=>['array'=>['driver'=>'array'],'file'=>['driver'=>'file','path'=>getenv('RS_PATH')],'redis'=>['driver'=>'redis','host'=>getenv('RH'),'port'=>(int)getenv('RP'),'password'=>getenv('RPW'),'database'=>(int)getenv('RDB')]]];$c=(new Astral\\Cache\\CacheManager($cfg))->store();$c->set('astral-dev-test','ok',60);$ok=$c->get('astral-dev-test')==='ok';$c->forget('astral-dev-test');echo $ok?'OK':'KO';}catch(Throwable $e){echo 'ERR:'.$e->getMessage();}";

/// Teste le cache d'un projet astral-cache avec les paramètres de son `.env` (tous les pilotes pris en charge).
#[tauri::command]
pub(crate) async fn cache_test(ctx: State<'_, Arc<Ctx>>, project: String) -> Result<String, AppError> {
    let c = ctx.inner().clone();
    blocking(move || {
        let dir = projects::project_dir(&c.paths.www, &project)?;
        let php = c.php_exe_for(&project).ok_or_else(|| AppError::BinaryNotFound("php.exe".into()))?;
        let env = std::fs::read_to_string(dir.join(".env")).map_err(|_| AppError::NotStartable(".env introuvable".into()))?;
        let get = |k: &str, d: &str| projects::env_value(&env, k).filter(|v| !v.is_empty()).unwrap_or_else(|| d.to_string());
        let driver = get("CACHE_DRIVER", "file");
        if !cache_setup::SETTABLE_DRIVERS.contains(&driver.as_str()) {
            return Err(AppError::NotStartable(format!("le pilote « {driver} » n'est pas testable ici (file, array ou redis)")));
        }
        if !dir.join("vendor").join("autoload.php").is_file() {
            return Err(AppError::NotStartable("vendor/autoload.php introuvable : installez les dépendances du projet (composer install)".into()));
        }
        if cache_setup::detect_support(&dir) != "astral-cache" {
            return Err(AppError::NotStartable("astral-cache n'est pas installé dans ce projet".into()));
        }
        let port: u16 = get("REDIS_PORT", "6379").parse().unwrap_or(6379);
        if driver == "redis" && !probe::port_open(port) {
            return Err(AppError::NotStartable(format!("Redis ne répond pas sur 127.0.0.1:{port} — démarrez-le (Tout démarrer) puis relancez le test")));
        }
        let path = projects::env_value(&env, "CACHE_PATH").filter(|v| !v.is_empty()).unwrap_or_else(|| dir.join("storage").join("cache").to_string_lossy().replace('\\', "/"));
        let mut cmd = std::process::Command::new(&php);
        cmd.arg("-r").arg(TEST_SCRIPT)
            .current_dir(&dir)
            .env("RS_DRIVER", &driver)
            .env("RS_PREFIX", get("CACHE_PREFIX", "astral:"))
            .env("RS_PATH", &path)
            .env("RH", get("REDIS_HOST", "127.0.0.1"))
            .env("RP", port.to_string())
            .env("RPW", projects::env_value(&env, "REDIS_PASSWORD").unwrap_or_default())
            .env("RDB", get("REDIS_DB", "0"))
            .stdin(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let out = cmd.output()?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if let Some(msg) = text.strip_prefix("ERR:") {
            return Err(AppError::StartFailed(format!("le cache « {driver} » ne répond pas correctement : {} (vérifiez les valeurs CACHE_* et REDIS_* du .env)", msg.trim())));
        }
        if text == "OK" {
            let note = if driver == "array" { " Ce pilote n'a pas de persistance entre les requêtes." } else { "" };
            Ok(format!("Cache « {driver} » opérationnel : astral-cache a écrit, relu puis supprimé une clé de test.{note}"))
        } else {
            let err = String::from_utf8_lossy(&out.stderr).lines().next().unwrap_or("").to_string();
            Err(AppError::StartFailed(format!("test du cache en échec ({}){}", if text.is_empty() { "pas de réponse" } else { &text }, if err.is_empty() { String::new() } else { format!(" : {err}") })))
        }
    })
    .await
}
