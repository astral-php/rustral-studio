//! Superviseur : possède les processus (ADR-002). États, démarrage avec sonde, arrêt gracieux puis kill.
use crate::error::AppError;
use crate::probe;
use crate::services::{start_order, ServiceRole, ServiceSpec, Stop};
use serde::Serialize;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const STOP_GRACE: Duration = Duration::from_secs(5);

#[derive(Serialize, Clone, PartialEq, Debug)]
pub struct ServiceStatus {
    pub id: &'static str,
    pub name: &'static str,
    pub meta: String,
    /// stopped | starting | running | stopping | failed | disabled
    pub state: &'static str,
    /// Lancé par astral-dev (arrêtable ici).
    pub managed: bool,
    /// Port occupé par un processus que nous n'avons pas lancé (ex. Laragon).
    pub external: bool,
    pub runtime: bool,
    pub pid: Option<u32>,
    pub error: Option<String>,
    /// Mode autonome : port occupé par un programme étranger (ex. Laragon) → message d'alerte.
    pub conflict: Option<String>,
    /// Port tenu par un processus d'astral-dev lui-même d'une session précédente (arrêtable ici).
    pub orphan: bool,
    /// Série de PHP desservie (workers php-cgi) : ces services sont masqués de la grille.
    pub pool: Option<String>,
}

/// Séries de PHP à faire tourner (défaut + sites) ; calculé à chaque démarrage.
pub type Wanted = Arc<dyn Fn() -> BTreeSet<String> + Send + Sync>;

#[derive(Serialize, Debug)]
pub struct OpResult {
    pub id: &'static str,
    pub ok: bool,
    pub note: Option<String>,
}

#[derive(Default)]
struct Inner {
    children: HashMap<&'static str, Child>,
    transient: HashMap<&'static str, &'static str>,
    errors: HashMap<&'static str, String>,
}

pub struct Supervisor {
    specs: Vec<ServiceSpec>,
    logs: PathBuf,
    inner: Mutex<Inner>,
    /// Racine d'astral-dev (mode autonome) : un port occupé hors de cette racine est un conflit.
    own_root: Option<String>,
    owners: Mutex<HashMap<&'static str, Option<String>>>,
    /// Propriétaire (programme étranger) d'un port supplémentaire, mis en cache tant que le port reste ouvert.
    extra_owners: Mutex<HashMap<(&'static str, u16), Option<String>>>,
    /// Ordre de démarrage (le moteur web actif occupe sa place) ; l'arrêt suit l'ordre inverse.
    order: Vec<&'static str>,
    wanted: Option<Wanted>,
    /// Services que l'utilisateur a démarrés et qui doivent tourner : un worker mort est relancé (`heal_workers`).
    desired: Mutex<HashSet<&'static str>>,
}

fn hide(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

/// Dernières lignes utiles du journal d'un service qui vient de s'arrêter (cause probable), pour l'afficher à l'écran.
fn log_cause(path: &std::path::Path) -> String {
    let Ok(text) = std::fs::read_to_string(path) else { return String::new() };
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let tail: Vec<&str> = lines.iter().rev().take(2).rev().copied().collect();
    if tail.is_empty() {
        return String::new();
    }
    let joined = tail.join(" / ");
    let short: String = joined.chars().take(300).collect();
    format!(" : {short}")
}

fn kill_tree(child: &mut Child) {
    let mut c = Command::new("taskkill");
    hide(&mut c)
        .args(["/PID", &child.id().to_string(), "/T", "/F"])
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let _ = c.status();
    let _ = child.kill();
    let _ = child.wait();
}

impl Supervisor {
    pub fn new(specs: Vec<ServiceSpec>, logs: PathBuf) -> Self {
        let workers: Vec<&'static str> = specs.iter().filter(|s| s.role == ServiceRole::PhpWorker).map(|s| s.id).collect();
        // moteurs web : l'arrière (Apache derrière Caddy) avant la façade
        let mut web: Vec<&'static str> = specs.iter().filter(|s| s.role == ServiceRole::Backend).map(|s| s.id).collect();
        web.extend(specs.iter().filter(|s| matches!(s.role, ServiceRole::Web | ServiceRole::FrontProxy)).map(|s| s.id));
        if web.is_empty() {
            web.push("apache");
        }
        let mut order = start_order(&web, &workers);
        // à la demande : présent dans l'ordre (arrêt, état) mais jamais démarré par `start_all`
        order.extend(specs.iter().filter(|s| s.role == ServiceRole::OnDemand).map(|s| s.id));
        Self {
            specs, logs, order, wanted: None, desired: Mutex::new(HashSet::new()),
            inner: Mutex::new(Inner::default()), own_root: None, owners: Mutex::new(HashMap::new()), extra_owners: Mutex::new(HashMap::new()),
        }
    }

    /// Limite le démarrage automatique des workers PHP aux séries utilisées (sinon : tous).
    pub fn with_wanted_series(mut self, w: Wanted) -> Self {
        self.wanted = Some(w);
        self
    }

    fn is_wanted(&self, spec: &ServiceSpec, wanted: &Option<BTreeSet<String>>) -> bool {
        match (&spec.pool, wanted) {
            (Some(series), Some(w)) => w.contains(series),
            _ => true,
        }
    }

    fn wanted_now(&self) -> Option<BTreeSet<String>> {
        self.wanted.as_ref().map(|f| f())
    }

    /// Démarre les workers des séries utilisées qui ne tournent pas encore (après un changement de série d'un site).
    pub fn start_workers(&self) -> Vec<OpResult> {
        let wanted = self.wanted_now();
        let mut out = vec![];
        for id in self.order.iter().copied() {
            let Ok(spec) = self.spec(id) else { continue };
            if spec.role != ServiceRole::PhpWorker || !self.is_wanted(spec, &wanted) {
                continue;
            }
            if self.lock().children.contains_key(id) || spec.port.map_or(false, probe::port_open) {
                continue;
            }
            match self.start(id) {
                Ok(()) => out.push(OpResult { id, ok: true, note: None }),
                Err(e) => out.push(OpResult { id, ok: false, note: Some(e.to_string()) }),
            }
        }
        out
    }

    /// Relance les workers que nous avions démarrés et qui se sont arrêtés (crash, kill).
    pub fn heal_workers(&self) -> Vec<&'static str> {
        let ids: Vec<&'static str> = self.desired.lock().unwrap_or_else(|e| e.into_inner()).iter().copied().collect();
        let mut healed = vec![];
        for id in ids {
            let Ok(spec) = self.spec(id) else { continue };
            if spec.role != ServiceRole::PhpWorker {
                continue;
            }
            let dead = {
                let mut g = self.lock();
                match g.children.get_mut(id) {
                    Some(c) => c.try_wait().ok().flatten().is_some(),
                    None => true,
                }
            };
            if dead && !spec.port.map_or(false, probe::port_open) {
                self.lock().children.remove(id);
                if self.start(id).is_ok() {
                    healed.push(id);
                }
            }
        }
        healed
    }

    pub fn with_own_root(mut self, root: Option<&str>) -> Self {
        self.own_root = root.map(|r| r.replace('\\', "/").to_lowercase());
        self
    }

    /// Alerte si le service est « externe » et que son processus n'appartient pas à astral-dev.
    fn conflict_of(&self, spec: &ServiceSpec, external: bool) -> (Option<String>, bool) {
        let Some(root) = self.own_root.as_ref() else { return (None, false) };
        let Some(port) = spec.port else { return (None, false) };
        if !external {
            self.owners.lock().unwrap_or_else(|e| e.into_inner()).remove(spec.id);
            return (None, false);
        }
        let cached = self.owners.lock().unwrap_or_else(|e| e.into_inner()).get(spec.id).cloned();
        let owner = match cached {
            Some(o) => o,
            None => {
                let o = probe::port_owner(port);
                self.owners.lock().unwrap_or_else(|e| e.into_inner()).insert(spec.id, o.clone());
                o
            }
        };
        let Some(path) = owner else { return (None, false) };
        if path.replace('\\', "/").to_lowercase().starts_with(root.as_str()) {
            return (None, true);
        }
        (Some(format!("Port {port} occupé par un autre programme : {path}. Changez le port dans le fichier de configuration ou arrêtez ce programme.")), false)
    }

    /// Port supplémentaire (ex. SMTP de Mailpit) tenu par un programme étranger : message d'alerte.
    fn extra_conflict(&self, spec: &ServiceSpec) -> Option<String> {
        let root = self.own_root.as_ref()?;
        for (label, port) in &spec.extra_ports {
            let key = (spec.id, *port);
            if !probe::port_open(*port) {
                self.extra_owners.lock().unwrap_or_else(|e| e.into_inner()).remove(&key);
                continue;
            }
            let cached = self.extra_owners.lock().unwrap_or_else(|e| e.into_inner()).get(&key).cloned();
            let owner = match cached {
                Some(o) => o,
                None => {
                    let o = probe::foreign_owner(*port, root);
                    self.extra_owners.lock().unwrap_or_else(|e| e.into_inner()).insert(key, o.clone());
                    o
                }
            };
            if let Some(path) = owner {
                return Some(format!("Port {label} {port} occupé par un autre programme : {path}. Utilisez « Choisir un port libre » ou arrêtez ce programme."));
            }
        }
        None
    }

    /// PID d'un processus d'astral-dev d'une session précédente qui tient encore le port de ce service.
    fn orphan_pid(&self, spec: &ServiceSpec) -> Option<u32> {
        let root = self.own_root.as_ref()?;
        let port = spec.port?;
        if !probe::port_open(port) || self.lock().children.contains_key(spec.id) {
            return None;
        }
        let pid = probe::port_pid(port)?;
        let path = probe::pid_path(pid)?;
        path.replace('\\', "/").to_lowercase().starts_with(root.as_str()).then_some(pid)
    }

    /// Arrête un processus orphelin d'astral-dev : arrêt gracieux (Redis/MySQL) puis fin d'arbre.
    fn stop_orphan(&self, spec: &ServiceSpec, pid: u32) {
        match &spec.stop {
            Stop::Kill | Stop::KillAndClean(_) => {}
            Stop::Redis { port, save, password } => probe::redis_shutdown(*port, *save, password.as_deref()),
            Stop::MysqlAdmin { exe, port } => {
                if exe.is_file() {
                    let mut c = Command::new(exe);
                    hide(&mut c)
                        .args(["-uroot", "--protocol=tcp", "--host=127.0.0.1", &format!("--port={port}"), "shutdown"])
                        .stdout(Stdio::null())
                        .stderr(Stdio::null());
                    let _ = c.status();
                }
            }
        }
        if let Some(port) = spec.port {
            let deadline = Instant::now() + STOP_GRACE;
            while Instant::now() < deadline && probe::port_open(port) {
                std::thread::sleep(Duration::from_millis(150));
            }
            if probe::port_open(port) {
                let mut c = Command::new("taskkill");
                hide(&mut c).args(["/PID", &pid.to_string(), "/T", "/F"]).stdout(Stdio::null()).stderr(Stdio::null());
                let _ = c.status();
            }
        }
        if let Stop::KillAndClean(f) = &spec.stop {
            f();
        }
    }

    /// « Tout arrêter » depuis l'interface ou la zone de notification : services lancés par cette session
    /// et processus d'astral-dev restés d'une session précédente (jamais ceux d'un autre programme).
    pub fn stop_everything(&self) -> Vec<OpResult> {
        let mut out = self.stop_all();
        for id in self.order.iter().rev().copied() {
            let Ok(spec) = self.spec(id) else { continue };
            if let Some(pid) = self.orphan_pid(spec) {
                self.stop_orphan(spec, pid);
                out.push(OpResult { id, ok: !spec.port.map_or(false, probe::port_open), note: Some("processus d'une session précédente".into()) });
            }
        }
        out
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn spec(&self, id: &str) -> Result<&ServiceSpec, AppError> {
        self.specs.iter().find(|s| s.id == id).ok_or_else(|| AppError::UnknownService(id.into()))
    }

    pub fn log_path(&self, id: &str) -> PathBuf {
        self.logs.join(format!("{id}.log"))
    }

    // ---------- état ----------

    /// PID des processus lancés par cette session (id du service, PID) : diagnostic et mesures de ressources.
    #[cfg(test)]
    pub fn child_pids(&self) -> Vec<(&'static str, u32)> {
        self.lock().children.iter().map(|(id, c)| (*id, c.id())).collect()
    }

    pub fn statuses(&self) -> Vec<ServiceStatus> {
        // Sondes en parallèle : un port fermé coûte ~150 ms.
        let open: Vec<bool> = std::thread::scope(|sc| {
            let hs: Vec<_> = self
                .specs
                .iter()
                .map(|s| sc.spawn(move || s.port.map(probe::port_open).unwrap_or(false)))
                .collect();
            hs.into_iter().map(|h| h.join().unwrap_or(false)).collect()
        });
        self.specs
            .iter()
            .zip(open)
            .map(|(s, o)| {
                let mut st = self.status_of(s, o);
                let (mut conflict, orphan) = self.conflict_of(s, st.external);
                if conflict.is_none() && !st.managed {
                    conflict = self.extra_conflict(s);
                }
                st.conflict = conflict;
                st.orphan = orphan;
                st
            })
            .collect()
    }

    fn status_of(&self, spec: &ServiceSpec, open: bool) -> ServiceStatus {
        let mut guard = self.lock();
        let inner = &mut *guard;
        let mut pid = None;
        let mut exited = None;
        if let Some(ch) = inner.children.get_mut(spec.id) {
            match ch.try_wait() {
                Ok(Some(st)) => exited = Some(format!("processus terminé ({st})")),
                Ok(None) => pid = Some(ch.id()),
                Err(_) => {}
            }
        }
        if let Some(msg) = exited {
            inner.children.remove(spec.id);
            inner.errors.insert(spec.id, msg);
        }
        let managed = inner.children.contains_key(spec.id);
        let transient = inner.transient.get(spec.id).copied();
        let error = inner.errors.get(spec.id).cloned();
        drop(guard);

        let state = if !spec.enabled {
            "disabled"
        } else if let Some(t) = transient {
            t
        } else if spec.runtime {
            if spec.launch.is_ok() { "running" } else { "failed" }
        } else if open {
            "running"
        } else if error.is_some() {
            "failed"
        } else {
            "stopped"
        };
        let error = error.or_else(|| {
            if spec.runtime { spec.launch.as_ref().err().cloned() } else { None }
        });
        ServiceStatus {
            id: spec.id,
            name: spec.name,
            meta: spec.meta.clone(),
            state,
            managed,
            external: open && !managed && !spec.runtime,
            runtime: spec.runtime,
            pid,
            error,
            conflict: None,
            orphan: false,
            pool: spec.pool.clone(),
        }
    }

    // ---------- démarrage ----------

    pub fn start(&self, id: &str) -> Result<(), AppError> {
        let spec = self.spec(id)?;
        if spec.runtime {
            return Err(AppError::NotStartable(format!("{} n'a pas de processus propre", spec.name)));
        }
        if !spec.enabled {
            return Err(AppError::NotStartable(format!("{} est désactivé dans la configuration", spec.name)));
        }
        if self.lock().children.contains_key(spec.id) {
            return Ok(());
        }
        if let Some(msg) = self.extra_conflict(spec) {
            return Err(AppError::StartFailed(msg));
        }
        if let Some(pf) = &spec.preflight {
            pf().map_err(AppError::StartFailed)?;
        }
        let port = spec.port.unwrap_or(0);
        if probe::port_open(port) {
            return Err(AppError::PortInUse(port)); // F-004
        }
        let launch = spec.launch.as_ref().map_err(|e| AppError::BinaryNotFound(e.clone()))?;

        {
            let mut g = self.lock();
            g.transient.insert(spec.id, "starting");
            g.errors.remove(spec.id);
        }
        let res = self.do_start(spec, launch, port);
        let mut g = self.lock();
        g.transient.remove(spec.id);
        if let Err(e) = &res {
            g.errors.insert(spec.id, e.to_string());
        } else if spec.role == ServiceRole::PhpWorker {
            self.desired.lock().unwrap_or_else(|e| e.into_inner()).insert(spec.id);
        }
        res
    }

    fn ready(spec: &ServiceSpec, port: u16) -> bool {
        if spec.id == "redis" { probe::redis_ping(port) } else { probe::port_open(port) }
    }

    fn do_start(&self, spec: &ServiceSpec, launch: &crate::services::Launch, port: u16) -> Result<(), AppError> {
        fs::create_dir_all(&self.logs)?;
        for (path, content) in &launch.write_files {
            if let Some(dir) = path.parent() {
                fs::create_dir_all(dir)?;
            }
            fs::write(path, content)?;
            if spec.id == "redis" && path.file_name().is_some_and(|n| n == "redis.conf") {
                crate::secrets::restrict_to_user(path); // contient requirepass
            }
        }
        let log_path = self.log_path(spec.id);
        if let Some(init) = &launch.init {
            if !init.marker.exists() {
                let out = OpenOptions::new().create(true).append(true).open(&log_path)?;
                let err = out.try_clone()?;
                let mut c = Command::new(&init.program);
                c.args(&init.args).current_dir(&init.cwd).stdin(Stdio::null()).stdout(Stdio::from(out)).stderr(Stdio::from(err));
                hide(&mut c);
                let st = c
                    .status()
                    .map_err(|e| AppError::StartFailed(format!("{} : initialisation impossible ({e})", spec.name)))?;
                if !st.success() {
                    return Err(AppError::StartFailed(format!("{} : initialisation échouée ({st}), voir les logs", spec.name)));
                }
            }
        }
        let out = OpenOptions::new().create(true).append(true).open(&log_path)?;
        let err = out.try_clone()?;
        let mut cmd = Command::new(&launch.program);
        cmd.args(&launch.args)
            .envs(launch.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .current_dir(&launch.cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::from(out))
            .stderr(Stdio::from(err));
        hide(&mut cmd);
        let child = cmd
            .spawn()
            .map_err(|e| AppError::StartFailed(format!("{} : lancement impossible ({e})", spec.name)))?;
        self.lock().children.insert(spec.id, child);

        let timeout = Duration::from_secs(spec.start_timeout_secs);
        let deadline = Instant::now() + timeout;
        loop {
            let exited = {
                let mut g = self.lock();
                let status = match g.children.get_mut(spec.id) {
                    Some(c) => c.try_wait().ok().flatten().map(|s| s.to_string()),
                    None => Some("processus absent".into()),
                };
                if status.is_some() {
                    g.children.remove(spec.id);
                }
                status
            };
            if let Some(st) = exited {
                return Err(AppError::StartFailed(format!(
                    "{} s'est arrêté au démarrage ({st}){} — voir {}",
                    spec.name,
                    log_cause(&log_path),
                    log_path.display()
                )));
            }
            if Self::ready(spec, port) {
                return Ok(());
            }
            if Instant::now() > deadline {
                self.kill(spec.id);
                return Err(AppError::Timeout(format!("{} n'a pas répondu en {} s", spec.name, timeout.as_secs())));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    // ---------- arrêt ----------

    fn kill(&self, id: &str) {
        let child = self.lock().children.remove(id);
        if let Some(mut c) = child {
            kill_tree(&mut c);
        }
    }

    pub fn stop(&self, id: &str) -> Result<(), AppError> {
        let spec = self.spec(id)?;
        self.desired.lock().unwrap_or_else(|e| e.into_inner()).remove(spec.id);
        if spec.runtime {
            return Err(AppError::NotStartable(format!("{} n'a pas de processus propre", spec.name)));
        }
        if !self.lock().children.contains_key(spec.id) {
            if let Some(pid) = self.orphan_pid(spec) {
                self.stop_orphan(spec, pid);
                return Ok(());
            }
            return match spec.port {
                Some(p) if probe::port_open(p) => Err(AppError::NotManaged(spec.name.into())),
                _ => Ok(()),
            };
        }
        self.lock().transient.insert(spec.id, "stopping");

        match &spec.stop {
            Stop::Kill | Stop::KillAndClean(_) => {}
            Stop::Redis { port, save, password } => probe::redis_shutdown(*port, *save, password.as_deref()),
            Stop::MysqlAdmin { exe, port } => {
                if exe.is_file() {
                    let mut c = Command::new(exe);
                    hide(&mut c)
                        .args(["-uroot", "--protocol=tcp", "--host=127.0.0.1", &format!("--port={port}"), "shutdown"])
                        .stdout(Stdio::null())
                        .stderr(Stdio::null());
                    let _ = c.status();
                }
            }
        }
        // Les services « Kill » n'ont pas d'arrêt gracieux : on passe directement à la fin d'arbre.
        if !matches!(spec.stop, Stop::Kill | Stop::KillAndClean(_)) {
            let deadline = Instant::now() + STOP_GRACE;
            while Instant::now() < deadline {
                let gone = {
                    let mut g = self.lock();
                    match g.children.get_mut(spec.id) {
                        Some(c) => c.try_wait().ok().flatten().is_some(),
                        None => true,
                    }
                };
                if gone {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        self.kill(spec.id); // no-op si déjà terminé (taskkill échoue silencieusement)
        if let Stop::KillAndClean(f) = &spec.stop {
            f();
        }
        let mut g = self.lock();
        g.transient.remove(spec.id);
        g.errors.remove(spec.id);
        Ok(())
    }

    pub fn restart(&self, id: &str) -> Result<(), AppError> {
        self.stop(id)?;
        self.start(id)
    }

    // ---------- groupes ----------

    pub fn start_all(&self) -> Vec<OpResult> {
        let mut out = vec![];
        let wanted = self.wanted_now();
        for id in self.order.iter().copied() {
            let Ok(spec) = self.spec(id) else { continue };
            if !spec.enabled || spec.role == ServiceRole::OnDemand || !self.is_wanted(spec, &wanted) {
                continue;
            }
            let external = spec.port.map(probe::port_open).unwrap_or(false) && !self.lock().children.contains_key(id);
            if external {
                out.push(OpResult { id, ok: true, note: Some("déjà actif (externe)".into()) });
                continue;
            }
            match self.start(id) {
                Ok(()) => out.push(OpResult { id, ok: true, note: None }),
                Err(e) => out.push(OpResult { id, ok: false, note: Some(e.to_string()) }),
            }
        }
        out
    }

    /// N'arrête que les services lancés par astral-dev.
    pub fn stop_all(&self) -> Vec<OpResult> {
        let mut out = vec![];
        for id in self.order.iter().rev().copied() {
            if !self.lock().children.contains_key(id) {
                continue;
            }
            match self.stop(id) {
                Ok(()) => out.push(OpResult { id, ok: true, note: None }),
                Err(e) => out.push(OpResult { id, ok: false, note: Some(e.to_string()) }),
            }
        }
        out
    }

    // ---------- logs ----------

    pub fn logs(&self, id: &str, lines: usize) -> Result<Vec<String>, AppError> {
        self.spec(id)?;
        let path = self.log_path(id);
        let Ok(mut f) = fs::File::open(&path) else { return Ok(vec![]) };
        let len = f.metadata()?.len();
        f.seek(SeekFrom::Start(len.saturating_sub(256 * 1024)))?;
        let mut buf = Vec::new();
        f.read_to_end(&mut buf)?;
        let text = String::from_utf8_lossy(&buf);
        let all: Vec<&str> = text.lines().collect();
        let start = all.len().saturating_sub(lines);
        Ok(all[start..].iter().map(|s| s.to_string()).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::paths::AppPaths;
    use crate::services;

    #[test]
    fn on_demand_service_is_known_and_stoppable_but_never_started_by_start_all() {
        let root = std::env::temp_dir().join(format!("rs-ondemand-{}", std::process::id()));
        let cfg = Config::standalone(&root.to_string_lossy().replace('\\', "/"), false, |_| false);
        let paths = AppPaths::from_config(&cfg);
        let sup = Supervisor::new(services::build(&cfg, &paths), paths.logs());
        assert!(sup.order.contains(&"adminer"), "présent dans l'ordre (état, arrêt) : {:?}", sup.order);
        assert_eq!(sup.order.last(), Some(&"adminer"), "arrêté en premier par `stop_all` (ordre inverse)");
        assert!(sup.start_all().iter().all(|r| r.id != "adminer"), "« Tout démarrer » ne lance pas Adminer");
        assert!(sup.statuses().iter().any(|s| s.id == "adminer"), "visible dans la liste des services");
        let _ = std::fs::remove_dir_all(&root);
    }

    fn sup_with(cfg: &Config, tag: &str) -> Supervisor {
        let mut cfg = cfg.clone();
        cfg.paths.data = std::env::temp_dir().join(format!("astral-dev-{tag}-{}", std::process::id())).to_string_lossy().to_string();
        let paths = AppPaths::from_config(&cfg);
        Supervisor::new(services::build(&cfg, &paths), paths.logs())
    }

    #[test]
    fn unknown_service_and_runtime_are_rejected() {
        let s = sup_with(&Config::default(), "rej");
        assert!(matches!(s.start("nope"), Err(AppError::UnknownService(_))));
        assert!(matches!(s.start("php"), Err(AppError::NotStartable(_))));
    }

    #[test]
    fn occupied_port_is_refused_and_flagged_external() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut cfg = Config::default();
        cfg.redis.port = l.local_addr().unwrap().port();
        let s = sup_with(&cfg, "port");
        assert!(matches!(s.start("redis"), Err(AppError::PortInUse(_))));
        let st = s.statuses().into_iter().find(|x| x.id == "redis").unwrap();
        assert!(st.external && st.state == "running" && !st.managed);
        assert!(matches!(s.stop("redis"), Err(AppError::NotManaged(_))));
    }

    /// Pile complète sur les ports par défaut : Laragon doit être arrêté.
    #[test]
    #[ignore]
    fn full_stack_cycle() {
        let s = sup_with(&Config::default(), "full");
        let res = s.start_all();
        for r in &res {
            assert!(r.ok, "{} : {:?}", r.id, r.note);
        }
        for st in s.statuses().into_iter().filter(|x| !x.runtime) {
            assert!(st.state == "running" && st.managed, "{} : {} {:?}", st.id, st.state, st.error);
        }
        let stopped = s.stop_all();
        assert!(stopped.iter().all(|r| r.ok), "{stopped:?}");
        for st in s.statuses().into_iter().filter(|x| !x.runtime) {
            assert_eq!(st.state, "stopped", "{}", st.id);
        }
    }

    /// Nécessite le vrai redis-server.exe : `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn redis_full_cycle() {
        let mut cfg = Config::default();
        cfg.redis.port = 16379;
        let s = sup_with(&cfg, "redis");
        s.start("redis").expect("start");
        let st = s.statuses().into_iter().find(|x| x.id == "redis").unwrap();
        assert!(st.state == "running" && st.managed && st.pid.is_some());
        assert!(probe::redis_ping(16379));
        s.stop("redis").expect("stop");
        assert!(!probe::port_open(16379));
        let st = s.statuses().into_iter().find(|x| x.id == "redis").unwrap();
        assert_eq!(st.state, "stopped");
    }

    /// Un port supplémentaire (SMTP de Mailpit) tenu par un autre programme bloque le démarrage avec un message
    /// qui nomme le port, et apparaît comme conflit dans l'état du service.
    #[test]
    fn foreign_program_on_an_extra_port_blocks_start_and_is_reported() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let mut cfg = Config::default();
        // port HTTP libre de CETTE machine (le Mailpit de Laragon peut occuper 8025) : seul le port SMTP est étranger
        cfg.mailpit.http = { let t = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); t.local_addr().unwrap().port() };
        let paths = AppPaths::from_config(&cfg);
        let mut specs = crate::services::build(&cfg, &paths);
        for sp in specs.iter_mut().filter(|sp| sp.id == "mailpit") {
            sp.extra_ports = vec![("SMTP", port)];
        }
        let sup = Supervisor::new(specs, std::env::temp_dir().join("astral-dev-extra-logs"))
            .with_own_root(Some("C:/astral-dev-inexistant"));
        let err = sup.start("mailpit").unwrap_err().to_string();
        assert!(err.contains("SMTP") && err.contains(&port.to_string()) && err.contains("occupé"), "{err}");
        let st = sup.statuses().into_iter().find(|s| s.id == "mailpit").unwrap();
        assert!(st.conflict.as_deref().map_or(false, |m| m.contains("SMTP")), "{:?}", st.conflict);
        drop(l);
    }

    /// Un contrôle de pré-lancement qui échoue bloque le démarrage et affiche la cause exacte (pas seulement un code de sortie).
    #[test]
    fn preflight_failure_blocks_start_with_the_exact_cause() {
        let cfg = Config::default();
        let paths = AppPaths::from_config(&cfg);
        let mut specs = crate::services::build(&cfg, &paths);
        for sp in specs.iter_mut().filter(|sp| sp.id == "redis") {
            sp.preflight = Some(std::sync::Arc::new(|| Err("AH00526: Syntax error on line 1 of auto.casse.test.conf".to_string())));
        }
        let sup = Supervisor::new(specs, std::env::temp_dir().join("astral-dev-preflight-logs"));
        let err = sup.start("redis").unwrap_err().to_string();
        assert!(err.contains("AH00526") && err.contains("auto.casse.test.conf"), "{err}");
    }

    #[test]
    fn log_cause_shows_the_last_useful_lines() {
        let d = std::env::temp_dir().join(format!("astral-dev-logcause-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("x.log");
        std::fs::write(&f, "démarrage

AH00526: Syntax error on line 1
Invalid command 'Foo'
").unwrap();
        let c = log_cause(&f);
        assert!(c.contains("AH00526") && c.contains("Invalid command"), "{c}");
        assert_eq!(log_cause(&d.join("absent.log")), "");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Mesures de la phase 8 (ignoré par défaut) : durée de démarrage de chaque service, mémoire de chaque arbre de
    /// processus, arrêt sans orphelin. Racine de test `C:/rustral-p8-test` avec une jonction `bin` vers un `bin/` installé
    /// (lecture seule) ; données, ports et configurations propres au test.
    #[test]
    #[ignore]
    fn real_stack_startup_memory_and_clean_shutdown() {
        use std::time::Instant;
        let root = std::env::var("ASTRAL_TEST_ROOT").unwrap_or_else(|_| "C:/rustral-p8-test".into());
        let mut cfg = Config::standalone(&root, false, |_| false);
        cfg.web.port = 18181;
        cfg.mysql.port = 13396;
        cfg.redis.port = 16396;
        cfg.mailpit.http = 18096;
        cfg.mailpit.smtp = 11096;
        cfg.adminer.port = 18097;
        let paths = AppPaths::from_config(&cfg);
        for d in [paths.www.clone(), paths.data.clone(), paths.logs(), paths.sites_enabled()] {
            std::fs::create_dir_all(d).unwrap();
        }
        let sup = Supervisor::new(services::build(&cfg, &paths), paths.logs());
        let ids: Vec<&'static str> = sup.statuses().iter().map(|s| s.id).collect();
        let mut order: Vec<&'static str> = vec!["mysql", "redis"];
        order.extend(ids.iter().copied().filter(|i| i.starts_with("php-")));
        order.extend(["apache", "caddy", "mailpit", "adminer"].iter().copied().filter(|i| ids.contains(i)));
        println!("== Démarrage (premier lancement d'un datadir MySQL neuf inclus)");
        let t0 = Instant::now();
        for id in &order {
            let t = Instant::now();
            let r = sup.start(id);
            println!("  {id:<14} {:>6.1} s  {}", t.elapsed().as_secs_f32(), r.as_ref().map(|_| "ok".to_string()).unwrap_or_else(|e| format!("ERREUR {e}")));
            r.unwrap_or_else(|e| panic!("{id} : {e}"));
        }
        println!("  {:<14} {:>6.1} s", "TOTAL", t0.elapsed().as_secs_f32());
        std::thread::sleep(Duration::from_secs(3));
        // mémoire (jeu de travail) de chaque arbre de processus
        let pids = sup.child_pids();
        let list = pids.iter().map(|(_, p)| p.to_string()).collect::<Vec<_>>().join(",");
        let script = format!(
            "$all = Get-CimInstance Win32_Process; $by = @{{}}; foreach($p in $all){{ $by[[int]$p.ParentProcessId] += @($p) }}; \
             function Tree($id){{ $s = 0; $n = 0; $stack = New-Object System.Collections.Stack; $stack.Push([int]$id); while($stack.Count){{ $c = $stack.Pop(); $q = $all | Where-Object {{ $_.ProcessId -eq $c }}; if($q){{ $s += [int64]$q.WorkingSetSize; $n++ }}; foreach($k in $by[$c]){{ $stack.Push([int]$k.ProcessId) }} }}; '{{0}} {{1}}' -f $s, $n }}; \
             foreach($i in @({list})){{ '{{0}} {{1}}' -f $i, (Tree $i) }}"
        );
        let out = Command::new("powershell").args(["-NoProfile", "-Command", &script]).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        println!("== Mémoire (jeu de travail, arbre de processus)");
        let mut total = 0u64;
        for l in text.lines() {
            let v: Vec<&str> = l.split_whitespace().collect();
            if v.len() == 3 {
                let pid: u32 = v[0].parse().unwrap_or(0);
                let (bytes, n): (u64, u32) = (v[1].parse().unwrap_or(0), v[2].parse().unwrap_or(0));
                let id = pids.iter().find(|(_, p)| *p == pid).map(|(i, _)| *i).unwrap_or("?");
                println!("  {id:<14} {:>7.1} Mo  ({n} processus)", bytes as f64 / 1048576.0);
                total += bytes;
            }
        }
        println!("  {:<14} {:>7.1} Mo", "TOTAL", total as f64 / 1048576.0);
        // arrêt propre : aucun processus ni port restant
        let t = Instant::now();
        let res = sup.stop_all();
        println!("== Arrêt : {:.1} s", t.elapsed().as_secs_f32());
        assert!(res.iter().all(|r| r.ok), "{res:?}");
        std::thread::sleep(Duration::from_millis(1500));
        for (id, pid) in &pids {
            let alive = Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/NH"]).output().map(|o| String::from_utf8_lossy(&o.stdout).contains(&pid.to_string())).unwrap_or(false);
            assert!(!alive, "{id} (PID {pid}) tourne encore après l'arrêt");
        }
        for port in [cfg.web.port, cfg.mysql.port, cfg.redis.port, cfg.mailpit.http, cfg.adminer.port] {
            assert!(!probe::port_open(port), "port {port} encore ouvert après l'arrêt");
        }
        println!("  aucun processus ni port restant");
    }

    /// Réel (ignoré par défaut) : les deux défauts de la 0.9.8. (1) Caddy sans aucun site doit démarrer ; (2) Apache lancé
    /// après la création d'un certificat (spécification calculée avant) écoute en HTTPS. Racine `C:/rustral-p9-test`
    /// avec jonction `bin` vers un `bin/` installé (lecture seule) ; certificat d'essai par openssl.
    #[test]
    #[ignore]
    fn real_caddy_without_site_starts_and_apache_picks_up_a_later_certificate() {
        let root = std::env::var("ASTRAL_TEST_ROOT").unwrap_or_else(|_| "C:/rustral-p9-test".into());
        let openssl = std::env::var("ASTRAL_TEST_OPENSSL").unwrap_or_else(|_| "D:/laragon/bin/git/usr/bin/openssl.exe".into());
        let mut cfg = Config::standalone(&root, false, |_| false);
        cfg.web.port = 18196;
        cfg.web.ssl_port = 18446;
        cfg.web.caddy_admin_port = 18029;
        cfg.adminer.port = 18197;
        let _ = std::fs::remove_dir_all(format!("{root}/etc"));
        let _ = std::fs::remove_dir_all(format!("{root}/data"));
        // Caddy seul, sans aucun site
        cfg.web.mode = "caddy".into();
        let paths = AppPaths::from_config(&cfg);
        std::fs::create_dir_all(paths.logs()).unwrap();
        let sup = Supervisor::new(services::build(&cfg, &paths), paths.logs());
        sup.start("caddy").unwrap_or_else(|e| panic!("Caddy sans site : {e}"));
        assert!(probe::port_open(cfg.web.port));
        sup.stop("caddy").unwrap();
        // Apache seul : la spécification est construite AVANT que le certificat existe
        cfg.web.mode = "apache".into();
        let paths = AppPaths::from_config(&cfg);
        let sup = Supervisor::new(services::build(&cfg, &paths), paths.logs());
        std::fs::create_dir_all(paths.ssl_dir()).unwrap();
        let (crt, key) = crate::mkcert::cert_paths(&paths.ssl_dir(), "demo.test");
        let out = std::process::Command::new(&openssl)
            .args(["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-subj", "/CN=demo.test", "-keyout"])
            .arg(&key)
            .arg("-out")
            .arg(&crt)
            .output()
            .expect("openssl");
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let public = paths.www.join("demo").join("public");
        std::fs::create_dir_all(&public).unwrap();
        std::fs::write(public.join("index.php"), "ok").unwrap();
        crate::vhosts::ensure(&paths.sites_enabled(), "demo.test", &public, &paths.ssl_dir(), None, cfg.web.port, cfg.ssl_port()).unwrap();
        sup.start("apache").unwrap_or_else(|e| panic!("Apache : {e}"));
        std::thread::sleep(Duration::from_millis(500));
        let https = probe::port_open(cfg.ssl_port());
        sup.stop("apache").unwrap();
        assert!(https, "le port HTTPS est ouvert dès ce démarrage, sans relancer l'application");
    }
}
