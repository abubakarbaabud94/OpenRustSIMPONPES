//! The pages under `/wa`, for admins, except that the treasurer may send the
//! messages about money by hand.

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use serde::Deserialize;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::notify::{self, Reminder};
use super::outbox::{self, MsgKind, Row, Status};
use super::require_wa_admin;
use super::settings::{self, Mode, RekapFrequency, SettingsError, SettingsForm};
use super::template::Kind;
use crate::app::AppState;
use crate::auth::CurrentUser;
use crate::error::AppError;
use crate::finance::{clock, date_label, require_finance, settings as finance_settings};
use crate::santri::{self, PAGE_SIZE};

const SETTINGS_PATH: &str = "/wa/pengaturan";
const SEND_PATH: &str = "/wa/kirim";
/// The most characters of a message shown in a list.
const SNIPPET_CHARS: usize = 120;

pub fn router() -> Router<AppState> {
    Router::new()
        .route(SETTINGS_PATH, get(settings_page).post(save_settings))
        .route(SEND_PATH, get(send_page))
        .route("/wa/kirim/ulang-semua", post(try_all_again))
        .route("/wa/kirim/{id}/sudah", post(mark_sent))
        .route("/wa/kirim/{id}/ulang", post(try_again))
        .route("/wa/antrean", get(queue_page))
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
    frequencies: &'a [RekapFrequency],
    messages: Vec<Message<'a>>,
    error: Option<&'a str>,
    /// A token or app secret was typed, and is now gone from the form.
    retype_secrets: bool,
    /// Why the worker stopped sending, if it did.
    account_error: Option<String>,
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
    let html = SettingsPage {
        user: Some(user),
        fields,
        token_mask,
        secret_mask,
        frequencies: &RekapFrequency::ALL,
        messages,
        error,
        // Secrets are typed only into a form that was sent, so they are
        // present here only when that form is being refused.
        retype_secrets: [&fields.token, &fields.app_secret]
            .iter()
            .any(|secret| !secret.trim().is_empty()),
        account_error: settings::account_error(&state.pool).await?,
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

fn line(row: Row, zone: clock::Zone) -> Line {
    let date = OffsetDateTime::parse(&row.created_at, &Rfc3339).map_or_else(
        |_| row.created_at.clone(),
        |time| date_label(&clock::local_date_of(time, zone).to_string()),
    );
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
    account_error: Option<String>,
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
        account_error: settings::account_error(&state.pool).await?,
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
    })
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
    let count = outbox::retry_all(&state.pool, user.id, !user.is_admin()).await?;
    Ok(Redirect::to(&format!("{SEND_PATH}?ulang={count}")).into_response())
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
