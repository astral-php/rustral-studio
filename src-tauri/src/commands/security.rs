//! Commandes Tauri : droits du dossier de données (ADR-023). Aucune ne reçoit de chemin : la racine vient de la configuration.
use super::{blocking, Ctx};
use crate::error::AppError;
use crate::secure::{self, DataDirSecurity};
use std::sync::Arc;
use tauri::State;

/// État des droits du dossier de données (réservé à l'utilisateur, ou accessible à d'autres comptes).
#[tauri::command]
pub(crate) async fn data_dir_security(ctx: State<'_, Arc<Ctx>>) -> Result<DataDirSecurity, AppError> {
    let c = ctx.inner().clone();
    blocking(move || Ok(secure::status(&c.paths.root, c.paths.standalone))).await
}

/// Restreint le dossier de données à l'utilisateur, SYSTEM et Administrateurs (action explicite de l'utilisateur).
#[tauri::command]
pub(crate) async fn restrict_data_dir(ctx: State<'_, Arc<Ctx>>) -> Result<DataDirSecurity, AppError> {
    let c = ctx.inner().clone();
    blocking(move || {
        if !c.paths.standalone {
            return Err(AppError::NotStartable("disponible en mode autonome seulement".into()));
        }
        secure::restrict_root(&c.paths.root)?;
        Ok(secure::status(&c.paths.root, c.paths.standalone))
    })
    .await
}
