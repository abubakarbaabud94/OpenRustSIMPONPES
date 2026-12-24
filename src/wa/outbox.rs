//! The queue of outgoing messages. A message is put in it in the same
//! transaction as the event that causes it.

use serde_json::json;
use sqlx::{AssertSqlSafe, SqliteConnection, SqlitePool};
use time::{Date, OffsetDateTime};

use super::settings::Mode;
use super::template::Kind;
use super::worker::CLAIM;
use crate::santri::PAGE_SIZE;
use crate::{audit, db};

const ENTITY: &str = "wa_outbox";
/// Why a message to a number the guardian no longer has is not sent.
const NUMBER_REPLACED: &str = "Nomor wali sudah diganti";
/// Why an unsent recap is taken off the queue.
const RECAP_REPLACED: &str = "Diganti rekap yang lebih baru";
/// What makes `g` the guardian to write to about the santri of the link `sg`.
const PRIMARY_CONTACT: &str =
    "sg.is_primary = 1 AND g.wa_status = 'terdaftar' AND g.wa_number <> ''";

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

    /// The template it is written from; `None` for a reply.
    pub fn template(self) -> Option<Kind> {
        match self {
            MsgKind::Balasan => None,
            MsgKind::Konfirmasi => Some(Kind::Konfirmasi),
            MsgKind::Ditolak => Some(Kind::Ditolak),
            MsgKind::Tagihan => Some(Kind::Tagihan),
            MsgKind::Hafalan => Some(Kind::Hafalan),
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
    /// The bills a message of kind tagihan asks to pay; `None` for the others.
    pub bill_ids: Option<Vec<i64>>,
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
    let bill_ids = new
        .bill_ids
        .map(|ids| serde_json::to_string(&ids))
        .transpose()?;
    let result = sqlx::query(
        "INSERT INTO wa_outbox(kind, priority, guardian_id, to_number, body, params, \
         next_attempt_at, queued_at, dedupe_key, created_at, bill_ids) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8, ?7, ?9) \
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
    .bind(bill_ids)
    .execute(conn)
    .await?;
    Ok((result.rows_affected() == 1).then(|| result.last_insert_rowid()))
}

/// Gives up on the unsent replies, waiting or failed, to a number that a
/// guardian no longer has, so that none can be tried again.
pub async fn fail_replies_to_in(conn: &mut SqliteConnection, number: &str) -> anyhow::Result<()> {
    sqlx::query(
        "UPDATE wa_outbox SET status = 'gagal', last_error = ? \
         WHERE to_number = ? AND kind = 'balasan' AND status IN ('menunggu','gagal')",
    )
    .bind(NUMBER_REPLACED)
    .bind(number)
    .execute(conn)
    .await?;
    Ok(())
}

/// The guardian who gets the messages about a santri.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Recipient {
    pub guardian_id: i64,
    pub name: String,
    pub wa_number: String,
}

/// A santri and who gets the messages about them.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct SantriRecipient {
    pub santri_id: i64,
    pub santri_name: String,
    #[sqlx(flatten)]
    pub to: Recipient,
}

/// The primary contact, if they are registered and have a number.
pub async fn recipient_for_santri_in(
    conn: &mut SqliteConnection,
    santri_id: i64,
) -> anyhow::Result<Option<Recipient>> {
    let sql = format!(
        "SELECT g.id AS guardian_id, g.full_name AS name, g.wa_number \
         FROM santri_guardians sg JOIN guardians g ON g.id = sg.guardian_id \
         WHERE sg.santri_id = ? AND {PRIMARY_CONTACT}"
    );
    Ok(sqlx::query_as(AssertSqlSafe(sql))
        .bind(santri_id)
        .fetch_optional(conn)
        .await?)
}

/// Every active santri with a primary contact to write to, as
/// [`recipient_for_santri_in`] picks it, in santri order.
pub async fn active_recipients_in(
    conn: &mut SqliteConnection,
) -> anyhow::Result<Vec<SantriRecipient>> {
    let sql = format!(
        "SELECT s.id AS santri_id, s.full_name AS santri_name, g.id AS guardian_id, \
         g.full_name AS name, g.wa_number FROM santri s \
         JOIN santri_guardians sg ON sg.santri_id = s.id \
         JOIN guardians g ON g.id = sg.guardian_id \
         WHERE s.status = 'aktif' AND {PRIMARY_CONTACT} ORDER BY s.id"
    );
    Ok(sqlx::query_as(AssertSqlSafe(sql)).fetch_all(conn).await?)
}

/// Takes off the queue the unsent recaps that the ones just queued replace:
/// those of the same santri whose period ended no later than `period_end`. The
/// new ones are those from `first_new` on. A recap the worker is sending right
/// now is left alone.
///
/// The santri, the first day and the kind of period of a recap are read from
/// its dedupe key, `hafalan:<santri>:<first day>[:bulanan]`.
pub async fn replace_recaps_in(
    conn: &mut SqliteConnection,
    santri_ids: &[i64],
    first_new: i64,
    period_end: Date,
) -> anyhow::Result<()> {
    let now = OffsetDateTime::now_utc();
    // The priority lets the index on status find the recaps.
    sqlx::query(
        "UPDATE wa_outbox SET status = 'manual', last_error = ?1 \
         WHERE status IN ('menunggu','gagal') AND priority = ?2 AND kind = 'hafalan' \
         AND id < ?3 \
         AND CAST(substr(dedupe_key, 9) AS INTEGER) IN (SELECT value FROM json_each(?4)) \
         AND date(substr(dedupe_key, 9 + instr(substr(dedupe_key, 9), ':'), 10), \
             CASE WHEN dedupe_key LIKE '%:bulanan' THEN '+1 month' ELSE '+7 days' END, \
             '-1 day') <= ?5 \
         AND NOT (status = 'menunggu' AND last_error IS NULL \
             AND next_attempt_at > ?6 AND next_attempt_at <= ?7)",
    )
    .bind(RECAP_REPLACED)
    .bind(MsgKind::Hafalan.priority())
    .bind(first_new)
    .bind(serde_json::to_string(santri_ids)?)
    .bind(period_end.to_string())
    .bind(db::timestamp(now)?)
    .bind(db::timestamp(now + CLAIM)?)
    .execute(conn)
    .await?;
    Ok(())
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
    /// `None` when the message has no guardian any more.
    pub wa_status: Option<String>,
    /// The guardian's number now.
    pub wa_number: Option<String>,
    /// Whether one of its bills is paid in full or cancelled.
    pub bill_closed: bool,
    /// Whether something was paid on one of its bills after it was written, so
    /// that the amount in it is out of date.
    pub bill_paid_since: bool,
}

/// Every message with what [`Row::blocked_reason`] needs to know about it.
const SELECT: &str = "SELECT o.id, o.kind, o.status, o.to_number, o.body, o.last_error, \
    o.created_at, g.full_name AS guardian_name, g.wa_status, g.wa_number, \
    EXISTS(SELECT 1 FROM json_each(o.bill_ids) j JOIN bills b ON b.id = j.value \
        WHERE b.status IN ('lunas','batal')) AS bill_closed, \
    EXISTS(SELECT 1 FROM json_each(o.bill_ids) j JOIN payments p ON p.bill_id = j.value \
        WHERE p.status = 'sah' AND p.created_at > o.created_at) AS bill_paid_since \
    FROM wa_outbox o LEFT JOIN guardians g ON g.id = o.guardian_id";

impl Row {
    pub fn kind_label(&self) -> &str {
        MsgKind::parse(&self.kind).map_or(self.kind.as_str(), |kind| kind.label())
    }

    pub fn status_label(&self) -> &str {
        Status::parse(&self.status).map_or(self.status.as_str(), |status| status.label())
    }

    /// Why this message must not go out any more, however it was to be sent.
    /// Replies answer whoever wrote, and are only held back once their number
    /// has been replaced, see [`fail_replies_to_in`].
    pub fn blocked_reason(&self) -> Option<&'static str> {
        if self.kind == MsgKind::Balasan.as_str() {
            let replaced = self.last_error.as_deref() == Some(NUMBER_REPLACED);
            return replaced.then_some(NUMBER_REPLACED);
        }
        match self.wa_status.as_deref() {
            Some("berhenti") => Some("Wali sudah berhenti berlangganan"),
            Some("terdaftar") if self.wa_number.as_deref() != Some(self.to_number.as_str()) => {
                Some(NUMBER_REPLACED)
            }
            Some("terdaftar") if self.kind == MsgKind::Tagihan.as_str() && self.bill_closed => {
                Some("Tagihan sudah lunas atau dibatalkan")
            }
            Some("terdaftar") if self.kind == MsgKind::Tagihan.as_str() && self.bill_paid_since => {
                Some("Tagihan sudah dibayar sebagian")
            }
            Some("terdaftar") => None,
            _ => Some("Wali belum terdaftar WhatsApp"),
        }
    }
}

/// [`Row::blocked_reason`] of one message as things are now; `None` also when
/// there is no such message.
pub async fn blocked_reason_in(
    conn: &mut SqliteConnection,
    id: i64,
) -> anyhow::Result<Option<&'static str>> {
    let sql = format!("{SELECT} WHERE o.id = ?");
    let row: Option<Row> = sqlx::query_as(AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(conn)
        .await?;
    Ok(row.and_then(|row| row.blocked_reason()))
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
    let sql = format!("{SELECT} WHERE {condition} ORDER BY {order} LIMIT ?2 OFFSET ?3");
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

/// One page of the messages left to send by hand, in the order they are to be
/// sent: the failed ones and, in manual mode, the waiting ones too. With
/// `finance_only`, only those the treasurer may see.
pub async fn to_send(
    pool: &SqlitePool,
    mode: Mode,
    finance_only: bool,
    page: u32,
) -> anyhow::Result<(Vec<Row>, u64)> {
    let mut condition = "o.status IN ('gagal', ?1)".to_owned();
    if finance_only {
        condition.push_str(" AND o.kind IN ('konfirmasi','ditolak','tagihan')");
    }
    let also = match mode {
        Mode::Manual => Status::Menunggu,
        Mode::Api => Status::Gagal,
    };
    let order = "o.priority, o.id";
    page_of(pool, &condition, Some(also.as_str()), order, page).await
}

/// The kind of a message, or `None` if there is no such message.
pub async fn kind_of(pool: &SqlitePool, id: i64) -> anyhow::Result<Option<MsgKind>> {
    let kind: Option<String> = sqlx::query_scalar("SELECT kind FROM wa_outbox WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await?;
    Ok(kind.as_deref().and_then(MsgKind::parse))
}

/// Takes a waiting or failed message off the list: noted as sent by hand or,
/// if it is blocked, as not sent, with the reason. Returns false, and changes
/// nothing, for any other.
pub async fn mark_manual(pool: &SqlitePool, actor: i64, id: i64) -> anyhow::Result<bool> {
    let now = db::timestamp(OffsetDateTime::now_utc())?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let blocked = blocked_reason_in(&mut tx, id).await?;
    let changed = sqlx::query(
        "UPDATE wa_outbox SET status = 'manual', marked_by = ?1, \
         sent_at = CASE WHEN ?2 IS NULL THEN ?3 END, last_error = COALESCE(?2, last_error) \
         WHERE id = ?4 AND status IN ('menunggu','gagal')",
    )
    .bind(actor)
    .bind(blocked)
    .bind(now)
    .bind(id)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if changed {
        let detail = json!({ "status": "manual", "blocked": blocked });
        audit::log(&mut *tx, Some(actor), "update", ENTITY, Some(id), detail).await?;
        tx.commit().await?;
    }
    Ok(changed)
}

/// Sets a failed message back to how a new one waits. Nothing of an earlier
/// send stays, so the next one counts towards the daily limit, and a report
/// about the earlier one no longer finds it.
const REQUEUE: &str = "UPDATE wa_outbox SET status = 'menunggu', attempts = 0, \
    next_attempt_at = ?1, queued_at = ?1, first_attempt_at = NULL, last_error = NULL, \
    sent_at = NULL, wa_message_id = NULL WHERE status = 'gagal'";

/// Puts a failed message back in the queue as if it were new. Returns false,
/// and changes nothing, for any other and for one that is blocked.
pub async fn retry(pool: &SqlitePool, actor: i64, id: i64) -> anyhow::Result<bool> {
    let now = db::timestamp(OffsetDateTime::now_utc())?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    if blocked_reason_in(&mut tx, id).await?.is_some() {
        return Ok(false);
    }
    let changed = sqlx::query(AssertSqlSafe(format!("{REQUEUE} AND id = ?2")))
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

/// [`retry`] for every failed message that is not blocked; with
/// `finance_only`, only for those the treasurer may see. Returns how many.
pub async fn retry_all(pool: &SqlitePool, actor: i64, finance_only: bool) -> anyhow::Result<usize> {
    let now = db::timestamp(OffsetDateTime::now_utc())?;
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let sql = format!("{SELECT} WHERE o.status = 'gagal'");
    let rows: Vec<Row> = sqlx::query_as(AssertSqlSafe(sql))
        .fetch_all(&mut *tx)
        .await?;
    let ids: Vec<i64> = rows
        .iter()
        .filter(|row| row.blocked_reason().is_none())
        .filter(|row| !finance_only || MsgKind::parse(&row.kind).is_some_and(MsgKind::is_finance))
        .map(|row| row.id)
        .collect();
    if ids.is_empty() {
        return Ok(0);
    }
    let sql = format!("{REQUEUE} AND id IN (SELECT value FROM json_each(?2))");
    sqlx::query(AssertSqlSafe(sql))
        .bind(now)
        .bind(serde_json::to_string(&ids)?)
        .execute(&mut *tx)
        .await?;
    let detail = json!({ "status": "menunggu", "count": ids.len() });
    audit::log(&mut *tx, Some(actor), "update", ENTITY, None, detail).await?;
    tx.commit().await?;
    Ok(ids.len())
}
