//! Commandes Tauri : base de données d'un projet (ADR-021). Aucune ne reçoit de SQL, de chemin ni d'identifiant :
//! tout est calculé à partir du projet (nom validé par `projects::project_dir`).
use super::{blocking, Ctx};
use crate::error::AppError;
use crate::project_db::{self, DbStatus, DbSummary};
use crate::projects;
use std::sync::Arc;
use tauri::State;

#[tauri::command]
pub(crate) async fn project_db_status(ctx: State<'_, Arc<Ctx>>, project: String) -> Result<DbStatus, AppError> {
    let c = ctx.inner().clone();
    blocking(move || {
        let dir = projects::project_dir(&c.paths.www, &project)?;
        Ok(project_db::status(&c.paths, &c.cfg, &dir, &project))
    })
    .await
}

/// Crée la base et l'utilisateur MySQL du projet (nom du projet), met à jour le `.env`. Le mot de passe n'est pas renvoyé.
#[tauri::command]
pub(crate) async fn create_mysql_db(ctx: State<'_, Arc<Ctx>>, project: String) -> Result<DbSummary, AppError> {
    let c = ctx.inner().clone();
    blocking(move || {
        if !c.paths.standalone {
            return Err(AppError::NotStartable("la création de base n'est disponible qu'en mode autonome".into()));
        }
        let dir = projects::project_dir(&c.paths.www, &project)?;
        project_db::create_mysql_db(&c.paths, &c.cfg, &dir, &project)
    })
    .await
}

/// Supprime la base et l'utilisateur MySQL du projet (projet sur SQLite, base créée par nous, nom retapé).
#[tauri::command]
pub(crate) async fn drop_mysql_db(ctx: State<'_, Arc<Ctx>>, project: String, confirm: String) -> Result<DbSummary, AppError> {
    let c = ctx.inner().clone();
    blocking(move || {
        if !c.paths.standalone {
            return Err(AppError::NotStartable("la suppression de base n'est disponible qu'en mode autonome".into()));
        }
        let dir = projects::project_dir(&c.paths.www, &project)?;
        project_db::drop_mysql_db(&c.paths, &c.cfg, &dir, &project, &confirm)
    })
    .await
}

/// Revient à SQLite (la base MySQL et son utilisateur sont conservés). Renvoie le fichier SQLite rétabli.
#[tauri::command]
pub(crate) async fn use_sqlite(ctx: State<'_, Arc<Ctx>>, project: String) -> Result<String, AppError> {
    let c = ctx.inner().clone();
    blocking(move || {
        let dir = projects::project_dir(&c.paths.www, &project)?;
        project_db::use_sqlite(&dir)
    })
    .await
}
