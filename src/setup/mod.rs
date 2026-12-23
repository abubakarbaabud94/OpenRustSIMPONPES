//! First-run setup: the pondok profile and the first admin account.

pub mod routes;

use std::sync::Arc;

use sqlx::{Executor, Sqlite};

/// A new six digit code for [`crate::app::AppState::setup_code`].
pub fn new_code() -> Arc<str> {
    format!("{:06}", rand::random_range(0..1_000_000)).into()
}

/// True once the pondok profile has been saved.
pub async fn is_done<'e>(executor: impl Executor<'e, Database = Sqlite>) -> anyhow::Result<bool> {
    let done = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pondok_profile WHERE id = 1)")
        .fetch_one(executor)
        .await?;
    Ok(done)
}
