//! First-run setup: the pondok profile and the first admin account.

pub mod code;
pub mod routes;

use sqlx::{Executor, Sqlite};

/// True once the pondok profile has been saved.
pub async fn is_done<'e>(executor: impl Executor<'e, Database = Sqlite>) -> anyhow::Result<bool> {
    let done = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pondok_profile WHERE id = 1)")
        .fetch_one(executor)
        .await?;
    Ok(done)
}
