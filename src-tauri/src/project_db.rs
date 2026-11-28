//! Base de données d'un projet Astral (ADR-021, SPEC F-173 à F-175) : état, création d'une base MySQL dédiée (base et
//! utilisateur portant le nom du projet), mise à jour du `.env`, retour à SQLite. Aucune valeur libre n'entre dans le SQL.
use crate::config::Config;
use crate::envfile;
use crate::error::AppError;
use crate::paths::AppPaths;
use crate::projects::env_value;
use serde::Serialize;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

/// Sauvegarde unique du `.env` d'origine (même fichier que le cache Redis).
const BACKUP: &str = ".env.astral-dev.bak";

fn io(e: std::io::Error) -> AppError {
    AppError::Io(e.to_string())
}

fn refuse<T>(msg: impl Into<String>) -> Result<T, AppError> {
    Err(AppError::NotStartable(msg.into()))
}

/// Nom de base (et d'utilisateur) = nom du projet, en minuscules, tirets remplacés par `_` (`demo-app` → `demo_app`).
/// Refus (jamais de nom inventé) : plus de 32 caractères, caractère inattendu.
pub fn db_name(project: &str) -> Result<String, AppError> {
    let n = project.to_lowercase().replace('-', "_");
    let ok = !n.is_empty()
        && n.len() <= 32
        && n.chars().next().map_or(false, |c| c.is_ascii_lowercase())
        && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    if ok && ["mysql", "sys", "information_schema", "performance_schema"].contains(&n.as_str()) {
        return refuse(format!("« {n} » est un nom de base réservé par MySQL : renommez le projet"));
    }
    if !ok {
        return refuse(format!("le nom du projet « {project} » ne peut pas servir de nom de base MySQL (32 caractères maximum : lettres, chiffres, tirets)"));
    }
    Ok(n)
}

/// Mot de passe aléatoire de 24 caractères alphanumériques (aucun caractère à échapper dans le SQL ni dans le `.env`).
pub fn random_password() -> Result<String, AppError> {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let mut out = String::with_capacity(24);
    let mut buf = [0u8; 64];
    while out.len() < 24 {
        getrandom::fill(&mut buf).map_err(|e| AppError::Io(format!("générateur aléatoire indisponible : {e}")))?;
        for b in buf {
            if b < 248 && out.len() < 24 {
                // 248 = 4 × 62 : pas de biais de répartition
                out.push(ALPHABET[(b % 62) as usize] as char);
            }
        }
    }
    Ok(out)
}

/// SQL de création : base, utilisateur (`127.0.0.1` et `localhost`), mot de passe aligné, droits limités à cette base.
/// Les identifiants sont validés par `db_name`, le mot de passe par `random_password` : rien d'autre n'est inséré.
fn creation_sql(db: &str, password: &str) -> String {
    debug_assert!(db_name(db).is_ok() && password.chars().all(|c| c.is_ascii_alphanumeric()));
    let mut s = format!("CREATE DATABASE IF NOT EXISTS `{db}` CHARACTER SET utf8mb4;\n");
    for host in ["127.0.0.1", "localhost"] {
        s.push_str(&format!("CREATE USER IF NOT EXISTS '{db}'@'{host}' IDENTIFIED BY '{password}';\n"));
        s.push_str(&format!("ALTER USER '{db}'@'{host}' IDENTIFIED BY '{password}';\n"));
        s.push_str(&format!("GRANT ALL PRIVILEGES ON `{db}`.* TO '{db}'@'{host}';\n"));
    }
    s
}

fn mysql_exe(paths: &AppPaths) -> Result<PathBuf, AppError> {
    let dir = paths.latest_in("mysql").ok_or_else(|| AppError::BinaryNotFound("MySQL (bin/mysql)".into()))?;
    let exe = dir.join("bin").join("mysql.exe");
    if exe.is_file() { Ok(exe) } else { Err(AppError::BinaryNotFound(exe.display().to_string())) }
}

/// Exécute du SQL en `root` sur la boucle locale (le SQL passe par l'entrée standard, jamais par la ligne de commande).
fn run_mysql(paths: &AppPaths, cfg: &Config, sql: &str) -> Result<String, AppError> {
    let mut cmd = Command::new(mysql_exe(paths)?);
    cmd.args(["--no-defaults", "--batch", "--skip-column-names", "--default-character-set=utf8mb4", "-h127.0.0.1", "-uroot"])
        .arg(format!("-P{}", cfg.mysql.port))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    let mut child = cmd.spawn().map_err(io)?;
    child.stdin.take().ok_or_else(|| AppError::Io("entrée standard indisponible".into()))?.write_all(sql.as_bytes()).map_err(io)?;
    let out = child.wait_with_output().map_err(io)?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).to_string());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let msg = err.lines().find(|l| l.contains("ERROR")).unwrap_or("échec de la commande MySQL").trim().to_string();
    Err(AppError::NotStartable(format!("MySQL : {msg}")))
}

#[derive(Serialize, Debug, PartialEq)]
pub struct DbSummary {
    pub db: String,
    pub user: String,
    pub port: u16,
}

/// (la base existe, l'utilisateur du même nom existe) : les deux ensemble = créés par Rustral Studio.
fn existence(paths: &AppPaths, cfg: &Config, db: &str) -> Result<(bool, bool), AppError> {
    let sql = format!("SELECT (SELECT COUNT(*) FROM information_schema.SCHEMATA WHERE SCHEMA_NAME='{db}'), (SELECT COUNT(*) FROM mysql.user WHERE User='{db}');\n");
    let found = run_mysql(paths, cfg, &sql)?;
    let mut it = found.split_whitespace().map(|v| v.parse::<u32>().unwrap_or(0));
    Ok((it.next().unwrap_or(0) > 0, it.next().unwrap_or(0) > 0))
}

/// Crée la base et l'utilisateur MySQL du projet, puis met à jour le `.env` (sauvegarde unique). Le mot de passe n'est
/// écrit que dans le `.env`. Refus si une base du même nom existe sans l'utilisateur correspondant (pas créée par nous).
pub fn create_mysql_db(paths: &AppPaths, cfg: &Config, project_dir: &Path, project: &str) -> Result<DbSummary, AppError> {
    let db = db_name(project)?;
    let env_path = project_dir.join(".env");
    let env = std::fs::read_to_string(&env_path).map_err(|_| AppError::NotStartable("ce projet n'a pas de fichier .env (copiez .env.example en .env)".into()))?;
    if !crate::probe::port_open(cfg.mysql.port) {
        return refuse("MySQL n'est pas démarré : démarrez-le d'abord (tableau de bord)");
    }
    // collision : une base de ce nom sans notre utilisateur n'est pas la nôtre
    let (db_exists, user_exists) = existence(paths, cfg, &db)?;
    if db_exists && !user_exists {
        return refuse(format!("une base nommée « {db} » existe déjà et n'a pas été créée par Rustral Studio : renommez le projet ou utilisez Adminer"));
    }
    let password = random_password()?;
    run_mysql(paths, cfg, &creation_sql(&db, &password))?;
    let backup = project_dir.join(BACKUP);
    if !backup.exists() {
        std::fs::write(&backup, &env).map_err(io)?;
    }
    let port = cfg.mysql.port.to_string();
    let out = envfile::set_keys(
        &env,
        &[
            ("DB_DRIVER", "mysql"),
            ("DB_HOST", "127.0.0.1"),
            ("DB_PORT", &port),
            ("DB_DATABASE", &db),
            ("DB_USERNAME", &db),
            ("DB_PASSWORD", &password),
            ("DB_CHARSET", "utf8mb4"),
        ],
    );
    std::fs::write(&env_path, out).map_err(io)?;
    Ok(DbSummary { user: db.clone(), db, port: cfg.mysql.port })
}

/// Supprime la base et l'utilisateur MySQL du projet. Garde-fous : le projet doit être sur SQLite (jamais la base en
/// cours d'utilisation), la base ET l'utilisateur doivent exister (créés par nous), et `confirm` doit être le nom de la base.
pub fn drop_mysql_db(paths: &AppPaths, cfg: &Config, project_dir: &Path, project: &str, confirm: &str) -> Result<DbSummary, AppError> {
    let db = db_name(project)?;
    if confirm != db {
        return refuse(format!("confirmation incorrecte : retapez exactement « {db} »"));
    }
    let env_path = project_dir.join(".env");
    let env = std::fs::read_to_string(&env_path).map_err(|_| AppError::NotStartable(".env introuvable".into()))?;
    if env_value(&env, "DB_DRIVER").map_or(false, |d| d.eq_ignore_ascii_case("mysql") || d.eq_ignore_ascii_case("mariadb")) {
        return refuse("ce projet utilise MySQL : revenez d'abord à SQLite avant de supprimer la base");
    }
    if !crate::probe::port_open(cfg.mysql.port) {
        return refuse("MySQL n'est pas démarré : démarrez-le d'abord (tableau de bord)");
    }
    let (db_exists, user_exists) = existence(paths, cfg, &db)?;
    if !(db_exists && user_exists) {
        return refuse(format!("aucune base « {db} » créée par Rustral Studio pour ce projet"));
    }
    let sql = format!("DROP DATABASE `{db}`;\nDROP USER IF EXISTS '{db}'@'127.0.0.1';\nDROP USER IF EXISTS '{db}'@'localhost';\n");
    run_mysql(paths, cfg, &sql)?;
    // le mot de passe de l'utilisateur supprimé n'a plus de raison de rester dans le .env
    std::fs::write(&env_path, envfile::set_keys(&env, &[("DB_PASSWORD", "")])).map_err(io)?;
    Ok(DbSummary { user: db.clone(), db, port: cfg.mysql.port })
}

/// Fichier SQLite d'origine : la sauvegarde du `.env` si elle contient un pilote SQLite, sinon l'unique `database/*.sqlite`.
fn original_sqlite(project_dir: &Path) -> Option<String> {
    if let Ok(b) = std::fs::read_to_string(project_dir.join(BACKUP)) {
        let sqlite = env_value(&b, "DB_DRIVER").map_or(true, |d| d.eq_ignore_ascii_case("sqlite"));
        if let (true, Some(f)) = (sqlite, env_value(&b, "DB_DATABASE").filter(|f| !f.is_empty())) {
            return Some(f);
        }
    }
    let found: Vec<String> = std::fs::read_dir(project_dir.join("database"))
        .ok()?
        .flatten()
        .filter(|e| e.path().extension().map_or(false, |x| x == "sqlite"))
        .map(|e| format!("database/{}", e.file_name().to_string_lossy()))
        .collect();
    (found.len() == 1).then(|| found[0].clone())
}

/// Revient à SQLite : `DB_DRIVER=sqlite` et `DB_DATABASE` d'origine. La base MySQL et son utilisateur sont conservés.
pub fn use_sqlite(project_dir: &Path) -> Result<String, AppError> {
    let env_path = project_dir.join(".env");
    let env = std::fs::read_to_string(&env_path).map_err(|_| AppError::NotStartable(".env introuvable".into()))?;
    let file = original_sqlite(project_dir)
        .ok_or_else(|| AppError::NotStartable("impossible de retrouver le fichier SQLite d'origine : renseignez DB_DATABASE dans le .env".into()))?;
    std::fs::write(&env_path, envfile::set_keys(&env, &[("DB_DRIVER", "sqlite"), ("DB_DATABASE", &file)])).map_err(io)?;
    Ok(file)
}

/// État de la section « Base de données » de la fiche projet.
#[derive(Serialize, Debug, PartialEq)]
pub struct DbStatus {
    /// `none` (pas de .env) · `sqlite` · `mysql` · `other` (pilote non pris en charge ici).
    pub kind: &'static str,
    pub driver: String,
    /// SQLite : chemin relatif du fichier ; MySQL : nom de la base.
    pub name: String,
    pub user: Option<String>,
    pub exists: bool,
    pub size: Option<u64>,
    pub mysql_up: bool,
    pub adminer_installed: bool,
    /// Un nom de base MySQL est utilisable pour ce projet (sinon la création est refusée).
    pub can_create_mysql: bool,
    /// Projet sur SQLite alors qu'une base MySQL créée par Rustral Studio existe (retour à MySQL ou suppression possibles).
    pub mysql_db_exists: bool,
}

pub fn status(paths: &AppPaths, cfg: &Config, project_dir: &Path, project: &str) -> DbStatus {
    let mysql_up = crate::probe::port_open(cfg.mysql.port);
    let adminer_installed = paths.root.join("bin").join("adminer").join("adminer.php").is_file();
    let can_create_mysql = db_name(project).is_ok();
    let base = |kind: &'static str, driver: String, name: String| DbStatus { kind, driver, name, user: None, exists: false, size: None, mysql_up, adminer_installed, can_create_mysql, mysql_db_exists: false };
    let Ok(env) = std::fs::read_to_string(project_dir.join(".env")) else {
        return base("none", String::new(), String::new());
    };
    let get = |k: &str| env_value(&env, k).filter(|v| !v.is_empty());
    let driver = get("DB_DRIVER").unwrap_or_else(|| "sqlite".into()).to_lowercase();
    match driver.as_str() {
        "sqlite" => {
            let rel = get("DB_DATABASE").unwrap_or_default();
            let meta = (!rel.is_empty()).then(|| std::fs::metadata(project_dir.join(rel.trim_start_matches(['/', '\\'])))).and_then(|m| m.ok()).filter(|m| m.is_file());
            let mysql_db_exists = mysql_up && can_create_mysql && db_name(project).ok().and_then(|db| existence(paths, cfg, &db).ok()).map_or(false, |(d, u)| d && u);
            DbStatus { exists: meta.is_some(), size: meta.map(|m| m.len()), mysql_db_exists, ..base("sqlite", driver, rel) }
        }
        "mysql" | "mariadb" => DbStatus { user: get("DB_USERNAME"), ..base("mysql", driver, get("DB_DATABASE").unwrap_or_default()) },
        _ => base("other", driver, get("DB_DATABASE").unwrap_or_default()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(tag: &str, env: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rs-pdb-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("database")).unwrap();
        if !env.is_empty() {
            std::fs::write(d.join(".env"), env).unwrap();
        }
        d
    }

    fn ctx(tag: &str) -> (Config, AppPaths) {
        let cfg = Config::standalone(&std::env::temp_dir().join(format!("rs-pdb-root-{tag}")).to_string_lossy().replace('\\', "/"), false, |_| false);
        let p = AppPaths::from_config(&cfg);
        (cfg, p)
    }

    #[test]
    fn db_name_is_the_normalised_project_name_and_never_invented() {
        assert_eq!(db_name("demo-app").unwrap(), "demo_app");
        assert_eq!(db_name("Blog2").unwrap(), "blog2");
        assert_eq!(db_name(&"a".repeat(32)).unwrap().len(), 32);
        for bad in ["", "1abc", "a b", "é", "a;drop", "a`b", "mysql", "sys", "information-schema", &"a".repeat(33)[..]] {
            assert!(db_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn password_is_24_alphanumeric_random_characters() {
        let a = random_password().unwrap();
        let b = random_password().unwrap();
        assert_ne!(a, b);
        assert!(a.len() == 24 && a.chars().all(|c| c.is_ascii_alphanumeric()), "{a}");
    }

    #[test]
    fn creation_sql_limits_the_grant_to_the_project_database() {
        let s = creation_sql("demo_app", "Abc123");
        assert!(s.contains("CREATE DATABASE IF NOT EXISTS `demo_app` CHARACTER SET utf8mb4;"));
        for host in ["127.0.0.1", "localhost"] {
            assert!(s.contains(&format!("CREATE USER IF NOT EXISTS 'demo_app'@'{host}' IDENTIFIED BY 'Abc123';")));
            assert!(s.contains(&format!("ALTER USER 'demo_app'@'{host}' IDENTIFIED BY 'Abc123';")), "mot de passe réaligné si l'utilisateur existait");
            assert!(s.contains(&format!("GRANT ALL PRIVILEGES ON `demo_app`.* TO 'demo_app'@'{host}';")));
        }
        assert!(!s.contains("*.*") && !s.contains("WITH GRANT OPTION"));
    }

    #[test]
    fn use_sqlite_restores_the_original_file_from_the_backup() {
        let d = project("revert", "APP_NAME=x\nDB_DRIVER=mysql\nDB_DATABASE=demo\nDB_PASSWORD=secret\n");
        std::fs::write(d.join(BACKUP), "APP_NAME=x\nDB_DRIVER=sqlite\nDB_DATABASE=database/starter.sqlite\n").unwrap();
        assert_eq!(use_sqlite(&d).unwrap(), "database/starter.sqlite");
        let env = std::fs::read_to_string(d.join(".env")).unwrap();
        assert_eq!((env_value(&env, "DB_DRIVER").as_deref(), env_value(&env, "DB_DATABASE").as_deref()), (Some("sqlite"), Some("database/starter.sqlite")));
        assert!(env.contains("APP_NAME=x"), "le reste du .env est intact");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn use_sqlite_ignores_a_backup_that_is_not_sqlite_and_falls_back_to_the_only_sqlite_file() {
        let d = project("fallback", "DB_DRIVER=mysql\nDB_DATABASE=demo\n");
        std::fs::write(d.join(BACKUP), "DB_DRIVER=mysql\nDB_DATABASE=ancien\n").unwrap();
        assert!(use_sqlite(&d).is_err(), "aucun fichier SQLite connu : refus explicite");
        std::fs::write(d.join("database/seul.sqlite"), b"x").unwrap();
        assert_eq!(use_sqlite(&d).unwrap(), "database/seul.sqlite");
        std::fs::write(d.join("database/autre.sqlite"), b"x").unwrap();
        std::fs::write(d.join(".env"), "DB_DRIVER=mysql\n").unwrap();
        assert!(use_sqlite(&d).is_err(), "deux fichiers : ambigu, refus");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn status_describes_sqlite_mysql_and_missing_env() {
        let (cfg, paths) = ctx("status");
        let none = project("none", "");
        assert_eq!(status(&paths, &cfg, &none, "p").kind, "none");
        let s = project("sq", "DB_DRIVER=sqlite\nDB_DATABASE=database/p.sqlite\n");
        let st = status(&paths, &cfg, &s, "p");
        assert_eq!((st.kind, st.name.as_str(), st.exists, st.size), ("sqlite", "database/p.sqlite", false, None));
        std::fs::write(s.join("database/p.sqlite"), vec![0u8; 120]).unwrap();
        let st = status(&paths, &cfg, &s, "p");
        assert_eq!((st.exists, st.size), (true, Some(120)));
        let m = project("my", "DB_DRIVER=mysql\nDB_DATABASE=demo_app\nDB_USERNAME=demo_app\nDB_PASSWORD=pw\n");
        let st = status(&paths, &cfg, &m, "demo-app");
        assert_eq!((st.kind, st.name.as_str(), st.user.as_deref(), st.can_create_mysql), ("mysql", "demo_app", Some("demo_app"), true));
        assert!(!serde_json::to_string(&st).unwrap().contains("pw"), "le mot de passe n'est jamais renvoyé à l'interface");
        assert!(!status(&paths, &cfg, &m, &"x".repeat(40)).can_create_mysql);
        let o = project("other", "DB_DRIVER=pgsql\n");
        assert_eq!(status(&paths, &cfg, &o, "p").kind, "other");
        for d in [none, s, m, o] {
            std::fs::remove_dir_all(d).unwrap();
        }
    }

    /// Test réel (ignoré par défaut) : MySQL du superviseur (datadir neuf), création de la base du projet, utilisateur limité,
    /// ouverture dans Adminer (utilisateur du projet puis `root` sans mot de passe), retour à SQLite.
    /// Prérequis : `C:/astral-dev-test-p7` avec `bin/adminer` installé et des jonctions `bin/php` et `bin/mysql` (lecture seule).
    #[test]
    #[ignore]
    fn real_mysql_project_database_then_adminer() {
        use crate::adminer::{target_from_env, write_token, Target};
        use crate::supervisor::Supervisor;
        let root = std::env::var("ASTRAL_TEST_ROOT").unwrap_or_else(|_| "C:/astral-dev-test-p7".into());
        let mut cfg = Config::standalone(&root, false, |_| false);
        cfg.mysql.port = 13391;
        cfg.adminer.port = 18093;
        let paths = AppPaths::from_config(&cfg);
        let project = paths.www.join("demo-app");
        std::fs::create_dir_all(project.join("database")).unwrap();
        std::fs::write(project.join("database/demo-app.sqlite"), b"x").unwrap();
        let _ = std::fs::remove_file(project.join(BACKUP));
        std::fs::write(project.join(".env"), "APP_NAME=Demo\nDB_DRIVER=sqlite\nDB_DATABASE=database/demo-app.sqlite\n").unwrap();
        std::fs::create_dir_all(paths.logs()).unwrap();

        let sup = Supervisor::new(crate::services::build(&cfg, &paths), paths.logs());
        sup.start("mysql").unwrap_or_else(|e| panic!("MySQL : {e}"));
        assert!(crate::probe::port_open(cfg.mysql.port));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            // collision : une base « collide » existe sans utilisateur du même nom
            run_mysql(&paths, &cfg, "CREATE DATABASE IF NOT EXISTS collide;").unwrap();
            let other = paths.www.join("collide");
            std::fs::create_dir_all(&other).unwrap();
            std::fs::write(other.join(".env"), "DB_DRIVER=sqlite\n").unwrap();
            let e = create_mysql_db(&paths, &cfg, &other, "collide").unwrap_err().to_string();
            assert!(e.contains("existe déjà"), "{e}");
            assert!(!other.join(BACKUP).exists() && !std::fs::read_to_string(other.join(".env")).unwrap().contains("mysql"), "rien d'écrit en cas de collision");

            // création
            let s = create_mysql_db(&paths, &cfg, &project, "demo-app").unwrap();
            assert_eq!((s.db.as_str(), s.user.as_str(), s.port), ("demo_app", "demo_app", 13391));
            let env = std::fs::read_to_string(project.join(".env")).unwrap();
            let pw1 = env_value(&env, "DB_PASSWORD").unwrap();
            assert_eq!((env_value(&env, "DB_DRIVER").as_deref(), env_value(&env, "DB_DATABASE").as_deref(), env_value(&env, "DB_USERNAME").as_deref()), (Some("mysql"), Some("demo_app"), Some("demo_app")));
            assert_eq!(pw1.len(), 24);
            assert!(env.contains("APP_NAME=Demo"));
            assert!(std::fs::read_to_string(project.join(BACKUP)).unwrap().contains("DB_DRIVER=sqlite"), "sauvegarde du .env d'origine");
            assert!(!serde_json::to_string(&s).unwrap().contains(&pw1), "mot de passe jamais renvoyé");
            // idempotent : l'utilisateur existe, le mot de passe est réaligné sur le nouveau .env
            create_mysql_db(&paths, &cfg, &project, "demo-app").unwrap();
            let pw2 = env_value(&std::fs::read_to_string(project.join(".env")).unwrap(), "DB_PASSWORD").unwrap();
            assert_ne!(pw1, pw2);
            run_mysql(&paths, &cfg, "CREATE TABLE IF NOT EXISTS demo_app.t1(id INT PRIMARY KEY, label VARCHAR(20)); REPLACE INTO demo_app.t1 VALUES (1,'é');").unwrap();

            // l'utilisateur du projet ne voit que sa base
            let mut c = Command::new(mysql_exe(&paths).unwrap());
            c.args(["--no-defaults", "-N", "-B", "-h127.0.0.1", "-udemo_app", &format!("-p{pw2}"), &format!("-P{}", cfg.mysql.port), "-e", "SHOW DATABASES"]);
            #[cfg(windows)]
            c.creation_flags(0x0800_0000);
            let shown = String::from_utf8_lossy(&c.output().unwrap().stdout).to_string();
            assert!(shown.contains("demo_app") && !shown.contains("collide") && !shown.contains("\nmysql"), "{shown}");

            // Adminer : utilisateur du projet, puis root sans mot de passe
            sup.start("adminer").unwrap_or_else(|e| panic!("Adminer : {e}"));
            let base = format!("http://127.0.0.1:{}", cfg.adminer.port);
            let curl = |args: &[&str]| -> (u16, String) {
                let mut a = vec!["-s", "--max-time", "20", "-o", "-", "-w", "\n%{http_code}"];
                a.extend_from_slice(args);
                let o = Command::new("curl").args(&a).output().expect("curl");
                let text = String::from_utf8_lossy(&o.stdout).to_string();
                let (body, code) = text.rsplit_once('\n').unwrap_or((&text, "0"));
                (code.trim().parse().unwrap_or(0), body.to_string())
            };
            for (label, target) in [
                ("utilisateur du projet", target_from_env(&project, &std::fs::read_to_string(project.join(".env")).unwrap()).unwrap()),
                ("root sans mot de passe", Target::Mysql { port: cfg.mysql.port, db: "demo_app".into(), user: "root".into(), password: String::new() }),
            ] {
                let (user, db, server) = match &target { Target::Mysql { user, db, port, .. } => (user.clone(), db.clone(), format!("127.0.0.1:{port}")), _ => unreachable!() };
                let jar = std::env::temp_dir().join(format!("rs-jar74-{}-{}.txt", std::process::id(), user));
                let _ = std::fs::remove_file(&jar);
                let jar_s = jar.to_string_lossy().to_string();
                let token = write_token(&paths, &target).unwrap();
                assert_eq!(curl(&["-c", &jar_s, "-b", &jar_s, &format!("{base}/?rs={token}")]).0, 200, "{label}");
                let (code, _) = curl(&["-c", &jar_s, "-b", &jar_s, "-X", "POST", &format!("{base}/adminer.php"), "-d", "auth[driver]=server", "-d", &format!("auth[server]={server}"), "-d", &format!("auth[username]={user}"), "-d", "auth[password]=x", "-d", &format!("auth[db]={db}")]);
                assert_eq!(code, 303, "{label} : connexion");
                let (code, page) = curl(&["-c", &jar_s, "-b", &jar_s, &format!("{base}/adminer.php?server={}&username={user}&db={db}", server.replace(':', "%3A"))]);
                assert_eq!(code, 200, "{label}");
                assert!(page.contains("table=t1"), "{label} : table listée");
                assert!(!page.contains(&pw2), "le mot de passe n'apparaît jamais dans une page");
                let _ = std::fs::remove_file(&jar);
            }

            // retour à SQLite
            assert_eq!(use_sqlite(&project).unwrap(), "database/demo-app.sqlite");
            let env = std::fs::read_to_string(project.join(".env")).unwrap();
            assert_eq!((env_value(&env, "DB_DRIVER").as_deref(), env_value(&env, "DB_DATABASE").as_deref()), (Some("sqlite"), Some("database/demo-app.sqlite")));
            assert!(crate::probe::port_open(cfg.mysql.port), "la base MySQL reste disponible");
            // retour à MySQL / suppression : la base créée par nous est détectée ; garde-fous de la suppression
            assert!(status(&paths, &cfg, &project, "demo-app").mysql_db_exists, "base détectée alors que le projet est sur SQLite");
            let e = drop_mysql_db(&paths, &cfg, &project, "demo-app", "autre").unwrap_err().to_string();
            assert!(e.contains("confirmation incorrecte"), "{e}");
            let sum = create_mysql_db(&paths, &cfg, &project, "demo-app").unwrap(); // « Revenir à MySQL » : idempotent
            assert_eq!(sum.db, "demo_app");
            let e = drop_mysql_db(&paths, &cfg, &project, "demo-app", "demo_app").unwrap_err().to_string();
            assert!(e.contains("revenez d'abord à SQLite"), "jamais la base en cours d'utilisation : {e}");
            use_sqlite(&project).unwrap();
            let d = drop_mysql_db(&paths, &cfg, &project, "demo-app", "demo_app").unwrap();
            assert_eq!(d.db, "demo_app");
            let env = std::fs::read_to_string(project.join(".env")).unwrap();
            assert_eq!(env_value(&env, "DB_PASSWORD").unwrap_or_default(), "", "mot de passe retiré du .env");
            assert_eq!(existence(&paths, &cfg, "demo_app").unwrap(), (false, false), "base et utilisateur supprimés");
            assert!(!status(&paths, &cfg, &project, "demo-app").mysql_db_exists);
            assert!(drop_mysql_db(&paths, &cfg, &project, "demo-app", "demo_app").is_err(), "plus rien à supprimer");
            assert!(existence(&paths, &cfg, "collide").unwrap().0, "les autres bases ne sont jamais touchées");
        }));
        let _ = sup.stop("adminer");
        let _ = sup.stop("mysql");
        std::thread::sleep(std::time::Duration::from_millis(800));
        assert!(!crate::probe::port_open(cfg.mysql.port) && !crate::probe::port_open(cfg.adminer.port), "services arrêtés");
        if let Err(e) = result {
            std::panic::resume_unwind(e);
        }
    }

    #[test]
    fn create_refuses_without_env_or_with_mysql_stopped_and_writes_nothing() {
        let (mut cfg, paths) = ctx("refuse");
        cfg.mysql.port = 1; // aucun serveur
        let no_env = project("noenv", "");
        assert!(create_mysql_db(&paths, &cfg, &no_env, "demo").unwrap_err().to_string().contains(".env"));
        let d = project("down", "DB_DRIVER=sqlite\nDB_DATABASE=database/demo.sqlite\n");
        let e = create_mysql_db(&paths, &cfg, &d, "demo").unwrap_err().to_string();
        assert!(e.contains("MySQL n'est pas démarré"), "{e}");
        assert!(!d.join(BACKUP).exists(), "aucune écriture quand un contrôle échoue");
        assert!(create_mysql_db(&paths, &cfg, &d, &"x".repeat(40)).is_err(), "nom trop long refusé avant tout");
        for d in [no_env, d] {
            std::fs::remove_dir_all(d).unwrap();
        }
    }
}
