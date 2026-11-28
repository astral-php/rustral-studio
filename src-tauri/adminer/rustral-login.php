<?php
require_once dirname(__DIR__) . '/rs-common.php';

/**
 * Plugin Adminer de Rustral Studio (ADR-021) : aucune saisie, la cible est celle de la session Rustral
 * (préparée par le routeur à partir d'un jeton à usage unique).
 */
class AdminerRustralLogin
{
    /** Le formulaire de connexion n'existe que posté par notre propre page : pas de jeton CSRF à fournir. */
    function verifyLoginToken()
    {
        return false;
    }

    function credentials()
    {
        $t = rs_target();
        return $t ? [$t['server'], $t['user'], $t['password']] : null;
    }

    function login($login, $password)
    {
        $t = rs_target();
        return $t !== null && $login === $t['user'];
    }

    function loginForm()
    {
        echo "<p>Ouvrez Adminer depuis Rustral Studio (fiche du projet).</p>";
        return true;
    }

    function database()
    {
        $t = rs_target();
        return $t ? $t['db'] : null;
    }

    function databases($flush = true)
    {
        $t = rs_target();
        return $t ? [$t['db']] : null;
    }
}
