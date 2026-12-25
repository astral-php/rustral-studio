// Couleurs ANSI de la console (ADR-022, amendement du lot 8.0) : séquences SGR -> segments, rendu par nœuds texte et
// <span> à classes. Jamais innerHTML : le contenu d'une commande n'est jamais interprété comme du HTML.
// Les séquences qui ne sont pas des couleurs (déplacement du curseur, effacement…) sont ignorées.
const ESC = "\u001b";
const clamp = (n) => Math.max(0, Math.min(255, Math.trunc(Number.isFinite(n) ? n : 0)));

export function initialState() {
  return { fg: null, bg: null, bold: false, dim: false, italic: false, underline: false };
}

// Couleur 256 : 0-15 = palette du thème, 16-231 = cube 6x6x6, 232-255 = niveaux de gris.
function color256(n) {
  if (n < 16) return { c: n };
  if (n < 232) {
    const k = n - 16, lv = (v) => (v === 0 ? 0 : 55 + v * 40);
    return { rgb: [lv(Math.floor(k / 36)), lv(Math.floor((k % 36) / 6)), lv(k % 6)] };
  }
  const g = 8 + (n - 232) * 10;
  return { rgb: [g, g, g] };
}

function applySgr(st, params) {
  const codes = params === "" ? [0] : params.split(";").map((p) => (p === "" ? 0 : parseInt(p, 10)));
  for (let i = 0; i < codes.length; i++) {
    const n = codes[i];
    if (Number.isNaN(n)) continue;
    if (n === 0) Object.assign(st, initialState());
    else if (n === 1) st.bold = true;
    else if (n === 2) st.dim = true;
    else if (n === 3) st.italic = true;
    else if (n === 4) st.underline = true;
    else if (n === 22) { st.bold = false; st.dim = false; }
    else if (n === 23) st.italic = false;
    else if (n === 24) st.underline = false;
    else if (n >= 30 && n <= 37) st.fg = { c: n - 30 };
    else if (n >= 90 && n <= 97) st.fg = { c: 8 + n - 90 };
    else if (n === 39) st.fg = null;
    else if (n >= 40 && n <= 47) st.bg = { c: n - 40 };
    else if (n >= 100 && n <= 107) st.bg = { c: 8 + n - 100 };
    else if (n === 49) st.bg = null;
    else if (n === 38 || n === 48) {
      let col = null;
      if (codes[i + 1] === 5) { col = color256(clamp(codes[i + 2])); i += 2; }
      else if (codes[i + 1] === 2) { col = { rgb: [clamp(codes[i + 2]), clamp(codes[i + 3]), clamp(codes[i + 4])] }; i += 4; }
      if (col) { if (n === 38) st.fg = col; else st.bg = col; }
    }
  }
}

/** Découpe `text` en segments `{ text, fg, bg, bold, dim, italic, underline }` ; `state` : état de la ligne précédente. */
export function parseAnsi(text, state = initialState()) {
  const st = { ...state };
  const segments = [];
  let buf = "";
  const flush = () => {
    if (buf) segments.push({ text: buf, fg: st.fg, bg: st.bg, bold: st.bold, dim: st.dim, italic: st.italic, underline: st.underline });
    buf = "";
  };
  let i = 0;
  while (i < text.length) {
    if (text[i] !== ESC) { buf += text[i++]; continue; }
    const next = text[i + 1];
    if (next === "[") {
      let j = i + 2;
      while (j < text.length && !(text.charCodeAt(j) >= 0x40 && text.charCodeAt(j) <= 0x7e)) j++;
      if (j >= text.length) break; // séquence tronquée : ignorée
      if (text[j] === "m") { flush(); applySgr(st, text.slice(i + 2, j)); }
      i = j + 1;
    } else if (next === "]") {
      let j = i + 2; // OSC : jusqu'à BEL ou ESC \
      while (j < text.length && text[j] !== "\u0007" && !(text[j] === ESC && text[j + 1] === "\\")) j++;
      i = text[j] === ESC ? j + 2 : j + 1;
    } else {
      i += 2; // autre séquence à deux caractères : ignorée
    }
  }
  flush();
  return { segments, state: st };
}

function classesOf(s) {
  const c = [];
  if (s.fg && s.fg.c !== undefined) c.push(`ansi-fg-${s.fg.c}`);
  if (s.bg && s.bg.c !== undefined) c.push(`ansi-bg-${s.bg.c}`);
  if (s.bold) c.push("ansi-b");
  if (s.dim) c.push("ansi-d");
  if (s.italic) c.push("ansi-i");
  if (s.underline) c.push("ansi-u");
  return c;
}

function toNode(s) {
  const cls = classesOf(s);
  const rgb = (s.fg && s.fg.rgb) || (s.bg && s.bg.rgb);
  if (!cls.length && !rgb) return document.createTextNode(s.text);
  const span = document.createElement("span");
  if (cls.length) span.className = cls.join(" ");
  if (s.fg && s.fg.rgb) span.style.color = `rgb(${s.fg.rgb.join(",")})`;
  if (s.bg && s.bg.rgb) span.style.backgroundColor = `rgb(${s.bg.rgb.join(",")})`;
  span.textContent = s.text;
  return span;
}

const MAX = 400000, KEEP = 300000;

/** Ajoute `text` (avec ses couleurs) à la zone de sortie `out` ; garde au plus ~400 000 caractères. */
export function appendAnsi(out, text) {
  if (!out.firstChild) { out._ansi = null; out._len = 0; }
  const { segments, state } = parseAnsi(text, out._ansi ?? initialState());
  out._ansi = state;
  for (const s of segments) {
    out.append(toNode(s));
    out._len = (out._len ?? 0) + s.text.length;
  }
  while (out._len > MAX && out.firstChild && out._len > KEEP) {
    out._len -= out.firstChild.textContent.length;
    out.removeChild(out.firstChild);
  }
  out.scrollTop = out.scrollHeight;
}
