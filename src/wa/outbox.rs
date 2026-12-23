//! The queue of outgoing messages. A message is put in it in the same
//! transaction as the event that causes it.

use serde_json::json;
use sqlx::{AssertSqlSafe, SqliteConnection, SqlitePool};
use time::OffsetDateTime;

use crate::santri::PAGE_SIZE;
use crate::{audit, db};

const ENTITY: &str = "wa_outbox";

/// What a queued message is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MsgKind {
    /// Anything said to someone who wrote first.
    Balasan,
    Konfirmasi,
    Ditolak,
    Tagihan,
    Hafalan,
}

impl MsgKind {
    pub const ALL: [MsgKind; 5] = [
        MsgKind::Balasan,
        MsgKind::Konfirmasi,
        MsgKind::Ditolak,
        MsgKind::Tagihan,
        MsgKind::Hafalan,
    ];

    /// The value stored in `wa_outbox.kind`.
    pub fn as_str(self) -> &'static str {
        match self {
            MsgKind::Balasan => "balasan",
            MsgKind::Konfirmasi => "konfirmasi",
            MsgKind::Ditolak => "ditolak",
            MsgKind::Tagihan => "tagihan",
            MsgKind::Hafalan => "hafalan",
        }
    }

    pub fn parse(value: &str) -> Option<MsgKind> {
        MsgKind::ALL.into_iter().find(|kind| kind.as_str() == value)
    }

    pub fn label(self) -> &'static str {
        match self {
            MsgKind::Balasan => "Balasan",
            MsgKind::Konfirmasi => "Konfirmasi pembayaran",
            MsgKind::Ditolak => "Bukti ditolak",
            MsgKind::Tagihan => "Tagihan",
            MsgKind::Hafalan => "Rekap hafalan",
        }
    }

    /// The lowest is sent first.
    pub fn priority(self) -> i64 {
        match self {
            MsgKind::Balasan => 1,
            MsgKind::Konfirmasi | MsgKind::Ditolak => 2,
            MsgKind::Tagihan => 3,
            MsgKind::Hafalan => 4,
        }
    }

    /// Whether the treasurer may see and act on it; hafalan and what people
    /// write are not the treasurer's business.
    pub fn is_finance(self) -> bool {
        matches!(
            self,
            MsgKind::Konfirmasi | MsgKind::Ditolak | MsgKind::Tagihan
        )
    }
}

/// A message to be queued.
#[derive(Debug, Clone)]
pub struct NewMessage {
    pub kind: MsgKind,
    pub guardian_id: Option<i64>,
    pub to_number: String,
    /// The whole text, as typed into WhatsApp by hand.
    pub body: String,
    /// The template parameters in order, for the official API.
    pub params: Option<Vec<String>>,
    /// A second message with the same key is not queued.
    pub dedupe_key: Option<String>,
}

/// Queues a message and returns its id, or `None` if its `dedupe_key` was
/// queued before.
pub async fn enqueue_in(
    conn: &mut SqliteConnection,
    new: NewMessage,
) -> anyhow::Result<Option<i64>> {
    let now = db::timestamp(OffsetDateTime::now_utc())?;
    let params = new
        .params
        .map(|params| serde_json::to_string(&params))
        .transpose()?;
    let result = sqlx::query(
        "INSERT INTO wa_outbox(kind, priority, guardian_id, to_number, body, params, \
         next_attempt_at, queued_at, dedupe_key, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8, ?7) \
         ON CONFLICT(dedupe_key) DO NOTHING",
    )
    .bind(new.kind.as_str())
    .bind(new.kind.priority())
    .bind(new.guardian_id)
    .bind(new.to_number)
    .bind(new.body)
    .bind(params)
    .bind(now)
    .bind(new.dedupe_key)
    .execute(conn)
    .await?;
    Ok((result.rows_affected() == 1).then(|| result.last_insert_rowid()))
}

/// The guardian who gets the messages about a santri.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Recipient {
    pub guardian_id: i64,
    pub name: String,
    pub wa_number: String,
}

/// The primary contact, if they are registered and have a number.
pub async fn recipient_for_santri_in(
    conn: &mut SqliteConnection,
    santri_id: i64,
) -> anyhow::Result<Option<Recipient>> {
    Ok(sqlx::query_as(
        "SELECT g.id AS guardian_id, g.full_name AS name, g.wa_number \
         FROM santri_guardians sg JOIN guardians g ON g.id = sg.guardian_id \
         WHERE sg.santri_id = ? AND sg.is_primary = 1 AND g.wa_status = 'terdaftar' \
         AND g.wa_number <> ''",
    )
    .bind(santri_id)
    .fetch_optional(conn)
    .await?)
}

/// One queued message with the guardian as they are now.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Row {
    pub id: i64,
    pub kind: String,
    pub status: String,
    pub to_number: String,
    pub body: String,
    pub last_error: Option<String>,
    /// RFC 3339 UTC.
    pub created_at: String,
    pub guardian_name: Option<String>,
    pub wa_status: Option<String>,
}

impl Row {
    pub fn kind_label(&self) -> &str {
        MsgKind::parse(&self.kind).map_or(self.kind.as_str(), |kind| kind.label())
    }

    pub fn status_label(&self) -> &str {
        Status::parse(&self.status).map_or(self.status.as_str(), |status| status.label())
    }

    /// A message the pondok starts whose guardian is no longer registered: it
    /// must not be sent any more.
    pub fn stopped(&self) -> bool {
        self.kind != MsgKind::Balasan.as_str() && self.wa_status.as_deref() != Some("terdaftar")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Menunggu,
    Terkirim,
    Gagal,
    Manual,
}

impl Status {
    pub const ALL: [Status; 4] = [
        Status::Menunggu,
        Status::Terkirim,
        Status::Gagal,
        Status::Manual,
    ];

    /// The value stored in `wa_outbox.status`.
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Menunggu => "menunggu",
            Status::Terkirim => "terkirim",
            Status::Gagal => "gagal",
            Status::Manual => "manual",
        }
    }

    pub fn parse(value: &str) -> Option<Status> {
        Status::ALL
            .into_iter()
            .find(|status| status.as_str() == value)
    }

    pub fn label(self) -> &'static str {
        match self {
            Status::Menunggu => "Menunggu",
            Status::Terkirim => "Terkirim",
            Status::Gagal => "Gagal",
            Status::Manual => "Ditandai manual",
        }
    }
}

/// One page of the messages that match `condition`, which holds `?1`.
async fn page_of(
    pool: &SqlitePool,
    condition: &str,
    value: Option<&str>,
    order: &str,
    page: u32,
) -> anyhow::Result<(Vec<Row>, u64)> {
    let count = format!("SELECT COUNT(*) FROM wa_outbox o WHERE {condition}");
    let total: i64 = sqlx::query_scalar(AssertSqlSafe(count))
        .bind(value)
        .fetch_one(pool)
        .await?;
    let sql = format!(
        "SELECT o.id, o.kind, o.status, o.to_number, o.body, o.last_error, o.created_at, \
         g.full_name AS guardian_name, g.wa_status \
         FROM wa_outbox o LEFT JOIN guardians g ON g.id = o.guardian_id \
         WHERE {condition} ORDER BY {order} LIMIT ?2 OFFSET ?3"
    );
    let rows = sqlx::query_as(AssertSqlSafe(sql))
        .bind(value)
        .bind(PAGE_SIZE)
        .bind(i64::from(page.max(1) - 1) * i64::from(PAGE_SIZE))
        .fetch_all(pool)
        .await?;
    Ok((rows, total.try_into()?))
}

/// One page of all messages, or of those with a status, newest first, and how
/// many there are. Pages are counted from 1.
pub async fn list(
    pool: &SqlitePool,
    status: Option<&str>,
    page: u32,
) -> anyhow::Result<(Vec<Row>, u64)> {
    let condition = "(?1 IS NULL OR o.status = ?1)";
    page_of(pool, condition, status, "o.id DESC", page).await
}

/// One page of the messages with a status in the order they are to be sent;
/// with `finance_only`, only those the treasurer may see.
pub async fn to_send(
    pool: &SqlitePool,
    status: Status,
    finance_only: bool,
    page: u32,
) -> anyhow::Result<(Vec<Row>, u64)> {
    let condition = if finance_only {
        "o.status = ?1 AND o.kind IN ('konfirmasi','ditolak','tagihan')"
    } else {
        "o.status = ?1"
    };
    let order = "o.priority, o.id";
    page_of(pool, condition, Some(status.as_str()), order, page).await
}

/// The kind of a message, or `None` if there is no such message.
pub async fn kind_of(pool: &SqlitePool, id: i64) -> anyhow::Result<Option<MsgKind>> {
    let kind: Option<String> = sqlx::query_scalar("SELECT kind FROM wa_outbox WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(kind.as_deref().and_then(MsgKind::parse))
}

/// Notes that a waiting or failed message was sent by hand. Returns false, and
/// changes nothing, for any other.
pub async fn mark_manual(pool: &SqlitePool, actor: i64, id: i64) -> anyhow::Result<bool> {
    let now = db::timestamp(OffsetDateTime::now_utc())?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let changed = sqlx::query(
        "UPDATE wa_outbox SET status = 'manual', sent_at = ?, marked_by = ? \
         WHERE id = ? AND status IN ('menunggu','gagal')",
    )
    .bind(now)
    .bind(actor)
    .bind(id)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if changed {
        let detail = json!({ "status": "manual" });
        audit::log(&mut *tx, Some(actor), "update", ENTITY, Some(id), detail).await?;
        tx.commit().await?;
    }
    Ok(changed)
}

/// Puts a failed message back in the queue as if it were new. Returns false,
/// and changes nothing, for any other.
pub async fn retry(pool: &SqlitePool, actor: i64, id: i64) -> anyhow::Result<bool> {
    let now = db::timestamp(OffsetDateTime::now_utc())?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let changed = sqlx::query(
        "UPDATE wa_outbox SET status = 'menunggu', attempts = 0, next_attempt_at = ?1, \
         queued_at = ?1, last_error = NULL WHERE id = ?2 AND status = 'gagal'",
    )
    .bind(now)
    .bind(id)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if changed {
        let detail = json!({ "status": "menunggu" });
        audit::log(&mut *tx, Some(actor), "update", ENTITY, Some(id), detail).await?;
        tx.commit().await?;
    }
    Ok(changed)
}
