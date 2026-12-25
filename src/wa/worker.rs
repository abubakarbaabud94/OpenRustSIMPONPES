//! The background task that sends the queue in API mode. Only the server
//! starts it.
//!
//! Each message is claimed in a transaction of its own right before it is
//! sent, by putting its next attempt ten minutes ahead, so that it is never
//! sent twice at once. If the program dies after Meta took a message and before
//! that is written down, it is sent again after those ten minutes.
//!
//! A problem with the account or the token is not held against the message:
//! nothing is sent for a while, and it waits.

use std::collections::HashSet;
use std::time::{Duration as StdDuration, Instant};

use sqlx::{AssertSqlSafe, SqliteConnection, SqlitePool};
use time::{Duration, OffsetDateTime};
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;

use super::outbox::{self, MsgKind};
use super::settings::{self, Mode};
use super::template;
use super::transport::{Content, Outgoing, SendError, Transport};
use crate::app::AppState;
use crate::db;

const EVERY: StdDuration = StdDuration::from_secs(15);
/// In the demo, where somebody waits for the answer of the simulator.
const EVERY_IN_DEMO: StdDuration = StdDuration::from_secs(2);
const SENDS_PER_TICK: u32 = 50;
/// This many failures in a row that are worth retrying mean the internet, or
/// Meta, is down.
const GIVE_UP_AFTER: u32 = 3;
pub(super) const CLAIM: Duration = Duration::minutes(10);
/// Counted from the first attempt.
const EXPIRES: Duration = Duration::hours(48);
/// For a message never attempted, such as one the daily limit holds back.
const EXPIRES_UNTRIED: Duration = Duration::days(14);
/// How long nothing is sent after an account or token error.
const PAUSE: Duration = Duration::minutes(15);
/// No delay set here is longer, so a time further ahead means that the PC clock
/// was set back.
const FURTHEST_DUE: Duration = Duration::minutes(61);
/// The waits before writing down a successful send is tried again.
const WRITE_AGAIN: [StdDuration; 3] = [
    StdDuration::from_millis(100),
    StdDuration::from_millis(500),
    StdDuration::from_secs(2),
];
const WINDOW: Duration = Duration::hours(24);
const MAX_DELAY_MINUTES: i64 = 60;

const EXPIRED: &str = "Tidak terkirim dalam 48 jam";
const EXPIRED_UNTRIED: &str = "Tidak terkirim dalam 14 hari";
/// What makes a waiting row due; `?1` is now, `?2` the furthest delay from now.
const DUE: &str = "status = 'menunggu' AND (next_attempt_at <= ?1 OR next_attempt_at > ?2)";
pub(crate) const WINDOW_CLOSED: &str = "Jendela 24 jam sudah lewat";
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

/// Sends the queue now and every [`EVERY`] after, until the server cycle of
/// `state` stops. A failed run is logged and tried again at the next one. Must
/// be called within a tokio runtime.
pub fn spawn(state: AppState) -> JoinHandle<()> {
    tokio::spawn(async move {
        let stop = state.lifecycle.stopping().clone();
        let mut interval = tokio::time::interval(match state.demo {
            Some(_) => EVERY_IN_DEMO,
            None => EVERY,
        });
        // After the PC slept, one run is enough.
        interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                biased;
                () = stop.cancelled() => break,
                // The first tick is immediate.
                _ = interval.tick() => {}
            }
            // What is sent must still be there when that is written down.
            let _in_use = match &state.demo {
                Some(demo) => Some(demo.in_use().await),
                None => None,
            };
            let now = OffsetDateTime::now_utc();
            let end = stop.child_token();
            let run = tick_until(&state.pool, state.wa.as_ref(), now, &end);
            let ended = match &state.demo {
                Some(demo) => demo.unless_reset(&end, run).await,
                None => run.await,
            };
            if let Err(error) = ended {
                say_error!("failed to send WhatsApp messages: {error:?}");
            }
        }
    })
}

/// The daily limit as this run sees it.
struct Limit {
    numbers: u32,
    /// Set once no further number may be messaged; none is freed within a run.
    full: bool,
}

/// What to do with a message that was due.
enum Claim {
    /// No longer due.
    Skip,
    /// Nothing is to be sent: the mode was changed, or sending is paused.
    Stop,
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
    tick_until(pool, transport, now, &CancellationToken::new()).await
}

/// [`tick`] that takes up no further message once `stop` is cancelled. The one
/// being sent is finished and written down.
async fn tick_until(
    pool: &SqlitePool,
    transport: &dyn Transport,
    now: OffsetDateTime,
    stop: &CancellationToken,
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
        "UPDATE wa_outbox SET status = 'gagal', \
         last_error = CASE WHEN first_attempt_at IS NULL THEN ?1 ELSE ?2 END \
         WHERE status = 'menunggu' AND CASE WHEN first_attempt_at IS NULL \
         THEN queued_at < ?3 ELSE first_attempt_at < ?4 END",
    )
    .bind(EXPIRED_UNTRIED)
    .bind(EXPIRED)
    .bind(db::timestamp(now - EXPIRES_UNTRIED)?)
    .bind(db::timestamp(now - EXPIRES)?)
    .execute(pool)
    .await?;
    report.failed += u32::try_from(expired.rows_affected())?;

    let mut limit = Limit {
        numbers: settings::daily_limit(pool).await?,
        full: false,
    };
    let (mut tried, mut retries_in_a_row) = (0, 0);
    // Looked at already in this run, so not to be picked again.
    let mut seen = HashSet::new();
    'sending: while tried < SENDS_PER_TICK && retries_in_a_row < GIVE_UP_AFTER {
        // Read again after every send, so that a reply queued meanwhile goes
        // ahead of what was already waiting.
        let at = clock();
        let due: Vec<i64> = sqlx::query_scalar(AssertSqlSafe(format!(
            "SELECT id FROM wa_outbox WHERE {DUE} ORDER BY priority, id"
        )))
        .bind(db::timestamp(at)?)
        .bind(db::timestamp(at + FURTHEST_DUE)?)
        .fetch_all(pool)
        .await?;
        for id in due {
            if stop.is_cancelled() {
                break 'sending;
            }
            if !seen.insert(id) {
                continue;
            }
            let (message, attempts) = match claim(pool, id, clock(), &mut limit).await? {
                Claim::Skip => continue,
                Claim::Stop => break 'sending,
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
                Err(SendError::Account(error)) => {
                    pause(pool, id, &error, clock()).await?;
                    break 'sending;
                }
            }
            continue 'sending;
        }
        break;
    }
    Ok(report)
}

/// Whether an account error still keeps everything waiting.
async fn paused(conn: &mut SqliteConnection, now: OffsetDateTime) -> anyhow::Result<bool> {
    let until = settings::paused_until_in(conn).await?;
    // Further ahead than a pause lasts: the PC clock was set back.
    Ok(until > db::timestamp(now)? && until <= db::timestamp(now + PAUSE)?)
}

/// Puts the message back, due at once and without an attempt counted, and
/// pauses the sending.
async fn pause(pool: &SqlitePool, id: i64, error: &str, now: OffsetDateTime) -> anyhow::Result<()> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query(
        "UPDATE wa_outbox SET next_attempt_at = ?, last_error = ? \
         WHERE id = ? AND status = 'menunggu'",
    )
    .bind(db::timestamp(now)?)
    .bind(error)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    settings::pause_in(&mut tx, error, &db::timestamp(now + PAUSE)?).await?;
    tx.commit().await?;
    Ok(())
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
    if settings::mode_in(&mut tx).await? != Mode::Api || paused(&mut tx, now).await? {
        return Ok(Claim::Stop);
    }
    let row: Option<(String, String, String, Option<String>, i64)> =
        sqlx::query_as(AssertSqlSafe(format!(
            "SELECT kind, to_number, body, params, attempts FROM wa_outbox WHERE id = ?3 AND {DUE}"
        )))
        .bind(db::timestamp(now)?)
        .bind(db::timestamp(now + FURTHEST_DUE)?)
        .bind(id)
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
    // Without an error and due later is how a claimed message is told apart
    // from one that waits to be tried again, see `outbox::replace_recaps_in`.
    sqlx::query("UPDATE wa_outbox SET next_attempt_at = ?, last_error = NULL WHERE id = ?")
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

/// What counts towards the limit: whatever Meta took in the last 24 hours, also
/// when an admin marked it during the send or Meta later could not deliver it.
/// What was only sent by hand does not count. `?1` is 24 hours ago; `?2` is now,
/// so that what was sent while the PC clock was ahead does not count for longer.
const COUNTED: &str = "kind <> 'balasan' AND sent_at > ?1 AND sent_at <= ?2 \
    AND (status = 'terkirim' OR wa_message_id IS NOT NULL)";

/// Whether the daily limit keeps a message to `to` waiting: the limit is on
/// the distinct numbers sent something other than a reply in the last 24 hours.
/// Messages on their way are not counted: the one worker sends one at a time.
async fn held(
    conn: &mut SqliteConnection,
    to: &str,
    now: OffsetDateTime,
    limit: &mut Limit,
) -> anyhow::Result<bool> {
    let since = db::timestamp(now - WINDOW)?;
    // `now` runs up to a second behind the clock that dates an admin's mark.
    let until = db::timestamp(now + Duration::seconds(1))?;
    let counted: bool = sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT EXISTS(SELECT 1 FROM wa_outbox WHERE {COUNTED} AND to_number = ?3)"
    )))
    .bind(&since)
    .bind(&until)
    .bind(to)
    .fetch_one(&mut *conn)
    .await?;
    if counted {
        return Ok(false);
    }
    if !limit.full {
        let numbers: i64 = sqlx::query_scalar(AssertSqlSafe(format!(
            "SELECT COUNT(DISTINCT to_number) FROM wa_outbox WHERE {COUNTED}"
        )))
        .bind(&since)
        .bind(&until)
        .fetch_one(conn)
        .await?;
        limit.full = numbers >= i64::from(limit.numbers);
    }
    Ok(limit.full)
}

/// What keeps messages from going out at the next run.
pub(crate) enum Waiting {
    Paused,
    /// The daily limit, of this many numbers.
    Limit(u32),
}

/// Why messages to `to` are still waiting in API mode, if it is not only that
/// the next run has yet to come.
pub(crate) async fn keeps_waiting(
    pool: &SqlitePool,
    to: &str,
    now: OffsetDateTime,
) -> anyhow::Result<Option<Waiting>> {
    let numbers = settings::daily_limit(pool).await?;
    let mut conn = pool.acquire().await?;
    let waiting = |condition| {
        format!(
            "SELECT EXISTS(SELECT 1 FROM wa_outbox \
             WHERE to_number = ? AND status = 'menunggu'{condition})"
        )
    };
    let any: bool = sqlx::query_scalar(AssertSqlSafe(waiting("")))
        .bind(to)
        .fetch_one(&mut *conn)
        .await?;
    if !any {
        return Ok(None);
    }
    if paused(&mut conn, now).await? {
        return Ok(Some(Waiting::Paused));
    }
    let limited: bool = sqlx::query_scalar(AssertSqlSafe(waiting(" AND kind <> 'balasan'")))
        .bind(to)
        .fetch_one(&mut *conn)
        .await?;
    let mut limit = Limit {
        numbers,
        full: false,
    };
    let held = limited && held(&mut conn, to, now, &mut limit).await?;
    Ok(held.then_some(Waiting::Limit(numbers)))
}

/// Writes down a successful send, which ends a pause. A message an admin marked
/// in the meantime keeps that mark. The write is tried a few times, as a
/// message left unwritten would be sent again.
async fn sent(
    pool: &SqlitePool,
    id: i64,
    message_id: &str,
    now: OffsetDateTime,
) -> anyhow::Result<()> {
    let now = db::timestamp(now)?;
    let mut waits = WRITE_AGAIN.iter();
    // An empty id is stored too: it says that Meta took the message.
    while let Err(error) = sqlx::query(
        "UPDATE wa_outbox SET status = CASE status WHEN 'manual' THEN status ELSE 'terkirim' END, \
         last_error = CASE status WHEN 'manual' THEN last_error END, attempts = attempts + 1, \
         wa_message_id = ?, sent_at = COALESCE(sent_at, ?) WHERE id = ?",
    )
    .bind(message_id)
    .bind(&now)
    .bind(id)
    .execute(pool)
    .await
    {
        let Some(wait) = waits.next() else {
            return Err(error.into());
        };
        tokio::time::sleep(*wait).await;
    }
    settings::end_pause_in(&mut *pool.acquire().await?).await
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
        "UPDATE wa_outbox SET attempts = ?, next_attempt_at = ?, last_error = ?, \
         first_attempt_at = COALESCE(first_attempt_at, ?) \
         WHERE id = ? AND status = 'menunggu'",
    )
    .bind(attempts)
    .bind(db::timestamp(now + Duration::minutes(minutes))?)
    .bind(error)
    .bind(db::timestamp(now)?)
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
