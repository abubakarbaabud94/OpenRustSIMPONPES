//! The pages under `/keuangan/tagihan`, for admins and the treasurer only.

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use serde::{Deserialize, Serialize};

use super::billing::{self, GenerateReport, GroupSpec, Target};
use super::bills::{self, Bill, BillError, BillFilter, BillStatus, Refused};
use super::fees::{self, FeeType};
use super::payment_routes::{PaymentLine, payment_line};
use super::routes::render;
use super::{clock, money, payments, require_finance, settings};
use crate::app::AppState;
use crate::auth::CurrentUser;
use crate::error::AppError;
use crate::master;
use crate::santri::{self, PAGE_SIZE, Santri, SantriFilter};

const LIST_PATH: &str = "/keuangan/tagihan";

const PICK_FEE: &str = "Pilih jenis tagihan dari daftar";
const PICK_TARGET: &str = "Pilih santri yang akan ditagih";
const PICK_CLASS: &str = "Pilih kelas";
const NO_SANTRI: &str = "Santri tidak ditemukan";
const TOO_MANY_SANTRI: &str =
    "Terlalu banyak santri cocok, ketik nama lebih lengkap atau pakai NIS";
const SEVERAL_SANTRI: &str = "Pilih salah satu santri di bawah, lalu simpan lagi";
const CODES_USED_UP: &str = "Kode unik habis: lebih dari 9.999 tagihan belum lunas. \
                             Lunasi atau batalkan sebagian tagihan dulu.";

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route(LIST_PATH, get(list))
        .route("/keuangan/tagihan/buat-bulan-ini", post(create_current))
        .route("/keuangan/tagihan/baru", get(new_page).post(create))
        .route("/keuangan/tagihan/{id}", get(detail))
        .route("/keuangan/tagihan/{id}/batalkan", post(cancel))
}

/// One bill in the list.
struct Row {
    bill: Bill,
    /// What is owed, and how to transfer it.
    summary: String,
}

fn row(bill: Bill) -> Row {
    let mut summary = money::format_rupiah(bill.amount);
    if bill.status.is_open() {
        summary = format!(
            "{summary} · sisa {} · transfer {} (kode {})",
            money::format_rupiah(bill.remaining()),
            money::format_rupiah(bill.transfer_amount()),
            bill.code_label(),
        );
    }
    Row { bill, summary }
}

#[derive(Template)]
#[template(path = "keuangan/tagihan_list.html", blocks = ["results"])]
struct ListPage<'a> {
    user: Option<&'a CurrentUser>,
    filter: &'a BillFilter,
    classes: &'a [(i64, String)],
    fees: &'a [FeeType],
    statuses: &'a [BillStatus],
    rows: &'a [Row],
    total: u64,
    page: u32,
    pages: u64,
    /// The query strings of the neighbouring pages.
    previous: Option<String>,
    next: Option<String>,
    /// What the last manual creation did.
    notice: Option<String>,
}

/// The filter as sent by the browser: all text, empty meaning "any". The last
/// three report a creation; only numbers, so that the address cannot put words
/// on the page.
#[derive(Default, Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    q: String,
    #[serde(default)]
    class_id: String,
    #[serde(default)]
    fee_type_id: String,
    #[serde(default)]
    period: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    page: String,
    #[serde(default)]
    dibuat: String,
    #[serde(default)]
    ada: String,
    #[serde(default)]
    bebas: String,
    #[serde(default)]
    lain: String,
    /// `1` after a run that found no free unique code.
    #[serde(default)]
    habis: String,
    /// `1` after a run refused because of the server's clock.
    #[serde(default)]
    jam: String,
}

impl ListQuery {
    /// Values that make no sense are ignored.
    fn filter(&self) -> BillFilter {
        let q = self.q.trim();
        BillFilter {
            q: (!q.is_empty()).then(|| q.to_owned()),
            class_id: self.class_id.parse().ok(),
            fee_type_id: self.fee_type_id.parse().ok(),
            period: Some(self.period.clone()).filter(|p| clock::valid_period(p)),
            status: self.status.parse().ok(),
            page: self.page.parse().unwrap_or(1).max(1),
        }
    }

    fn notice(&self) -> Option<String> {
        if self.habis == "1" {
            return Some(CODES_USED_UP.to_owned());
        }
        if self.jam == "1" {
            return Some(billing::CLOCK_WRONG.to_owned());
        }
        let created: u64 = self.dibuat.parse().ok()?;
        let mut notice = format!("{created} tagihan dibuat");
        for (count, what) in [
            (&self.ada, "sudah ada"),
            (&self.bebas, "santri dibebaskan"),
            (&self.lain, "santri di luar cakupan jenis tagihan"),
        ] {
            if let Some(count) = count.parse::<u64>().ok().filter(|&count| count > 0) {
                notice.push_str(&format!(", {count} {what}"));
            }
        }
        Some(notice)
    }
}

/// The query string of a page of the same search.
#[derive(Serialize)]
struct PageLink<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    q: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    class_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fee_type_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    period: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<&'a str>,
    page: u32,
}

fn page_link(filter: &BillFilter, page: u32) -> Result<String, AppError> {
    let link = PageLink {
        q: filter.q.as_deref(),
        class_id: filter.class_id,
        fee_type_id: filter.fee_type_id,
        period: filter.period.as_deref(),
        status: filter.status.map(BillStatus::as_str),
        page,
    };
    Ok(serde_urlencoded::to_string(link).map_err(anyhow::Error::from)?)
}

async fn list(
    State(state): State<AppState>,
    user: CurrentUser,
    headers: HeaderMap,
    Query(query): Query<ListQuery>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    // When restoring its history htmx wants the whole page.
    let partial =
        headers.contains_key("HX-Request") && !headers.contains_key("HX-History-Restore-Request");
    let filter = query.filter();
    let (found, total) = bills::list(&state.pool, &filter).await?;
    let rows: Vec<Row> = found.into_iter().map(row).collect();
    let classes = master::list_classes(&state.pool).await?;
    let fees = fees::list(&state.pool).await?;
    let page = filter.page;
    let pages = total.div_ceil(u64::from(PAGE_SIZE)).max(1);
    let previous = (page > 1)
        // From beyond the end, go back to the last page.
        .then(|| u64::from(page - 1).min(pages) as u32)
        .map(|page| page_link(&filter, page))
        .transpose()?;
    let next = (u64::from(page) < pages)
        .then(|| page_link(&filter, page + 1))
        .transpose()?;
    let view = ListPage {
        user: Some(&user),
        filter: &filter,
        classes: &classes,
        fees: &fees,
        statuses: &BillStatus::ALL,
        rows: &rows,
        total,
        page,
        pages,
        previous,
        next,
        notice: query.notice(),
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

/// The manual creation form.
#[derive(Default, Deserialize)]
pub struct NewFields {
    #[serde(default)]
    fee_type_id: String,
    /// `santri`, `kelas`, `putra`, `putri` or `semua`.
    #[serde(default)]
    target: String,
    /// NIS or name, for the target `santri`.
    #[serde(default)]
    santri: String,
    /// The santri picked from the matches of `santri_query`.
    #[serde(default)]
    santri_id: String,
    #[serde(default)]
    santri_query: String,
    #[serde(default)]
    class_id: String,
    #[serde(default)]
    period: String,
    #[serde(default)]
    amount: String,
    #[serde(default)]
    title: String,
}

#[derive(Template)]
#[template(path = "keuangan/tagihan_baru.html")]
struct NewPage<'a> {
    user: Option<&'a CurrentUser>,
    fields: &'a NewFields,
    /// The active fee types with their default amount.
    fees: &'a [(i64, String)],
    classes: &'a [(i64, String)],
    /// Santri to choose from when the search text is not enough.
    matches: &'a [Santri],
    error: Option<&'a str>,
}

async fn show_form(
    state: &AppState,
    user: &CurrentUser,
    fields: &NewFields,
    matches: &[Santri],
    error: Option<&str>,
) -> Result<Response, AppError> {
    let fees: Vec<(i64, String)> = fees::list(&state.pool)
        .await?
        .into_iter()
        .filter(|fee| fee.active)
        .map(|fee| {
            let label = format!(
                "{} ({}, {})",
                fee.name,
                money::format_rupiah(fee.default_amount),
                fee.recurrence.label(),
            );
            (fee.id, label)
        })
        .collect();
    let classes = master::list_classes(&state.pool).await?;
    render(NewPage {
        user: Some(user),
        fields,
        fees: &fees,
        classes: &classes,
        matches,
        error,
    })
}

async fn new_page(State(state): State<AppState>, user: CurrentUser) -> Result<Response, AppError> {
    require_finance(&user)?;
    let zone = settings::zone(&state.pool).await?;
    let fields = NewFields {
        target: "santri".to_owned(),
        period: clock::period_of(clock::local_today(zone)),
        ..NewFields::default()
    };
    show_form(&state, &user, &fields, &[], None).await
}

/// What the typed santri text stands for.
enum Found {
    One(i64),
    /// None, or several to pick from.
    Choose(Vec<Santri>),
    /// More matches than one list holds.
    TooMany,
}

/// Which santri the typed text means: the one picked from the list, or the only
/// one with exactly that NIS or name.
async fn find_target(
    state: &AppState,
    user: &CurrentUser,
    fields: &NewFields,
) -> Result<Found, AppError> {
    let text = fields.santri.trim();
    if text.is_empty() {
        return Ok(Found::Choose(Vec::new()));
    }
    // A choice only counts for the search it was made from.
    if fields.santri_query.trim() == text
        && let Ok(id) = fields.santri_id.parse()
    {
        return Ok(Found::One(id));
    }
    let filter = SantriFilter {
        q: Some(text.to_owned()),
        status: Some(santri::STATUSES[0].to_owned()),
        ..SantriFilter::default()
    };
    let exact_nis: Option<i64> =
        sqlx::query_scalar("SELECT id FROM santri WHERE nis = ? AND status = 'aktif'")
            .bind(text)
            .fetch_optional(&state.pool)
            .await?;
    if let Some(id) = exact_nis {
        return Ok(Found::One(id));
    }
    let (matches, total) = santri::search(&state.pool, user, &filter).await?;
    // A namesake could be among those not looked at.
    if total > u64::from(PAGE_SIZE) {
        return Ok(Found::TooMany);
    }
    let wanted = text.to_lowercase();
    let mut named = matches
        .iter()
        .filter(|santri| santri.full_name.to_lowercase() == wanted);
    Ok(match (named.next(), named.next()) {
        (Some(santri), None) => Found::One(santri.id),
        _ => Found::Choose(matches),
    })
}

/// The list page reporting what was done.
fn done(report: &GenerateReport) -> Response {
    let to = format!(
        "{LIST_PATH}?dibuat={}&ada={}&bebas={}&lain={}",
        report.created, report.existing, report.exempt, report.skipped_scope
    );
    Redirect::to(&to).into_response()
}

async fn create(
    State(state): State<AppState>,
    user: CurrentUser,
    Form(fields): Form<NewFields>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    let refuse = async |error: &str| show_form(&state, &user, &fields, &[], Some(error)).await;

    let Ok(fee_type_id) = fields.fee_type_id.parse() else {
        return refuse(PICK_FEE).await;
    };
    let target = match fields.target.as_str() {
        "santri" => match find_target(&state, &user, &fields).await? {
            Found::One(id) => Target::Santri(id),
            Found::TooMany => return refuse(TOO_MANY_SANTRI).await,
            Found::Choose(matches) => {
                let error = if matches.is_empty() {
                    NO_SANTRI
                } else {
                    SEVERAL_SANTRI
                };
                return show_form(&state, &user, &fields, &matches, Some(error)).await;
            }
        },
        "kelas" => match fields.class_id.parse() {
            Ok(id) => Target::Class(id),
            Err(_) => return refuse(PICK_CLASS).await,
        },
        "putra" => Target::Gender("L".to_owned()),
        "putri" => Target::Gender("P".to_owned()),
        "semua" => Target::AllActive,
        _ => return refuse(PICK_TARGET).await,
    };
    let gross_amount = match fields.amount.trim() {
        "" => None,
        typed => match money::parse_rupiah(typed) {
            Ok(amount) => Some(amount),
            Err(error) => return refuse(error).await,
        },
    };
    let spec = GroupSpec {
        fee_type_id,
        target: target.clone(),
        period: fields.period.clone(),
        gross_amount,
        title: Some(fields.title.clone()),
    };
    let report = match billing::generate_for(&state.pool, user.id, spec).await {
        Ok(report) => report,
        Err(error) => match error.downcast_ref::<Refused>() {
            Some(refused) => return refuse(refused.0).await,
            None => return Err(error.into()),
        },
    };
    // For one santri, "already billed" is a mistake to point out.
    if let Target::Santri(santri_id) = target
        && report.existing > 0
    {
        let fee = fees::find(&state.pool, fee_type_id)
            .await?
            .ok_or(AppError::NotFound)?;
        let period = billing::period_for(&state.pool, &fee, &fields.period).await?;
        let title = bills::title_of(&state.pool, santri_id, fee_type_id, &period)
            .await?
            .ok_or(AppError::NotFound)?;
        return refuse(&format!("Sudah ada tagihan {title} untuk santri ini")).await;
    }
    Ok(done(&report))
}

/// Makes the monthly bills that are still missing, up to this month.
async fn create_current(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    let zone = settings::zone(&state.pool).await?;
    let error =
        match billing::generate_current(&state.pool, user.id, clock::local_today(zone)).await {
            Ok(report) => return Ok(done(&report)),
            Err(error) => error,
        };
    // A wrong clock, or else no unique code left: the only refusals of this run.
    let flag = match error.downcast_ref::<Refused>() {
        Some(refused) if refused.0 == billing::CLOCK_WRONG => "jam",
        Some(_) => "habis",
        None => return Err(error.into()),
    };
    Ok(Redirect::to(&format!("{LIST_PATH}?{flag}=1")).into_response())
}

#[derive(Template)]
#[template(path = "keuangan/tagihan_detail.html")]
struct DetailPage<'a> {
    user: Option<&'a CurrentUser>,
    bill: &'a Bill,
    period: String,
    gross: String,
    discount: String,
    amount: String,
    paid: String,
    remaining: String,
    transfer: String,
    cancel_reason: Option<String>,
    payments: &'a [PaymentLine],
    error: Option<&'a str>,
}

async fn show_detail(
    state: &AppState,
    user: &CurrentUser,
    id: i64,
    error: Option<&str>,
) -> Result<Response, AppError> {
    let bill = bills::find(&state.pool, id)
        .await?
        .ok_or(AppError::NotFound)?;
    let history: Vec<PaymentLine> = payments::for_bill(&state.pool, id)
        .await?
        .into_iter()
        .map(payment_line)
        .collect();
    render(DetailPage {
        user: Some(user),
        bill: &bill,
        period: clock::period_label(&bill.period),
        gross: money::format_rupiah(bill.gross_amount),
        discount: money::format_rupiah(bill.discount_amount),
        amount: money::format_rupiah(bill.amount),
        paid: money::format_rupiah(bill.paid_amount),
        remaining: money::format_rupiah(bill.remaining()),
        transfer: money::format_rupiah(bill.transfer_amount()),
        cancel_reason: bills::cancel_reason(&state.pool, id).await?,
        payments: &history,
        error,
    })
}

async fn detail(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    show_detail(&state, &user, id, None).await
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
    match bills::cancel(&state.pool, user.id, id, &fields.reason).await {
        Ok(()) => Ok(Redirect::to(&format!("{LIST_PATH}/{id}")).into_response()),
        Err(BillError::NotFound) => Err(AppError::NotFound),
        Err(BillError::Internal(error)) => Err(error.into()),
        Err(error) => show_detail(&state, &user, id, error.message()).await,
    }
}
