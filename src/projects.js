// Page Projets : liste, création (Composer), console Astral (liste blanche), exposition .local.
// Contenu affiché via textContent uniquement.
import { appendAnsi } from "./ansi.js";
const T = () => window.__TAURI__;
const invoke = (c, a) => T().core.invoke(c, a);
const $ = (id) => document.getElementById(id);
const el = (tag, cls, text) => {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text !== undefined) e.textContent = text;
  return e;
};

import { installRecommended } from "./components.js";

// Commandes de la console (liste blanche côté Rust). « aide » n'est pas une commande Astral : l'aide d'une commande est
// `<commande> --help` ; on choisit donc la commande dans un second menu.
const COMMANDS = ["list", "migrate", "migrate:status", "migrate:rollback", "cache:clear", "make:module", "make:model", "make:dao", "make:controller", "make:migration"];
const HELP = "__aide";
const HINTS = {
  "make:module": "Nom ex. Article [--api] [--no-migrate]",
  "make:model": "Nom ex. Article",
  "make:dao": "Nom ex. Article",
  "make:controller": "Nom ex. Article [--resource | --api]",
  "make:migration": "Nom ex. create_articles_table",
};
let toast = (m) => console.error(m);
let currentJob = null;
let currentProject = null;
let onJobDone = null;
let ficheName = null;
let consoleUi = "job"; // « job » : fenêtre console ; « fiche » : console intégrée à la fiche
const cu = (s) => $(`${consoleUi}-${s}`);
let lastList = [];
let lastPhp = { installed: [], default: null, standalone: false, web_mode: "apache" };

export function initProjects(toastFn) {
  toast = toastFn;
  $("projects-refresh").addEventListener("click", load);
  $("orphans-clean").addEventListener("click", cleanOrphans);
  $("project-new").addEventListener("click", openNew);
  $("projects-www").addEventListener("click", () => invoke("open_folder", { target: "www" }).catch(toast));
  $("fiche-close").addEventListener("click", () => $("fiche").close());
  $("fiche-open").addEventListener("click", () => invoke("open_site", { name: ficheName }).catch(toast));
  $("fiche-folder").addEventListener("click", () => invoke("open_folder", { target: ficheName }).catch(toast));
  $("fiche-www").addEventListener("click", () => invoke("open_folder", { target: "www" }).catch(toast));
  $("fiche-run").addEventListener("click", () => runConsole("fiche"));
  $("fiche-args").addEventListener("keydown", (e) => { if (e.key === "Enter") { e.preventDefault(); runConsole("fiche"); } });
  $("fiche").addEventListener("close", () => { ficheName = null; });
  $("np-template").addEventListener("change", updateTemplateHint);
  $("np-cancel").addEventListener("click", () => $("new-project").close());
  $("new-project-form").addEventListener("submit", createProject);
  $("job-close").addEventListener("click", () => $("job").close());
  $("cache-close").addEventListener("click", () => $("cache").close());
  $("job-run").addEventListener("click", () => runConsole("job"));
  for (const ui of ["job", "fiche"]) {
    const sel = $(`${ui}-cmd`), help = $(`${ui}-help`), args = $(`${ui}-args`);
    sel.replaceChildren(...COMMANDS.map((c) => { const o = el("option", null, c); o.value = c; return o; }), Object.assign(el("option", null, "aide d'une commande…"), { value: HELP }));
    help.replaceChildren(...COMMANDS.filter((c) => c !== "list").map((c) => { const o = el("option", null, c); o.value = c; return o; }));
    const refresh = () => {
      const isHelp = sel.value === HELP;
      help.hidden = !isHelp;
      args.hidden = isHelp;
      args.placeholder = HINTS[sel.value] ?? "arguments (facultatif)";
    };
    sel.addEventListener("change", refresh);
    refresh();
  }
  // F-016 : un nouveau dossier apparaît sous www/
  T().event.listen("www-new-project", (e) => {
    toast(`Nouveau dossier détecté : ${e.payload}`, "info");
    if (!$("view-projects").hidden) load();
  });
  T().event.listen("console-line", (e) => {
    if (e.payload.job !== currentJob) return;
    // couleurs ANSI de la console Astral rendues comme dans un terminal (nœuds texte et <span>, jamais innerHTML)
    appendAnsi(cu("out"), (e.payload.stderr ? "! " : "") + e.payload.line + "\n");
  });
  T().event.listen("console-done", (e) => {
    if (e.payload.job !== currentJob) return;
    cu("status").textContent = e.payload.error ? `Échec : ${e.payload.error}` : e.payload.code === 0 ? "Terminé ✓" : `Terminé avec le code ${e.payload.code}`;
    cu("run").disabled = false;
    currentJob = null;
    if (onJobDone) onJobDone(e.payload.code);
    if (ficheName && $("fiche").open) load(); // la section « Base de données » reflète le nouvel état (fichier créé…)
  });
}

export function onProjectsShown(shown) { if (shown) load(); }

// state : true (vert) | false (gris) | "warn" (orange : configuré mais pas de confiance côté Windows)
function badge(text, state, title) {
  const b = el("span", "badge " + (state === "warn" ? "warn" : state ? "ok" : "off"), text);
  if (title) b.title = title;
  return b;
}

let httpsAvailable = false;
let caTrusted = false;
let sslPort = 443;

async function load() {
  try {
    try {
      const m = await invoke("mkcert_status");
      httpsAvailable = m.installed;
      caTrusted = m.ca_trusted;
      sslPort = m.ssl_port ?? 443;
    } catch (_) { httpsAvailable = false; caTrusted = false; }
    const list = await invoke("list_projects");
    let php = { installed: [], default: null, standalone: false, web_mode: "apache" };
    try { php = await invoke("list_php_versions"); } catch (_) { /* mode adopt : pas de sélecteur */ }
    lastList = list;
    lastPhp = php;
    $("projects-sub").textContent = `${list.length} dossiers · ${list.filter((p) => p.astral).length} projets Astral`;
    const body = $("projects-body");
    body.replaceChildren();
    for (const p of list) {
      const tr = el("tr");
      tr.append(el("td", "mono", p.name));
      tr.append(el("td", null, p.package ? `${p.package.replace("astral-php/", "")}${p.version ? " " + p.version : ""}` : "—"));
      tr.append(el("td", "mono", p.domain));
      tr.append(phpCell(p, php));
      tr.append(backendCell(p, php));
      tr.append(el("td", null, p.cache_driver ?? "—"));
      const acc = el("td");
      acc.append(badge("vhost", p.vhost), " ", badge("hosts", p.hosts), " ", badge(p.https && !caTrusted ? "https ⚠" : "https", p.https ? (caTrusted ? true : "warn") : false,
        p.https ? (caTrusted ? "HTTPS actif et approuvé par Windows" : "HTTPS configuré, mais l'autorité locale n'est pas approuvée : le navigateur affichera un avertissement (page Composants → HTTPS local)") : "HTTPS non configuré pour ce projet"), " ", badge("redis", p.cache_driver === "redis"));
      tr.append(acc);
      const act = el("td", "acts");
      const box = el("div", "row");
      act.append(box);
      const fb = el("button", "btn small primary", "Fiche");
      fb.title = "Ouvre la fiche du projet : site, serveur, PHP, HTTPS, cache, outils";
      fb.addEventListener("click", () => openFiche(p.name));
      box.append(fb);
      if (p.astral) {
        const c = el("button", "btn small", "Console");
        c.addEventListener("click", () => openConsole(p.name));
        const k = el("button", "btn small", "Cache");
        k.title = "Ouvre la fiche du projet (section Cache : installation d'astral-cache, choix du pilote, test)";
        k.addEventListener("click", () => openFiche(p.name));
        box.append(c, k);
      }
      if (!(p.vhost && p.hosts)) {
        const x = el("button", "btn small", "Activer");
        x.title = "Crée la configuration du serveur web et la ligne hosts du projet";
        x.addEventListener("click", () => expose(p.name, p.domain));
        box.append(x);
      }
      const hb = httpsButton(p);
      if (hb) box.append(hb);
      if (p.vhost || p.hosts) {
        const r = el("button", "btn small", "Retirer");
        r.title = "Retire le vhost, le certificat et la ligne hosts (les fichiers du projet sont conservés)";
        r.addEventListener("click", () => unexpose(p.name, p.domain));
        box.append(r);
      }
      tr.append(act);
      body.append(tr);
    }
    if (ficheName && $("fiche").open) renderFiche();
    loadOrphans();
  } catch (e) { toast(e); }
}

// Sites activés ou lignes du fichier hosts dont le dossier de projet a disparu (supprimé à la main).
let orphanList = [];
async function loadOrphans() {
  const box = $("projects-orphans");
  try { orphanList = (await invoke("list_orphans")) ?? []; } catch (e) { orphanList = []; }
  box.hidden = orphanList.length === 0;
  $("orphans-text").textContent = orphanList.length ? `⚠ ${orphanList.length} site(s) sans dossier de projet : ${orphanList.join(", ")}` : "";
}

async function cleanOrphans() {
  if (!confirm(`Nettoyer ${orphanList.join(", ")} ?\n\nLa configuration du serveur web, le certificat et la ligne du fichier hosts sont retirés (autorisation administrateur demandée). Aucun dossier n'est supprimé.`)) return;
  try {
    const r = await invoke("clean_orphans");
    if (r.restart_needed) await restartApache();
    toast(`${r.removed} site(s) sans dossier retiré(s).`, "success");
    load();
  } catch (e) { toast(e); }
}

function httpsButton(p) {
  if (!(p.vhost && httpsAvailable)) return null;
  const h = el("button", "btn small" + (p.https ? (caTrusted ? " on" : " warn") : ""), p.https ? (caTrusted ? "HTTPS ✓" : "HTTPS ⚠") : "HTTPS");
  h.title = p.https
    ? (caTrusted ? "HTTPS actif pour ce projet (cliquer pour régénérer le certificat)" : "HTTPS configuré mais autorité locale non approuvée : installez-la depuis la page Composants (HTTPS local) pour supprimer l'avertissement du navigateur")
    : "Crée le certificat mkcert et active HTTPS pour ce projet";
  // HTTPS inactif : activer ; HTTPS actif : boîte de dialogue (adresse, régénérer, DÉSACTIVER).
  h.addEventListener("click", () => (p.https ? openHttpsDialog(p.name, p.domain) : enableHttps(p.name)));
  return h;
}

// ---------- Phase 5 : fiche projet (ADR-020) ----------
function openFiche(name) {
  ficheName = name;
  consoleUi = "fiche";
  $("fiche-out").textContent = "";
  $("fiche-status").textContent = "";
  $("fiche-args").value = "";
  $("fiche-run").disabled = false;
  renderFiche();
  $("fiche").showModal();
}

function quickCommand(cmd) {
  $("fiche-cmd").value = cmd;
  $("fiche-cmd").dispatchEvent(new Event("change"));
  $("fiche-args").value = "";
  runConsole("fiche");
}

function renderFiche() {
  const p = lastList.find((x) => x.name === ficheName);
  if (!p) { $("fiche").close(); return; }
  const live = p.vhost && p.hosts;
  const url = `${p.https ? "https" : "http"}://${p.domain}${p.https && sslPort !== 443 ? ":" + sslPort : ""}`;
  $("fiche-title").textContent = p.name;
  $("fiche-url").textContent = url;
  $("fiche-sub").textContent = p.package ? p.package.replace("astral-php/", "") + (p.version ? " " + p.version : "") : "Projet PHP";
  const open = $("fiche-open");
  open.disabled = !live;
  open.title = live ? "Ouvre le site dans le navigateur par défaut" : "Activez d'abord le projet (crée la configuration du serveur web et la ligne hosts)";
  const field = (label, ...nodes) => { const f = el("div", "fiche-field"); f.append(el("span", null, label), ...nodes); return f; };
  // Configuration technique : serveur, version de PHP
  $("fiche-config").replaceChildren(
    field("Serveur", ...Array.from(backendCell(p, lastPhp).childNodes)),
    field("Version de PHP", ...Array.from(phpCell(p, lastPhp).childNodes)),
  );
  // Options : HTTPS (le cache a sa propre section)
  const hb = httpsButton(p);
  $("fiche-options").replaceChildren(
    field("HTTPS", hb ?? el("span", "muted", p.vhost ? "mkcert non installé (page Composants)" : "Activez d'abord le projet")),
  );
  const tip = httpsTip(p);
  if (tip) { const f = el("span", "flash info", "ℹ " + tip); f.setAttribute("role", "status"); $("fiche-options").append(f); }
  // Console : outils sans argument en un clic ; la console elle-même reste en place
  $("fiche-console").hidden = !p.astral;
  if (p.astral && !$("fiche-quick").childElementCount) {
    const group = (label, cmds) => {
      const g = el("div", "grp");
      g.append(el("span", null, label));
      for (const c of cmds) { const b = el("button", "btn small", c); b.addEventListener("click", () => quickCommand(c)); g.append(b); }
      return g;
    };
    $("fiche-quick").append(group("Général", ["list", "cache:clear"]), group("Base de données", ["migrate", "migrate:rollback", "migrate:status"]));
  }
  // Pied : Retirer / Activer, en bas à droite
  const foot = $("fiche-foot");
  foot.replaceChildren();
  if (p.vhost || p.hosts) {
    const r = el("button", "btn small", "Retirer");
    r.title = "Retire la configuration du serveur web, le certificat et la ligne hosts (les fichiers du projet sont conservés)";
    r.addEventListener("click", () => { $("fiche").close(); unexpose(p.name, p.domain); });
    foot.append(r);
  }
  if (!live) {
    const x = el("button", "btn small primary", "Activer");
    x.title = "Crée la configuration du serveur web et la ligne hosts du projet";
    x.addEventListener("click", () => expose(p.name, p.domain));
    foot.append(x);
  }
  foot.hidden = !foot.childElementCount;
  renderCache(p);
  renderMail(p);
  renderDb(p);
}

// ---------- 0.9.6 : conseil HTTPS et section « Courrier » de la fiche (ADR-024) ----------
// Conseil affiché quand un projet activé est en http : un navigateur le signale « Non sécurisé ».
function httpsTip(p) {
  if (!(p.vhost && p.hosts)) return null;
  if (p.https) return caTrusted ? null : "HTTPS est configuré mais l'autorité locale n'est pas approuvée : approuvez-la (Composants → HTTPS local) pour supprimer l'avertissement du navigateur.";
  if (!httpsAvailable) return "Ce site est en http : le navigateur le signale « Non sécurisé ». Installez mkcert (page Composants) puis activez HTTPS pour obtenir https://.";
  if (!caTrusted) return "Ce site est en http : le navigateur le signale « Non sécurisé ». Approuvez l'autorité locale (Composants → HTTPS local), puis cliquez sur HTTPS.";
  return "Ce site est en http : le navigateur le signale « Non sécurisé ». Cliquez sur HTTPS pour obtenir https://.";
}

async function renderMail(p) {
  const sec = $("fiche-mail");
  const name = p.name;
  if (!p.astral) { sec.hidden = true; return; }
  let s;
  try { s = await invoke("mail_status", { project: name }); } catch (e) { sec.hidden = true; return; }
  if (ficheName !== name) return;
  if (!s.has_env) { sec.hidden = true; return; } // le .env se crée depuis la section Cache
  sec.hidden = false;
  const info = $("fiche-mail-info"), acts = $("fiche-mail-actions");
  info.replaceChildren();
  acts.replaceChildren();
  const field = (label, ...nodes) => { const f = el("div", "fiche-field"); f.append(el("span", null, label), ...nodes); return f; };
  const btn = (label, title, fn, cls = "btn small") => {
    const b = el("button", cls, label);
    if (title) b.title = title;
    b.addEventListener("click", async () => { b.disabled = true; try { await fn(); } catch (e) { toast(e); } if (ficheName === name) renderMail(p); });
    acts.append(b);
    return b;
  };
  const flash = (kind, text) => { const f = el("span", "flash " + kind, (kind === "warning" ? "⚠ " : kind === "danger" ? "✕ " : "ℹ ") + text); f.setAttribute("role", kind === "info" ? "status" : "alert"); acts.append(f); };
  const target = s.driver ? `${s.driver}${s.host ? ` → ${s.host}${s.port ? ":" + s.port : ""}` : ""}` : "non défini";
  info.append(field("Courrier", el("span", "mono", target)));
  if (!s.mailpit_installed) {
    flash("warning", "Mailpit n'est pas installé (page Composants).");
    return;
  }
  if (s.to_mailpit) {
    info.append(field("Destination", el("span", "mono", `Mailpit (SMTP ${s.smtp_port})`)));
    const t = btn("Envoyer un message de test", "Envoie un message à Mailpit puis ouvrez Mailpit pour le voir", async () => {
      await invoke("mail_test", { project: name });
      toast("Message de test envoyé à Mailpit : ouvrez Mailpit pour le voir.", "success");
    });
    const o = btn("Ouvrir Mailpit", "Ouvre l'interface de Mailpit", async () => { await invoke("open_mailpit"); });
    btn("Rétablir l'ancien réglage", "Remet les valeurs MAIL_* d'origine dans le .env", async () => {
      if (!confirm(`Rétablir l'ancien réglage du courrier de « ${name} » ?\n\nLes clés MAIL_* du .env reprennent leurs valeurs d'origine (sauvegarde .env.astral-dev.bak).`)) return;
      await invoke("mail_restore", { project: name });
      toast("Ancien réglage du courrier rétabli.", "success");
    });
    if (!s.mailpit_up) {
      t.disabled = true;
      o.disabled = true;
      flash("warning", "Mailpit n'est pas démarré : démarrez-le (tableau de bord).");
    }
    return;
  }
  btn("Envoyer le courrier vers Mailpit", "Écrit MAIL_DRIVER=smtp, MAIL_HOST=127.0.0.1 et MAIL_PORT dans le .env pour que les courriers de ce projet arrivent dans Mailpit", async () => {
    if (!confirm(`Envoyer le courrier de « ${name} » vers Mailpit ?\n\nLe .env est modifié : MAIL_DRIVER=smtp, MAIL_HOST=127.0.0.1, MAIL_PORT=${s.smtp_port}, identifiants et chiffrement vides (sauvegarde .env.astral-dev.bak). Les courriers de l'application ne partent plus vers un vrai serveur : ils arrivent dans Mailpit.`)) return;
    await invoke("mail_set_mailpit", { project: name });
    toast("Le courrier de ce projet arrive maintenant dans Mailpit.", "success");
  }, "btn small primary");
  flash("info", "Les courriers de ce projet n'arrivent pas dans Mailpit pour l'instant.");
}

// ---------- 0.9.3 : section « Cache » de la fiche (ADR-022) ----------
async function renderCache(p) {
  const sec = $("fiche-cache");
  const name = p.name;
  if (!p.astral) { sec.hidden = true; return; }
  let s;
  try { s = await invoke("cache_status", { project: name }); } catch (e) { sec.hidden = true; return; }
  if (ficheName !== name) return;
  sec.hidden = false;
  const info = $("fiche-cache-info"), acts = $("fiche-cache-actions");
  info.replaceChildren();
  acts.replaceChildren();
  const field = (label, ...nodes) => { const f = el("div", "fiche-field"); f.append(el("span", null, label), ...nodes); return f; };
  const btn = (label, title, fn, cls = "btn small") => {
    const b = el("button", cls, label);
    if (title) b.title = title;
    b.addEventListener("click", async () => { b.disabled = true; try { await fn(); } catch (e) { toast(e); } if (ficheName === name) renderCache(p); });
    acts.append(b);
    return b;
  };
  const flash = (kind, text) => { const f = el("span", "flash " + kind, (kind === "warning" ? "⚠ " : kind === "danger" ? "✕ " : "ℹ ") + text); f.setAttribute("role", kind === "info" ? "status" : "alert"); acts.append(f); };

  if (!s.has_env) {
    info.append(field("Cache", el("span", "muted", "—")));
    btn("Créer le .env", "Copie .env.example en .env (sans jamais écraser un .env existant)", async () => {
      await invoke("create_env", { project: name });
      toast("Fichier .env créé depuis .env.example.", "success");
      load();
    }, "btn small primary");
    flash("warning", ".env introuvable : le projet n'est pas configuré.");
    return;
  }
  if (s.support === "integre") {
    info.append(field("Cache", el("span", "mono", s.driver ?? "—")), field("Type", el("span", "mono", "intégré au projet")));
    btn("Cache Redis…", "Cache intégré au projet : utilisation de Redis (fenêtre dédiée)", async () => openCache(name));
    return;
  }
  if (s.support === "absent") {
    info.append(field("Cache", el("span", "muted", "astral-cache n'est pas installé")));
    btn("Installer astral-cache", "composer require astral-php/astral-cache, enregistrement du provider et .env (pilote fichiers par défaut)", async () => installCachePackage(name), "btn small primary");
    return;
  }
  // astral-cache installé
  info.append(field("Pilote", el("span", "mono", s.driver ?? "non défini")));
  if (s.needs_setup) {
    flash("warning", "Installation à terminer : provider non enregistré ou CACHE_DRIVER absent du .env.");
    btn("Terminer l'installation", "Enregistre le CacheServiceProvider et ajoute CACHE_DRIVER=file, CACHE_PREFIX, CACHE_TTL au .env (sans écraser l'existant)", async () => {
      const r = await invoke("cache_prepare", { project: name });
      toast(`Installation terminée${r.keys_added.length ? ` : ${r.keys_added.join(", ")} ajouté(s) au .env` : ""}.`, "success");
      load();
    }, "btn small primary");
    return;
  }
  const sel = document.createElement("select");
  sel.className = "btn small";
  sel.setAttribute("aria-label", "Pilote du cache");
  const known = s.drivers.map((d) => d.id);
  if (s.driver && !known.includes(s.driver)) {
    const o = document.createElement("option");
    o.value = s.driver; o.textContent = `${s.driver} (non géré ici)`; o.disabled = true;
    sel.append(o);
  }
  for (const d of s.drivers) {
    const o = document.createElement("option");
    o.value = d.id;
    o.textContent = d.available ? d.label : `${d.label} — indisponible`;
    o.disabled = !d.available;
    sel.append(o);
  }
  sel.value = s.driver ?? "file";
  const field2 = field("Changer de pilote", sel);
  info.append(field2);
  const noteBox = el("span", "flash info");
  noteBox.hidden = true;
  const showNote = () => {
    const d = s.drivers.find((x) => x.id === sel.value);
    const note = d?.note;
    noteBox.hidden = !note;
    noteBox.className = "flash " + (d && !d.available ? "warning" : "info");
    noteBox.textContent = note ? (d.available ? "ℹ " : "⚠ ") + note : "";
  };
  const apply = btn("Appliquer", "Écrit CACHE_DRIVER dans le .env puis lance cache:clear", async () => {
    const driver = sel.value;
    if (!confirm(`Passer le cache de « ${name} » sur « ${driver} » ?\n\nLe .env est modifié (CACHE_DRIVER${driver === "redis" ? " et REDIS_*" : ""}, sauvegarde .env.astral-dev.bak), puis « cache:clear » est lancé.`)) return;
    await invoke("cache_set_driver", { project: name, driver });
    toast(`Cache : pilote « ${driver} » appliqué.`, "success");
    quickCommand("cache:clear");
  }, "btn small primary");
  apply.disabled = sel.value === s.driver;
  sel.addEventListener("change", () => {
    const d = s.drivers.find((x) => x.id === sel.value);
    apply.disabled = sel.value === s.driver || !d?.available;
    showNote();
  });
  btn("Tester le cache", "PHP écrit, relit puis supprime une clé avec astral-cache et les valeurs du .env", async () => {
    toast(await invoke("cache_test", { project: name }), "success");
  });
  acts.append(noteBox);
  showNote();
  // Redis indisponible : sa raison reste visible (l'option est grisée et ne peut pas être sélectionnée)
  const rd = s.drivers.find((x) => x.id === "redis");
  if (rd && !rd.available) flash("warning", `Redis : ${rd.note}`);
}

// ---------- Phase 7 : section « Base de données » de la fiche (ADR-021) ----------
const fmtSize = (n) => (n < 1024 ? `${n} o` : n < 1048576 ? `${Math.round(n / 1024)} Ko` : `${(n / 1048576).toFixed(1)} Mo`);
const dbNameOf = (project) => project.toLowerCase().replace(/-/g, "_");

async function renderDb(p) {
  const sec = $("fiche-db");
  const name = p.name;
  if (!p.astral) { sec.hidden = true; return; }
  let s;
  try { s = await invoke("project_db_status", { project: name }); } catch (e) { sec.hidden = true; return; }
  if (ficheName !== name) return; // la fiche a changé pendant l'attente
  if (s.kind === "none") { sec.hidden = true; return; }
  sec.hidden = false;
  const info = $("fiche-db-info"), acts = $("fiche-db-actions");
  info.replaceChildren();
  acts.replaceChildren();
  const field = (label, ...nodes) => { const f = el("div", "fiche-field"); f.append(el("span", null, label), ...nodes); return f; };
  const btn = (label, title, fn, cls = "btn small") => {
    const b = el("button", cls, label);
    if (title) b.title = title;
    b.addEventListener("click", async () => { b.disabled = true; try { await fn(); } catch (e) { toast(e); } if (ficheName === name) renderDb(p); });
    acts.append(b);
    return b;
  };
  // message statique à côté des boutons : info (bleu), warning (orange), danger (rouge)
  const flash = (kind, text) => { const f = el("span", "flash " + kind, (kind === "warning" ? "⚠ " : kind === "danger" ? "✕ " : "ℹ ") + text); f.setAttribute("role", kind === "info" ? "status" : "alert"); acts.append(f); };
  const adminerBtn = () => {
    if (!s.adminer_installed) {
      btn("Installer Adminer", "Télécharge Adminer et son thème (somme SHA-256 vérifiée) depuis la page Composants", async () => {
        $("fiche").close();
        document.querySelector('#nav a[data-view="components"]')?.click();
        await installRecommended(false, ["adminer", "adminer-theme"]);
      }, "btn small primary");
      return;
    }
    btn("Ouvrir Adminer", "Ouvre Adminer sur la base de ce projet (connexion automatique, sans mot de passe à saisir)", async () => {
      await invoke("open_adminer", { project: name });
    }, "btn small primary");
  };
  const migrate = (title) => btn("Lancer migrate", title, async () => quickCommand("migrate"));
  const db = dbNameOf(name);

  if (s.kind === "sqlite") {
    info.append(field("Type", el("span", "mono", "SQLite")), field("Fichier", el("span", "mono", s.name || "—")),
      field("Taille", el("span", "mono", s.exists ? fmtSize(s.size ?? 0) : "—")));
    if (s.exists) adminerBtn();
    else migrate("Crée les tables (et le fichier SQLite) avec la console Astral");
    if (s.mysql_db_exists) {
      // la base MySQL du projet existe encore : retour possible, ou suppression définitive
      btn("Revenir à MySQL", `Remet le .env sur la base MySQL « ${db} » (nouveau mot de passe)`, async () => {
        if (!confirm(`Revenir à MySQL pour « ${name} » ?\n\nLe .env est modifié (DB_DRIVER=mysql, base « ${db} », nouveau mot de passe aléatoire). Les données de la base sont conservées.`)) return;
        const r = await invoke("create_mysql_db", { project: name });
        toast(`MySQL rétabli : base « ${r.db} ».`, "success");
        load();
      });
      btn("Supprimer la base MySQL", `Supprime définitivement la base « ${db} » et son utilisateur`, async () => openDropDb(name, db), "btn small danger");
    } else {
      const b = btn("Créer une base MySQL…", "Crée une base et un utilisateur MySQL portant le nom du projet, puis met à jour le .env", async () => {
        if (!confirm(`Créer une base MySQL pour « ${name} » ?\n\n• base et utilisateur : ${db} (droits limités à cette base)\n• mot de passe aléatoire, écrit uniquement dans le .env du projet\n• le .env d'origine est sauvegardé (.env.astral-dev.bak)\n• le fichier SQLite n'est ni supprimé ni migré : lancez « migrate » ensuite`)) return;
        const r = await invoke("create_mysql_db", { project: name });
        toast(`Base « ${r.db} » créée, .env mis à jour. Lancez « migrate » pour créer les tables.`, "success");
        load();
      });
      if (!s.can_create_mysql) {
        b.disabled = true;
        b.title = "Le nom du projet ne peut pas servir de nom de base MySQL";
        flash("danger", "Nom de projet inutilisable comme nom de base MySQL (32 caractères maximum, nom non réservé).");
      } else if (!s.mysql_up) {
        b.disabled = true;
        flash("warning", "MySQL n'est pas démarré : démarrez-le pour créer une base.");
      }
    }
  } else if (s.kind === "mysql") {
    info.append(field("Type", el("span", "mono", "MySQL")), field("Base", el("span", "mono", s.name || "—")), field("Utilisateur", el("span", "mono", s.user ?? "—")));
    if (!s.mysql_up) {
      btn("Démarrer MySQL", null, async () => { await invoke("start_service", { id: "mysql" }); });
      flash("warning", "MySQL n'est pas démarré.");
    } else {
      adminerBtn();
      migrate("Crée les tables avec la console Astral");
    }
    btn("Revenir à SQLite", "Remet DB_DRIVER=sqlite dans le .env ; la base MySQL et son utilisateur sont conservés", async () => {
      if (!confirm(`Revenir à SQLite pour « ${name} » ?\n\nLe .env est modifié (DB_DRIVER, DB_DATABASE). La base MySQL « ${s.name} » et son utilisateur sont conservés : vous pourrez y revenir ou la supprimer.`)) return;
      const f = await invoke("use_sqlite", { project: name });
      toast(`SQLite rétabli : ${f}`, "success");
      load();
    });
  } else {
    info.append(field("Type", el("span", "mono", s.driver || "—")));
    flash("info", "Ce pilote de base n'est pas pris en charge ici (SQLite ou MySQL).");
  }
}

// Suppression définitive : le nom de la base doit être retapé.
function openDropDb(project, db) {
  const d = $("dropdb");
  $("dd-title").textContent = `Supprimer la base « ${db} »`;
  $("dd-text").textContent = `Supprime DÉFINITIVEMENT la base MySQL « ${db} » avec toutes ses données, ainsi que son utilisateur. Le projet reste sur SQLite et son fichier n'est pas touché. Pour confirmer, retapez le nom de la base :`;
  $("dd-name").value = "";
  $("dd-cancel").onclick = () => d.close();
  $("dd-ok").onclick = async () => {
    if ($("dd-name").value.trim() !== db) return toast(`Retapez exactement « ${db} » pour confirmer.`, "warning");
    d.close();
    try {
      await invoke("drop_mysql_db", { project, confirm: db });
      toast(`Base « ${db} » supprimée.`, "success");
    } catch (e) { toast(e); }
    if (ficheName === project) renderFiche();
  };
  d.showModal();
  $("dd-name").focus();
}

// Version de PHP du projet : sélecteur pour un site exposé (mode autonome), texte sinon.
function phpCell(p, php) {
  const td = el("td", "mono");
  if (!php.standalone || !php.installed.length) { td.textContent = "—"; return td; }
  if (!p.vhost) { td.textContent = php.default ? `${php.default} (défaut)` : "—"; td.title = "Activez le projet pour choisir sa version de PHP"; return td; }
  const sel = document.createElement("select");
  sel.className = "btn small";
  const def = document.createElement("option");
  def.value = ""; def.textContent = `Par défaut (${php.default ?? "?"})`;
  sel.append(def);
  for (const v of php.installed) { const o = document.createElement("option"); o.value = v; o.textContent = `PHP ${v}`; sel.append(o); }
  sel.value = p.php_own ? p.php : "";
  sel.title = "Version de PHP de ce site (console, Composer et serveur web)";
  sel.addEventListener("change", async () => {
    sel.disabled = true;
    try {
      const r = await invoke("set_project_php", { name: p.name, series: sel.value });
      toast(`PHP ${sel.value || "par défaut"} pour « ${p.name} »${r.restart_needed ? await restartApache() : ""}`, false);
    } catch (e) { toast(e); }
    load();
  });
  td.append(sel);
  return td;
}

// Serveur du projet : sélecteur Caddy / Apache en topologie « Caddy ➔ Apache », nom du serveur sinon.
function backendCell(p, php) {
  const td = el("td", "mono");
  const mode = php.web_mode ?? "apache";
  if (mode !== "caddy+apache") { td.textContent = mode === "caddy" ? "Caddy" : "Apache"; return td; }
  if (!p.vhost) { td.textContent = "—"; td.title = "Activez le projet pour choisir son serveur"; return td; }
  const sel = document.createElement("select");
  sel.className = "btn small";
  for (const [v, t] of [["apache", "Apache (.htaccess)"], ["caddy", "Caddy"]]) { const o = document.createElement("option"); o.value = v; o.textContent = t; sel.append(o); }
  sel.value = p.backend ?? "apache";
  sel.title = "Serveur qui exécute ce site : Apache lit les .htaccess, Caddy sert PHP directement";
  sel.addEventListener("change", async () => {
    sel.disabled = true;
    try {
      const r = await invoke("set_project_backend", { name: p.name, backend: sel.value });
      toast(`« ${p.name} » servi par ${sel.value === "caddy" ? "Caddy" : "Apache"}${r.restart_needed ? await restartApache() : ""}`, false);
    } catch (e) { toast(e); }
    load();
  });
  td.append(sel);
  return td;
}

function updateTemplateHint() {
  $("np-hint").textContent = $("np-template").value === "vide"
    ? "Crée www/<nom>/public/index.php (phpinfo), sans Composer. Minuscules, chiffres et tirets."
    : "Créé dans www/ via composer create-project. Minuscules, chiffres et tirets.";
}

async function openNew() {
  try {
    const t = await invoke("list_templates");
    const opts = t.map(([k, pkg]) => { const o = el("option", null, `${k} — ${pkg}`); o.value = k; return o; });
    const blank = el("option", null, "vide — projet PHP vide (sans Composer)"); blank.value = "vide";
    $("np-template").replaceChildren(...opts, blank);
    updateTemplateHint();
    $("new-project").showModal();
  } catch (e) { toast(e); }
}

function openJob(title, withControls) {
  consoleUi = "job";
  $("job-title").textContent = title;
  $("job-controls").hidden = !withControls;
  $("job-out").textContent = "";
  $("job-status").textContent = "";
  $("job").showModal();
}

async function createProject(ev) {
  ev.preventDefault();
  const name = $("np-name").value.trim();
  const template = $("np-template").value;
  $("new-project").close();
  if (template === "vide") {
    try { await invoke("create_blank_project", { name }); toast(`Projet vide « ${name} » créé dans www/ — activez-le pour obtenir son adresse`, false); load(); }
    catch (e) { toast(e); }
    return;
  }
  openJob(`Création de « ${name} » (${template})`, false);
  $("job-status").textContent = "Composer en cours…";
  onJobDone = (code) => { onJobDone = null; if (code === 0) load(); };
  try { currentJob = await invoke("create_project", { name, template }); }
  catch (e) { $("job-status").textContent = typeof e === "string" ? e : (e?.message ?? "Erreur"); toast(e); }
}

function openConsole(project) {
  currentProject = project;
  onJobDone = null;
  openJob(`Console Astral — ${project}`, true);
}

async function runConsole(ui = "job") {
  consoleUi = ui;
  if (ui === "fiche") currentProject = ficheName;
  const isHelp = cu("cmd").value === HELP;
  const extra = isHelp ? ["--help"] : cu("args").value.trim().split(/\s+/).filter(Boolean);
  const args = [isHelp ? cu("help").value : cu("cmd").value, ...extra];
  cu("out").textContent = `$ php bin/console ${args.join(" ")}\n`;
  cu("status").textContent = "En cours…";
  cu("run").disabled = true;
  try { currentJob = await invoke("run_console", { project: currentProject, args }); }
  catch (e) { cu("run").disabled = false; cu("status").textContent = ""; toast(e); }
}

function unexpose(name, domain) {
  const d = $("unexpose");
  $("ux-title").textContent = `Retirer « ${domain} »`;
  $("ux-delete").checked = false;
  $("ux-confirm").hidden = true;
  $("ux-name").value = "";
  $("ux-delete").onchange = () => { $("ux-confirm").hidden = !$("ux-delete").checked; };
  $("ux-cancel").onclick = () => d.close();
  $("ux-ok").onclick = async () => {
    const del = $("ux-delete").checked;
    if (del && $("ux-name").value.trim() !== name) return toast(`Retapez exactement « ${name} » pour confirmer la suppression du dossier.`);
    d.close();
    try {
      const r = await invoke("unexpose_project", { name, deleteFiles: del });
      let msg = `vhost : ${r.vhost} · hosts : ${r.hosts} · dossier : ${r.files}`;
      if (r.restart_needed) msg += await restartApache();
      toast(msg, false);
      load();
    } catch (e) { toast(e); }
  };
  d.showModal();
}

// Le moteur web prend en compte la nouvelle configuration : rechargement à chaud (sans couper les sites),
// repli sur un redémarrage, démarrage s'il est arrêté.
async function restartApache() {
  try {
    const r = await invoke("reload_web");
    return { reload: " · serveur web rechargé sans coupure", restart: " · serveur web redémarré", start: " · serveur web démarré" }[r.mode] ?? "";
  } catch (e) { return " — redémarrez le serveur web pour l'appliquer"; }
}

function openHttpsDialog(name, domain) {
  const d = $("https-dlg");
  const url = `https://${domain}${sslPort === 443 ? "" : ":" + sslPort}/`;
  $("hd-title").textContent = `HTTPS actif — ${name}`;
  $("hd-text").textContent = `Adresse : ${url} · ` + (caTrusted
    ? "autorité locale approuvée : aucun avertissement du navigateur."
    : "autorité locale NON approuvée : le navigateur affichera un avertissement (page Composants → HTTPS local).");
  $("hd-regen").onclick = () => { d.close(); enableHttps(name); };
  $("hd-off").onclick = async () => {
    if (!confirm(`Désactiver HTTPS pour « ${name} » ?\n\nLe site restera accessible en http://. Le certificat est conservé : vous pourrez réactiver HTTPS à tout moment.`)) return;
    d.close();
    try {
      await invoke("disable_https", { name });
      toast(`HTTPS désactivé pour « ${name} »${await restartApache()}`, false);
      load();
    } catch (e) { toast(e); }
  };
  $("hd-close").onclick = () => d.close();
  d.showModal();
}

async function enableHttps(name) {
  try {
    const r = await invoke("enable_https", { name });
    const warn = r.ca_trusted ? "" : " (autorité mkcert non approuvée : voir la page Composants)";
    toast(`HTTPS : ${r.url}${warn}${await restartApache()}`, false);
  } catch (e) { toast(e); }
}

async function expose(name, domain) {
  if (!confirm(`Activer « ${domain} » ?\n\n• crée la configuration du serveur web (sans écraser l'existant)\n• ajoute ${domain} au fichier hosts : Windows va demander une autorisation administrateur (UAC).`)) return;
  try {
    const r = await invoke("expose_project", { name });
    const hint = r.ssl === "aucun" ? " · Astuce : installez mkcert (page Composants) pour obtenir https:// sans avertissement du navigateur." : r.ssl === "mkcert" && !caTrusted ? " · Astuce : approuvez l'autorité locale (Composants → HTTPS local) pour supprimer l'avertissement du navigateur." : "";
    toast(`vhost : ${r.vhost} · hosts : ${r.hosts} · SSL : ${r.ssl}${r.restart_needed ? await restartApache() : ""}${hint}`, false);
    load();
  } catch (e) { toast(e); }
}
// ---------- Phase 4 : « Utiliser Redis pour ce projet » ----------
const SUPPORT = { "astral-cache": "astral-cache installé", integre: "cache intégré au projet", absent: "aucun cache compatible" };

function check(ok, text, warn = false) {
  const li = el("li", ok ? "ok" : warn ? "warn" : "ko");
  li.append(el("span", "mark", ok ? "✓" : warn ? "!" : "✗"), document.createTextNode(" " + text));
  return li;
}

async function openCache(project) {
  currentProject = project;
  $("cache-title").textContent = `Cache Redis — ${project}`;
  try {
    const s = await invoke("cache_status", { project });
    const items = [
      check(s.astral, "Projet Astral (bin/console)"),
      check(s.has_env, ".env présent"),
      check(s.redis_up, `Redis répond sur 127.0.0.1:${s.redis_port}`),
      check(s.ext_redis, "Extension PHP redis (ext-redis) dans le PHP actif"),
      check(s.support !== "absent", `Support cache : ${SUPPORT[s.support] ?? s.support}`),
    ];
    if (s.support === "astral-cache") items.push(check(s.provider_registered, "CacheServiceProvider enregistré (config/dependencies.php)", true));
    items.push(el("li", "info", `CACHE_DRIVER actuel : ${s.driver ?? "(non défini)"}`));
    $("cache-checks").replaceChildren(...items);
    $("cache-hint").textContent = s.support === "astral-cache" && !s.provider_registered
      ? "« Activer » enregistrera Astral\\Cache\\CacheServiceProvider dans config/dependencies.php (sauvegarde config/dependencies.php.astral-dev.bak)."
      : "Le .env d'origine est sauvegardé une fois dans .env.astral-dev.bak.";
    const acts = [];
    if (s.driver === "redis") {
      const b = el("button", "btn small", "Revenir à file");
      b.addEventListener("click", () => disableCache(project));
      acts.push(b);
    }
    if (s.support === "absent") {
      const b = el("button", "btn small", "Installer astral-cache");
      b.disabled = !s.astral;
      b.addEventListener("click", () => installCachePackage(project));
      acts.push(b);
    }
    if (s.driver === "redis") {
      const t = el("button", "btn small", "Tester le cache");
      t.title = "PHP écrit puis relit une clé (astral:cache:astral-dev-test) avec les paramètres du .env";
      t.addEventListener("click", async () => {
        t.disabled = true;
        try { toast(await invoke("cache_test", { project }), false); } catch (e) { toast(e); }
        t.disabled = false;
      });
      acts.push(t);
    }
    const on = el("button", "btn small primary", s.driver === "redis" ? "Réappliquer" : "Activer Redis");
    on.disabled = !(s.astral && s.has_env && s.redis_up && s.ext_redis && s.support !== "absent");
    on.addEventListener("click", () => enableCache(project));
    acts.push(on);
    $("cache-actions").replaceChildren(...acts);
    if (!$("cache").open) $("cache").showModal();
  } catch (e) { toast(e); }
}

async function enableCache(project) {
  if (!confirm(`Activer Redis pour « ${project} » ?\n\nLe .env sera modifié : CACHE_DRIVER=redis et REDIS_* (sauvegarde dans .env.astral-dev.bak), puis « cache:clear » sera lancé.`)) return;
  try {
    await invoke("cache_enable", { project });
    $("cache").close();
    currentProject = project;
    onJobDone = null;
    openJob(`Activation Redis — ${project}`, false);
    $("job-out").textContent = "$ php bin/console cache:clear\n";
    $("job-status").textContent = "En cours…";
    currentJob = await invoke("run_console", { project, args: ["cache:clear"] });
    onJobDone = () => { onJobDone = null; load(); };
  } catch (e) { toast(e); }
}

async function disableCache(project) {
  if (!confirm(`Remettre le cache de « ${project} » sur son driver d'origine (file) ?`)) return;
  try {
    const d = await invoke("cache_disable", { project });
    toast(`CACHE_DRIVER=${d}`, false);
    load();
    openCache(project);
  } catch (e) { toast(e); }
}

async function installCachePackage(project) {
  if (!confirm(`Lancer « composer require astral-php/astral-cache » dans ${project} ?`)) return;
  $("cache").close();
  openJob(`composer require astral-cache — ${project}`, false);
  $("job-status").textContent = "Composer en cours…";
  onJobDone = async (code) => {
    onJobDone = null;
    $("job").close();
    if (code !== 0) { toast("L'installation d'astral-cache a échoué : voir la console.", "danger"); return; }
    try {
      const r = await invoke("cache_prepare", { project });
      toast(`astral-cache installé et configuré${r.provider_registered ? " (provider enregistré)" : ""}${r.keys_added.length ? ` ; .env : ${r.keys_added.join(", ")}` : ""}. Pilote : fichiers.`, "success");
    } catch (e) { toast(e); }
    if (ficheName === project) renderCache(lastList.find((x) => x.name === project) ?? { name: project, astral: true });
    load();
  };
  try { currentJob = await invoke("add_cache_package", { project }); } catch (e) { toast(e); }
}