//! The pages under `/wa`, for admins, except that the treasurer may send the
//! messages about money by hand; and the webhook, which is for Meta.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use askama::Template;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::header;
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use hmac::{Hmac, KeyInit, Mac};
use serde::Deserialize;
use serde_json::json;
use sha2::Sha256;
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime};
use tokio::sync::watch;

use super::inbox::{self, InboxError};
use super::notify::{self, Reminder};
use super::outbox::{self, MsgKind, Row, Status};
use super::registration::{self, ApproveChoice, PendingRow, RegError};
use super::require_wa_admin;
use super::settings::{self, Mode, RekapFrequency, SettingsError, SettingsForm};
use super::template::Kind;
use super::transport::SendError;
use super::webhook;
use crate::app::AppState;
use crate::audit;
use crate::auth::CurrentUser;
use crate::demo;
use crate::error::AppError;
use crate::finance::{clock, date_label, require_finance, settings as finance_settings};
use crate::santri::{self, PAGE_SIZE};
use crate::server::Lifecycle;
use crate::tunnel;
use crate::wali::RELATIONS;

const SETTINGS_PATH: &str = "/wa/pengaturan";
const REGISTER_PATH: &str = "/wa/pengaturan/daftarkan-nomor";
const SUBSCRIBE_PATH: &str = "/wa/pengaturan/sambungkan-webhook";
/// The most characters of Meta's words about an error that are shown.
const MAX_TITLE_CHARS: usize = 200;
/// How many clicks on those two buttons are remembered.
const KEPT_CLICKS: usize = 64;
const SEND_PATH: &str = "/wa/kirim";
const INBOX_PATH: &str = "/wa/masuk";
const REGISTRATIONS_PATH: &str = "/wa/pendaftaran";
/// The most characters of a message shown in a list.
const SNIPPET_CHARS: usize = 120;
/// Until a photo is this old, it is not yet called lost.
const DOWNLOAD_TIME: Duration = Duration::minutes(5);

pub fn router() -> Router<AppState> {
    Router::new()
        .route(SETTINGS_PATH, get(settings_page).post(save_settings))
        .route(REGISTER_PATH, post(register_number))
        .route(SUBSCRIBE_PATH, post(subscribe_webhook))
        .route(SEND_PATH, get(send_page))
        .route("/wa/kirim/ulang-semua", post(try_all_again))
        .route("/wa/kirim/{id}/sudah", post(mark_sent))
        .route("/wa/kirim/{id}/ulang", post(try_again))
        .route("/wa/antrean", get(queue_page))
        .route(INBOX_PATH, get(inbox_page))
        .route("/wa/masuk/{id}/balas", post(answer))
        .route("/wa/masuk/{id}/selesai", post(close))
        .route(REGISTRATIONS_PATH, get(registrations_page))
        .route("/wa/pendaftaran/{id}/setujui", post(approve))
        .route("/wa/pendaftaran/{id}/tolak", post(reject))
        .route(
            "/wa/webhook",
            get(webhook::verify)
                .post(webhook::receive)
                .layer(DefaultBodyLimit::max(webhook::MAX_BODY_BYTES)),
        )
        .route("/keuangan/santri/{id}/kirim-tagihan", post(remind))
}

/// The fields of one message on the settings page.
struct Message<'a> {
    kind: Kind,
    text: &'a str,
    meta: &'a str,
}

impl Message<'_> {
    /// The placeholders as they are typed, for the hint under the text.
    fn placeholders(&self) -> String {
        let names: Vec<String> = self
            .kind
            .placeholders()
            .iter()
            .map(|name| format!("{{{name}}}"))
            .collect();
        names.join(" ")
    }
}

#[derive(Template)]
#[template(path = "wa/pengaturan.html")]
struct SettingsPage<'a> {
    user: Option<&'a CurrentUser>,
    /// The secrets typed here are never put back on the page.
    fields: &'a SettingsForm,
    token_mask: Option<String>,
    secret_mask: Option<String>,
    /// The full address for Meta, once the public address is saved.
    webhook_url: Option<String>,
    quick_tunnel: bool,
    frequencies: &'a [RekapFrequency],
    messages: Vec<Message<'a>>,
    error: Option<&'a str>,
    /// A token or app secret was typed, and is now gone from the form.
    retype_secrets: bool,
    /// How many messages the API mode would send at once.
    held: i64,
    /// Why the worker stopped sending, if it did.
    account_error: Option<String>,
    /// How many incoming messages are open.
    inbox: u64,
    /// What Meta was just asked to do, and did.
    notice: Option<&'a str>,
    /// The buttons that ask Meta, when the saved settings allow them.
    meta: Option<MetaForms>,
}

/// The forms of the two buttons.
struct MetaForms {
    register: String,
    /// Only with a WABA ID.
    subscribe: Option<String>,
}

/// The buttons for the saved settings: API mode with all it needs.
async fn meta_forms(state: &AppState) -> Result<Option<MetaForms>, AppError> {
    if settings::mode(&state.pool).await? != Mode::Api {
        return Ok(None);
    }
    Ok(settings::api_config(&state.pool)
        .await?
        .map(|config| MetaForms {
            register: state.meta_clicks.ticket(),
            subscribe: (!config.waba_id.is_empty()).then(|| state.meta_clicks.ticket()),
        }))
}

async fn page(
    state: &AppState,
    user: &CurrentUser,
    fields: &SettingsForm,
    error: Option<&str>,
    notice: Option<&str>,
) -> Result<Response, AppError> {
    let (token_mask, secret_mask) = settings::secret_masks(&state.pool).await?;
    let messages = Kind::ALL
        .into_iter()
        .map(|kind| {
            let (text, meta) = fields.message(kind);
            Message { kind, text, meta }
        })
        .collect();
    let address = tunnel::public_url(&state.pool).await?;
    let html = SettingsPage {
        user: Some(user),
        fields,
        token_mask,
        secret_mask,
        webhook_url: address.as_deref().map(tunnel::webhook_url),
        quick_tunnel: address.as_deref().is_some_and(tunnel::is_quick_tunnel),
        frequencies: &RekapFrequency::ALL,
        messages,
        error,
        // Secrets are typed only into a form that was sent, so they are
        // present here only when that form is being refused.
        retype_secrets: [&fields.token, &fields.app_secret]
            .iter()
            .any(|secret| !secret.trim().is_empty()),
        held: settings::held_messages(&state.pool).await?,
        account_error: settings::account_error(&state.pool).await?,
        inbox: inbox::open_count(&state.pool).await?,
        notice,
        meta: meta_forms(state).await?,
    }
    .render()
    .map_err(anyhow::Error::from)?;
    // A page from the browser's memory would hold a used ticket.
    Ok(([(header::CACHE_CONTROL, "no-store")], Html(html)).into_response())
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Confirmed {
    /// What Meta just confirmed.
    hasil: String,
}

async fn settings_page(
    State(state): State<AppState>,
    user: CurrentUser,
    Query(query): Query<Confirmed>,
) -> Result<Response, AppError> {
    require_wa_admin(&user)?;
    let fields = settings::current(&state.pool).await?;
    let notice = [MetaAction::REGISTER, MetaAction::SUBSCRIBE]
        .into_iter()
        .find(|(done, _)| *done == query.hasil)
        .map(|(_, notice)| notice);
    page(&state, &user, &fields, None, notice).await
}

async fn save_settings(
    State(state): State<AppState>,
    user: CurrentUser,
    Form(mut fields): Form<SettingsForm>,
) -> Result<Response, AppError> {
    require_wa_admin(&user)?;
    let error = match settings::save(&state.pool, user.id, fields.clone()).await {
        Ok(()) => return Ok(Redirect::to(SETTINGS_PATH).into_response()),
        Err(SettingsError::Internal(error)) => return Err(error.into()),
        Err(error) => error.message(),
    };
    fields.follow_mode();
    page(&state, &user, &fields, error, None).await
}

/// What a button asks of Meta. No `Debug`: it holds the PIN.
enum MetaAction {
    Register(String),
    Subscribe,
}

impl MetaAction {
    /// The `hasil` of the address after success, and what the page then says:
    /// what Meta answered then, as a reload may come much later.
    const REGISTER: (&str, &str) = (
        "nomor",
        "Saat tombol Daftarkan nomor ditekan, Meta menyatakan pendaftaran nomor berhasil.",
    );
    const SUBSCRIBE: (&str, &str) = (
        "webhook",
        "Saat tombol Sambungkan webhook ditekan, Meta menyatakan aplikasi tersambung ke akun \
         WhatsApp. Alamat webhook dan Verify token tetap diisi di situs Meta.",
    );
}

/// `Err` holds what the page says.
type Outcome = Result<(), String>;

/// Why a ticket gets nothing sent and has no outcome.
enum Unsent {
    /// Not issued by this process, or older than one that was dropped.
    Stale,
    /// Used already, with another PIN.
    OtherPin,
}

/// One click that asked Meta.
struct Asked {
    number: u64,
    pin: [u8; 32],
    outcome: watch::Receiver<Option<Outcome>>,
}

#[derive(Default)]
struct Tickets {
    /// How many were issued; also the number of the next one.
    issued: u64,
    /// Below this, a number that is not in `asked` may have been used.
    floor: u64,
    asked: VecDeque<Asked>,
}

/// The tickets of the two buttons that ask Meta, and the latest clicks with
/// their outcomes. A second request with the same ticket and PIN, from a double
/// click or a reload, waits for the first one's outcome: Meta is not asked
/// again. No `Debug`: it holds the key of the PIN hashes.
pub struct MetaClicks {
    /// Tells the tickets of this process from those of an earlier one.
    prefix: String,
    key: [u8; 32],
    tickets: Mutex<Tickets>,
}

impl Default for MetaClicks {
    fn default() -> Self {
        Self {
            prefix: format!("{:016x}", rand::random::<u64>()),
            key: rand::random(),
            tickets: Mutex::default(),
        }
    }
}

impl MetaClicks {
    fn tickets(&self) -> std::sync::MutexGuard<'_, Tickets> {
        self.tickets.lock().expect("no panic while locked")
    }

    /// A new ticket, which tells one click from the next.
    fn ticket(&self) -> String {
        let mut tickets = self.tickets();
        let number = tickets.issued;
        tickets.issued += 1;
        format!("{}{number:016x}", self.prefix)
    }

    /// The outcome of the click with `ticket` and `pin`; `ask` runs only for
    /// the first request that has them, and runs to its end also when that one
    /// is given up.
    fn once(
        &self,
        lifecycle: &Lifecycle,
        ticket: &str,
        pin: &str,
        ask: impl Future<Output = Outcome> + Send + 'static,
    ) -> Result<watch::Receiver<Option<Outcome>>, Unsent> {
        let number = ticket
            .strip_prefix(&self.prefix)
            .and_then(|number| u64::from_str_radix(number, 16).ok())
            .ok_or(Unsent::Stale)?;
        let mut mac =
            Hmac::<Sha256>::new_from_slice(&self.key).expect("HMAC takes a key of any length");
        mac.update(pin.as_bytes());
        let pin: [u8; 32] = mac.finalize().into_bytes().into();

        let mut tickets = self.tickets();
        if let Some(asked) = tickets.asked.iter().find(|asked| asked.number == number) {
            return if asked.pin == pin {
                Ok(asked.outcome.clone())
            } else {
                Err(Unsent::OtherPin)
            };
        }
        if number < tickets.floor || number >= tickets.issued {
            return Err(Unsent::Stale);
        }
        let (sender, outcome) = watch::channel(None);
        if tickets.asked.len() >= KEPT_CLICKS
            && let Some(dropped) = tickets.asked.pop_front()
        {
            tickets.floor = tickets.floor.max(dropped.number + 1);
        }
        tickets.asked.push_back(Asked {
            number,
            pin,
            outcome: outcome.clone(),
        });
        // A stop waits for it: Meta may count the attempt.
        lifecycle.spawn(async move {
            // Nobody may be left to hear it.
            let _ = sender.send(Some(ask.await));
        });
        Ok(outcome)
    }
}

/// Meta's code in an error text, where it stands as `(#190)`.
fn meta_code(text: &str) -> Option<i64> {
    text.split_once("(#")?.1.split_once(')')?.0.parse().ok()
}

/// `text`, shortened to what the page shows of Meta's words.
fn cut(text: &str) -> String {
    let mut shown: String = text.chars().take(MAX_TITLE_CHARS).collect();
    if shown.len() < text.len() {
        shown.push('…');
    }
    shown
}

/// What the page says about a failure, and Meta's code if Meta refused; `None`
/// if whether it was done is not known.
fn explain(action: &MetaAction, error: &SendError) -> (String, Option<Option<i64>>) {
    let (SendError::Retry(text) | SendError::Fatal(text) | SendError::Account(text)) = error;
    let code = meta_code(text);
    // For too many guesses the second line says how long to wait.
    let (message, details) = match text.split_once('\n') {
        Some((message, details)) if matches!(code, Some(133008 | 133009)) => {
            (message, Some(details))
        }
        _ => (text.as_str(), None),
    };
    let mut title = cut(message);
    if let Some(details) = details {
        title.push_str(&format!(". Keterangan: {}", cut(details)));
    }
    let register = matches!(action, MetaAction::Register(_));
    let known = match code {
        Some(133005) => Some(
            "PIN salah. Nomor ini sudah punya verifikasi dua langkah dengan PIN lain. Isi PIN \
             lama, jangan menebak: tiap percobaan dihitung.",
        ),
        Some(133016) => Some(
            "Batas Meta tercapai: 10 percobaan dalam 72 jam sudah habis untuk nomor ini. \
             Tunggu 72 jam sebelum mencoba lagi.",
        ),
        Some(133008) => Some(
            "Terlalu banyak PIN salah untuk nomor ini. Tunggu selama yang disebut Meta sebelum \
             mencoba lagi.",
        ),
        Some(133009) => Some("PIN dicoba terlalu cepat. Tunggu dulu sebelum mencoba lagi."),
        Some(133006) => Some(
            "Nomor belum diverifikasi. Verifikasi dulu di situs Meta (SMS atau telepon), lalu \
             coba lagi.",
        ),
        Some(133015) => Some(
            "Nomor ini baru saja dihapus dan penghapusannya belum selesai. Tunggu 5 menit, lalu \
             coba lagi.",
        ),
        Some(190) => Some(
            "Token akses sudah kedaluwarsa atau tidak sah. Buat token baru di Meta, simpan di \
             halaman ini, lalu coba lagi.",
        ),
        Some(10 | 200..=299) if register => Some(
            "Token tidak punya izin untuk ini. Periksa izin whatsapp_business_management dan \
             whatsapp_business_messaging pada token.",
        ),
        // Meta's pages name no permission for the subscription.
        Some(10 | 200..=299) => Some("Token tidak punya izin untuk ini. Periksa izin pada token."),
        Some(100) if register => {
            Some("Meta menolak isian permintaan. Periksa Phone Number ID di pengaturan.")
        }
        Some(100) => Some(
            "Meta menolak isian permintaan. Salah satu kemungkinan: WABA ID keliru. Periksa di \
             pengaturan.",
        ),
        Some(4 | 80007 | 130429) => {
            Some("Meta sedang membatasi permintaan. Tunggu beberapa saat sebelum mencoba lagi.")
        }
        // No answer, trouble at Meta, or an answer that does not say.
        _ if matches!(error, SendError::Retry(_)) => None,
        _ => Some("Meta menolak permintaan."),
    };
    match known {
        Some(said) => (format!("{said} Jawaban Meta: {title}"), Some(code)),
        None => {
            let check = if register {
                "Jangan langsung mencoba lagi: periksa dulu status nomor di WhatsApp Manager. \
                 Tiap percobaan dihitung dalam batas 10 kali per 72 jam."
            } else {
                "Periksa dulu: kirim pesan dari HP ke nomor pondok, lalu lihat Kotak masuk."
            };
            (format!("Hasil tidak diketahui: {title}. {check}"), None)
        }
    }
}

/// Asks Meta and records the outcome, without the PIN and without Meta's words.
async fn ask_meta(state: AppState, actor: i64, action: MetaAction) -> Outcome {
    let (name, result) = match &action {
        MetaAction::Register(pin) => ("register", state.wa.register(pin).await),
        MetaAction::Subscribe => ("subscribe", state.wa.subscribe().await),
    };
    let (outcome, detail) = match result {
        Ok(()) => (Ok(()), json!({ "hasil": "berhasil" })),
        Err(error) => {
            let (said, refused) = explain(&action, &error);
            let detail = match refused {
                Some(code) => json!({ "hasil": "ditolak", "kode": code }),
                None => json!({ "hasil": "tidak_diketahui" }),
            };
            (Err(said), detail)
        }
    };
    // Meta has been asked: a log that cannot be written must not hide that.
    if let Err(error) = audit::log(&state.pool, Some(actor), name, "wa_meta", None, detail).await {
        say_error!("failed to record the request to Meta: {error:#}");
    }
    outcome
}

/// The settings page with `error`.
async fn refused(state: &AppState, user: &CurrentUser, error: &str) -> Result<Response, AppError> {
    let fields = settings::current(&state.pool).await?;
    page(state, user, &fields, Some(error), None).await
}

/// Runs a click on one of the two buttons: redirects after success, so that a
/// reload asks for nothing.
async fn click(
    state: AppState,
    user: CurrentUser,
    ticket: &str,
    action: MetaAction,
) -> Result<Response, AppError> {
    let ((done, _), pin) = match &action {
        MetaAction::Register(pin) => (MetaAction::REGISTER, pin.clone()),
        MetaAction::Subscribe => (MetaAction::SUBSCRIBE, String::new()),
    };
    let clicks = Arc::clone(&state.meta_clicks);
    let asked = clicks.once(
        &state.lifecycle,
        ticket,
        &pin,
        ask_meta(state.clone(), user.id, action),
    );
    let mut outcome = match asked {
        Ok(outcome) => outcome,
        Err(unsent) => {
            let error = match unsent {
                Unsent::Stale => {
                    "Halaman ini sudah lama. Belum dikirim ke Meta. Ulangi dari formulir di bawah."
                }
                Unsent::OtherPin => {
                    "Belum dikirim ke Meta. Formulir ini sudah dipakai untuk PIN lain. Isi PIN \
                     di bawah, lalu tekan tombolnya lagi."
                }
            };
            return refused(&state, &user, error).await;
        }
    };
    let outcome = outcome
        .wait_for(Option::is_some)
        .await
        .map_err(anyhow::Error::from)?
        .clone();
    match outcome {
        Some(Err(error)) => refused(&state, &user, &error).await,
        _ => {
            let to = Redirect::to(&format!("{SETTINGS_PATH}?hasil={done}"));
            Ok(([(header::CACHE_CONTROL, "no-store")], to).into_response())
        }
    }
}

/// No `Debug`: it holds the PIN.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Click {
    tiket: String,
    pin: String,
}

const NOT_AVAILABLE: &str = "Belum dikirim ke Meta. Tombol ini hanya untuk mode API yang sudah \
     disimpan, lengkap dengan token dan ID.";

async fn register_number(
    State(state): State<AppState>,
    user: CurrentUser,
    Form(form): Form<Click>,
) -> Result<Response, AppError> {
    require_wa_admin(&user)?;
    if state.demo.is_some() {
        return refused(&state, &user, demo::UNAVAILABLE).await;
    }
    if meta_forms(&state).await?.is_none() {
        return refused(&state, &user, NOT_AVAILABLE).await;
    }
    let pin = form.pin.trim();
    if pin.len() != 6 || !pin.bytes().all(|b| b.is_ascii_digit()) {
        let error = "Belum dikirim ke Meta. PIN harus tepat 6 angka.";
        return refused(&state, &user, error).await;
    }
    let action = MetaAction::Register(pin.to_owned());
    click(state, user, &form.tiket, action).await
}

async fn subscribe_webhook(
    State(state): State<AppState>,
    user: CurrentUser,
    Form(form): Form<Click>,
) -> Result<Response, AppError> {
    require_wa_admin(&user)?;
    if state.demo.is_some() {
        return refused(&state, &user, demo::UNAVAILABLE).await;
    }
    if meta_forms(&state)
        .await?
        .and_then(|forms| forms.subscribe)
        .is_none()
    {
        return refused(&state, &user, NOT_AVAILABLE).await;
    }
    click(state, user, &form.tiket, MetaAction::Subscribe).await
}

/// A queued message as the lists show it.
struct Line {
    row: Row,
    name: String,
    date: String,
    snippet: String,
    /// Opens WhatsApp with the text filled in, or the simulator of the demo,
    /// which only takes numbers that nobody can have.
    link: Option<String>,
}

/// Every byte but the unreserved ones written as `%XX`; a space is not `+`,
/// which WhatsApp would show as it is.
fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The date on which a stored time falls in the pondok's zone.
fn local_date_label(stored: &str, zone: clock::Zone) -> String {
    OffsetDateTime::parse(stored, &Rfc3339).map_or_else(
        |_| stored.to_owned(),
        |time| date_label(&clock::local_date_of(time, zone).to_string()),
    )
}

fn line(row: Row, zone: clock::Zone, demo: bool) -> Line {
    let date = local_date_label(&row.created_at, zone);
    let mut snippet: String = row.body.chars().take(SNIPPET_CHARS).collect();
    if snippet.len() < row.body.len() {
        snippet.push('…');
    }
    let number = percent_encode(&row.to_number);
    let link = if demo {
        demo::routes::is_sample(&row.to_number).then(|| format!("/simulator?nomor={number}"))
    } else {
        let text = percent_encode(&row.body);
        Some(format!("https://wa.me/{number}?text={text}"))
    };
    Line {
        name: row
            .guardian_name
            .clone()
            .unwrap_or_else(|| "Tanpa nama".to_owned()),
        date,
        snippet,
        link,
        row,
    }
}

async fn lines(state: &AppState, rows: Vec<Row>) -> Result<Vec<Line>, AppError> {
    let zone = finance_settings::zone(&state.pool).await?;
    let demo = state.demo.is_some();
    Ok(rows.into_iter().map(|row| line(row, zone, demo)).collect())
}

fn pages(total: u64) -> u64 {
    total.div_ceil(u64::from(PAGE_SIZE)).max(1)
}

/// The page asked for, counted from 1; nonsense means the first.
fn page_number(typed: &str) -> u32 {
    typed.parse().unwrap_or(1).max(1)
}

#[derive(Default, Deserialize)]
struct ListQuery {
    #[serde(default)]
    status: String,
    #[serde(default)]
    page: String,
    /// How many messages "Coba lagi semua" just put back.
    #[serde(default)]
    ulang: String,
    /// How many it left alone.
    #[serde(default)]
    lewat: String,
}

#[derive(Template)]
#[template(path = "wa/kirim.html")]
struct SendPage<'a> {
    user: Option<&'a CurrentUser>,
    admin: bool,
    /// Whether the links lead to the simulator.
    demo: bool,
    /// In API mode only failed messages are listed here, and they can be tried
    /// again.
    api: bool,
    rows: &'a [Line],
    total: u64,
    page: u32,
    pages: u64,
    /// Whether there is a next page.
    more: bool,
    retried: Option<usize>,
    skipped: usize,
    account_error: Option<String>,
    /// How many incoming messages are open; only shown to admins.
    inbox: u64,
}

async fn send_page(
    State(state): State<AppState>,
    user: CurrentUser,
    Query(query): Query<ListQuery>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    let mode = settings::mode(&state.pool).await?;
    let finance_only = !user.is_admin();
    let mut page = page_number(&query.page);
    let (mut rows, total) = outbox::to_send(&state.pool, mode, finance_only, page).await?;
    // The last page may just have been emptied.
    if u64::from(page) > pages(total) {
        page = u32::try_from(pages(total)).map_err(anyhow::Error::from)?;
        rows = outbox::to_send(&state.pool, mode, finance_only, page)
            .await?
            .0;
    }
    let rows = lines(&state, rows).await?;
    render(SendPage {
        user: Some(&user),
        admin: user.is_admin(),
        demo: state.demo.is_some(),
        api: mode == Mode::Api,
        rows: &rows,
        total,
        page,
        pages: pages(total),
        more: u64::from(page) < pages(total),
        retried: query.ulang.parse().ok(),
        skipped: query.lewat.parse().unwrap_or(0),
        account_error: settings::account_error(&state.pool).await?,
        inbox: inbox::open_count(&state.pool).await?,
    })
}

#[derive(Template)]
#[template(path = "wa/antrean.html")]
struct QueuePage<'a> {
    user: Option<&'a CurrentUser>,
    statuses: &'a [Status],
    /// `None` for every status.
    status: Option<Status>,
    rows: &'a [Line],
    total: u64,
    page: u32,
    pages: u64,
    /// Whether there is a next page.
    more: bool,
    account_error: Option<String>,
    inbox: u64,
}

async fn queue_page(
    State(state): State<AppState>,
    user: CurrentUser,
    Query(query): Query<ListQuery>,
) -> Result<Response, AppError> {
    require_wa_admin(&user)?;
    let status = Status::parse(&query.status);
    let page = page_number(&query.page);
    let (rows, total) = outbox::list(&state.pool, status.map(Status::as_str), page).await?;
    let rows = lines(&state, rows).await?;
    render(QueuePage {
        user: Some(&user),
        statuses: &Status::ALL,
        status,
        rows: &rows,
        total,
        page,
        pages: pages(total),
        more: u64::from(page) < pages(total),
        account_error: settings::account_error(&state.pool).await?,
        inbox: inbox::open_count(&state.pool).await?,
    })
}

/// An incoming message as the inbox shows it.
struct Incoming {
    row: inbox::Row,
    name: String,
    date: String,
    /// The guardian no longer wants messages from the pondok.
    stopped: bool,
    /// A photo so new that its download may still be running.
    downloading: bool,
    /// What was typed into its answer box, when the answer was refused.
    typed: String,
}

#[derive(Template)]
#[template(path = "wa/masuk.html")]
struct InboxPage<'a> {
    user: Option<&'a CurrentUser>,
    rows: &'a [Incoming],
    total: u64,
    page: u32,
    pages: u64,
    /// Whether there is a next page.
    more: bool,
    error: Option<&'a str>,
}

/// The inbox; `refused` is an answer that was not accepted: the message, what
/// was typed and why.
async fn inbox_view(
    state: &AppState,
    user: &CurrentUser,
    page: u32,
    refused: Option<(i64, &str, &str)>,
) -> Result<Response, AppError> {
    let mut page = page;
    let (mut rows, total) = inbox::needs_admin(&state.pool, page).await?;
    if u64::from(page) > pages(total) {
        page = u32::try_from(pages(total)).map_err(anyhow::Error::from)?;
        rows = inbox::needs_admin(&state.pool, page).await?.0;
    }
    let zone = finance_settings::zone(&state.pool).await?;
    let rows: Vec<Incoming> = rows
        .into_iter()
        .map(|row| Incoming {
            name: row
                .guardian_name
                .clone()
                .unwrap_or_else(|| "Tanpa nama".to_owned()),
            date: local_date_label(&row.received_at, zone),
            stopped: row.wa_status.as_deref() == Some("berhenti"),
            downloading: OffsetDateTime::parse(&row.received_at, &Rfc3339)
                .is_ok_and(|at| OffsetDateTime::now_utc() - at < DOWNLOAD_TIME),
            typed: refused
                .filter(|(id, ..)| *id == row.id)
                .map_or_else(String::new, |(_, typed, _)| typed.to_owned()),
            row,
        })
        .collect();
    render(InboxPage {
        user: Some(user),
        rows: &rows,
        total,
        page,
        pages: pages(total),
        more: u64::from(page) < pages(total),
        error: refused.map(|(.., error)| error),
    })
}

async fn inbox_page(
    State(state): State<AppState>,
    user: CurrentUser,
    Query(query): Query<ListQuery>,
) -> Result<Response, AppError> {
    require_wa_admin(&user)?;
    inbox_view(&state, &user, page_number(&query.page), None).await
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Answer {
    text: String,
}

fn back_to_inbox(query: &ListQuery) -> Response {
    let page = page_number(&query.page);
    Redirect::to(&format!("{INBOX_PATH}?page={page}")).into_response()
}

async fn answer(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Query(query): Query<ListQuery>,
    Form(form): Form<Answer>,
) -> Result<Response, AppError> {
    require_wa_admin(&user)?;
    match inbox::reply(&state.pool, user.id, id, &form.text).await {
        // Handled already: most likely the button was pressed twice.
        Ok(()) | Err(InboxError::Handled) => Ok(back_to_inbox(&query)),
        Err(InboxError::Internal(error)) => Err(error.into()),
        Err(error) => {
            let message = error.message().ok_or(AppError::NotFound)?;
            let refused = Some((id, form.text.as_str(), message));
            inbox_view(&state, &user, page_number(&query.page), refused).await
        }
    }
}

async fn close(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Query(query): Query<ListQuery>,
) -> Result<Response, AppError> {
    require_wa_admin(&user)?;
    inbox::mark_handled(&state.pool, user.id, id).await?;
    Ok(back_to_inbox(&query))
}

/// A waiting request and the date it came in.
struct Request {
    row: PendingRow,
    date: String,
    /// Why it was just not approved, and the form that was sent.
    failed: Option<(String, Approval)>,
}

impl Request {
    fn error(&self) -> Option<&str> {
        self.failed.as_ref().map(|(error, _)| error.as_str())
    }

    /// What was sent with the form of this guardian, or with that for a new one.
    fn typed(&self, guardian_id: Option<i64>) -> Option<&Approval> {
        let wanted = guardian_id.map(|id| id.to_string()).unwrap_or_default();
        self.failed
            .as_ref()
            .map(|(_, form)| form)
            .filter(|form| form.guardian_id == wanted)
    }

    fn ticked(&self, guardian_id: &i64) -> bool {
        self.typed(Some(*guardian_id))
            .is_some_and(|form| form.is_primary.is_some())
    }

    fn chose(&self, guardian_id: &i64, relation: &str) -> bool {
        self.typed(Some(*guardian_id))
            .is_some_and(|form| form.relation == relation)
    }

    fn new_tried(&self) -> bool {
        self.typed(None).is_some()
    }

    fn new_name(&self) -> &str {
        self.typed(None).map_or("", |form| &form.full_name)
    }

    fn new_relation(&self, relation: &str) -> bool {
        self.typed(None)
            .is_some_and(|form| form.relation == relation)
    }

    fn new_ticked(&self) -> bool {
        self.typed(None)
            .is_some_and(|form| form.is_primary.is_some())
    }
}

#[derive(Template)]
#[template(path = "wa/pendaftaran.html")]
struct RegistrationsPage<'a> {
    user: Option<&'a CurrentUser>,
    requests: &'a [Request],
    relations: &'a [&'a str],
    notice: Option<&'a str>,
    error: Option<&'a str>,
}

async fn registrations_view(
    state: &AppState,
    user: &CurrentUser,
    notice: Option<&str>,
    mut failed: Option<(i64, String, Approval)>,
) -> Result<Response, AppError> {
    let zone = finance_settings::zone(&state.pool).await?;
    let requests: Vec<Request> = registration::pending(&state.pool)
        .await?
        .into_iter()
        .map(|row| Request {
            date: local_date_label(&row.created_at, zone),
            failed: failed
                .take_if(|(id, ..)| *id == row.id)
                .map(|(_, error, form)| (error, form)),
            row,
        })
        .collect();
    render(RegistrationsPage {
        user: Some(user),
        requests: &requests,
        relations: &RELATIONS,
        notice,
        // Its request is no longer on the page.
        error: failed.as_ref().map(|(_, error, _)| error.as_str()),
    })
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Decided {
    /// What was just done.
    hasil: String,
}

async fn registrations_page(
    State(state): State<AppState>,
    user: CurrentUser,
    Query(query): Query<Decided>,
) -> Result<Response, AppError> {
    require_wa_admin(&user)?;
    let notice = match query.hasil.as_str() {
        "disetujui" => Some("Pendaftaran disetujui"),
        "ditolak" => Some("Pendaftaran ditolak"),
        _ => None,
    };
    registrations_view(&state, &user, notice, None).await
}

/// The forms that approve a request.
#[derive(Clone, Default, Deserialize)]
#[serde(default)]
struct Approval {
    /// Set by the forms for a guardian who is recorded already.
    guardian_id: String,
    /// The number of that guardian as the page showed it.
    nomor_tampil: String,
    full_name: String,
    relation: String,
    /// The checkbox is only sent when ticked.
    is_primary: Option<String>,
}

impl Approval {
    fn choice(self) -> Result<ApproveChoice, RegError> {
        let primary = self.is_primary.is_some();
        if self.guardian_id.is_empty() {
            return Ok(ApproveChoice::New {
                full_name: self.full_name,
                relation: self.relation,
                primary,
            });
        }
        Ok(ApproveChoice::Existing {
            guardian_id: self
                .guardian_id
                .parse()
                .map_err(|_| RegError::UnknownGuardian)?,
            shown_number: Some(self.nomor_tampil).filter(|number| !number.is_empty()),
            relation: Some(self.relation).filter(|relation| !relation.is_empty()),
            primary,
        })
    }
}

/// Back to the list after a decision, or the list with why there was none.
async fn decided(
    state: &AppState,
    user: &CurrentUser,
    id: i64,
    form: Approval,
    result: Result<(), RegError>,
    done: &str,
) -> Result<Response, AppError> {
    match result {
        Ok(()) => {
            let url = format!("{REGISTRATIONS_PATH}?hasil={done}");
            Ok(Redirect::to(&url).into_response())
        }
        Err(RegError::Internal(error)) => Err(error.into()),
        Err(error) => {
            let message = error.message().ok_or(AppError::NotFound)?;
            registrations_view(state, user, None, Some((id, message, form))).await
        }
    }
}

async fn approve(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Form(form): Form<Approval>,
) -> Result<Response, AppError> {
    require_wa_admin(&user)?;
    let result = match form.clone().choice() {
        Ok(choice) => registration::approve(&state.pool, user.id, id, choice).await,
        Err(error) => Err(error),
    };
    decided(&state, &user, id, form, result, "disetujui").await
}

async fn reject(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    require_wa_admin(&user)?;
    let result = registration::reject(&state.pool, user.id, id).await;
    let form = Approval::default();
    decided(&state, &user, id, form, result, "ditolak").await
}

fn render(page: impl Template) -> Result<Response, AppError> {
    let html = page.render().map_err(anyhow::Error::from)?;
    Ok(Html(html).into_response())
}

/// Refuses those who may not act on this message.
async fn may_act(state: &AppState, user: &CurrentUser, id: i64) -> Result<(), AppError> {
    require_finance(user)?;
    let kind: MsgKind = outbox::kind_of(&state.pool, id)
        .await?
        .ok_or(AppError::NotFound)?;
    if !kind.is_finance() {
        require_wa_admin(user)?;
    }
    Ok(())
}

/// Back to the page of the list that the button was on.
fn back(query: &ListQuery) -> Response {
    let page = page_number(&query.page);
    Redirect::to(&format!("{SEND_PATH}?page={page}")).into_response()
}

async fn mark_sent(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Query(query): Query<ListQuery>,
) -> Result<Response, AppError> {
    may_act(&state, &user, id).await?;
    outbox::mark_manual(&state.pool, user.id, id).await?;
    Ok(back(&query))
}

async fn try_again(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Query(query): Query<ListQuery>,
) -> Result<Response, AppError> {
    may_act(&state, &user, id).await?;
    outbox::retry(&state.pool, user.id, id).await?;
    Ok(back(&query))
}

async fn try_all_again(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    let retried = outbox::retry_all(&state.pool, user.id, !user.is_admin()).await?;
    let (again, skipped) = (retried.again, retried.skipped);
    Ok(Redirect::to(&format!("{SEND_PATH}?ulang={again}&lewat={skipped}")).into_response())
}

/// The button on the santri's page.
async fn remind(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    santri::find(&state.pool, id)
        .await?
        .ok_or(AppError::NotFound)?;
    let code = match notify::bills_reminder(&state.pool, user.id, id).await? {
        Reminder::Queued => "antre",
        Reminder::NothingToPay => "tanpa-tagihan",
        Reminder::NoRecipient => "tanpa-wali",
    };
    Ok(Redirect::to(&format!("/santri/{id}?tagihan={code}#keuangan")).into_response())
}
