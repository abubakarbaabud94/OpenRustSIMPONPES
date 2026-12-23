//! Recording payments: the pages under `/bayar` and `/pembayaran`, for admins
//! and the treasurer only.

use std::collections::HashSet;

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use serde::Deserialize;
use sqlx::{QueryBuilder, SqlitePool};
use time::format_description::well_known::Iso8601;
use time::{Date, Month};

use super::bills::{self, Bill};
use super::payments::{self, Method, NewPayment, Payment, PaymentError};
use super::routes::render;
use super::transfers::MAX_ROUNDING;
use super::{clock, money, require_finance, settings};
use crate::app::AppState;
use crate::auth::CurrentUser;
use crate::db;
use crate::error::AppError;
use crate::santri::{self, Santri, SantriFilter};

const SEARCH_PATH: &str = "/bayar";

const MAX_NOTE_CHARS: usize = 200;

const BAD_METHOD: &str = "Pilih metode pembayaran";
const BAD_DATE: &str = "Tanggal bayar tidak valid";
const FUTURE_DATE: &str = "Tanggal bayar tidak boleh setelah hari ini";
const TOO_OLD_DATE: &str = "Tanggal bayar tidak boleh sebelum 1 Januari 2000";
const ROUNDING_TOO_LARGE: &str =
    "Selisih lebih dari Rp 9.999 tidak bisa dicatat sebagai pembulatan";
const NOTE_TOO_LONG: &str = "Catatan maksimal 200 karakter";

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route(SEARCH_PATH, get(search))
        .route("/bayar/pratinjau", get(preview))
        .route("/bayar/santri/{id}", get(santri_bills))
        .route("/bayar/tagihan/{id}", get(pay_page).post(pay))
        .route("/pembayaran/{id}", get(summary))
        .route("/pembayaran/{id}/kuitansi", get(receipt))
        .route("/pembayaran/{id}/batalkan", post(cancel))
}

/// One santri found by the search.
struct Found {
    santri: Santri,
    owes: bool,
}

#[derive(Template)]
#[template(path = "keuangan/bayar.html", blocks = ["results"])]
struct SearchPage<'a> {
    user: Option<&'a CurrentUser>,
    q: &'a str,
    rows: &'a [Found],
    total: u64,
}

#[derive(Deserialize)]
struct SearchQuery {
    #[serde(default)]
    q: String,
}

/// Which of these santri have a bill that is not paid yet.
async fn owing(pool: &SqlitePool, santri: &[Santri]) -> anyhow::Result<HashSet<i64>> {
    if santri.is_empty() {
        return Ok(HashSet::new());
    }
    let mut query = QueryBuilder::new(
        "SELECT DISTINCT santri_id FROM bills \
         WHERE status IN ('belum','sebagian') AND santri_id IN (",
    );
    let mut ids = query.separated(", ");
    for one in santri {
        ids.push_bind(one.id);
    }
    query.push(")");
    let found: Vec<i64> = query.build_query_scalar().fetch_all(pool).await?;
    Ok(found.into_iter().collect())
}

async fn search(
    State(state): State<AppState>,
    user: CurrentUser,
    headers: HeaderMap,
    Query(query): Query<SearchQuery>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    // When restoring its history htmx wants the whole page.
    let partial =
        headers.contains_key("HX-Request") && !headers.contains_key("HX-History-Restore-Request");
    let q = query.q.trim();
    let (santri, total) = if q.is_empty() {
        (Vec::new(), 0)
    } else {
        // Every status: someone who has left may still owe.
        let filter = SantriFilter {
            q: Some(q.to_owned()),
            active_first: true,
            ..SantriFilter::default()
        };
        santri::search(&state.pool, &user, &filter).await?
    };
    let owing = owing(&state.pool, &santri).await?;
    let rows: Vec<Found> = santri
        .into_iter()
        .map(|santri| Found {
            owes: owing.contains(&santri.id),
            santri,
        })
        .collect();
    let view = SearchPage {
        user: Some(&user),
        q,
        rows: &rows,
        total,
    };
    let mut response = if partial {
        render(view.as_results())?
    } else {
        render(view)?
    };
    // Keeps the browser from showing a cached fragment as the whole page.
    response
        .headers_mut()
        .insert(header::VARY, HeaderValue::from_static("HX-Request"));
    Ok(response)
}

#[derive(Deserialize)]
struct PreviewQuery {
    #[serde(default)]
    amount: String,
}

/// How the typed amount is read, shown before saving.
async fn preview(
    user: CurrentUser,
    Query(query): Query<PreviewQuery>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    // Only a number or one of the fixed messages: nothing typed is echoed.
    let text = match money::parse_rupiah(&query.amount) {
        Ok(amount) => format!("Akan dicatat: {}", money::format_rupiah(amount)),
        Err(error) => error.to_owned(),
    };
    Ok(Html(text).into_response())
}

/// An open bill on the santri's page.
struct OpenBill {
    id: i64,
    title: String,
    remaining: String,
}

/// A payment in a list.
pub(crate) struct PaymentLine {
    pub id: i64,
    pub receipt_no: String,
    pub title: String,
    pub date: String,
    pub amount: String,
    pub method: &'static str,
    pub cancelled: bool,
}

pub(super) fn payment_line(payment: Payment) -> PaymentLine {
    PaymentLine {
        id: payment.id,
        date: date_label(&payment.paid_on),
        amount: money::format_rupiah(payment.amount),
        method: payment.method.label(),
        cancelled: payment.cancelled,
        receipt_no: payment.receipt_no,
        title: payment.bill_title,
    }
}

/// `"2027-01-05"` -> `"5 Januari 2027"`. Text that is not a date is returned as is.
pub(super) fn date_label(date: &str) -> String {
    match date.rsplit_once('-') {
        Some((period, day)) if db::valid_date(date) => format!(
            "{} {}",
            day.trim_start_matches('0'),
            clock::period_label(period)
        ),
        _ => date.to_owned(),
    }
}

#[derive(Template)]
#[template(path = "keuangan/bayar_santri.html")]
struct SantriPage<'a> {
    user: Option<&'a CurrentUser>,
    santri: &'a Santri,
    bills: &'a [OpenBill],
    payments: &'a [PaymentLine],
}

async fn santri_bills(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    let santri = santri::find(&state.pool, id)
        .await?
        .ok_or(AppError::NotFound)?;
    let open: Vec<OpenBill> = bills::open_for_santri(&state.pool, id)
        .await?
        .into_iter()
        .map(|bill| OpenBill {
            id: bill.id,
            remaining: money::format_rupiah(bill.remaining()),
            title: bill.title,
        })
        .collect();
    let history: Vec<PaymentLine> = payments::for_santri(&state.pool, id)
        .await?
        .into_iter()
        .map(payment_line)
        .collect();
    render(SantriPage {
        user: Some(&user),
        santri: &santri,
        bills: &open,
        payments: &history,
    })
}

/// The payment form: all text, so that nonsense gets a message on the form.
#[derive(Default, Deserialize)]
pub struct PayFields {
    #[serde(default)]
    amount: String,
    #[serde(default)]
    method: String,
    #[serde(default)]
    paid_on: String,
    #[serde(default)]
    note: String,
    #[serde(default)]
    rounding_amount: String,
    #[serde(default)]
    form_token: String,
}

/// The difference of a transfer: nothing typed and 0 both mean none.
fn parse_rounding(typed: &str) -> Result<i64, &'static str> {
    let compact: String = typed.split_whitespace().collect();
    if compact.is_empty() || compact == "0" {
        return Ok(0);
    }
    let rounding = money::parse_rupiah(typed)?;
    if rounding > MAX_ROUNDING {
        return Err(ROUNDING_TOO_LARGE);
    }
    Ok(rounding)
}

/// What the form asks for, checked as far as it can be without the bill.
fn read_form(bill_id: i64, fields: &PayFields, today: Date) -> Result<NewPayment, &'static str> {
    let amount = money::parse_rupiah(&fields.amount)?;
    let method = match fields.method.as_str() {
        "" | "tunai" => Method::Tunai,
        "transfer" => Method::Transfer,
        _ => return Err(BAD_METHOD),
    };
    let rounding_amount = match method {
        Method::Tunai => 0,
        Method::Transfer => parse_rounding(&fields.rounding_amount)?,
    };
    if !db::valid_date(&fields.paid_on) {
        return Err(BAD_DATE);
    }
    let paid_on = Date::parse(&fields.paid_on, &Iso8601::DATE).map_err(|_| BAD_DATE)?;
    if paid_on > today {
        return Err(FUTURE_DATE);
    }
    if Date::from_calendar_date(2000, Month::January, 1).is_ok_and(|first| paid_on < first) {
        return Err(TOO_OLD_DATE);
    }
    let note = fields.note.trim();
    if note.chars().count() > MAX_NOTE_CHARS {
        return Err(NOTE_TOO_LONG);
    }
    let token = fields.form_token.trim();
    Ok(NewPayment {
        bill_id,
        amount,
        rounding_amount,
        method,
        paid_on,
        proof_id: None,
        form_token: (!token.is_empty()).then(|| token.to_owned()),
        note: (!note.is_empty()).then(|| note.to_owned()),
    })
}

#[derive(Template)]
#[template(path = "keuangan/bayar_form.html")]
struct PayPage<'a> {
    user: Option<&'a CurrentUser>,
    bill: &'a Bill,
    remaining: String,
    transfer: String,
    fields: &'a PayFields,
    today: String,
    error: Option<&'a str>,
}

async fn show_pay(
    state: &AppState,
    user: &CurrentUser,
    bill_id: i64,
    mut fields: PayFields,
    today: Date,
    error: Option<&str>,
) -> Result<Response, AppError> {
    let bill = bills::find(&state.pool, bill_id)
        .await?
        .ok_or(AppError::NotFound)?;
    if fields.form_token.trim().is_empty() {
        fields.form_token = format!("{:032x}", rand::random::<u128>());
    }
    // A bill that is not open has no form, only the reason.
    let closed = match bill.status {
        bills::BillStatus::Lunas => Some(PaymentError::BillPaid),
        bills::BillStatus::Batal => Some(PaymentError::BillCancelled),
        _ => None,
    }
    .and_then(|reason| reason.message());
    let mut response = render(PayPage {
        user: Some(user),
        bill: &bill,
        remaining: money::format_rupiah(bill.remaining()),
        transfer: money::format_rupiah(bill.transfer_amount()),
        fields: &fields,
        today: today.to_string(),
        error: closed.as_deref().or(error),
    })?;
    // With Back a cached form would return with its used token, and the next
    // installment typed into it would not be stored.
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

async fn today(state: &AppState) -> Result<Date, AppError> {
    Ok(clock::local_today(settings::zone(&state.pool).await?))
}

async fn pay_page(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    let today = today(&state).await?;
    let bill = bills::find(&state.pool, id)
        .await?
        .ok_or(AppError::NotFound)?;
    let fields = PayFields {
        amount: money::format_number(bill.remaining()),
        method: Method::Tunai.as_str().to_owned(),
        paid_on: today.to_string(),
        rounding_amount: "0".to_owned(),
        ..PayFields::default()
    };
    show_pay(&state, &user, id, fields, today, None).await
}

fn payment_page(id: i64) -> Response {
    Redirect::to(&format!("/pembayaran/{id}")).into_response()
}

async fn pay(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Form(fields): Form<PayFields>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    let today = today(&state).await?;
    let new = match read_form(id, &fields, today) {
        Ok(new) => new,
        Err(error) => return show_pay(&state, &user, id, fields, today, Some(error)).await,
    };
    // The write lock is taken first, so that the remaining amount cannot change
    // between checking and storing.
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    match payments::record_in(&mut tx, user.id, new).await {
        Ok(payment) => {
            tx.commit().await?;
            Ok(payment_page(payment))
        }
        Err(PaymentError::Duplicate(payment)) => {
            Ok(Redirect::to(&format!("/pembayaran/{payment}?ulang=1")).into_response())
        }
        Err(error) => {
            tx.rollback().await?;
            match (error.message(), error) {
                (Some(message), _) => {
                    show_pay(&state, &user, id, fields, today, Some(&message)).await
                }
                (None, PaymentError::Internal(error)) => Err(error.into()),
                (None, _) => Err(AppError::NotFound),
            }
        }
    }
}

#[derive(Template)]
#[template(path = "keuangan/pembayaran.html")]
struct SummaryPage<'a> {
    user: Option<&'a CurrentUser>,
    payment: &'a Payment,
    date: String,
    amount: String,
    rounding: String,
    remaining: String,
    /// The form of this payment was sent again.
    repeated: bool,
    error: Option<&'a str>,
}

async fn show_summary(
    state: &AppState,
    user: &CurrentUser,
    id: i64,
    repeated: bool,
    error: Option<&str>,
) -> Result<Response, AppError> {
    let payment = payments::find(&state.pool, id)
        .await?
        .ok_or(AppError::NotFound)?;
    render(SummaryPage {
        user: Some(user),
        payment: &payment,
        date: date_label(&payment.paid_on),
        amount: money::format_rupiah(payment.amount),
        rounding: money::format_rupiah(payment.rounding_amount),
        remaining: money::format_rupiah(payment.remaining_after),
        repeated,
        error,
    })
}

#[derive(Deserialize)]
struct SummaryQuery {
    #[serde(default)]
    ulang: String,
}

async fn summary(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Query(query): Query<SummaryQuery>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    show_summary(&state, &user, id, query.ulang == "1", None).await
}

#[derive(Template)]
#[template(path = "keuangan/kuitansi.html")]
struct ReceiptPage<'a> {
    user: Option<&'a CurrentUser>,
    pondok_name: String,
    pondok_address: Option<String>,
    payment: &'a Payment,
    date: String,
    amount: String,
    words: String,
    rounding: String,
    remaining: String,
}

/// `"tiga ratus ribu rupiah"` -> `"Tiga ratus ribu rupiah"`.
fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

async fn receipt(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    let payment = payments::find(&state.pool, id)
        .await?
        .ok_or(AppError::NotFound)?;
    let (pondok_name, pondok_address): (String, Option<String>) =
        sqlx::query_as("SELECT name, address FROM pondok_profile WHERE id = 1")
            .fetch_one(&state.pool)
            .await?;
    render(ReceiptPage {
        user: Some(&user),
        pondok_name,
        pondok_address,
        payment: &payment,
        date: date_label(&payment.paid_on),
        amount: money::format_rupiah(payment.amount),
        words: capitalized(&money::terbilang(payment.amount)),
        rounding: money::format_rupiah(payment.rounding_amount),
        remaining: money::format_rupiah(payment.remaining_after),
    })
}

#[derive(Deserialize)]
pub struct CancelFields {
    #[serde(default)]
    reason: String,
}

async fn cancel(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Form(fields): Form<CancelFields>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    let error = match payments::cancel(&state.pool, user.id, id, &fields.reason).await {
        Ok(()) => return Ok(payment_page(id)),
        Err(error) => error,
    };
    match (error.message(), error) {
        (Some(message), _) => show_summary(&state, &user, id, false, Some(&message)).await,
        (None, PaymentError::Internal(error)) => Err(error.into()),
        (None, _) => Err(AppError::NotFound),
    }
}
