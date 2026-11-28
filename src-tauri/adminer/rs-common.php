<?php
declare(strict_types=1);
// Rustral Studio — partagé par le routeur et le plugin Adminer (ADR-021).
// Dossier de travail : <data>/adminer/{docroot,tokens,sessions,php-sessions}.

function rs_base(): string
{
    return dirname(__DIR__);
}

/** Session Rustral : cookie opaque `rs_sid` -> fichier sessions/<sid>.json ; null si absente, expirée ou invalide. */
function rs_target(): ?array
{
    $sid = $_COOKIE['rs_sid'] ?? '';
    if (!is_string($sid) || !preg_match('/^[a-f0-9]{64}$/', $sid)) {
        return null;
    }
    $f = rs_base() . DIRECTORY_SEPARATOR . 'sessions' . DIRECTORY_SEPARATOR . $sid . '.json';
    $raw = is_file($f) ? file_get_contents($f) : false;
    $t = $raw !== false ? json_decode($raw, true) : null;
    if (!is_array($t) || ($t['session_expires'] ?? 0) < time()) {
        return null;
    }
    return $t;
}
