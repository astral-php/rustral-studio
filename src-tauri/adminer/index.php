<?php
declare(strict_types=1);
// Routeur de Rustral Studio pour `php -S 127.0.0.1:<port>` (ADR-021) : seul point d'entrée d'Adminer.
require __DIR__ . '/rs-common.php';

$port = getenv('RS_PORT') ?: '';
$base = rs_base();
$host = $_SERVER['HTTP_HOST'] ?? '';

// Défense contre le DNS rebinding : seule l'adresse de boucle locale exacte est acceptée.
if ($port === '' || !in_array($host, ["127.0.0.1:$port", "localhost:$port"], true)) {
    http_response_code(403);
    echo 'Hôte refusé.';
    exit;
}
header('Referrer-Policy: no-referrer');
header('X-Content-Type-Options: nosniff');

$path = parse_url($_SERVER['REQUEST_URI'] ?? '/', PHP_URL_PATH) ?: '/';

// 1. Entrée par jeton à usage unique : /?rs=<64 hex>
if ($path === '/' && isset($_GET['rs'])) {
    $tok = (string) $_GET['rs'];
    if (!preg_match('/^[a-f0-9]{64}$/', $tok)) {
        http_response_code(403);
        echo 'Jeton invalide.';
        exit;
    }
    $f = $base . DIRECTORY_SEPARATOR . 'tokens' . DIRECTORY_SEPARATOR . $tok . '.json';
    $raw = is_file($f) ? file_get_contents($f) : false;
    if ($raw !== false) {
        @unlink($f); // usage unique
    }
    $t = $raw !== false ? json_decode($raw, true) : null;
    if (!is_array($t) || ($t['expires'] ?? 0) < time()) {
        http_response_code(403);
        echo 'Jeton expiré ou déjà utilisé : rouvrez Adminer depuis Rustral Studio.';
        exit;
    }
    $t['session_expires'] = time() + 4 * 3600;
    $sid = bin2hex(random_bytes(32));
    file_put_contents($base . DIRECTORY_SEPARATOR . 'sessions' . DIRECTORY_SEPARATOR . $sid . '.json', json_encode($t));
    setcookie('rs_sid', $sid, ['expires' => 0, 'path' => '/', 'httponly' => true, 'samesite' => 'Strict']);
    // sessions expirées : nettoyage au passage
    foreach (glob($base . DIRECTORY_SEPARATOR . 'sessions' . DIRECTORY_SEPARATOR . '*.json') ?: [] as $s) {
        $d = json_decode((string) @file_get_contents($s), true);
        if (!is_array($d) || ($d['session_expires'] ?? 0) < time()) {
            @unlink($s);
        }
    }
    // Connexion automatique : formulaire posté par cette page ; le vrai mot de passe vient du plugin.
    header('Content-Type: text/html; charset=utf-8');
    $e = static fn (string $v): string => htmlspecialchars($v, ENT_QUOTES);
    echo '<!doctype html><meta charset="utf-8"><title>Rustral Studio</title>'
        . '<form id="f" method="post" action="/adminer.php">'
        . '<input type="hidden" name="auth[driver]" value="' . $e($t['driver']) . '">'
        . '<input type="hidden" name="auth[server]" value="' . $e($t['server']) . '">'
        . '<input type="hidden" name="auth[username]" value="' . $e($t['user']) . '">'
        . '<input type="hidden" name="auth[password]" value="x">'
        . '<input type="hidden" name="auth[db]" value="' . $e($t['db']) . '">'
        . '<noscript><button>Continuer</button></noscript></form>'
        . '<script>document.getElementById("f").submit()</script>';
    exit;
}

// 2. Adminer : session Rustral obligatoire, cible imposée.
if ($path === '/adminer.php') {
    $tg = rs_target();
    if ($tg === null) {
        http_response_code(403);
        echo 'Ouvrez Adminer depuis Rustral Studio.';
        exit;
    }
    // Toute autre base, tout autre utilisateur ou serveur dans l'adresse est refusé (sinon ?db=<autre fichier SQLite>).
    $mismatch = (isset($_GET['db']) && $_GET['db'] !== $tg['db'])
        || (isset($_GET['username']) && $_GET['username'] !== $tg['user'])
        || (isset($_GET['server']) && $_GET['server'] !== $tg['server'])
        || (isset($_GET['sqlite']) && $tg['driver'] !== 'sqlite');
    if ($mismatch) {
        http_response_code(403);
        echo 'Cible non autorisée.';
        exit;
    }
    chdir(__DIR__); // adminer-plugins/ et adminer.css sont relatifs à ce dossier
    require __DIR__ . '/adminer.php';
    exit;
}

// 3. Thème : fichier statique.
if ($path === '/adminer.css') {
    return false;
}
http_response_code(404);
echo 'Introuvable.';
