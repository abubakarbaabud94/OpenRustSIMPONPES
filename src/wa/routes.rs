//! The pages under `/wa`, for admins, except that the treasurer may send the
//! messages about money by hand; and the webhook, which is for Meta.

use askama::Template;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use serde::Deserialize;
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime};

use super::inbox::{self, InboxError};
use super::notify::{self, Reminder};
use super::outbox::{self, MsgKind, Row, Status};
use super::registration::{self, ApproveChoice, PendingRow, RegError};
use super::require_wa_admin;
use super::settings::{self, Mode, RekapFrequency, SettingsError, SettingsForm};
use super::template::Kind;
use super::webhook;
use crate::app::AppState;
use crate::auth::CurrentUser;
use crate::error::AppError;
use crate::finance::{clock, date_label, require_finance, settings as finance_settings};
use crate::santri::{self, PAGE_SIZE};
use crate::tunnel;
use crate::wali::RELATIONS;

const SETTINGS_PATH: &str = "/wa/pengaturan";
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
}

async fn page(
    state: &AppState,
    user: &CurrentUser,
    fields: &SettingsForm,
    error: Option<&str>,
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
    }
    .render()
    .map_err(anyhow::Error::from)?;
    Ok(Html(html).into_response())
}

async fn settings_page(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Response, AppError> {
    require_wa_admin(&user)?;
    let fields = settings::current(&state.pool).await?;
    page(&state, &user, &fields, None).await
}

async fn save_settings(
    State(state): State<AppState>,
    user: CurrentUser,
    Form(fields): Form<SettingsForm>,
) -> Result<Response, AppError> {
    require_wa_admin(&user)?;
    let error = match settings::save(&state.pool, user.id, fields.clone()).await {
        Ok(()) => return Ok(Redirect::to(SETTINGS_PATH).into_response()),
        Err(SettingsError::Internal(error)) => return Err(error.into()),
        Err(error) => error.message(),
    };
    page(&state, &user, &fields, error).await
}

/// A queued message as the lists show it.
struct Line {
    row: Row,
    name: String,
    date: String,
    snippet: String,
    /// Opens WhatsApp with the text filled in.
    link: String,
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

fn line(row: Row, zone: clock::Zone) -> Line {
    let date = local_date_label(&row.created_at, zone);
    let mut snippet: String = row.body.chars().take(SNIPPET_CHARS).collect();
    if snippet.len() < row.body.len() {
        snippet.push('…');
    }
    Line {
        name: row
            .guardian_name
            .clone()
            .unwrap_or_else(|| "Tanpa nama".to_owned()),
        date,
        snippet,
        link: format!(
            "https://wa.me/{}?text={}",
            percent_encode(&row.to_number),
            percent_encode(&row.body)
        ),
        row,
    }
}

async fn lines(state: &AppState, rows: Vec<Row>) -> Result<Vec<Line>, AppError> {
    let zone = finance_settings::zone(&state.pool).await?;
    Ok(rows.into_iter().map(|row| line(row, zone)).collect())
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
