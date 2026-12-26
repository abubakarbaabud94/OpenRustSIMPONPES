//! What arrives from Meta: the webhook, and the commands guardians send.
//!
//! The webhook is open to the whole internet, so nothing is read from a request
//! before its signature has been checked. Nothing here logs a message text, a
//! phone number or a secret.

use axum::body::Bytes;
use axum::extract::{Query, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use hmac::{Hmac, KeyInit, Mac};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::SqliteConnection;
use time::{Duration, OffsetDateTime};
use tokio::sync::oneshot;

use super::notify;
use super::outbox::{self, MsgKind, NewMessage};
use super::registration::{self, COMMANDS};
use super::settings::{self, Mode};
use crate::app::AppState;
use crate::error::AppError;
use crate::finance::{bills, clock, money, settings as app_settings, transfers};
use crate::hafalan::rekap;
use crate::{db, wali};

/// The largest request body that is read.
pub const MAX_BODY_BYTES: usize = 1024 * 1024;
/// The most characters WhatsApp takes in a text message; also the most that is
/// kept of an incoming one.
pub(crate) const MAX_TEXT_CHARS: usize = 4096;
/// The longest error from Meta that is kept, in characters.
const MAX_ERROR_CHARS: usize = 300;
/// The most replies in 24 hours to a number that is not a registered
/// guardian's, so that nobody can keep the pondok answering.
pub(crate) const MAX_STRANGER_REPLIES: i64 = 10;
/// `HAFALAN` looks this many days back, today included.
const HAFALAN_DAYS: i64 = 28;

const UNREGISTERED: &str = "Nomor ini belum terdaftar. Kirim DAFTAR <NIS> (contoh: DAFTAR 12345) \
     untuk mendaftar sebagai wali santri.";
const FOREIGN: &str = "Nomor luar negeri belum didukung. Silakan hubungi admin pondok.";
const FORWARDED: &str = "Pesan Anda sudah diteruskan ke admin pondok.";
const NO_BILLS: &str = "Tidak ada tagihan yang belum lunas.";
const NO_ACTIVE_CHILD: &str = "Tidak ada santri aktif yang terhubung ke nomor ini.";
const PHOTO_RECEIVED: &str = "Bukti diterima, menunggu verifikasi bendahara.";
const PHOTO_REFUSED: &str = "Foto belum bisa kami terima. Coba kirim ulang.";
const FAILED_AT_META: &str = "Gagal dikirim menurut Meta";

/// A photo of a registered guardian that is still to be downloaded. Until then
/// its inbox row waits for the admin.
#[derive(Debug)]
pub struct PendingImage {
    inbox_id: i64,
    media_id: String,
    number: String,
    guardian_id: i64,
    /// Their child, if they have just one.
    santri_id: Option<i64>,
}

/// What [`ingest`] left to do.
#[derive(Debug, Default)]
pub struct Ingested {
    pub images: Vec<PendingImage>,
    /// The first database error; the other messages were still handled.
    pub failed: Option<anyhow::Error>,
}

/// Stores the messages of a payload that is for our number, runs their commands, queues the replies
/// and notes the delivery reports. Each message is one transaction, and one
/// already stored is skipped. Anything of an unknown shape is ignored.
pub async fn ingest(state: &AppState, payload: &Value, now: OffsetDateTime) -> Ingested {
    let mut ingested = Ingested::default();
    let ours = match app_settings::get(&state.pool, settings::PHONE_KEY).await {
        Ok(ours) => ours.unwrap_or_default(),
        Err(error) => {
            ingested.failed = Some(error);
            return ingested;
        }
    };
    let values = list(&payload["entry"])
        .flat_map(|entry| list(&entry["changes"]))
        .map(|change| &change["value"])
        .filter(|value| {
            let theirs = value["metadata"]["phone_number_id"].as_str();
            let wanted = ours.is_empty() || theirs.is_none_or(|theirs| theirs == ours);
            if !wanted {
                say_error!("skipped a WhatsApp change for another phone number id");
            }
            wanted
        });
    for value in values {
        for message in list(&value["messages"]).filter_map(|m| Incoming::read(m, now)) {
            match store(state, message, now).await {
                Ok(image) => ingested.images.extend(image),
                Err(error) => {
                    ingested.failed.get_or_insert(error);
                }
            }
        }
        for status in list(&value["statuses"]) {
            if let Err(error) = note_status(state, status).await {
                ingested.failed.get_or_insert(error);
            }
        }
    }
    ingested
}

/// [`ingest`] and the downloads it left, all awaited.
pub async fn handle_payload(
    state: &AppState,
    payload: &Value,
    now: OffsetDateTime,
) -> anyhow::Result<()> {
    let ingested = ingest(state, payload, now).await;
    fetch_images(state, ingested.images).await;
    ingested.failed.map_or(Ok(()), Err)
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

enum Content {
    Text(String),
    Image { media_id: String, caption: String },
    Other,
}

struct Incoming {
    id: String,
    /// Digits only, with the country code.
    from: String,
    content: Content,
    /// When it was sent, by Meta's clock, which opens the 24 hour window.
    sent: OffsetDateTime,
}

fn cut(text: &str, chars: usize) -> String {
    text.chars().take(chars).collect()
}

impl Incoming {
    /// `None` for what nobody has to see or answer: reactions, notes of the
    /// system, and shapes that are not a message.
    fn read(message: &Value, now: OffsetDateTime) -> Option<Incoming> {
        let field = |value: &Value| value.as_str().filter(|s| !s.is_empty()).map(str::to_owned);
        let id = field(&message["id"])?;
        let from = field(&message["from"]).filter(|from| {
            (8..=15).contains(&from.len()) && from.bytes().all(|b| b.is_ascii_digit())
        })?;
        let content = match message["type"].as_str()? {
            "text" => message["text"]["body"]
                .as_str()
                .map_or(Content::Other, |body| {
                    Content::Text(cut(body, MAX_TEXT_CHARS))
                }),
            "image" => field(&message["image"]["id"]).map_or(Content::Other, |media_id| {
                let caption = message["image"]["caption"].as_str().unwrap_or_default();
                Content::Image {
                    media_id,
                    caption: cut(caption, MAX_TEXT_CHARS),
                }
            }),
            "reaction" | "system" => return None,
            _ => Content::Other,
        };
        // Never later than now; now if it is missing or nonsense.
        let sent = message["timestamp"]
            .as_str()
            .and_then(|text| text.parse::<u64>().ok())
            .and_then(|seconds| i64::try_from(seconds).ok())
            .and_then(|seconds| OffsetDateTime::from_unix_timestamp(seconds).ok())
            .map_or(now, |sent| sent.min(now));
        Some(Incoming {
            id,
            from,
            content,
            sent,
        })
    }
}

enum Command {
    Daftar(String),
    Berhenti,
    Spp,
    Hafalan,
    Other,
}

impl Command {
    fn parse(text: &str) -> Command {
        let mut words = text.split_whitespace();
        let first = words.next().unwrap_or_default().to_uppercase();
        let rest = words.collect::<Vec<_>>().join(" ");
        match (first.as_str(), rest.is_empty()) {
            ("DAFTAR", _) => Command::Daftar(rest),
            ("BERHENTI", true) => Command::Berhenti,
            ("SPP" | "TAGIHAN", true) => Command::Spp,
            ("HAFALAN", true) => Command::Hafalan,
            _ => Command::Other,
        }
    }
}

/// Queues an answer to whoever wrote; `stranger` if the number was not that of a
/// registered guardian.
async fn reply(
    conn: &mut SqliteConnection,
    guardian_id: Option<i64>,
    to: &str,
    body: &str,
    stranger: bool,
) -> anyhow::Result<()> {
    let new = NewMessage {
        kind: MsgKind::Balasan,
        guardian_id,
        to_number: to.to_owned(),
        body: cut(body, MAX_TEXT_CHARS),
        ..NewMessage::default()
    };
    let id = outbox::enqueue_in(&mut *conn, new).await?;
    if stranger {
        sqlx::query("UPDATE wa_outbox SET to_stranger = 1 WHERE id = ?")
            .bind(id)
            .execute(conn)
            .await?;
    }
    Ok(())
}

/// The santri of a guardian, by name; with `active_only`, only those still at
/// the pondok.
pub(crate) async fn children(
    conn: &mut SqliteConnection,
    guardian_id: i64,
    active_only: bool,
) -> anyhow::Result<Vec<(i64, String)>> {
    Ok(sqlx::query_as(
        "SELECT s.id, s.full_name FROM santri_guardians sg JOIN santri s ON s.id = sg.santri_id \
         WHERE sg.guardian_id = ?1 AND (NOT ?2 OR s.status = 'aktif') \
         ORDER BY s.full_name COLLATE NOCASE, s.id",
    )
    .bind(guardian_id)
    .bind(active_only)
    .fetch_all(conn)
    .await?)
}

/// Whether a number that is not a registered guardian's has had all the replies
/// it gets for now. Only replies made while it was not one count.
pub(crate) async fn answered_enough(
    conn: &mut SqliteConnection,
    number: &str,
    now: OffsetDateTime,
) -> anyhow::Result<bool> {
    // Replies made while the PC clock was ahead are left out. Those to earlier
    // messages of the same payload are dated after `now`, but not in the future.
    let latest = OffsetDateTime::now_utc().max(now);
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM wa_outbox \
         WHERE to_stranger = 1 AND to_number = ? AND created_at > ? AND created_at <= ?",
    )
    .bind(number)
    .bind(db::timestamp(now - Duration::hours(24))?)
    .bind(db::timestamp(latest)?)
    .fetch_one(conn)
    .await?;
    Ok(count >= MAX_STRANGER_REPLIES)
}

/// Stores one message and answers it, in one transaction. A message seen before
/// does nothing.
async fn store(
    state: &AppState,
    message: Incoming,
    now: OffsetDateTime,
) -> anyhow::Result<Option<PendingImage>> {
    // Meta's numbers are international without the plus. With it, a foreign
    // number starting with 8 is not taken for an Indonesian one.
    let indonesian = wali::phone::normalize(&format!("+{}", message.from)).ok();
    let number = indonesian.as_deref().unwrap_or(&message.from);
    let (kind, body, media_id) = match &message.content {
        Content::Text(text) => ("teks", Some(text.as_str()), None),
        Content::Image { media_id, caption } => (
            "gambar",
            Some(caption.as_str()).filter(|caption| !caption.is_empty()),
            Some(media_id.as_str()),
        ),
        Content::Other => ("lain", None, None),
    };

    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    let guardian: Option<(i64, String)> =
        sqlx::query_as("SELECT id, wa_status FROM guardians WHERE wa_number = ?")
            .bind(number)
            .fetch_optional(&mut *tx)
            .await?;
    let guardian_id = guardian.as_ref().map(|(id, _)| *id);
    let registered = guardian
        .filter(|(_, status)| status == "terdaftar")
        .map(|(id, _)| id);
    let inbox_id: Option<i64> = sqlx::query_scalar(
        "INSERT INTO wa_inbox(wa_message_id, from_number, guardian_id, kind, body, media_id, \
         received_at) VALUES (?, ?, ?, ?, ?, ?, ?) \
         ON CONFLICT(wa_message_id) DO NOTHING RETURNING id",
    )
    .bind(&message.id)
    .bind(number)
    .bind(guardian_id)
    .bind(kind)
    .bind(body)
    .bind(media_id)
    .bind(db::timestamp(message.sent)?)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(inbox_id) = inbox_id else {
        return Ok(None);
    };

    let mut command = match &message.content {
        Content::Text(text) => Command::parse(text),
        _ => Command::Other,
    };
    // Someone who only asked to register takes that back. It is done even when
    // the number gets no more replies.
    let withdrawn = registered.is_none()
        && matches!(command, Command::Berhenti)
        && registration::withdraw_in(&mut tx, number, now).await?;
    if registered.is_none() && answered_enough(&mut tx, number, now).await? {
        tx.commit().await?;
        return Ok(None);
    }
    // A registered guardian who writes a sentence that happens to start with
    // "daftar" is asking something.
    if let Command::Daftar(nis) = &command
        && registered.is_some()
        && nis.contains(' ')
        && registration::santri_in(&mut tx, nis).await?.is_none()
    {
        command = Command::Other;
    }
    let mut image = None;
    let answer = if indonesian.is_none() {
        Some(FOREIGN.to_owned())
    } else if let Command::Daftar(nis) = &command {
        Some(registration::request_in(&mut tx, number, registered, nis, now).await?)
    } else if let Some(guardian_id) = registered {
        match command {
            Command::Berhenti => {
                Some(registration::stop_in(&mut tx, guardian_id, number, now).await?)
            }
            Command::Spp => Some(spp(&mut tx, guardian_id).await?),
            Command::Hafalan => Some(hafalan(&mut tx, guardian_id, now).await?),
            _ => {
                // Flagged before anything is downloaded, so that a photo is
                // not lost if the program stops in between.
                sqlx::query("UPDATE wa_inbox SET needs_admin = 1 WHERE id = ?")
                    .bind(inbox_id)
                    .execute(&mut *tx)
                    .await?;
                if let Some(media_id) = media_id {
                    let santri_id = match children(&mut tx, guardian_id, false).await?.as_slice() {
                        [(id, _)] => Some(*id),
                        _ => None,
                    };
                    image = Some(PendingImage {
                        inbox_id,
                        media_id: media_id.to_owned(),
                        number: number.to_owned(),
                        guardian_id,
                        santri_id,
                    });
                    None
                } else {
                    Some(format!("{FORWARDED}\n{COMMANDS}"))
                }
            }
        }
    } else if withdrawn {
        Some(registration::STOPPED.to_owned())
    } else {
        Some(UNREGISTERED.to_owned())
    };
    if let Some(answer) = answer {
        reply(&mut tx, guardian_id, number, &answer, registered.is_none()).await?;
    }
    tx.commit().await?;
    Ok(image)
}

/// The answer to `SPP`: the open bills of each child, then where to pay.
async fn spp(conn: &mut SqliteConnection, guardian_id: i64) -> anyhow::Result<String> {
    // For each bill, its line and the name of the child it is the first of.
    let mut lines: Vec<(Option<String>, String)> = Vec::new();
    for (santri_id, name) in children(conn, guardian_id, false).await? {
        let open = bills::open_for_santri_in(conn, santri_id).await?;
        for (index, bill) in open.iter().enumerate() {
            let line = format!(
                "- {}: transfer {} (kode {})",
                bill.title,
                money::format_rupiah(bill.transfer_amount()),
                bill.code_label()
            );
            lines.push(((index == 0).then(|| format!("{name}:")), line));
        }
    }
    if lines.is_empty() {
        return Ok(NO_BILLS.to_owned());
    }
    let account = notify::account_in(conn).await?;
    Ok(join_bills(&lines, &account))
}

/// The bills and the account. When they do not all fit in one message, as many
/// bills as do and how many are left out.
fn join_bills(lines: &[(Option<String>, String)], account: &str) -> String {
    let text = |shown: usize| {
        let mut out = String::new();
        for (name, line) in &lines[..shown] {
            if let Some(name) = name {
                out.push_str(name);
                out.push('\n');
            }
            out.push_str(line);
            out.push('\n');
        }
        if shown < lines.len() {
            out.push_str(&format!("dan {} tagihan lain\n", lines.len() - shown));
        }
        out.push_str(account);
        out
    };
    let fits = |shown: &usize| text(*shown).chars().count() <= MAX_TEXT_CHARS;
    let shown = (0..=lines.len()).rev().find(fits).unwrap_or(0);
    text(shown)
}

/// The answer to `HAFALAN`: one line for each child.
async fn hafalan(
    conn: &mut SqliteConnection,
    guardian_id: i64,
    now: OffsetDateTime,
) -> anyhow::Result<String> {
    let today = clock::local_date_of(now, app_settings::zone_in(conn).await?);
    let from = today - Duration::days(HAFALAN_DAYS - 1);
    let mut lines = Vec::new();
    for (santri_id, name) in children(conn, guardian_id, true).await? {
        let summary = rekap::summary_since_in(conn, santri_id, from).await?;
        lines.push(format!(
            "{name}: {} setoran, {} ayat disetor dalam 4 minggu terakhir. Total hafalan {}.",
            summary.setoran,
            money::format_number(summary.new_ayat.into()),
            summary.total.label()
        ));
    }
    Ok(if lines.is_empty() {
        NO_ACTIVE_CHILD.to_owned()
    } else {
        lines.join("\n")
    })
}

/// A report that a message could not be delivered marks it failed. One marked
/// by hand stays; other reports are ignored.
async fn note_status(state: &AppState, status: &Value) -> anyhow::Result<()> {
    let Some(id) = status["id"].as_str().filter(|id| !id.is_empty()) else {
        return Ok(());
    };
    if status["status"].as_str() != Some("failed") {
        return Ok(());
    }
    let error = status["errors"][0]["title"]
        .as_str()
        .unwrap_or(FAILED_AT_META);
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    let found = sqlx::query(
        "UPDATE wa_outbox SET status = 'gagal', last_error = ? \
         WHERE wa_message_id = ? AND status = 'terkirim'",
    )
    .bind(cut(error, MAX_ERROR_CHARS))
    .bind(id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if found == 0 {
        say_error!("a WhatsApp delivery failure matched no sent message");
        return Ok(());
    }
    // It can be sent again now, and the account may have changed since.
    notify::account_changed_in(&mut tx).await?;
    tx.commit().await?;
    Ok(())
}

/// Downloads the photos and answers each. A failure is logged, and the message
/// stays in the admin's inbox.
pub async fn fetch_images(state: &AppState, images: Vec<PendingImage>) {
    for image in images {
        if let Err(error) = fetch_image(state, image).await {
            say_error!("failed to handle a WhatsApp photo: {error:?}");
        }
    }
}

/// Stores the photo as a transfer proof; `None` if it cannot be.
async fn store_photo(state: &AppState, image: &PendingImage) -> Option<i64> {
    let bytes = match state.wa.download_media(&image.media_id).await {
        Ok(bytes) => bytes,
        Err(error) => {
            // Meta may name the file in its text; the token is gone already.
            let error = format!("{error:?}").replace(&image.media_id, "••••");
            say_error!("failed to download a WhatsApp photo: {error}");
            return None;
        }
    };
    let stored = transfers::store_proof(
        state,
        None,
        image.santri_id,
        Some(image.guardian_id),
        "wa",
        &bytes,
    )
    .await;
    match stored {
        Ok(id) => Some(id),
        Err(transfers::ProofError::Internal(error)) => {
            say_error!("failed to store a WhatsApp photo: {error:?}");
            None
        }
        Err(_) => None,
    }
}

async fn fetch_image(state: &AppState, image: PendingImage) -> anyhow::Result<()> {
    let proof_id = store_photo(state, &image).await;
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    let answer = match proof_id {
        Some(proof_id) => {
            sqlx::query("UPDATE wa_inbox SET proof_id = ?, needs_admin = 0 WHERE id = ?")
                .bind(proof_id)
                .bind(image.inbox_id)
                .execute(&mut *tx)
                .await?;
            PHOTO_RECEIVED
        }
        None => PHOTO_REFUSED,
    };
    let guardian_id = Some(image.guardian_id);
    reply(&mut tx, guardian_id, &image.number, answer, false).await?;
    tx.commit().await?;
    Ok(())
}

/// The query of Meta's check that the address is ours.
#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Handshake {
    #[serde(rename = "hub.mode")]
    mode: String,
    #[serde(rename = "hub.verify_token")]
    verify_token: String,
    #[serde(rename = "hub.challenge")]
    challenge: String,
}

/// Compares in a time that does not depend on where the two differ.
pub(crate) fn same_token(given: &str, stored: &str) -> bool {
    Sha256::digest(given)
        .iter()
        .zip(Sha256::digest(stored).iter())
        .fold(0, |differences, (a, b)| differences | (a ^ b))
        == 0
}

/// `GET /wa/webhook`: Meta's handshake, or the program's own check of the
/// tunnel, which is answered in both modes.
pub(super) async fn verify(
    State(state): State<AppState>,
    RawQuery(raw): RawQuery,
    Query(query): Query<Handshake>,
) -> Result<Response, AppError> {
    if let Some(answer) = state.tunnel.answer(raw.as_deref()) {
        return Ok(answer);
    }
    if settings::mode(&state.pool).await? != Mode::Api {
        return Err(AppError::NotFound);
    }
    let stored = app_settings::get(&state.pool, settings::VERIFY_KEY)
        .await?
        .unwrap_or_default();
    let ours = !stored.is_empty() && same_token(&query.verify_token, &stored);
    if query.mode != "subscribe" || !ours {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    Ok(query.challenge.into_response())
}

/// Whether `X-Hub-Signature-256` is the HMAC of the body under the app secret.
/// An empty secret signs nothing.
fn signed(secret: &str, headers: &HeaderMap, body: &[u8]) -> bool {
    let Some(hex) = headers
        .get("X-Hub-Signature-256")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("sha256="))
        .filter(|hex| hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
    else {
        return false;
    };
    if secret.is_empty() {
        return false;
    }
    let signature: Vec<u8> = (0..hex.len())
        .step_by(2)
        .filter_map(|at| u8::from_str_radix(&hex[at..at + 2], 16).ok())
        .collect();
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(body);
    mac.verify_slice(&signature).is_ok()
}

/// `POST /wa/webhook`. Meta sends again whatever is not answered with 200, and
/// a message already stored is skipped then.
pub(super) async fn receive(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, AppError> {
    if settings::mode(&state.pool).await? != Mode::Api {
        return Err(AppError::NotFound);
    }
    let secret = app_settings::get(&state.pool, settings::APP_SECRET_KEY)
        .await?
        .unwrap_or_default();
    if !signed(&secret, &headers, &body) {
        return Ok(StatusCode::UNAUTHORIZED);
    }
    // Sending something unreadable again would not help.
    let Ok(payload) = serde_json::from_slice::<Value>(&body) else {
        return Ok(StatusCode::OK);
    };
    // A task of its own, so that a connection that drops cannot stop it
    // between storing a photo's message and downloading the photo. A server
    // that stops waits for it.
    let (stored, result) = oneshot::channel();
    let lifecycle = state.lifecycle.clone();
    lifecycle.spawn(async move {
        // The request may end before this does.
        let _in_use = match &state.demo {
            Some(demo) => Some(demo.in_use().await),
            None => None,
        };
        let ingested = ingest(&state, &payload, OffsetDateTime::now_utc()).await;
        // Nobody may be waiting any more.
        let _ = stored.send(ingested.failed);
        fetch_images(&state, ingested.images).await;
    });
    match result.await.map_err(anyhow::Error::from)? {
        Some(error) => Err(error.into()),
        None => Ok(StatusCode::OK),
    }
}
