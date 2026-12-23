//! The background task that sends the queue in API mode. Only the server
//! starts it.
//!
//! Each message is claimed in a transaction of its own right before it is
//! sent, by putting its next attempt ten minutes ahead, so that it is never
//! sent twice at once. If the program dies after Meta took a message and before
//! that is written down, it is sent again after those ten minutes.

use std::time::{Duration as StdDuration, Instant};

use sqlx::{SqliteConnection, SqlitePool};
use time::{Duration, OffsetDateTime};
use tokio::time::MissedTickBehavior;

use super::outbox::{self, MsgKind};
use super::settings::{self, Mode};
use super::template;
use super::transport::{Content, Outgoing, SendError, Transport};
use crate::app::AppState;
use crate::db;

const EVERY: StdDuration = StdDuration::from_secs(15);
const SENDS_PER_TICK: u32 = 50;
/// This many failures in a row that are worth retrying mean the internet, or
/// Meta, is down.
const GIVE_UP_AFTER: u32 = 3;
const CLAIM: Duration = Duration::minutes(10);
const EXPIRES: Duration = Duration::hours(48);
const WINDOW: Duration = Duration::hours(24);
const MAX_DELAY_MINUTES: i64 = 60;

const EXPIRED: &str = "Tidak terkirim dalam 48 jam";
const WINDOW_CLOSED: &str = "Jendela 24 jam sudah lewat";
const NO_PARAMS: &str = "Isi template tidak tersedia";

/// What one run did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TickReport {
    pub sent: u32,
    pub retried: u32,
    /// Given up on, expired ones included.
    pub failed: u32,
    /// Left waiting because of the daily limit.
    pub held_by_limit: u32,
}

/// Sends the queue now and every 15 seconds after. A failed run is logged and
/// tried again at the next one. Must be called within a tokio runtime.
pub fn spawn(state: AppState) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(EVERY);
        // After the PC slept, one run is enough.
        interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            // The first tick is immediate.
            interval.tick().await;
            let now = OffsetDateTime::now_utc();
            if let Err(error) = tick(&state.pool, state.wa.as_ref(), now).await {
                eprintln!("failed to send WhatsApp messages: {error:?}");
            }
        }
    });
}

/// The daily limit as this run sees it.
struct Limit {
    numbers: u32,
    /// Set once no further number may be messaged; none is freed within a run.
    full: bool,
}

/// What to do with a message that was due.
enum Claim {
    /// No longer due, or the mode was changed.
    Skip,
    Held,
    Failed,
    Send {
        message: Outgoing,
        attempts: i64,
    },
}

/// Sends what is due, as of `now`. Does nothing in manual mode.
pub async fn tick(
    pool: &SqlitePool,
    transport: &dyn Transport,
    now: OffsetDateTime,
) -> anyhow::Result<TickReport> {
    let mut report = TickReport::default();
    if settings::mode(pool).await? != Mode::Api {
        return Ok(report);
    }
    let started = Instant::now();
    // A run can take minutes; the times written down should not lag behind.
    // Whole seconds, so that a quick run writes exactly `now`.
    let clock = || now + Duration::seconds(started.elapsed().as_secs() as i64);

    let expired = sqlx::query(
        "UPDATE wa_outbox SET status = 'gagal', last_error = ? \
         WHERE status = 'menunggu' AND queued_at < ?",
    )
    .bind(EXPIRED)
    .bind(db::timestamp(now - EXPIRES)?)
    .execute(pool)
    .await?;
    report.failed += u32::try_from(expired.rows_affected())?;

    let due: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM wa_outbox WHERE status = 'menunggu' AND next_attempt_at <= ? \
         ORDER BY priority, id",
    )
    .bind(db::timestamp(now)?)
    .fetch_all(pool)
    .await?;
    let mut limit = Limit {
        numbers: settings::daily_limit(pool).await?,
        full: false,
    };
    let (mut tried, mut retries_in_a_row) = (0, 0);
    for id in due {
        if tried == SENDS_PER_TICK || retries_in_a_row == GIVE_UP_AFTER {
            break;
        }
        let (message, attempts) = match claim(pool, id, clock(), &mut limit).await? {
            Claim::Skip => continue,
            Claim::Held => {
                report.held_by_limit += 1;
                continue;
            }
            Claim::Failed => {
                report.failed += 1;
                continue;
            }
            Claim::Send { message, attempts } => (message, attempts),
        };
        tried += 1;
        // No transaction is open while the network is waited for.
        match transport.send(&message).await {
            Ok(message_id) => {
                sent(pool, id, &message_id, clock()).await?;
                report.sent += 1;
                retries_in_a_row = 0;
            }
            Err(SendError::Retry(error)) => {
                try_later(pool, id, attempts + 1, &error, clock()).await?;
                report.retried += 1;
                retries_in_a_row += 1;
            }
            Err(SendError::Fatal(error)) => {
                give_up(&mut *pool.acquire().await?, id, &error).await?;
                report.failed += 1;
                retries_in_a_row = 0;
            }
        }
    }
    Ok(report)
}

/// Checks a due message once more and, if it may go out, keeps other runs away
/// from it.
async fn claim(
    pool: &SqlitePool,
    id: i64,
    now: OffsetDateTime,
    limit: &mut Limit,
) -> anyhow::Result<Claim> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    if settings::mode_in(&mut tx).await? != Mode::Api {
        return Ok(Claim::Skip);
    }
    let row: Option<(String, String, String, Option<String>, i64)> = sqlx::query_as(
        "SELECT kind, to_number, body, params, attempts FROM wa_outbox \
         WHERE id = ? AND status = 'menunggu' AND next_attempt_at <= ?",
    )
    .bind(id)
    .bind(db::timestamp(now)?)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((kind, to, body, params, attempts)) = row else {
        return Ok(Claim::Skip);
    };

    let content = match outbox::blocked_reason_in(&mut tx, id).await? {
        Some(reason) => Err(reason.to_owned()),
        None => content(&mut tx, &kind, &to, body, params, now).await?,
    };
    let content = match content {
        Ok(content) => content,
        Err(reason) => {
            give_up(&mut tx, id, &reason).await?;
            tx.commit().await?;
            return Ok(Claim::Failed);
        }
    };
    if kind != MsgKind::Balasan.as_str() && held(&mut tx, &to, now, limit).await? {
        return Ok(Claim::Held);
    }
    sqlx::query("UPDATE wa_outbox SET next_attempt_at = ? WHERE id = ?")
        .bind(db::timestamp(now + CLAIM)?)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Claim::Send {
        message: Outgoing { to, content },
        attempts,
    })
}

/// What to send, or why it cannot be sent: a reply goes as text while the
/// number may be answered, everything else as the Meta template of its kind.
async fn content(
    conn: &mut SqliteConnection,
    kind: &str,
    to: &str,
    body: String,
    params: Option<String>,
    now: OffsetDateTime,
) -> anyhow::Result<Result<Content, String>> {
    let Some(kind) = MsgKind::parse(kind).and_then(MsgKind::template) else {
        let open: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM wa_inbox WHERE from_number = ? AND received_at > ?)",
        )
        .bind(to)
        .bind(db::timestamp(now - WINDOW)?)
        .fetch_one(conn)
        .await?;
        return Ok(if open {
            Ok(Content::Text(body))
        } else {
            Err(WINDOW_CLOSED.to_owned())
        });
    };
    let Some(name) = template::meta_name_in(conn, kind).await? else {
        return Ok(Err(format!(
            "Nama template Meta untuk {} belum diisi",
            kind.as_str()
        )));
    };
    let Some(params) = params.and_then(|json| serde_json::from_str(&json).ok()) else {
        return Ok(Err(NO_PARAMS.to_owned()));
    };
    Ok(Ok(Content::Template {
        name,
        lang: settings::template_lang_in(conn).await?,
        params,
    }))
}

/// Whether the daily limit keeps a message to `to` waiting: the limit is on
/// the distinct numbers sent something other than a reply in the last 24 hours.
async fn held(
    conn: &mut SqliteConnection,
    to: &str,
    now: OffsetDateTime,
    limit: &mut Limit,
) -> anyhow::Result<bool> {
    let since = db::timestamp(now - WINDOW)?;
    let counted: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM wa_outbox WHERE to_number = ? AND sent_at > ? \
         AND status = 'terkirim' AND kind <> 'balasan')",
    )
    .bind(to)
    .bind(&since)
    .fetch_one(&mut *conn)
    .await?;
    if counted {
        return Ok(false);
    }
    if !limit.full {
        let numbers: i64 = sqlx::query_scalar(
            "SELECT COUNT(DISTINCT to_number) FROM wa_outbox WHERE sent_at > ? \
             AND status = 'terkirim' AND kind <> 'balasan'",
        )
        .bind(&since)
        .fetch_one(conn)
        .await?;
        limit.full = numbers >= i64::from(limit.numbers);
    }
    Ok(limit.full)
}

/// Writes down a successful send. A message an admin marked in the meantime
/// keeps that mark.
async fn sent(
    pool: &SqlitePool,
    id: i64,
    message_id: &str,
    now: OffsetDateTime,
) -> anyhow::Result<()> {
    sqlx::query(
        "UPDATE wa_outbox SET status = CASE status WHEN 'manual' THEN status ELSE 'terkirim' END, \
         last_error = CASE status WHEN 'manual' THEN last_error END, attempts = attempts + 1, \
         wa_message_id = ?, sent_at = COALESCE(sent_at, ?) WHERE id = ?",
    )
    .bind(message_id)
    .bind(db::timestamp(now)?)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

/// Waits 1, 2, 4, 8, … minutes after the first, second, … failure, at most an
/// hour.
async fn try_later(
    pool: &SqlitePool,
    id: i64,
    attempts: i64,
    error: &str,
    now: OffsetDateTime,
) -> anyhow::Result<()> {
    // 2^6 is already more than an hour.
    let minutes = (1_i64 << (attempts - 1).clamp(0, 6)).min(MAX_DELAY_MINUTES);
    sqlx::query(
        "UPDATE wa_outbox SET attempts = ?, next_attempt_at = ?, last_error = ? \
         WHERE id = ? AND status = 'menunggu'",
    )
    .bind(attempts)
    .bind(db::timestamp(now + Duration::minutes(minutes))?)
    .bind(error)
    .bind(id)
    .execute(pool)
    .await?;
    Ok(())
}

async fn give_up(conn: &mut SqliteConnection, id: i64, reason: &str) -> anyhow::Result<()> {
    sqlx::query(
        "UPDATE wa_outbox SET status = 'gagal', attempts = attempts + 1, last_error = ? \
         WHERE id = ? AND status = 'menunggu'",
    )
    .bind(reason)
    .bind(id)
    .execute(conn)
    .await?;
    Ok(())
}
