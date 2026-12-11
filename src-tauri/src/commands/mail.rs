//! Commandes Tauri : courrier d'un projet vers Mailpit (ADR-024). Aucune ne reçoit autre chose que le nom du projet.
use super::{blocking, Ctx};
use crate::error::AppError;
use crate::mail_setup::{self, MailStatus};
use crate::{probe, projects};
use std::sync::Arc;
use tauri::State;

fn dir_of(c: &Ctx, project: &str) -> Result<std::path::PathBuf, AppError> {
    projects::project_dir(&c.paths.www, project)
}

#[tauri::command]
pub(crate) async fn mail_status(ctx: State<'_, Arc<Ctx>>, project: String) -> Result<MailStatus, AppError> {
    let c = ctx.inner().clone();
    blocking(move || {
        let dir = dir_of(&c, &project)?;
        let installed = c.paths.latest_in("mailpit").is_some();
        Ok(mail_setup::status(&dir, c.cfg.mailpit.smtp, installed, probe::port_open(c.cfg.mailpit.smtp)))
    })
    .await
}

/// Envoie le courrier du projet vers Mailpit (écrit les clés `MAIL_*` du `.env`, sauvegarde unique).
#[tauri::command]
pub(crate) async fn mail_set_mailpit(ctx: State<'_, Arc<Ctx>>, project: String) -> Result<(), AppError> {
    let c = ctx.inner().clone();
    blocking(move || mail_setup::set_mailpit(&dir_of(&c, &project)?, c.cfg.mailpit.smtp)).await
}

/// Rétablit l'ancien réglage du courrier (valeurs de la sauvegarde ou du cœur).
#[tauri::command]
pub(crate) async fn mail_restore(ctx: State<'_, Arc<Ctx>>, project: String) -> Result<(), AppError> {
    let c = ctx.inner().clone();
    blocking(move || mail_setup::restore(&dir_of(&c, &project)?)).await
}

/// Message de test vers Mailpit (adresses fixes).
#[tauri::command]
pub(crate) async fn mail_test(ctx: State<'_, Arc<Ctx>>, project: String) -> Result<(), AppError> {
    let c = ctx.inner().clone();
    blocking(move || {
        dir_of(&c, &project)?; // le projet doit exister (nom validé)
        mail_setup::send_test(c.cfg.mailpit.smtp, &project)
    })
    .await
}
