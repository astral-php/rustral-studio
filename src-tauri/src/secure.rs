//! Droits du dossier de données (ADR-023, SPEC F-191) : réservé à l'utilisateur courant, à SYSTEM et aux Administrateurs.
//! Un dossier créé sous `C:\` hérite des droits de la racine du disque (modifiable par tous les utilisateurs authentifiés) ;
//! il contient les binaires exécutés, les projets et `data/secrets`. Les groupes sont désignés par leur SID (indépendant de la langue).
use crate::config::{FILE_NAME, LEGACY_FILE_NAME};
use crate::error::AppError;
use serde::Serialize;
use std::path::{Component, Path};
use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

const SID_SYSTEM: &str = "S-1-5-18";
const SID_ADMINS: &str = "S-1-5-32-544";
/// Tout le monde, Utilisateurs authentifiés, Utilisateurs.
const OPEN_SIDS: [&str; 3] = ["S-1-1-0", "S-1-5-11", "S-1-5-32-545"];

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct DataDirSecurity {
    pub path: String,
    /// `Some(true)` : réservé à l'utilisateur ; `Some(false)` : accessible à d'autres comptes ; `None` : état inconnu.
    pub restricted: Option<bool>,
    /// La restriction peut être appliquée ; sinon `reason` dit pourquoi.
    pub can_restrict: bool,
    pub reason: Option<String>,
}

fn refuse<T>(msg: impl Into<String>) -> Result<T, AppError> {
    Err(AppError::NotStartable(msg.into()))
}

/// Garde-fous : jamais une racine de disque, jamais un dossier qui n'est pas celui de l'application (fichier de
/// configuration absent), jamais un nom avec apostrophe (la commande de lecture est écrite entre apostrophes).
pub fn validate_root(root: &Path) -> Result<(), AppError> {
    let normals = root.components().filter(|c| matches!(c, Component::Normal(_))).count();
    if normals < 1 {
        return refuse("une racine de disque ne peut pas être restreinte");
    }
    if root.to_string_lossy().contains('\'') {
        return refuse("chemin avec apostrophe : restriction impossible");
    }
    if !root.is_dir() {
        return refuse("dossier de données introuvable");
    }
    if !(root.join(FILE_NAME).is_file() || root.join(LEGACY_FILE_NAME).is_file()) {
        return refuse("ce dossier ne contient pas le fichier de configuration de l'application : restriction refusée par prudence");
    }
    if crate::provision::find_laragon().map_or(false, |l| same_dir(&l, root)) {
        return refuse("le dossier de Laragon n'est jamais modifié");
    }
    Ok(())
}

fn same_dir(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().replace('\\', "/").trim_end_matches('/').to_lowercase();
    norm(a) == norm(b)
}

/// Arguments d'`icacls` : héritage retiré, groupes larges retirés, accès complet à l'utilisateur, SYSTEM et Administrateurs.
pub fn icacls_args(root: &str, user_sid: &str) -> Vec<String> {
    let grant = |sid: &str| format!("*{sid}:(OI)(CI)F");
    let mut a = vec![root.to_string(), "/inheritance:r".to_string(), "/remove:g".to_string()];
    a.extend(OPEN_SIDS.iter().map(|s| format!("*{s}")));
    a.push("/grant:r".into());
    a.extend([grant(user_sid), grant(SID_SYSTEM), grant(SID_ADMINS)]);
    a
}

fn hidden(mut c: Command) -> Command {
    #[cfg(windows)]
    c.creation_flags(0x0800_0000);
    c
}

/// SID de l'utilisateur courant (`whoami /user` : « "DOMAINE\nom","S-1-5-21-…" »).
fn current_user_sid() -> Result<String, AppError> {
    let out = hidden(Command::new("whoami")).args(["/user", "/fo", "csv", "/nh"]).output().map_err(|e| AppError::Io(e.to_string()))?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    parse_sid(&text).ok_or_else(|| AppError::Io("SID de l'utilisateur introuvable".into()))
}

pub fn parse_sid(csv: &str) -> Option<String> {
    let sid = csv.trim().rsplit(',').next()?.trim().trim_matches('"').to_string();
    (sid.starts_with("S-1-") && sid.chars().all(|c| c.is_ascii_digit() || c == '-' || c == 'S')).then_some(sid)
}

/// Applique la restriction (après `validate_root`).
pub fn restrict_root(root: &Path) -> Result<(), AppError> {
    validate_root(root)?;
    let sid = current_user_sid()?;
    let args = icacls_args(&root.to_string_lossy().replace('/', "\\"), &sid);
    let out = hidden(Command::new("icacls")).args(&args).output().map_err(|e| AppError::Io(format!("icacls : {e}")))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(AppError::Io(format!("icacls a échoué : {}", String::from_utf8_lossy(&out.stdout).lines().last().unwrap_or("").trim())))
    }
}

/// Le dossier est-il fermé aux groupes larges (aucune entrée « autoriser » pour Tout le monde, Utilisateurs authentifiés, Utilisateurs) ?
pub fn is_restricted(root: &Path) -> Option<bool> {
    validate_root(root).ok()?;
    let ps = format!(
        "$sids = (Get-Acl -LiteralPath '{}').Access | Where-Object {{ $_.AccessControlType -eq 'Allow' }} | ForEach-Object {{ try {{ $_.IdentityReference.Translate([System.Security.Principal.SecurityIdentifier]).Value }} catch {{ '' }} }}; @($sids | Where-Object {{ @({}) -contains $_ }}).Count",
        root.to_string_lossy().replace('/', "\\"),
        OPEN_SIDS.iter().map(|s| format!("'{s}'")).collect::<Vec<_>>().join(",")
    );
    let out = hidden(Command::new("powershell")).args(["-NoProfile", "-NonInteractive", "-Command", &ps]).output().ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse::<u32>().ok().map(|n| n == 0)
}

pub fn status(root: &Path, standalone: bool) -> DataDirSecurity {
    let path = root.to_string_lossy().replace('\\', "/");
    if !standalone {
        return DataDirSecurity { path, restricted: None, can_restrict: false, reason: Some("mode Laragon : les dossiers de Laragon ne sont jamais modifiés".into()) };
    }
    match validate_root(root) {
        Err(e) => DataDirSecurity { path, restricted: None, can_restrict: false, reason: Some(e.to_string()) },
        Ok(()) => DataDirSecurity { restricted: is_restricted(root), path, can_restrict: true, reason: None },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icacls_arguments_use_sids_remove_wide_groups_and_cut_inheritance() {
        let a = icacls_args("C:\\rustral-studio", "S-1-5-21-1-2-3-1001");
        assert_eq!(a[0], "C:\\rustral-studio");
        assert_eq!(&a[1..3], ["/inheritance:r", "/remove:g"]);
        for open in ["*S-1-1-0", "*S-1-5-11", "*S-1-5-32-545"] {
            let remove_at = a.iter().position(|x| x == "/remove:g").unwrap();
            let grant_at = a.iter().position(|x| x == "/grant:r").unwrap();
            let i = a.iter().position(|x| x == open).unwrap();
            assert!(i > remove_at && i < grant_at, "{open} retiré avant les droits accordés");
        }
        let grants: Vec<&String> = a.iter().skip_while(|x| *x != "/grant:r").skip(1).collect();
        assert_eq!(grants, ["*S-1-5-21-1-2-3-1001:(OI)(CI)F", "*S-1-5-18:(OI)(CI)F", "*S-1-5-32-544:(OI)(CI)F"]);
    }

    #[test]
    fn sid_is_parsed_from_whoami_csv() {
        assert_eq!(parse_sid("\"DESKTOP-X\\franc\",\"S-1-5-21-1111-2222-3333-1001\"\r\n").as_deref(), Some("S-1-5-21-1111-2222-3333-1001"));
        assert_eq!(parse_sid("erreur"), None);
        assert_eq!(parse_sid("\"a\",\"S-1-5-21-1; calc\""), None);
    }

    #[test]
    fn validate_root_refuses_disk_roots_and_foreign_folders() {
        assert!(validate_root(Path::new("C:\\")).is_err());
        assert!(validate_root(Path::new("C:/")).is_err());
        let t = std::env::temp_dir().join(format!("rs-sec-{}", std::process::id()));
        std::fs::create_dir_all(&t).unwrap();
        assert!(validate_root(&t).unwrap_err().to_string().contains("fichier de configuration"), "dossier sans configuration");
        std::fs::write(t.join(FILE_NAME), "mode = \"standalone\"\n").unwrap();
        assert!(validate_root(&t).is_ok());
        assert!(validate_root(&t.join("inexistant")).is_err());
        // mode Laragon : jamais
        let st = status(&t, false);
        assert!((st.restricted, st.can_restrict) == (None, false) && st.reason.unwrap().contains("Laragon"));
        std::fs::remove_dir_all(&t).unwrap();
    }

    /// Réel (ignoré par défaut) : dossier créé sous `C:\` (hérite des droits larges), restriction, vérification, accès conservé.
    #[test]
    #[ignore]
    fn real_restriction_closes_the_folder_and_keeps_our_access() {
        let root = Path::new("C:/rustral-acl-test");
        let _ = std::fs::remove_dir_all(root);
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(root.join(FILE_NAME), "mode = \"standalone\"\n").unwrap();
        std::fs::write(root.join("bin").join("x.txt"), "x").unwrap();
        assert_eq!(is_restricted(root), Some(false), "avant : hérite des droits larges de C:\\");
        restrict_root(root).unwrap();
        assert_eq!(is_restricted(root), Some(true), "après : fermé aux groupes larges");
        assert_eq!(is_restricted(&root.join("bin")), None, "seule la racine configurée est évaluée");
        // notre compte garde l'accès (création, lecture, suppression), y compris dans les sous-dossiers existants
        std::fs::write(root.join("nouveau.txt"), "ok").unwrap();
        std::fs::write(root.join("bin").join("y.txt"), "ok").unwrap();
        assert_eq!(std::fs::read_to_string(root.join("bin").join("x.txt")).unwrap(), "x");
        restrict_root(root).unwrap(); // idempotent
        assert_eq!(is_restricted(root), Some(true));
        std::fs::remove_dir_all(root).unwrap();
    }
}
