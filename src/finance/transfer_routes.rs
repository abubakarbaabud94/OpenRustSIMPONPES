//! Checking transfer proofs and giving back what was paid too much: the pages
//! under `/keuangan/transfer`, `/keuangan/kelebihan` and `/bukti`, for admins and
//! the treasurer only.

use std::collections::HashMap;
use std::io::ErrorKind;

use anyhow::Context;
use askama::Template;
use axum::extract::multipart::{Multipart, MultipartError};
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use serde::Deserialize;
use time::format_description::well_known::{Iso8601, Rfc3339};
use time::{Date, OffsetDateTime};

use super::bills::{self, Bill};
use super::clock::{self, Zone};
use super::payment_routes::{PaymentLine, date_label, payment_line};
use super::routes::render;
use super::transfers::{self, Acceptance, Leftover, Proof, ProofError, ProofStatus, TransferError};
use super::{money, payments, require_finance, settings};
use crate::app::AppState;
use crate::auth::CurrentUser;
use crate::db;
use crate::error::AppError;
use crate::santri::{self, PAGE_SIZE, Santri, SantriFilter};

const QUEUE_PATH: &str = "/keuangan/transfer";
const REFUNDS_PATH: &str = "/keuangan/kelebihan";

/// Above the limit for a photo, so that a too large one still gets a message.
const MAX_BODY_BYTES: usize = 6 * 1024 * 1024;

const NO_FILE: &str = "Pilih foto bukti transfer";
const UNREADABLE_FORM: &str = "Formulir tidak bisa dibaca.";
const NO_SANTRI: &str = "Santri tidak ditemukan";
const PICK_SANTRI: &str = "Pilih santri dulu";
const PICK_LEFTOVER: &str = "Pilih perlakuan untuk selisih";
const BAD_TRANSFER_DATE: &str = "Tanggal transfer tidak valid";
const BAD_RETURN_DATE: &str = "Tanggal pengembalian tidak valid";

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route(QUEUE_PATH, get(queue))
        .route(
            "/keuangan/transfer/unggah",
            get(upload_page)
                .post(upload)
                .layer(DefaultBodyLimit::max(MAX_BODY_BYTES)),
        )
        .route("/keuangan/transfer/{id}", get(detail))
        .route("/keuangan/transfer/{id}/cocokkan", get(check))
        .route("/keuangan/transfer/{id}/terima", post(accept))
        .route("/keuangan/transfer/{id}/tolak", post(reject))
        .route("/bukti/{id}/foto", get(photo))
        .route(REFUNDS_PATH, get(refunds))
        .route("/keuangan/kelebihan/{id}/dikembalikan", post(mark_returned))
}

/// When a proof was stored, as a date of the pondok.
fn day_of(created_at: &str, zone: Zone) -> String {
    match OffsetDateTime::parse(created_at, &Rfc3339) {
        Ok(time) => date_label(&clock::local_date_of(time, zone).to_string()),
        Err(_) => created_at.to_owned(),
    }
}

/// The number of pages and the neighbours of `page`.
fn pager(page: u32, total: u64) -> (u64, Option<u64>, Option<u64>) {
    let pages = total.div_ceil(u64::from(PAGE_SIZE)).max(1);
    let page = u64::from(page);
    // From beyond the end, go back to the last page.
    let previous = (page > 1).then(|| (page - 1).min(pages));
    let next = (page < pages).then(|| page + 1);
    (pages, previous, next)
}

/// One proof in the queue.
struct QueueRow {
    proof: Proof,
    day: String,
    amount: Option<String>,
}

#[derive(Template)]
#[template(path = "keuangan/transfer_list.html")]
struct QueuePage<'a> {
    user: Option<&'a CurrentUser>,
    status: ProofStatus,
    statuses: &'a [ProofStatus],
    rows: &'a [QueueRow],
    total: u64,
    page: u32,
    pages: u64,
    previous: Option<u64>,
    next: Option<u64>,
}

#[derive(Deserialize)]
struct QueueQuery {
    #[serde(default)]
    status: String,
    #[serde(default)]
    page: String,
}

async fn queue(
    State(state): State<AppState>,
    user: CurrentUser,
    Query(query): Query<QueueQuery>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    let status = ProofStatus::ALL
        .into_iter()
        .find(|status| status.as_str() == query.status)
        .unwrap_or(ProofStatus::Menunggu);
    let page = query.page.parse().unwrap_or(1).max(1);
    let zone = settings::zone(&state.pool).await?;
    let (proofs, total) = transfers::list(&state.pool, status, page).await?;
    let rows: Vec<QueueRow> = proofs
        .into_iter()
        .map(|proof| QueueRow {
            day: day_of(&proof.created_at, zone),
            amount: proof.received_amount.map(money::format_rupiah),
            proof,
        })
        .collect();
    let (pages, previous, next) = pager(page, total);
    render(QueuePage {
        user: Some(&user),
        status,
        statuses: &ProofStatus::ALL,
        rows: &rows,
        total,
        page,
        pages,
        previous,
        next,
    })
}

#[derive(Template)]
#[template(path = "keuangan/transfer_unggah.html", blocks = ["santri"])]
struct UploadPage<'a> {
    user: Option<&'a CurrentUser>,
    q: &'a str,
    /// The santri that `q` finds, to pick one from.
    matches: &'a [Santri],
    total: u64,
    error: Option<&'a str>,
}

/// Every status: someone who has left may still owe.
async fn find_santri(
    state: &AppState,
    user: &CurrentUser,
    q: &str,
) -> Result<(Vec<Santri>, u64), AppError> {
    if q.is_empty() {
        return Ok((Vec::new(), 0));
    }
    let filter = SantriFilter {
        q: Some(q.to_owned()),
        active_first: true,
        ..SantriFilter::default()
    };
    Ok(santri::search(&state.pool, user, &filter).await?)
}

#[derive(Deserialize)]
struct UploadQuery {
    #[serde(default)]
    q: String,
}

async fn upload_page(
    State(state): State<AppState>,
    user: CurrentUser,
    headers: HeaderMap,
    Query(query): Query<UploadQuery>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    let q = query.q.trim();
    let (matches, total) = find_santri(&state, &user, q).await?;
    let view = UploadPage {
        user: Some(&user),
        q,
        matches: &matches,
        total,
        error: None,
    };
    // Only the list of santri is replaced, so that a chosen photo stays chosen.
    let partial =
        headers.contains_key("HX-Request") && !headers.contains_key("HX-History-Restore-Request");
    let mut response = if partial {
        render(view.as_santri())?
    } else {
        render(view)?
    };
    response
        .headers_mut()
        .insert(header::VARY, HeaderValue::from_static("HX-Request"));
    Ok(response)
}

fn upload_form(user: &CurrentUser, error: &str) -> Result<Response, AppError> {
    render(UploadPage {
        user: Some(user),
        q: "",
        matches: &[],
        total: 0,
        error: Some(error),
    })
}

/// The chosen santri, as typed, and the photo, if one was chosen.
async fn read_upload(
    mut multipart: Multipart,
) -> Result<(String, Option<Vec<u8>>), MultipartError> {
    let mut santri_id = String::new();
    let mut photo = None;
    while let Some(field) = multipart.next_field().await? {
        match field.name() {
            Some("santri_id") => santri_id = field.text().await?,
            Some("foto") => {
                // Browsers send an empty, nameless part when no file is chosen.
                let chosen = field.file_name().is_some_and(|name| !name.is_empty());
                let content = field.bytes().await?.to_vec();
                photo = chosen.then_some(content);
            }
            _ => {}
        }
    }
    Ok((santri_id, photo))
}

async fn upload(
    State(state): State<AppState>,
    user: CurrentUser,
    multipart: Multipart,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    let (santri_id, photo) = match read_upload(multipart).await {
        Ok(form) => form,
        Err(error) if error.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            let message = ProofError::TooLarge.message().unwrap_or_default();
            return upload_form(&user, message);
        }
        Err(_) => return Err(AppError::BadRequest(UNREADABLE_FORM.into())),
    };
    let Some(photo) = photo else {
        return upload_form(&user, NO_FILE);
    };
    let santri_id = match santri_id.trim() {
        "" => None,
        typed => {
            let Ok(id) = typed.parse() else {
                return upload_form(&user, NO_SANTRI);
            };
            if santri::find(&state.pool, id).await?.is_none() {
                return upload_form(&user, NO_SANTRI);
            }
            Some(id)
        }
    };
    let stored =
        transfers::store_proof(&state, Some(user.id), santri_id, None, "manual", &photo).await;
    match stored {
        Ok(id) => Ok(proof_page(id)),
        Err(ProofError::Internal(error)) => Err(error.into()),
        Err(error) => upload_form(&user, error.message().unwrap_or_default()),
    }
}

fn proof_page(id: i64) -> Response {
    Redirect::to(&format!("{QUEUE_PATH}/{id}")).into_response()
}

/// What the accept form holds, all text: `nominal`, `q`, `pilih` (the santri
/// chosen by hand), `santri_id`, `alloc_<bill id>`, `leftover` and `paid_on`.
type Fields = HashMap<String, String>;

fn field<'a>(fields: &'a Fields, name: &str) -> &'a str {
    fields
        .get(name)
        .map(|value| value.trim())
        .unwrap_or_default()
}

/// An open bill with its allocation input.
struct AllocationRow {
    bill_id: i64,
    title: String,
    remaining: String,
    value: String,
}

/// A bill that the amount pays exactly.
struct MatchRow {
    santri_id: i64,
    santri_name: String,
    nis: String,
    title: String,
}

/// What the accept form suggests for an amount.
#[derive(Default)]
struct Suggestion {
    /// The amount as read, or why it cannot be read.
    received: Option<Result<String, &'static str>>,
    matches: Vec<MatchRow>,
    /// The santri found by the search.
    found: Vec<Santri>,
    santri: Option<Santri>,
    rows: Vec<AllocationRow>,
    /// The difference of an exact match, filled in.
    difference: Option<String>,
    /// `pembulatan`, `kelebihan` or empty.
    leftover: String,
}

/// The santri of the matches if they all are of one.
fn only_santri(matches: &[Bill]) -> Option<i64> {
    let first = matches.first()?.santri_id;
    matches
        .iter()
        .all(|bill| bill.santri_id == first)
        .then_some(first)
}

/// Works out what to show for the form's fields. With `typed`, the allocations
/// are those of the form; without, they are suggested.
async fn suggest(
    state: &AppState,
    user: &CurrentUser,
    proof: &Proof,
    fields: &Fields,
    typed: bool,
) -> Result<Suggestion, AppError> {
    let mut suggestion = Suggestion::default();
    let mut matches = Vec::new();
    let nominal = field(fields, "nominal");
    if !nominal.is_empty() {
        suggestion.received = Some(match money::parse_rupiah(nominal) {
            Ok(received) => {
                matches = transfers::matches(&state.pool, received).await?;
                Ok(money::format_rupiah(received))
            }
            Err(error) => Err(error),
        });
    }
    suggestion.found = find_santri(state, user, field(fields, "q")).await?.0;

    // Chosen by hand, else told by the amount, else known from the upload.
    let chosen = if typed {
        field(fields, "santri_id").parse().ok()
    } else {
        chosen_santri(fields)
            .parse()
            .ok()
            .or_else(|| only_santri(&matches))
            .or(proof.santri_id)
    };
    if let Some(id) = chosen {
        suggestion.santri = santri::find(&state.pool, id).await?;
    }
    if let Some(santri) = &suggestion.santri {
        let mut own = matches.iter().filter(|bill| bill.santri_id == santri.id);
        let exact = match (own.next(), own.next()) {
            (Some(bill), None) if !typed => Some(bill),
            _ => None,
        };
        if let Some(bill) = exact {
            suggestion.difference = Some(money::format_rupiah(bill.unique_code));
            suggestion.leftover = "pembulatan".to_owned();
        }
        suggestion.rows = bills::open_for_santri(&state.pool, santri.id)
            .await?
            .into_iter()
            .map(|bill| AllocationRow {
                value: if typed {
                    field(fields, &format!("alloc_{}", bill.id)).to_owned()
                } else if exact.is_some_and(|exact| exact.id == bill.id) {
                    money::format_number(bill.remaining())
                } else {
                    String::new()
                },
                bill_id: bill.id,
                remaining: money::format_rupiah(bill.remaining()),
                title: bill.title,
            })
            .collect();
    }
    if typed {
        suggestion.leftover = field(fields, "leftover").to_owned();
    }
    suggestion.matches = matches
        .into_iter()
        .map(|bill| MatchRow {
            santri_id: bill.santri_id,
            santri_name: bill.santri_name,
            nis: bill.nis,
            title: bill.title,
        })
        .collect();
    Ok(suggestion)
}

/// What became of a decided proof.
struct Decision {
    received: Option<String>,
    payments: Vec<PaymentLine>,
    refunds: Vec<String>,
}

#[derive(Template)]
#[template(path = "keuangan/transfer_detail.html")]
struct DetailPage<'a> {
    user: Option<&'a CurrentUser>,
    proof: &'a Proof,
    day: String,
    status: &'static str,
    waiting: bool,
    decision: Decision,
    nominal: &'a str,
    q: &'a str,
    pilih: &'a str,
    paid_on: &'a str,
    today: String,
    reason: &'a str,
    suggestion: Suggestion,
    /// The message of the accept form, and of the reject form.
    error: Option<&'a str>,
}

/// The part of the accept form that htmx replaces.
#[derive(Template)]
#[template(path = "keuangan/transfer_cocok.html")]
struct CheckFragment<'a> {
    proof: &'a Proof,
    q: &'a str,
    paid_on: &'a str,
    today: &'a str,
    suggestion: &'a Suggestion,
}

/// How the detail page is to be shown.
#[derive(Default)]
struct Shown<'a> {
    /// Only the part of the form that depends on the amount, for htmx.
    fragment: bool,
    /// The accept form was sent: keep what was typed.
    typed: bool,
    reason: &'a str,
    error: Option<&'a str>,
}

/// The santri chosen by hand: a choice button (`ganti`) pressed just now wins
/// over the one the page was drawn for (`pilih`).
fn chosen_santri(fields: &Fields) -> &str {
    match field(fields, "ganti") {
        "" => field(fields, "pilih"),
        pressed => pressed,
    }
}

async fn show_detail(
    state: &AppState,
    user: &CurrentUser,
    id: i64,
    fields: &Fields,
    shown: Shown<'_>,
) -> Result<Response, AppError> {
    let proof = transfers::find(&state.pool, id)
        .await?
        .ok_or(AppError::NotFound)?;
    let zone = settings::zone(&state.pool).await?;
    let today = clock::local_today(zone).to_string();
    let status = ProofStatus::ALL
        .into_iter()
        .find(|status| status.as_str() == proof.status)
        .context("status bukti transfer tidak dikenal")?;
    let waiting = status == ProofStatus::Menunggu;
    let suggestion = if waiting {
        suggest(state, user, &proof, fields, shown.typed).await?
    } else {
        Suggestion::default()
    };
    let decision = Decision {
        received: proof.received_amount.map(money::format_rupiah),
        payments: payments::for_proof(&state.pool, id)
            .await?
            .into_iter()
            .map(payment_line)
            .collect(),
        refunds: transfers::refunds_of(&state.pool, id)
            .await?
            .into_iter()
            .map(|refund| {
                let status = if refund.returned {
                    "sudah dikembalikan"
                } else {
                    "harus dikembalikan"
                };
                format!("{} {status}", money::format_rupiah(refund.amount))
            })
            .collect(),
    };
    let paid_on = match field(fields, "paid_on") {
        "" => &today,
        typed => typed,
    };
    if shown.fragment {
        return render(CheckFragment {
            proof: &proof,
            q: field(fields, "q"),
            paid_on,
            today: &today,
            suggestion: &suggestion,
        });
    }
    render(DetailPage {
        user: Some(user),
        day: day_of(&proof.created_at, zone),
        status: status.label(),
        proof: &proof,
        waiting,
        decision,
        nominal: field(fields, "nominal"),
        q: field(fields, "q"),
        pilih: chosen_santri(fields),
        paid_on,
        today: today.clone(),
        reason: shown.reason,
        suggestion,
        error: shown.error,
    })
}

async fn detail(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Query(fields): Query<Fields>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    show_detail(&state, &user, id, &fields, Shown::default()).await
}

async fn check(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Query(fields): Query<Fields>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    let shown = Shown {
        fragment: true,
        ..Shown::default()
    };
    show_detail(&state, &user, id, &fields, shown).await
}

/// A date of a form: nothing typed means today.
fn parse_date(typed: &str, bad: &'static str) -> Result<Option<Date>, &'static str> {
    if typed.is_empty() {
        return Ok(None);
    }
    if !db::valid_date(typed) {
        return Err(bad);
    }
    Date::parse(typed, &Iso8601::DATE)
        .map(Some)
        .map_err(|_| bad)
}

/// What the accept form asks for. The library checks it against the bills.
fn read_acceptance(fields: &Fields) -> Result<Acceptance, &'static str> {
    let received_amount = money::parse_rupiah(field(fields, "nominal"))?;
    let santri_id = field(fields, "santri_id")
        .parse()
        .map_err(|_| PICK_SANTRI)?;
    let mut allocations = Vec::new();
    for (name, value) in fields {
        let Some(bill_id) = name.strip_prefix("alloc_").and_then(|id| id.parse().ok()) else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() || value == "0" {
            continue;
        }
        allocations.push((bill_id, money::parse_rupiah(value)?));
    }
    // Oldest bill first, as on the form: it takes the rounding.
    allocations.sort_unstable();
    let allocated = allocations
        .iter()
        .fold(0i64, |sum, &(_, amount)| sum.saturating_add(amount));
    let leftover = match field(fields, "leftover") {
        "pembulatan" => Leftover::Rounding,
        "kelebihan" => Leftover::Refund,
        // Something left over has to be dealt with on purpose.
        _ if !allocations.is_empty() && received_amount > allocated => return Err(PICK_LEFTOVER),
        _ => Leftover::Rounding,
    };
    Ok(Acceptance {
        received_amount,
        santri_id,
        allocations,
        leftover,
        paid_on: parse_date(field(fields, "paid_on"), BAD_TRANSFER_DATE)?,
    })
}

/// The detail page with the message of a refused decision.
async fn refused(
    state: &AppState,
    user: &CurrentUser,
    id: i64,
    fields: &Fields,
    reason: &str,
    error: TransferError,
) -> Result<Response, AppError> {
    match (error.message(), &error) {
        (Some(message), _) => {
            let shown = Shown {
                typed: fields.contains_key("nominal"),
                reason,
                error: Some(message),
                ..Shown::default()
            };
            show_detail(state, user, id, fields, shown).await
        }
        (None, _) => match error {
            TransferError::Internal(error) => Err(error.into()),
            _ => Err(AppError::NotFound),
        },
    }
}

async fn accept(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Form(fields): Form<Fields>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    let error = match read_acceptance(&fields) {
        Ok(acceptance) => match transfers::accept(&state.pool, user.id, id, acceptance).await {
            Ok(_) => return Ok(proof_page(id)),
            Err(error) => error,
        },
        Err(message) => TransferError::Refused(message.to_owned()),
    };
    refused(&state, &user, id, &fields, "", error).await
}

#[derive(Deserialize)]
struct RejectFields {
    #[serde(default)]
    reason: String,
}

async fn reject(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Form(form): Form<RejectFields>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    match transfers::reject(&state.pool, user.id, id, &form.reason).await {
        Ok(()) => Ok(proof_page(id)),
        Err(error) => refused(&state, &user, id, &Fields::new(), &form.reason, error).await,
    }
}

async fn photo(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    let (path, kind) = transfers::photo(&state, id)
        .await?
        .ok_or(AppError::NotFound)?;
    let bytes = match tokio::fs::read(&path).await {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Err(AppError::NotFound),
        Err(error) => {
            return Err(anyhow::Error::from(error)
                .context("gagal membaca foto bukti")
                .into());
        }
    };
    // After a reset of the demo, another photo may have the same address.
    let caching = match state.demo {
        Some(_) => "no-store",
        None => "private, max-age=3600",
    };
    let headers = [
        (header::CONTENT_TYPE, kind),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::CACHE_CONTROL, caching),
    ];
    Ok((headers, bytes).into_response())
}

/// One refund in the list.
struct RefundRow {
    id: i64,
    santri_name: String,
    nis: String,
    proof_id: Option<i64>,
    amount: String,
    returned: bool,
    returned_on: String,
}

#[derive(Template)]
#[template(path = "keuangan/kelebihan_list.html")]
struct RefundsPage<'a> {
    user: Option<&'a CurrentUser>,
    rows: &'a [RefundRow],
    today: String,
    total: u64,
    page: u32,
    pages: u64,
    previous: Option<u64>,
    next: Option<u64>,
    error: Option<&'a str>,
}

async fn show_refunds(
    state: &AppState,
    user: &CurrentUser,
    page: u32,
    error: Option<&str>,
) -> Result<Response, AppError> {
    let (refunds, total) = transfers::refunds(&state.pool, page).await?;
    let rows: Vec<RefundRow> = refunds
        .into_iter()
        .map(|refund| RefundRow {
            id: refund.id,
            santri_name: refund.santri_name,
            nis: refund.nis,
            proof_id: refund.proof_id,
            amount: money::format_rupiah(refund.amount),
            returned: refund.returned,
            returned_on: refund
                .returned_on
                .map(|date| date_label(&date))
                .unwrap_or_default(),
        })
        .collect();
    let today = clock::local_today(settings::zone(&state.pool).await?);
    let (pages, previous, next) = pager(page, total);
    render(RefundsPage {
        user: Some(user),
        rows: &rows,
        today: today.to_string(),
        total,
        page,
        pages,
        previous,
        next,
        error,
    })
}

#[derive(Deserialize)]
struct PageQuery {
    #[serde(default)]
    page: String,
}

async fn refunds(
    State(state): State<AppState>,
    user: CurrentUser,
    Query(query): Query<PageQuery>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    let page = query.page.parse().unwrap_or(1).max(1);
    show_refunds(&state, &user, page, None).await
}

#[derive(Deserialize)]
struct ReturnFields {
    #[serde(default)]
    returned_on: String,
}

async fn mark_returned(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Form(fields): Form<ReturnFields>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    let today = clock::local_today(settings::zone(&state.pool).await?);
    let error = match parse_date(fields.returned_on.trim(), BAD_RETURN_DATE) {
        Ok(date) => {
            let date = date.unwrap_or(today);
            match transfers::mark_returned(&state.pool, user.id, id, date).await {
                Ok(()) => return Ok(Redirect::to(REFUNDS_PATH).into_response()),
                Err(error) => error,
            }
        }
        Err(message) => TransferError::Refused(message.to_owned()),
    };
    match (error.message(), &error) {
        (Some(message), _) => show_refunds(&state, &user, 1, Some(message)).await,
        (None, _) => match error {
            TransferError::Internal(error) => Err(error.into()),
            _ => Err(AppError::NotFound),
        },
    }
}
