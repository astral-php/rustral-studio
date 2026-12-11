//! Courrier d'un projet Astral vers Mailpit (ADR-024, SPEC F-193 et F-194). Seules les clés `MAIL_*` listées sont écrites
//! dans le `.env` (sauvegarde unique partagée `.env.astral-dev.bak`) ; le message de test passe directement par le SMTP
//! de Mailpit avec des adresses fixes.
use crate::envfile;
use crate::error::AppError;
use crate::projects::env_value;
use serde::Serialize;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

const BACKUP: &str = ".env.astral-dev.bak";
const KEYS: [&str; 6] = ["MAIL_DRIVER", "MAIL_HOST", "MAIL_PORT", "MAIL_USERNAME", "MAIL_PASSWORD", "MAIL_ENCRYPTION"];
/// Valeurs par défaut du cœur (`config/app.php`) quand une clé est absente.
const CORE_DEFAULTS: [(&str, &str); 3] = [("MAIL_DRIVER", "mail"), ("MAIL_HOST", "localhost"), ("MAIL_PORT", "25")];

fn refuse<T>(msg: impl Into<String>) -> Result<T, AppError> {
    Err(AppError::NotStartable(msg.into()))
}

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct MailStatus {
    pub has_env: bool,
    pub driver: Option<String>,
    pub host: Option<String>,
    pub port: Option<u16>,
    /// Le courrier de ce projet arrive dans Mailpit (`smtp`, hôte local, port = SMTP de Mailpit).
    pub to_mailpit: bool,
    pub smtp_port: u16,
    pub mailpit_installed: bool,
    pub mailpit_up: bool,
    pub has_backup: bool,
}

pub fn status(dir: &Path, smtp_port: u16, mailpit_installed: bool, mailpit_up: bool) -> MailStatus {
    let env = std::fs::read_to_string(dir.join(".env")).ok();
    let get = |k: &str| env.as_deref().and_then(|t| env_value(t, k)).filter(|v| !v.is_empty());
    let (driver, host) = (get("MAIL_DRIVER"), get("MAIL_HOST"));
    let port = get("MAIL_PORT").and_then(|p| p.parse::<u16>().ok());
    let local = host.as_deref().map_or(false, |h| ["127.0.0.1", "localhost"].contains(&h));
    MailStatus {
        has_env: env.is_some(),
        to_mailpit: driver.as_deref().map_or(false, |d| d.eq_ignore_ascii_case("smtp")) && local && port == Some(smtp_port),
        driver,
        host,
        port,
        smtp_port,
        mailpit_installed,
        mailpit_up,
        has_backup: dir.join(BACKUP).is_file(),
    }
}

/// Valeur brute (guillemets conservés) de la première ligne active `clé=…`.
fn raw_value(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let t = l.trim();
        if t.starts_with('#') {
            return None;
        }
        let (k, v) = t.split_once('=')?;
        (k.trim() == key).then(|| v.trim().to_string())
    })
}

/// Envoie le courrier du projet vers Mailpit : `smtp`, `127.0.0.1`, port SMTP de Mailpit, sans identifiants ni chiffrement.
pub fn set_mailpit(dir: &Path, smtp_port: u16) -> Result<(), AppError> {
    let path = dir.join(".env");
    let text = std::fs::read_to_string(&path).map_err(|_| AppError::NotStartable(".env introuvable : créez-le d'abord (section Cache → Créer le .env)".into()))?;
    let backup = dir.join(BACKUP);
    if !backup.exists() {
        std::fs::write(&backup, &text)?;
    }
    let port = smtp_port.to_string();
    let out = envfile::set_keys(
        &text,
        &[("MAIL_DRIVER", "smtp"), ("MAIL_HOST", "127.0.0.1"), ("MAIL_PORT", &port), ("MAIL_USERNAME", ""), ("MAIL_PASSWORD", ""), ("MAIL_ENCRYPTION", "")],
    );
    std::fs::write(&path, out)?;
    Ok(())
}

/// Rétablit l'ancien réglage : valeurs de la sauvegarde ; clé absente de la sauvegarde = valeur par défaut du cœur.
pub fn restore(dir: &Path) -> Result<(), AppError> {
    let path = dir.join(".env");
    let text = std::fs::read_to_string(&path).map_err(|_| AppError::NotStartable(".env introuvable".into()))?;
    let bak = std::fs::read_to_string(dir.join(BACKUP)).unwrap_or_default();
    let values: Vec<(&str, String)> = KEYS
        .iter()
        .map(|k| {
            let v = raw_value(&bak, k).unwrap_or_else(|| CORE_DEFAULTS.iter().find(|(d, _)| d == k).map(|(_, v)| v.to_string()).unwrap_or_default());
            (*k, v)
        })
        .collect();
    let pairs: Vec<(&str, &str)> = values.iter().map(|(k, v)| (*k, v.as_str())).collect();
    std::fs::write(&path, envfile::set_keys(&text, &pairs))?;
    Ok(())
}

/// Lit la réponse SMTP complète (dernière ligne `NNN ` sans tiret) et renvoie son code.
fn read_reply(s: &mut TcpStream) -> Result<u16, AppError> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 512];
    loop {
        let n = s.read(&mut chunk).map_err(|e| AppError::Io(format!("réponse SMTP : {e}")))?;
        if n == 0 {
            return Err(AppError::Io("connexion SMTP fermée par Mailpit".into()));
        }
        buf.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&buf);
        if let Some(last) = text.trim_end().lines().last() {
            if last.len() >= 4 && last.as_bytes()[3] == b' ' && text.ends_with('\n') {
                return last[..3].parse::<u16>().map_err(|_| AppError::Io(format!("réponse SMTP inattendue : {last}")));
            }
        }
        if buf.len() > 8192 {
            return Err(AppError::Io("réponse SMTP trop longue".into()));
        }
    }
}

fn expect(s: &mut TcpStream, send: &str, code: u16) -> Result<(), AppError> {
    if !send.is_empty() {
        s.write_all(send.as_bytes()).map_err(|e| AppError::Io(format!("envoi SMTP : {e}")))?;
    }
    let got = read_reply(s)?;
    if got == code {
        Ok(())
    } else {
        Err(AppError::StartFailed(format!("Mailpit a répondu {got} (attendu {code}) à « {} »", send.trim())))
    }
}

/// Envoie un message de test à Mailpit (SMTP direct, adresses fixes). `project` : nom de projet déjà validé.
pub fn send_test(smtp_port: u16, project: &str) -> Result<(), AppError> {
    if project.is_empty() || !project.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
        return refuse("nom de projet invalide");
    }
    let addr: SocketAddr = ([127, 0, 0, 1], smtp_port).into();
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).map_err(|_| AppError::NotStartable(format!("Mailpit ne répond pas sur 127.0.0.1:{smtp_port} : démarrez-le (tableau de bord)")))?;
    s.set_read_timeout(Some(Duration::from_secs(5))).ok();
    s.set_write_timeout(Some(Duration::from_secs(5))).ok();
    expect(&mut s, "", 220)?;
    expect(&mut s, "EHLO rustral-studio\r\n", 250)?;
    expect(&mut s, "MAIL FROM:<rustral-studio@localhost>\r\n", 250)?;
    expect(&mut s, "RCPT TO:<dev@localhost>\r\n", 250)?;
    expect(&mut s, "DATA\r\n", 354)?;
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let message = format!(
        "From: Rustral Studio <rustral-studio@localhost>\\r\\nTo: dev@localhost\\r\\nSubject: Test Rustral Studio - {project}\\r\\nMessage-ID: <{stamp}@rustral-studio.localhost>\\r\\nMIME-Version: 1.0\\r\\nContent-Type: text/plain; charset=us-ascii\\r\\n\\r\\nMessage de test envoye par Rustral Studio pour le projet {project}.\\r\\n.\\r\\n"
    )
    .replace("\\r\\n", "\r\n");
    expect(&mut s, &message, 250)?;
    let _ = s.write_all(b"QUIT\r\n");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn project(tag: &str, env: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("rs-mail-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        if !env.is_empty() {
            std::fs::write(d.join(".env"), env).unwrap();
        }
        d
    }

    #[test]
    fn status_recognises_mail_going_to_mailpit() {
        let d = project("status", "MAIL_DRIVER=mail\nMAIL_HOST=localhost\nMAIL_PORT=25\n");
        let s = status(&d, 1026, true, true);
        assert!(s.has_env && !s.to_mailpit);
        assert_eq!((s.driver.as_deref(), s.host.as_deref(), s.port), (Some("mail"), Some("localhost"), Some(25)));
        std::fs::write(d.join(".env"), "MAIL_DRIVER=smtp\nMAIL_HOST=127.0.0.1\nMAIL_PORT=1026\n").unwrap();
        assert!(status(&d, 1026, true, true).to_mailpit);
        assert!(!status(&d, 1025, true, true).to_mailpit, "autre port SMTP : pas Mailpit");
        std::fs::write(d.join(".env"), "MAIL_DRIVER=smtp\nMAIL_HOST=smtp.exemple.com\nMAIL_PORT=1026\n").unwrap();
        assert!(!status(&d, 1026, true, true).to_mailpit, "hôte distant");
        assert!(!status(&project("noenv", ""), 1026, true, true).has_env);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn set_mailpit_writes_only_mail_keys_backs_up_once_and_restore_reverts() {
        let original = "APP_NAME=x\nMAIL_DRIVER=mail\nMAIL_HOST=localhost\nMAIL_PORT=25\nMAIL_USERNAME=\nMAIL_PASSWORD=\"mot de passe\"\nMAIL_FROM=noreply@localhost\n";
        let d = project("set", original);
        set_mailpit(&d, 1026).unwrap();
        let env = std::fs::read_to_string(d.join(".env")).unwrap();
        for k in ["MAIL_DRIVER=smtp\n", "MAIL_HOST=127.0.0.1\n", "MAIL_PORT=1026\n", "MAIL_USERNAME=\n", "MAIL_PASSWORD=\n", "MAIL_ENCRYPTION=\n"] {
            assert!(env.contains(k), "{k} : {env}");
        }
        assert!(env.contains("MAIL_FROM=noreply@localhost\n") && env.starts_with("APP_NAME=x\n"), "autres clés intactes");
        assert_eq!(std::fs::read_to_string(d.join(BACKUP)).unwrap(), original);
        set_mailpit(&d, 1026).unwrap(); // idempotent, sauvegarde d'origine conservée
        assert_eq!(std::fs::read_to_string(d.join(BACKUP)).unwrap(), original);
        assert!(status(&d, 1026, true, true).to_mailpit);
        restore(&d).unwrap();
        let back = std::fs::read_to_string(d.join(".env")).unwrap();
        assert!(back.contains("MAIL_DRIVER=mail\n") && back.contains("MAIL_HOST=localhost\n") && back.contains("MAIL_PORT=25\n"));
        assert!(back.contains("MAIL_PASSWORD=\"mot de passe\"\n"), "guillemets d'origine conservés : {back}");
        assert!(!status(&d, 1026, true, true).to_mailpit);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn restore_without_backup_or_keys_uses_the_core_defaults() {
        let d = project("defaults", "APP_NAME=x\n");
        set_mailpit(&d, 1025).unwrap();
        std::fs::remove_file(d.join(BACKUP)).unwrap();
        restore(&d).unwrap();
        let env = std::fs::read_to_string(d.join(".env")).unwrap();
        assert!(env.contains("MAIL_DRIVER=mail\n") && env.contains("MAIL_HOST=localhost\n") && env.contains("MAIL_PORT=25\n"), "{env}");
        assert!(set_mailpit(&project("none", ""), 1025).is_err(), "sans .env : refus");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn test_message_follows_the_smtp_dialogue_with_fixed_addresses() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut c, _) = listener.accept().unwrap();
            let mut log = String::new();
            c.write_all(b"220 fake ESMTP\r\n").unwrap();
            let mut buf = [0u8; 4096];
            let mut in_data = false;
            let mut data = String::new();
            loop {
                let n = c.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                let chunk = String::from_utf8_lossy(&buf[..n]).to_string();
                if in_data {
                    data.push_str(&chunk);
                    if data.ends_with("\r\n.\r\n") {
                        in_data = false;
                        c.write_all(b"250 queued\r\n").unwrap();
                    }
                    continue;
                }
                log.push_str(&chunk);
                if chunk.starts_with("EHLO") {
                    c.write_all(b"250-fake\r\n250 8BITMIME\r\n").unwrap();
                } else if chunk.starts_with("DATA") {
                    in_data = true;
                    c.write_all(b"354 go\r\n").unwrap();
                } else if chunk.starts_with("QUIT") {
                    break;
                } else {
                    c.write_all(b"250 ok\r\n").unwrap();
                }
            }
            (log, data)
        });
        send_test(port, "demo-app").unwrap();
        let (log, data) = server.join().unwrap();
        assert!(log.contains("MAIL FROM:<rustral-studio@localhost>") && log.contains("RCPT TO:<dev@localhost>"), "{log}");
        assert!(data.contains("Subject: Test Rustral Studio - demo-app") && data.contains("projet demo-app."), "{data}");
        assert!(data.ends_with("\r\n.\r\n"));
        // nom de projet douteux ou service absent
        assert!(send_test(port, "a\r\nRCPT TO:<x@y>").is_err());
        assert!(send_test(1, "demo").unwrap_err().to_string().contains("Mailpit ne répond pas"));
    }

    /// Réel (ignoré par défaut) : le VRAI Mailpit reçoit le message de test (vérifié par son API). Racine `C:/rustral-p8-test`
    /// avec une jonction `bin` vers un `bin/` installé (lecture seule).
    #[test]
    #[ignore]
    fn real_mailpit_receives_the_test_message() {
        use crate::{config::Config, paths::AppPaths, services, supervisor::Supervisor};
        let root = std::env::var("ASTRAL_TEST_ROOT").unwrap_or_else(|_| "C:/rustral-p8-test".into());
        let mut cfg = Config::standalone(&root, false, |_| false);
        cfg.mailpit.smtp = 11097;
        cfg.mailpit.http = 18098;
        let paths = AppPaths::from_config(&cfg);
        std::fs::create_dir_all(paths.logs()).unwrap();
        let sup = Supervisor::new(services::build(&cfg, &paths), paths.logs());
        sup.start("mailpit").unwrap_or_else(|e| panic!("Mailpit : {e}"));
        let result = std::panic::catch_unwind(|| {
            send_test(11097, "demo-app").unwrap();
            std::thread::sleep(Duration::from_millis(700));
            let out = std::process::Command::new("curl").args(["-s", "--max-time", "10", "http://127.0.0.1:18098/api/v1/messages"]).output().unwrap();
            let json = String::from_utf8_lossy(&out.stdout).to_string();
            assert!(json.contains("Test Rustral Studio - demo-app") && json.contains("rustral-studio@localhost") && json.contains("dev@localhost"), "{json}");
        });
        let _ = sup.stop("mailpit");
        if let Err(e) = result {
            std::panic::resume_unwind(e);
        }
    }
}
