//! The activity log: who changed what.

use sqlx::SqliteExecutor;
use time::OffsetDateTime;

use crate::db;

/// Adds one entry. `action` is `create`, `update`, `delete`, `deactivate`,
/// `activate`, `reset_password`, `import`, for guardians `attach`, `detach`,
/// `set_primary` or `stop`, or for WhatsApp registrations `approve`, `reject` or
/// `stop`, for requests to Meta `register` or `subscribe`, or for backups `download`, `restore` (and
/// `update` for the second folder). `detail` must never hold a password or a
/// password hash, or a PIN.
///
/// Takes the pool, or a transaction so that the entry is stored together with
/// the change it describes.
pub async fn log<'e>(
    executor: impl SqliteExecutor<'e>,
    actor: Option<i64>,
    action: &str,
    entity: &str,
    entity_id: Option<i64>,
    detail: serde_json::Value,
) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO audit_log(user_id, action, entity, entity_id, detail, created_at) \
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(actor)
    .bind(action)
    .bind(entity)
    .bind(entity_id)
    .bind(detail.to_string())
    .bind(db::timestamp(OffsetDateTime::now_utc())?)
    .execute(executor)
    .await?;
    Ok(())
}
