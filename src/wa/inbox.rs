//! The messages of guardians that an admin has to answer.

use serde_json::json;
use sqlx::SqlitePool;
use time::{Duration, OffsetDateTime};

use super::outbox::{self, MsgKind, NewMessage};
use crate::santri::PAGE_SIZE;
use crate::{audit, db};

const ENTITY: &str = "wa_inbox";
/// The longest answer, in characters.
const MAX_REPLY_CHARS: usize = 1000;
/// Meta takes free text only this long after the last message from a number.
const WINDOW: Duration = Duration::hours(24);
const OPEN: &str = "needs_admin = 1 AND handled_at IS NULL";

/// One message waiting for an answer.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Row {
    pub id: i64,
    pub from_number: String,
    /// `teks`, `gambar` or `lain`.
    pub kind: String,
    pub body: Option<String>,
    /// RFC 3339 UTC.
    pub received_at: String,
    pub guardian_name: Option<String>,
    pub wa_status: Option<String>,
}

/// One page of the messages still open, newest first, and how many there are.
/// Pages are counted from 1.
pub async fn needs_admin(pool: &SqlitePool, page: u32) -> anyhow::Result<(Vec<Row>, u64)> {
    let rows = sqlx::query_as(
        "SELECT i.id, i.from_number, i.kind, i.body, i.received_at, \
         g.full_name AS guardian_name, g.wa_status \
         FROM wa_inbox i LEFT JOIN guardians g ON g.id = i.guardian_id \
         WHERE i.needs_admin = 1 AND i.handled_at IS NULL \
         ORDER BY i.received_at DESC, i.id DESC LIMIT ? OFFSET ?",
    )
    .bind(PAGE_SIZE)
    .bind(i64::from(page.max(1) - 1) * i64::from(PAGE_SIZE))
    .fetch_all(pool)
    .await?;
    Ok((rows, open_count(pool).await?))
}

/// How many messages are still open.
pub async fn open_count(pool: &SqlitePool) -> anyhow::Result<u64> {
    let count: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM wa_inbox WHERE {OPEN}"
    )))
    .fetch_one(pool)
    .await?;
    Ok(count.try_into()?)
}

/// Why no answer was queued.
#[derive(Debug)]
pub enum InboxError {
    NotFound,
    /// Answered or closed already.
    Handled,
    BadText,
    WindowClosed,
    Internal(anyhow::Error),
}

impl InboxError {
    /// The message for the form, if there is one.
    pub fn message(&self) -> Option<&'static str> {
        match self {
            InboxError::NotFound | InboxError::Internal(_) => None,
            InboxError::Handled => Some("Pesan ini sudah ditandai selesai"),
            InboxError::BadText => Some("Tulis balasan 1 sampai 1.000 karakter"),
            InboxError::WindowClosed => Some(
                "Jendela 24 jam sudah lewat. Kirim pesan lewat template atau hubungi wali \
                 langsung.",
            ),
        }
    }
}

impl From<sqlx::Error> for InboxError {
    fn from(error: sqlx::Error) -> Self {
        InboxError::Internal(error.into())
    }
}

impl From<anyhow::Error> for InboxError {
    fn from(error: anyhow::Error) -> Self {
        InboxError::Internal(error)
    }
}

/// Queues an answer to an open message and closes it.
pub async fn reply(
    pool: &SqlitePool,
    actor: i64,
    inbox_id: i64,
    text: &str,
) -> Result<(), InboxError> {
    let text = text.replace("\r\n", "\n");
    let text = text.trim();
    let now = OffsetDateTime::now_utc();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let (number, guardian_id, open): (String, Option<i64>, bool) = sqlx::query_as(
        "SELECT from_number, guardian_id, needs_admin = 1 AND handled_at IS NULL \
         FROM wa_inbox WHERE id = ?",
    )
    .bind(inbox_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(InboxError::NotFound)?;
    if !open {
        return Err(InboxError::Handled);
    }
    if !(1..=MAX_REPLY_CHARS).contains(&text.chars().count()) {
        return Err(InboxError::BadText);
    }
    // The same window that the worker checks before sending.
    let within: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM wa_inbox WHERE from_number = ? AND received_at > ?)",
    )
    .bind(&number)
    .bind(db::timestamp(now - WINDOW)?)
    .fetch_one(&mut *tx)
    .await?;
    if !within {
        return Err(InboxError::WindowClosed);
    }
    let new = NewMessage {
        kind: MsgKind::Balasan,
        guardian_id,
        to_number: number,
        body: text.to_owned(),
        params: None,
        dedupe_key: None,
        bill_ids: None,
    };
    outbox::enqueue_in(&mut tx, new).await?;
    sqlx::query("UPDATE wa_inbox SET handled_at = ? WHERE id = ?")
        .bind(db::timestamp(now)?)
        .bind(inbox_id)
        .execute(&mut *tx)
        .await?;
    let detail = json!({ "action": "balas" });
    audit::log(
        &mut *tx,
        Some(actor),
        "update",
        ENTITY,
        Some(inbox_id),
        detail,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Closes an open message without an answer. Returns false, and changes
/// nothing, for any other.
pub async fn mark_handled(pool: &SqlitePool, actor: i64, id: i64) -> anyhow::Result<bool> {
    let now = db::timestamp(OffsetDateTime::now_utc())?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let changed = sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE wa_inbox SET handled_at = ? WHERE id = ? AND {OPEN}"
    )))
    .bind(now)
    .bind(id)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if changed {
        let detail = json!({ "action": "selesai" });
        audit::log(&mut *tx, Some(actor), "update", ENTITY, Some(id), detail).await?;
        tx.commit().await?;
    }
    Ok(changed)
}
