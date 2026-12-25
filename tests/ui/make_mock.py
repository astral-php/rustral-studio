"""Banc d'essai de l'interface sans Tauri : génère tests/ui/_mock.html (fausse API Tauri).

Usage, depuis la racine du dépôt :
    python tests/ui/make_mock.py
    python -m http.server 8765 --bind 127.0.0.1
Ouvrir http://127.0.0.1:8765/tests/ui/_mock.html, parcourir chaque page du menu, puis lire `window.__errors`
(doit rester vide). Leçon de la 0.7.0-dev : une erreur dans `show()` avait vidé toutes les pages.
_mock.html n'est pas versionné.
"""
import pathlib

root = pathlib.Path(__file__).resolve().parents[2]
t = (root / "src" / "index.html").read_text(encoding="utf-8")

mock = r"""<script>
const svc = (id, name, meta, state, extra = {}) => ({ id, name, meta, state, managed: true, orphan: false, external: false, conflict: null, error: null, runtime: false, pool: null, ...extra });
const MOCK = {
  list_services: () => [svc("caddy","Caddy","port 80 · caddy-v2","running"), svc("apache","Apache","port 8081 · httpd","running"), svc("php","PHP","8.3.33","running",{runtime:true}), svc("mysql","MySQL","port 3306","running"), svc("redis","Redis","127.0.0.1:6379","running"), svc("mailpit","Mailpit","SMTP 1025 · UI 8025","stopped"), svc("php-8.3-1","PHP 8.3 · worker 1","port 9083","running",{pool:"8.3"}), svc("php-8.3-2","PHP 8.3 · worker 2","port 9183","running",{pool:"8.3"})],
  startup_warnings: () => [],
  setup_status: () => ({ standalone: true, ready: true, missing: [], total: 6, laragon: null }),
  settings_get: () => ({ standalone: true, file: "C:/astral-dev/astral-dev.toml", php_version: "8.3", php_installed: ["8.3","8.4"], php_workers: 2, redis_version: "", web_mode: "caddy+apache", apache_port: 8081, caddy_admin_port: 2019, caddy_installed: true, web_port: 80, tld: "test", mysql_port: 3306, redis_port: 6379, mailpit_http: 8025, mailpit_smtp: 1025, close_to_tray: false, start_minimized: false, autostart_services: false, mailpit_window: true, www: "C:/astral-dev/www" }),
  mkcert_status: () => ({ installed: true, ca_trusted: true, ssl_port: 443 }),
  list_projects: () => [
    { name: "demo", astral: true, package: "astral-php/astral-starter", version: "1.0", domain: "demo.test", vhost: true, hosts: true, https: true, cache_driver: "redis", php: "8.3", php_own: false, backend: "apache" },
    { name: "htest", astral: false, package: null, version: null, domain: "htest.test", vhost: false, hosts: false, https: false, cache_driver: null, php: "8.3", php_own: false, backend: null }],
  list_php_versions: () => ({ default: "8.3", installed: ["8.3","8.4"], workers: 2, standalone: true, web_mode: "caddy+apache" }),
  list_templates: () => [["starter","astral-php/astral-starter"]],
  components_list: () => ({ components: window.__comps ?? [{ id: "caddy", name: "Caddy", required: false, versions: [{ version: "latest", installed: true, size: 0 }] }] }),
  list_logs: () => ["caddy.log", "apache.log"],
  tail_log: () => ["ligne 1", "ligne 2"],
  redis_info: () => ({ version: "5.0.14", uptime_seconds: 100, used_memory_human: "1K", connected_clients: 1, keyspace_hits: 1, keyspace_misses: 1, ops_per_sec: 1, dbsize: 3 }),
  // Phase 7 : état de la base d'un projet, modifiable depuis le test (window.__db)
  project_db_status: () => window.__db,
  cache_status: () => window.__cache,
  cache_prepare: () => ({ provider_registered: true, keys_added: ["CACHE_DRIVER"] }), cache_set_driver: () => null, cache_test: () => "Cache « file » opérationnel : astral-cache a écrit, relu puis supprimé une clé de test.",
  data_dir_security: () => window.__sec, restrict_data_dir: () => { window.__sec = { path: "C:/rustral-studio", restricted: true, can_restrict: true, reason: null }; return window.__sec; },
  mail_status: () => window.__mail, mail_set_mailpit: () => null, mail_restore: () => null, mail_test: () => null, open_mailpit: () => null,
  install_component: () => null, cancel_install: () => null, use_caddy_fallback: () => ({ switched: true, reason: null }),
  list_orphans: () => window.__orphans ?? [], clean_orphans: () => { const n = (window.__orphans ?? []).length; window.__orphans = []; return { removed: n, restart_needed: false }; },
  open_adminer: () => null, create_mysql_db: () => ({ db: "demo", user: "demo", port: 3306 }), use_sqlite: () => "database/demo.sqlite", drop_mysql_db: () => ({ db: "demo", user: "demo", port: 3306 }), start_service: () => null,
  redis_scan: () => ({ cursor: "0", keys: [{ key: "astral:cache:a", kind: "string", ttl: 60 }] }),
};
window.__calls = [];
window.__listeners = {};
window.__args = [];
window.__mail = { has_env: true, driver: "mail", host: "localhost", port: 25, to_mailpit: false, smtp_port: 1026, mailpit_installed: true, mailpit_up: true, has_backup: false };
window.__sec = { path: "C:/rustral-studio", restricted: false, can_restrict: true, reason: null };
window.__cache = { astral: true, has_env: true, driver: "file", support: "astral-cache", provider_registered: true, ext_redis: true, redis_up: true, redis_port: 6379, has_backup: false, needs_setup: false,
  drivers: [{id:"file",label:"Fichiers (défaut)",available:true,note:null},{id:"array",label:"Mémoire (array)",available:true,note:"sans persistance entre les requêtes : pour les tests"},{id:"redis",label:"Redis",available:true,note:null},{id:"memcache",label:"Memcache",available:false,note:"Memcached n'est pas fourni par Rustral Studio"}] };
window.__db = { kind: "sqlite", driver: "sqlite", name: "database/demo.sqlite", user: null, exists: true, size: 4096, mysql_up: true, adminer_installed: true, can_create_mysql: true, mysql_db_exists: false };
window.__TAURI__ = { core: { invoke: async (c, a) => { window.__calls.push(c); window.__args.push([c, a]); if (MOCK[c]) return MOCK[c](a); return null; } }, event: { listen: async (n, cb) => { (window.__listeners[n] ??= []).push(cb); return () => {}; } }, app: { getVersion: async () => "test" } };
window.__errors = [];
window.addEventListener("error", (e) => window.__errors.push(e.message));
window.addEventListener("unhandledrejection", (e) => window.__errors.push("promise: " + (e.reason?.message ?? e.reason)));
</script>
"""

t = t.replace('<script type="module" src="main.js"></script>', mock + '<script type="module" src="main.js"></script>')
t = t.replace("<head>", '<head>\n  <base href="/src/">', 1)
(root / "tests" / "ui" / "_mock.html").write_text(t, encoding="utf-8")
print("ok : tests/ui/_mock.html")
