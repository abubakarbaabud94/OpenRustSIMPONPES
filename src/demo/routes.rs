//! The pages that only the demo has.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use anyhow::Context;
use askama::Template;
use axum::extract::multipart::{Multipart, MultipartError};
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use serde::Deserialize;
use serde_json::Value;
use sqlx::SqlitePool;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::sync::oneshot;

use super::seed::{GUARDIANS, Guardian};
use super::{Demo, photo, reset, sim};
use crate::app::AppState;
use crate::auth::{self, CurrentUser, Role};
use crate::error::AppError;
use crate::finance::bills::{self, Refused};
use crate::finance::clock::{self, Zone};
use crate::finance::transfers::{self, ProofError};
use crate::finance::{date_label, settings as app_settings};
use crate::wa::settings::{self, Mode};
use crate::wa::webhook::{self, MAX_STRANGER_REPLIES, MAX_TEXT_CHARS};
use crate::wa::worker::{self, WINDOW_CLOSED, Waiting};
use crate::wali::phone::{self, PhoneError};
use crate::{santri, wali};

pub(super) const RESET_PATH: &str = "/demo/reset";
/// The largest upload that is read: one photo and the rest of the form.
const MAX_BODY_BYTES: usize = 6 * 1024 * 1024;
/// How many messages of a conversation are shown.
const MAX_MESSAGES: i64 = 50;

const NOT_A_SAMPLE: &str = "Pakai nomor contoh yang diawali 0800. Jangan isi nomor WA sungguhan.";
const WRONG_LENGTH: &str = "Nomor contoh harus 10 sampai 15 angka, misalnya 080012345678.";
const NO_TEXT: &str = "Tulis pesannya dulu.";
const NO_PHOTO: &str = "Pilih foto dulu.";

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/demo", get(about))
        .route(RESET_PATH, post(reset_data))
        .route("/simulator", get(simulator))
        .route("/simulator/percakapan", get(refresh))
        .route("/simulator/teks", post(send_text))
        .route(
            "/simulator/foto",
            post(send_photo).layer(DefaultBodyLimit::max(MAX_BODY_BYTES)),
        )
}

#[derive(Template)]
#[template(path = "demo/index.html")]
struct AboutPage<'a> {
    user: Option<&'a CurrentUser>,
    error: Option<&'a str>,
}

fn page(user: Option<&CurrentUser>, error: Option<&str>) -> Result<Html<String>, AppError> {
    let page = AboutPage { user, error };
    Ok(Html(page.render().map_err(anyhow::Error::from)?))
}

/// Open to everyone: it tells how to log in.
async fn about(user: Result<CurrentUser, Response>) -> Result<Html<String>, AppError> {
    page(user.ok().as_ref(), None)
}

/// Also logs out whoever asked for it.
async fn reset_data(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    // Work of its own, which goes on if the browser gives up.
    let (sender, receiver) = oneshot::channel();
    let lifecycle = state.lifecycle.clone();
    lifecycle.spawn(async move {
        let today = clock::local_today(Zone::Wib);
        // Nobody may be left to hear it.
        let _ = sender.send(reset::reset(&state, today).await);
    });
    let done = receiver.await.context("reset terhenti").flatten();
    let Err(error) = done else {
        return Ok(Redirect::to("/login").into_response());
    };
    if let Some(Refused(message)) = error.downcast_ref() {
        return Ok(page(Some(&user), Some(message))?.into_response());
    }
    say_error!("failed to reset the demo: {error:?}");
    let page = page(
        Some(&user),
        Some("Reset gagal, jadi data tidak berubah. Coba lagi."),
    )?;
    Ok((StatusCode::INTERNAL_SERVER_ERROR, page).into_response())
}

// --- The simulator: the phone of a guardian, who has no account --------------

/// A typed number as it is stored, if nobody can have it.
fn sample_number(typed: &str) -> Result<String, &'static str> {
    match phone::normalize(typed) {
        Ok(number) if is_sample(&number) => Ok(number),
        Err(PhoneError::TooShort | PhoneError::TooLong) => Err(WRONG_LENGTH),
        _ => Err(NOT_A_SAMPLE),
    }
}

/// Whether a stored number is one that nobody can have, which the simulator
/// takes.
pub(crate) fn is_sample(number: &str) -> bool {
    number.starts_with("62800")
}

/// A message on the phone.
#[derive(Hash)]
struct Bubble {
    from_guardian: bool,
    /// The date, on the first message of a day.
    day: Option<String>,
    time: String,
    photo: bool,
    text: String,
}

/// What to do next, or why nothing arrives, with a link to the page for it.
#[derive(Hash)]
struct Hint {
    before: String,
    /// Address and name.
    page: Option<(&'static str, &'static str)>,
    after: &'static str,
}

impl Hint {
    fn text(text: impl Into<String>) -> Self {
        Self {
            before: text.into(),
            page: None,
            after: "",
        }
    }

    fn link(
        before: impl Into<String>,
        page: (&'static str, &'static str),
        after: &'static str,
    ) -> Self {
        Self {
            before: before.into(),
            page: Some(page),
            after,
        }
    }
}

/// What the phone with a number shows.
#[derive(Hash)]
struct Phone {
    number: String,
    /// Only of an example guardian: the page needs no login, and other names may
    /// be those of real people.
    name: Option<String>,
    /// Of the santri to register for.
    nis: String,
    api: bool,
    hints: Vec<Hint>,
    bubbles: Vec<Bubble>,
}

impl Phone {
    async fn read(pool: &SqlitePool, number: String) -> anyhow::Result<Self> {
        let api = settings::mode(pool).await? == Mode::Api;
        let guardian = wali::find_by_wa(pool, &number).await?;
        let example = GUARDIANS.iter().find(|one| one.wa_number == number);
        let nis = match (example, &guardian) {
            (Some(example), Some(guardian)) => first_nis(pool, guardian.id)
                .await?
                .unwrap_or_else(|| example.nis.to_owned()),
            (Some(example), None) => example.nis.to_owned(),
            (None, _) => "12345".to_owned(),
        };
        Ok(Self {
            api,
            hints: hints(pool, &number, guardian.as_ref(), &nis, api).await?,
            name: guardian
                .filter(|_| example.is_some())
                .map(|guardian| guardian.full_name),
            nis,
            bubbles: bubbles(pool, &number).await?,
            number,
        })
    }

    /// Begins with [`Phone::mode`], and changes with anything that is shown.
    fn version(&self) -> String {
        let mut hasher = DefaultHasher::new();
        self.hash(&mut hasher);
        format!("{}-{:016x}", self.mode(), hasher.finish())
    }

    fn mode(&self) -> &'static str {
        if self.api { "api" } else { "manual" }
    }
}

/// The NIS of the santri that the answers to this guardian name first.
async fn first_nis(pool: &SqlitePool, guardian_id: i64) -> anyhow::Result<Option<String>> {
    let children = webhook::children(&mut *pool.acquire().await?, guardian_id, false).await?;
    let Some((santri_id, _)) = children.first() else {
        return Ok(None);
    };
    Ok(santri::find(pool, *santri_id)
        .await?
        .map(|santri| santri.nis))
}

async fn bubbles(pool: &SqlitePool, number: &str) -> anyhow::Result<Vec<Bubble>> {
    // A message taken off the list of those to send by hand has no time of
    // sending. The worker dates a whole run by its beginning, which may be just
    // before the message was made. Within a second, the question comes first.
    let rows: Vec<(String, bool, bool, Option<String>)> = sqlx::query_as(
        "SELECT at, from_guardian, photo, body FROM ( \
         SELECT received_at AS at, 1 AS from_guardian, kind = 'gambar' AS photo, body, id \
         FROM wa_inbox WHERE from_number = ?1 \
         UNION ALL \
         SELECT MAX(sent_at, created_at), 0, 0, body, id FROM wa_outbox \
         WHERE to_number = ?1 AND status IN ('terkirim','manual') AND sent_at IS NOT NULL \
         ) ORDER BY at DESC, from_guardian, id DESC LIMIT ?2",
    )
    .bind(number)
    .bind(MAX_MESSAGES)
    .fetch_all(pool)
    .await?;
    let offset = app_settings::zone(pool).await?.offset();
    let mut latest = None;
    let mut bubbles = Vec::with_capacity(rows.len());
    for (at, from_guardian, photo, body) in rows.into_iter().rev() {
        let at = OffsetDateTime::parse(&at, &Rfc3339)?.to_offset(offset);
        let day = (latest.replace(at.date()) != Some(at.date()))
            .then(|| date_label(&at.date().to_string()));
        bubbles.push(Bubble {
            from_guardian,
            day,
            time: format!("{:02}.{:02}", at.hour(), at.minute()),
            photo,
            text: body.unwrap_or_default(),
        });
    }
    Ok(bubbles)
}

const QUEUE: (&str, &str) = ("/wa/kirim", "Kirim pesan");
const SETTINGS: (&str, &str) = ("/wa/pengaturan", "Pengaturan WhatsApp");

async fn hints(
    pool: &SqlitePool,
    number: &str,
    guardian: Option<&wali::Guardian>,
    nis: &str,
    api: bool,
) -> anyhow::Result<Vec<Hint>> {
    let status = guardian.map(|guardian| guardian.wa_status.as_str());
    // Whose turn it is: the admin's for a request or a message, the treasurer's
    // for a photo. Then what the queue holds for this number.
    let (request, message, proof, waiting, unsent): (bool, bool, bool, bool, bool) =
        sqlx::query_as(
            "SELECT \
             EXISTS(SELECT 1 FROM wa_registrations WHERE from_number = ?1 AND status = 'menunggu'), \
             EXISTS(SELECT 1 FROM wa_inbox \
             WHERE from_number = ?1 AND needs_admin = 1 AND handled_at IS NULL), \
             EXISTS(SELECT 1 FROM wa_inbox i JOIN transfer_proofs p ON p.id = i.proof_id \
             WHERE i.from_number = ?1 AND p.status = 'menunggu'), \
             EXISTS(SELECT 1 FROM wa_outbox WHERE to_number = ?1 AND status = 'menunggu'), \
             EXISTS(SELECT 1 FROM wa_outbox \
             WHERE to_number = ?1 AND status IN ('menunggu','gagal'))",
        )
        .bind(number)
        .fetch_one(pool)
        .await?;
    let mut hints = Vec::new();
    if api {
        hints.extend(trouble(pool, number, status, waiting).await?);
    } else if unsent {
        hints.push(Hint::link(
            "Ada pesan untuk HP ini. Buka ",
            QUEUE,
            ", lalu tekan Sudah dikirim supaya pesannya muncul di sini.",
        ));
    }
    if request {
        let page = ("/wa/pendaftaran", "Pendaftaran WhatsApp");
        hints.push(Hint::link(
            "Buka ",
            page,
            " sebagai admin untuk menyetujui.",
        ));
    }
    if proof {
        let page = ("/keuangan/transfer", "Verifikasi transfer");
        let after = " sebagai bendahara untuk memeriksa foto bukti.";
        hints.push(Hint::link("Buka ", page, after));
    }
    if message {
        let page = ("/wa/masuk", "Kotak masuk");
        let after = " sebagai admin untuk membalas pesan wali.";
        hints.push(Hint::link("Buka ", page, after));
    }
    // Nothing else to do: what a guardian may write.
    if api && hints.is_empty() {
        let register = format!("Kirim DAFTAR {nis} untuk mendaftar");
        hints.push(Hint::text(match status {
            Some("terdaftar") => {
                "Nomor ini sudah terdaftar. Coba kirim SPP, HAFALAN, atau foto bukti transfer."
                    .to_owned()
            }
            Some("berhenti") => format!("Wali ini sudah berhenti menerima pesan. {register} lagi."),
            _ => format!("Nomor ini belum terdaftar. {register}."),
        }));
    }
    Ok(hints)
}

/// Why something the pondok sends in API mode is not on the phone.
async fn trouble(
    pool: &SqlitePool,
    number: &str,
    status: Option<&str>,
    waiting: bool,
) -> anyhow::Result<Option<Hint>> {
    let now = OffsetDateTime::now_utc();
    if waiting {
        let hint = match worker::keeps_waiting(pool, number, now).await? {
            Some(Waiting::Paused) => {
                let why = settings::account_error(pool).await?;
                let why = why.unwrap_or_else(|| "ada masalah pada akun WhatsApp".to_owned());
                let text = "Pesan dikirim sendiri setelah jedanya selesai, paling lama 15 menit.";
                Hint::text(format!("Pengiriman pesan sedang dijeda: {why}. {text}"))
            }
            Some(Waiting::Limit(numbers)) => {
                let text = "jadi pesan dari pondok untuk HP ini menunggu. Pertanyaan wali tetap \
                     dibalas. Admin bisa mengubah batasnya di ";
                let reached = format!("Batas kirim {numbers} nomor dalam 24 jam sudah tercapai");
                Hint::link(format!("{reached}, {text}"), SETTINGS, ".")
            }
            None => Hint::text("Pesan dari pondok sedang dikirim. Tunggu beberapa detik."),
        };
        return Ok(Some(hint));
    }
    let latest: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT status, last_error FROM wa_outbox WHERE to_number = ? ORDER BY id DESC LIMIT 1",
    )
    .bind(number)
    .fetch_optional(pool)
    .await?;
    if let Some((status, error)) = latest
        && status == "gagal"
    {
        let error = error.unwrap_or_default();
        let error = error.trim_end_matches('.');
        let window = if error == WINDOW_CLOSED {
            " Pondok hanya boleh membalas dalam 24 jam setelah pesan terakhir wali. Kirim pesan \
             baru dari HP ini, lalu tekan Coba lagi."
        } else {
            ""
        };
        let failed = format!("Pesan terakhir dari pondok tidak terkirim: {error}.{window}");
        return Ok(Some(Hint::link(
            format!("{failed} Pesannya ada di "),
            QUEUE,
            ".",
        )));
    }
    let conn = &mut *pool.acquire().await?;
    let silent = status != Some("terdaftar") && webhook::answered_enough(conn, number, now).await?;
    Ok(silent.then(|| {
        Hint::text(format!(
            "Nomor yang belum terdaftar hanya dibalas {MAX_STRANGER_REPLIES} kali dalam 24 jam, \
             dan untuk nomor ini sudah habis. Pakai nomor lain."
        ))
    }))
}

/// What was typed, shown again with an error.
#[derive(Default)]
struct Typed<'a> {
    number: &'a str,
    text: &'a str,
    error: Option<&'a str>,
}

#[derive(Template)]
#[template(path = "demo/simulator.html")]
struct SimulatorPage<'a> {
    user: Option<&'a CurrentUser>,
    /// With their names now, if they are still there.
    guardians: &'a [(&'static Guardian, Option<String>)],
    phone: Option<&'a Phone>,
    typed: Typed<'a>,
    /// Tells a second click from another message.
    ticket: String,
    /// Always false, see [`RefreshPart`].
    refreshed: bool,
}

#[derive(Template)]
#[template(path = "demo/percakapan.html")]
struct RefreshPart<'a> {
    phone: &'a Phone,
    /// The hints go along, to be put in their place outside the conversation.
    refreshed: bool,
}

async fn phone_page(
    pool: &SqlitePool,
    user: Option<&CurrentUser>,
    phone: Option<&Phone>,
    typed: Typed<'_>,
) -> Result<Response, AppError> {
    let mut guardians = Vec::with_capacity(GUARDIANS.len());
    for guardian in &GUARDIANS {
        let found = wali::find_by_wa(pool, guardian.wa_number).await?;
        guardians.push((guardian, found.map(|found| found.full_name)));
    }
    let page = SimulatorPage {
        user,
        guardians: &guardians,
        phone,
        typed,
        ticket: format!("{:032x}", rand::random::<u128>()),
        refreshed: false,
    };
    let page = Html(page.render().map_err(anyhow::Error::from)?);
    // The browser must not show a page again whose ticket was used.
    Ok(([(header::CACHE_CONTROL, "no-store")], page).into_response())
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct PhoneQuery {
    nomor: String,
    versi: String,
    /// A message that was being typed when a quick one was sent.
    draf: String,
}

async fn simulator(
    State(state): State<AppState>,
    user: Result<CurrentUser, Response>,
    Query(query): Query<PhoneQuery>,
) -> Result<Response, AppError> {
    let user = user.ok();
    if query.nomor.trim().is_empty() {
        return phone_page(&state.pool, user.as_ref(), None, Typed::default()).await;
    }
    match sample_number(&query.nomor) {
        Ok(number) => {
            let phone = Phone::read(&state.pool, number).await?;
            let typed = Typed {
                text: &query.draf,
                ..Typed::default()
            };
            phone_page(&state.pool, user.as_ref(), Some(&phone), typed).await
        }
        Err(error) => refused_number(&state.pool, user.as_ref(), &query.nomor, error).await,
    }
}

async fn refused_number(
    pool: &SqlitePool,
    user: Option<&CurrentUser>,
    number: &str,
    error: &str,
) -> Result<Response, AppError> {
    let typed = Typed {
        number,
        error: Some(error),
        ..Typed::default()
    };
    phone_page(pool, user, None, typed).await
}

/// What an open page asks for every two seconds: nothing while nothing changed,
/// so that nobody loses their place in the conversation.
async fn refresh(
    State(state): State<AppState>,
    Query(query): Query<PhoneQuery>,
) -> Result<Response, AppError> {
    let number =
        sample_number(&query.nomor).map_err(|error| AppError::BadRequest(error.to_owned()))?;
    let phone = Phone::read(&state.pool, number).await?;
    if query.versi == phone.version() {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    let shown = query.versi.split_once('-').map(|(mode, _)| mode);
    if shown.is_some_and(|shown| shown != phone.mode()) {
        // The rest of the page depends on the mode.
        return Ok(([("HX-Refresh", "true")], ()).into_response());
    }
    let part = RefreshPart {
        phone: &phone,
        refreshed: true,
    };
    let part = Html(part.render().map_err(anyhow::Error::from)?);
    Ok(([(header::CACHE_CONTROL, "no-store")], part).into_response())
}

/// Hands a message to the webhook as Meta would, and shows the phone again.
/// `content` tells the messages of one page apart.
async fn deliver(
    state: &AppState,
    number: &str,
    mut payload: Value,
    ticket: &str,
    content: &[u8],
    draft: &str,
) -> Result<Response, AppError> {
    if ticket.len() == 32 && ticket.bytes().all(|b| b.is_ascii_hexdigit()) {
        let mut hasher = DefaultHasher::new();
        content.hash(&mut hasher);
        let id = format!("wamid.demo-masuk-{ticket}-{:016x}", hasher.finish());
        sim::set_message_id(&mut payload, id);
    }
    // Work of its own, as in the webhook: a browser that gives up must not stop
    // it between storing the message and fetching its photo.
    let (sender, receiver) = oneshot::channel();
    let lifecycle = state.lifecycle.clone();
    let state = state.clone();
    lifecycle.spawn(async move {
        let _in_use = match &state.demo {
            Some(demo) => Some(demo.in_use().await),
            None => None,
        };
        let handled = webhook::handle_payload(&state, &payload, OffsetDateTime::now_utc()).await;
        let _ = sender.send(handled);
    });
    receiver.await.context("pesan terhenti").flatten()?;
    let mut query = vec![("nomor", number)];
    if !draft.trim().is_empty() {
        query.push(("draf", draft));
    }
    let query = serde_urlencoded::to_string(query).map_err(anyhow::Error::from)?;
    Ok(Redirect::to(&format!("/simulator?{query}#hp")).into_response())
}

async fn phone_number_id(pool: &SqlitePool) -> anyhow::Result<String> {
    let id = app_settings::get(pool, settings::PHONE_KEY).await?;
    Ok(id.unwrap_or_default())
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct TextForm {
    nomor: String,
    tiket: String,
    teks: String,
    /// The text of a quick button, sent in place of `teks`, which is kept.
    cepat: String,
}

async fn send_text(
    State(state): State<AppState>,
    user: Result<CurrentUser, Response>,
    Form(form): Form<TextForm>,
) -> Result<Response, AppError> {
    let user = user.ok();
    let number = match sample_number(&form.nomor) {
        Ok(number) => number,
        Err(error) => return refused_number(&state.pool, user.as_ref(), &form.nomor, error).await,
    };
    let typed = form.teks.replace("\r\n", "\n");
    let (text, draft) = match form.cepat.trim() {
        "" => (typed.trim(), ""),
        quick => (quick, typed.as_str()),
    };
    // It comes back in an address, which must not get too long.
    let draft = match draft.char_indices().nth(MAX_TEXT_CHARS) {
        Some((end, _)) => &draft[..end],
        None => draft,
    };
    let too_long = format!("Pesan terlalu panjang (maksimal {MAX_TEXT_CHARS} huruf).");
    let error = match text.chars().count() {
        0 => Some(NO_TEXT),
        1..=MAX_TEXT_CHARS => None,
        _ => Some(too_long.as_str()),
    };
    let manual = settings::mode(&state.pool).await? != Mode::Api;
    if manual || error.is_some() {
        let phone = Phone::read(&state.pool, number).await?;
        let typed = Typed {
            text,
            // In manual mode the page says why.
            error: error.filter(|_| !manual),
            ..Typed::default()
        };
        return phone_page(&state.pool, user.as_ref(), Some(&phone), typed).await;
    }
    let id = phone_number_id(&state.pool).await?;
    let payload = sim::text_payload(&id, &number, text, OffsetDateTime::now_utc());
    deliver(
        &state,
        &number,
        payload,
        &form.tiket,
        text.as_bytes(),
        draft,
    )
    .await
}

#[derive(Default)]
struct PhotoForm {
    number: String,
    ticket: String,
    /// The example photo is wanted, not one of their own.
    example: bool,
    photo: Vec<u8>,
}

impl PhotoForm {
    /// Reads a form into this one, which keeps what came before an error.
    async fn read(&mut self, mut form: Multipart) -> Result<(), MultipartError> {
        while let Some(field) = form.next_field().await? {
            match field.name() {
                Some("nomor") => self.number = field.text().await?,
                Some("tiket") => self.ticket = field.text().await?,
                Some("contoh") => self.example = true,
                // Empty when none was chosen.
                Some("foto") => self.photo = field.bytes().await?.to_vec(),
                _ => {}
            }
        }
        Ok(())
    }
}

async fn send_photo(
    State(state): State<AppState>,
    user: Result<CurrentUser, Response>,
    multipart: Multipart,
) -> Result<Response, AppError> {
    let user = user.ok();
    let mut form = PhotoForm::default();
    let too_large = match form.read(multipart).await {
        Ok(()) => false,
        Err(error) if error.status() == StatusCode::PAYLOAD_TOO_LARGE => true,
        Err(_) => return Err(AppError::BadRequest("Formulir tidak bisa dibaca.".into())),
    };
    let large = ProofError::TooLarge.message();
    let number = match sample_number(&form.number) {
        Ok(number) => number,
        Err(error) => {
            // The number may not have been read when there was too much.
            let error = large.filter(|_| too_large).unwrap_or(error);
            return refused_number(&state.pool, user.as_ref(), &form.number, error).await;
        }
    };
    let error = if too_large {
        large
    } else if form.example {
        None
    } else if form.photo.is_empty() {
        Some(NO_PHOTO)
    } else {
        // WhatsApp sends nothing else as a photo either.
        let checked = transfers::check_photo(&form.photo);
        checked.err().and_then(|error| error.message())
    };
    let manual = settings::mode(&state.pool).await? != Mode::Api;
    if manual || error.is_some() {
        let phone = Phone::read(&state.pool, number).await?;
        let typed = Typed {
            error: error.filter(|_| !manual),
            ..Typed::default()
        };
        return phone_page(&state.pool, user.as_ref(), Some(&phone), typed).await;
    }

    let mut hasher = DefaultHasher::new();
    let photo = if form.example {
        // Its time may change between two clicks.
        example_photo(&state.pool, &number).await?
    } else {
        form.photo.hash(&mut hasher);
        form.photo
    };
    let demo: Arc<Demo> = state.demo.clone().context("bukan mode demo")?;
    let media = demo.sim.put_photo(photo);
    let id = phone_number_id(&state.pool).await?;
    let payload = sim::image_payload(&id, &number, &media, "", OffsetDateTime::now_utc());
    let content = format!("foto-{:016x}", hasher.finish());
    let done = deliver(
        &state,
        &number,
        payload,
        &form.ticket,
        content.as_bytes(),
        "",
    )
    .await;
    // Still there if nobody asked for it, as for a number that is not registered.
    demo.sim.take_photo(&media);
    done
}

/// The slip of a transfer for the first open bill that `SPP` tells this
/// guardian, so that the treasurer finds the bill by its amount.
async fn example_photo(pool: &SqlitePool, number: &str) -> anyhow::Result<Vec<u8>> {
    let guardian = wali::find_by_wa(pool, number).await?;
    let mut amount = None;
    if let Some(guardian) = &guardian {
        let children = webhook::children(&mut *pool.acquire().await?, guardian.id, false).await?;
        for (santri_id, _) in children {
            if let Some(bill) = bills::open_for_santri(pool, santri_id).await?.first() {
                amount = Some(bill.transfer_amount());
                break;
            }
        }
    }
    let name = guardian.map_or("Wali contoh".to_owned(), |guardian| guardian.full_name);
    let now = OffsetDateTime::now_utc().to_offset(app_settings::zone(pool).await?.offset());
    let date = date_label(&now.date().to_string());
    let clock = format!("{:02}:{:02}", now.hour(), now.minute());
    Ok(photo::transfer(&date, &clock, &name, amount))
}
