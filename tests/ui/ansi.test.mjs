// Tests du module ansi.js (sans navigateur) : node tests/ui/ansi.test.mjs
import assert from "node:assert/strict";
import { initialState, parseAnsi } from "../../src/ansi.js";

const texts = (r) => r.segments.map((s) => s.text).join("");

// texte sans couleur
let r = parseAnsi("texte simple é\n");
assert.equal(r.segments.length, 1);
assert.equal(texts(r), "texte simple é\n");

// l'aide d'une commande : couleurs et retour au normal
r = parseAnsi("\u001b[36mmigrate\u001b[0m — Exécute");
assert.deepEqual(r.segments.map((s) => [s.text, s.fg?.c ?? null]), [["migrate", 6], [" — Exécute", null]]);

// gras puis couleur combinée, 16 couleurs vives
r = parseAnsi("\u001b[1m| Migration |\u001b[0m \u001b[32mapplied\u001b[0m \u001b[91mErreur\u001b[0m");
assert.equal(r.segments[0].bold, true);
assert.equal(r.segments[2].fg.c, 2);
assert.equal(r.segments[4].fg.c, 9);

// l'état passe d'une ligne à l'autre tant qu'il n'est pas remis à zéro
let a = parseAnsi("\u001b[33mjaune");
let b = parseAnsi(" toujours jaune\n", a.state);
assert.equal(b.segments[0].fg.c, 3);
let c = parseAnsi("fin\u001b[0m", b.state);
assert.equal(c.state.fg, null);

// 256 couleurs et couleurs vraies (valeurs bornées)
r = parseAnsi("\u001b[38;5;196mrouge\u001b[48;2;300;0;-5mfond");
assert.deepEqual(r.segments[0].fg.rgb, [255, 0, 0]);
assert.deepEqual(r.segments[1].bg.rgb, [255, 0, 0]);
r = parseAnsi("\u001b[38;5;9mx\u001b[38;5;240my");
assert.equal(r.segments[0].fg.c, 9);
assert.deepEqual(r.segments[1].fg.rgb, [88, 88, 88]);

// séquences qui ne sont pas des couleurs : ignorées ; séquence tronquée : ignorée ; OSC : ignorée
assert.equal(texts(parseAnsi("a\u001b[2Kb\u001b[1;5Hc")), "abc");
assert.equal(texts(parseAnsi("fin\u001b[3")), "fin");
assert.equal(texts(parseAnsi("x\u001b]0;titre\u0007y")), "xy");
assert.equal(texts(parseAnsi("x\u001b]8;;http://a\u001b\\lien\u001b]8;;\u001b\\z")), "xlienz");

// aucun balisage : le texte « HTML » reste du texte
r = parseAnsi("<img src=x onerror=alert(1)> \u001b[31m<b>x</b>\u001b[0m");
assert.equal(texts(r), "<img src=x onerror=alert(1)> <b>x</b>");

// paramètres vides = réinitialisation ; paramètres invalides ignorés
r = parseAnsi("\u001b[31ma\u001b[mb\u001b[xyzc");
assert.equal(r.segments[0].fg.c, 1);
assert.equal(r.segments[1].fg, null);
assert.equal(initialState().bold, false);

console.log("ansi.js : tous les tests passent");
