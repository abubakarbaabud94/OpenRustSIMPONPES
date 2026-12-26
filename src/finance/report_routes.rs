//! The finance home page, the reports under `/keuangan/laporan` and the CSV
//! downloads, for admins and the treasurer only.

use askama::Template;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use time::Date;
use time::format_description::well_known::Iso8601;

use super::bills::BillStatus;
use super::fees::{self, Discount, FeeType};
use super::money::format_rupiah;
use super::payment_routes::{PaymentLine, date_label, payment_line};
use super::reports::{self, ArrearsFilter, ArrearsGroup, ArrearsRow, Cell, Overpayment};
use super::routes::render;
use super::{clock, require_finance, settings};
use crate::app::AppState;
use crate::auth::CurrentUser;
use crate::error::AppError;
use crate::santri::PAGE_SIZE;
use crate::{db, master, santri};

const ARREARS_PATH: &str = "/keuangan/laporan/tunggakan";
const RECAP_PATH: &str = "/keuangan/laporan/rekap";

const BAD_DATE: &str = "Tanggal tidak valid";
const DATES_REVERSED: &str = "Tanggal awal tidak boleh setelah tanggal akhir";
const BAD_YEAR: &str = "Tahun tidak valid";

pub(super) fn router() -> Router<AppState> {
    Router::new()
        .route(ARREARS_PATH, get(arrears))
        .route(RECAP_PATH, get(recap))
        .route("/santri/{id}/keuangan.csv", get(santri_csv))
}

async fn today(pool: &SqlitePool) -> anyhow::Result<Date> {
    Ok(clock::local_today(settings::zone(pool).await?))
}

/// A CSV file to be saved as `<name>-<today>.csv`; `name` must be ASCII.
pub(crate) async fn download(
    pool: &SqlitePool,
    name: &str,
    headers: &[&str],
    rows: &[Vec<Cell>],
) -> Result<Response, AppError> {
    let disposition = format!("attachment; filename=\"{name}-{}.csv\"", today(pool).await?);
    let headers_out = [
        (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_owned()),
        (header::CONTENT_DISPOSITION, disposition),
    ];
    Ok((headers_out, reports::to_csv(headers, rows)).into_response())
}

pub(crate) fn text(value: impl Into<String>) -> Cell {
    Cell::Text(value.into())
}

#[derive(Template)]
#[template(path = "keuangan/menu.html")]
struct MenuPage<'a> {
    user: Option<&'a CurrentUser>,
    today: String,
    month: String,
    arrears: String,
    santri_in_arrears: i64,
    waiting_transfers: i64,
    to_return: String,
}

pub(super) async fn menu(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    let summary = reports::summary(&state.pool, today(&state.pool).await?).await?;
    render(MenuPage {
        user: Some(&user),
        today: format_rupiah(summary.received_today),
        month: format_rupiah(summary.received_this_month),
        arrears: format_rupiah(summary.arrears),
        santri_in_arrears: summary.santri_in_arrears,
        waiting_transfers: summary.waiting_transfers,
        to_return: format_rupiah(summary.to_return),
    })
}

/// All text, empty meaning "any".
#[derive(Default, Deserialize)]
struct ArrearsQuery {
    #[serde(default)]
    class_id: String,
    #[serde(default)]
    room_id: String,
    #[serde(default)]
    fee_type_id: String,
    #[serde(default)]
    sampai: String,
    #[serde(default)]
    page: String,
    #[serde(default)]
    format: String,
}

/// The query string of the same report.
#[derive(Serialize)]
struct ArrearsLink<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    class_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    room_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fee_type_id: Option<i64>,
    sampai: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    page: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    format: Option<&'a str>,
}

fn arrears_link(
    filter: &ArrearsFilter,
    page: Option<u64>,
    format: Option<&str>,
) -> Result<String, AppError> {
    let link = ArrearsLink {
        class_id: filter.class_id,
        room_id: filter.room_id,
        fee_type_id: filter.fee_type_id,
        sampai: filter.up_to_period.as_deref().unwrap_or_default(),
        page,
        format,
    };
    Ok(serde_urlencoded::to_string(link).map_err(anyhow::Error::from)?)
}

/// One santri on the page.
struct Debtor {
    santri_id: i64,
    name: String,
    nis: String,
    class: String,
    total: String,
    /// (title, what remains).
    bills: Vec<(String, String)>,
}

fn debtor(group: &ArrearsGroup) -> Debtor {
    let first = &group.rows[0];
    Debtor {
        santri_id: first.santri_id,
        name: first.name.clone(),
        nis: first.nis.clone(),
        class: first.class.clone().unwrap_or_else(|| "-".to_owned()),
        total: format_rupiah(group.remaining),
        bills: group
            .rows
            .iter()
            .map(|row| (row.bill_title.clone(), format_rupiah(row.remaining)))
            .collect(),
    }
}

#[derive(Template)]
#[template(path = "keuangan/laporan_tunggakan.html")]
struct ArrearsPage<'a> {
    user: Option<&'a CurrentUser>,
    filter: &'a ArrearsFilter,
    up_to: &'a str,
    classes: &'a [(i64, String)],
    rooms: &'a [(i64, String)],
    fees: &'a [FeeType],
    debtors: &'a [Debtor],
    santri_count: usize,
    total: String,
    page: u64,
    pages: u64,
    csv: String,
    previous: Option<String>,
    next: Option<String>,
}

fn arrears_cells(row: &ArrearsRow) -> Vec<Cell> {
    vec![
        text(&row.nis),
        text(&row.name),
        text(row.class.clone().unwrap_or_default()),
        text(row.room.clone().unwrap_or_default()),
        text(&row.bill_title),
        text(&row.period),
        Cell::Number(row.remaining),
    ]
}

async fn arrears(
    State(state): State<AppState>,
    user: CurrentUser,
    Query(query): Query<ArrearsQuery>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    // Values that make no sense are ignored.
    let up_to = if clock::valid_period(&query.sampai) {
        query.sampai.clone()
    } else {
        clock::period_of(today(&state.pool).await?)
    };
    let filter = ArrearsFilter {
        class_id: query.class_id.parse().ok(),
        room_id: query.room_id.parse().ok(),
        fee_type_id: query.fee_type_id.parse().ok(),
        up_to_period: Some(up_to.clone()),
    };
    let (rows, total) = reports::arrears(&state.pool, &filter).await?;
    if query.format == "csv" {
        let cells: Vec<Vec<Cell>> = rows.iter().map(arrears_cells).collect();
        let headers = ["NIS", "Nama", "Kelas", "Kamar", "Tagihan", "Bulan", "Sisa"];
        return download(&state.pool, "tunggakan", &headers, &cells).await;
    }
    let groups = reports::by_santri(&rows);
    let size = PAGE_SIZE as usize;
    let page = u64::from(query.page.parse::<u32>().unwrap_or(1).max(1));
    let pages = (groups.len().div_ceil(size) as u64).max(1);
    let debtors: Vec<Debtor> = groups
        .iter()
        .skip((page as usize - 1).saturating_mul(size))
        .take(size)
        .map(debtor)
        .collect();
    let previous = (page > 1)
        // From beyond the end, go back to the last page.
        .then(|| arrears_link(&filter, Some((page - 1).min(pages)), None))
        .transpose()?;
    let next = (page < pages)
        .then(|| arrears_link(&filter, Some(page + 1), None))
        .transpose()?;
    render(ArrearsPage {
        user: Some(&user),
        filter: &filter,
        up_to: &up_to,
        classes: &master::list_classes(&state.pool).await?,
        rooms: &master::list_rooms(&state.pool).await?,
        fees: &fees::list(&state.pool).await?,
        debtors: &debtors,
        santri_count: groups.len(),
        total: format_rupiah(total),
        page,
        pages,
        csv: arrears_link(&filter, None, Some("csv"))?,
        previous,
        next,
    })
}

#[derive(Default, Deserialize)]
struct RecapQuery {
    #[serde(default)]
    dari: String,
    #[serde(default)]
    sampai: String,
    /// Asks for the months of a year instead of the days of a range.
    #[serde(default)]
    tahun: String,
    #[serde(default)]
    format: String,
}

/// What the recap covers.
struct Range {
    from: Date,
    to: Date,
    /// Set for a recap per month.
    year: Option<i32>,
}

/// By default from the first of the month up to today.
fn range(query: &RecapQuery, today: Date) -> Result<Range, &'static str> {
    let year = query.tahun.trim();
    if !year.is_empty() {
        let year: i32 = year
            .parse()
            .ok()
            .filter(|year| (2000..=9999).contains(year))
            .ok_or(BAD_YEAR)?;
        let day = |month, day| Date::from_calendar_date(year, month, day).map_err(|_| BAD_YEAR);
        return Ok(Range {
            from: day(time::Month::January, 1)?,
            to: day(time::Month::December, 31)?,
            year: Some(year),
        });
    }
    let date = |typed: &str| {
        if typed.is_empty() {
            return Ok(None);
        }
        Date::parse(typed, &Iso8601::DATE)
            .ok()
            .filter(|_| db::valid_date(typed))
            .map(Some)
            .ok_or(BAD_DATE)
    };
    let to = date(&query.sampai)?.unwrap_or(today);
    let from = match date(&query.dari)? {
        Some(from) => from,
        None => to.replace_day(1).map_err(|_| BAD_DATE)?,
    };
    if from > to {
        return Err(DATES_REVERSED);
    }
    Ok(Range {
        from,
        to,
        year: None,
    })
}

/// One day or month of the recap, or their sum.
struct Sums {
    label: String,
    cash: String,
    transfer: String,
    rounding: String,
    total: String,
}

/// (cash, transfer, rounding, total) of one day or month.
struct Figures {
    /// `YYYY-MM-DD` or `YYYY-MM`.
    key: String,
    values: [i64; 4],
}

fn sums(label: String, [cash, transfer, rounding, total]: [i64; 4]) -> Sums {
    Sums {
        label,
        cash: format_rupiah(cash),
        transfer: format_rupiah(transfer),
        rounding: format_rupiah(rounding),
        total: format_rupiah(total),
    }
}

async fn figures(pool: &SqlitePool, range: &Range) -> anyhow::Result<Vec<Figures>> {
    Ok(match range.year {
        Some(year) => reports::monthly(pool, year)
            .await?
            .into_iter()
            .map(|m| Figures {
                key: m.period,
                values: [m.cash, m.transfer, m.rounding, m.total],
            })
            .collect(),
        None => reports::daily(pool, range.from, range.to)
            .await?
            .into_iter()
            .map(|d| Figures {
                key: d.date,
                values: [d.cash, d.transfer, d.rounding, d.total],
            })
            .collect(),
    })
}

struct CancelledLine {
    id: i64,
    receipt_no: String,
    santri_name: String,
    date: String,
    amount: String,
    reason: String,
}

struct OverpaymentLine {
    santri: String,
    amount: String,
    date: String,
    returned_on: Option<String>,
}

/// The overpayments that are still to be returned, or those that have been.
struct OverpaymentGroup {
    title: &'static str,
    total: String,
    lines: Vec<OverpaymentLine>,
}

fn overpayment_groups(found: &[Overpayment]) -> Vec<OverpaymentGroup> {
    [(false, "Belum dikembalikan"), (true, "Sudah dikembalikan")]
        .into_iter()
        .map(|(returned, title)| {
            let of_group = || found.iter().filter(move |o| o.returned == returned);
            OverpaymentGroup {
                title,
                total: format_rupiah(of_group().map(|o| o.amount).sum()),
                lines: of_group()
                    .map(|o| OverpaymentLine {
                        santri: format!("{} ({})", o.santri_name, o.nis),
                        amount: format_rupiah(o.amount),
                        date: date_label(&o.received_on),
                        returned_on: o.returned_on.as_deref().map(date_label),
                    })
                    .collect(),
            }
        })
        .collect()
}

/// Everything found for a range.
struct Recap {
    rows: Vec<Sums>,
    sum: Sums,
    cancelled: Vec<CancelledLine>,
    overpayments: Vec<OverpaymentGroup>,
    /// The query string of the file.
    csv: String,
}

#[derive(Template)]
#[template(path = "keuangan/laporan_rekap.html")]
struct RecapPage<'a> {
    user: Option<&'a CurrentUser>,
    from: String,
    to: String,
    year: String,
    error: Option<&'a str>,
    recap: Option<Recap>,
}

async fn recap(
    State(state): State<AppState>,
    user: CurrentUser,
    Query(query): Query<RecapQuery>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    let today = today(&state.pool).await?;
    let range = match range(&query, today) {
        Ok(range) => range,
        Err(error) => {
            return render(RecapPage {
                user: Some(&user),
                from: query.dari,
                to: query.sampai,
                year: query.tahun,
                error: Some(error),
                recap: None,
            });
        }
    };
    let figures = figures(&state.pool, &range).await?;
    if query.format == "csv" {
        let (name, first) = match range.year {
            Some(_) => ("rekap-bulanan", "Bulan"),
            None => ("rekap-harian", "Tanggal"),
        };
        let cells: Vec<Vec<Cell>> = figures
            .into_iter()
            .map(|line| {
                let mut row = vec![text(line.key)];
                row.extend(line.values.map(Cell::Number));
                row
            })
            .collect();
        let headers = [
            first,
            "Tunai",
            "Transfer",
            "Selisih kode unik",
            "Uang masuk",
        ];
        return download(&state.pool, name, &headers, &cells).await;
    }
    let mut all = [0; 4];
    for line in &figures {
        for (sum, value) in all.iter_mut().zip(line.values) {
            *sum += value;
        }
    }
    let rows = figures
        .into_iter()
        .map(|line| {
            let label = match range.year {
                Some(_) => clock::period_label(&line.key),
                None => date_label(&line.key),
            };
            sums(label, line.values)
        })
        .collect();
    // Cancelled payments are listed per day only.
    let cancelled = match range.year {
        Some(_) => Vec::new(),
        None => reports::cancelled(&state.pool, range.from, range.to).await?,
    };
    let cancelled = cancelled
        .into_iter()
        .map(|c| CancelledLine {
            id: c.id,
            receipt_no: c.receipt_no,
            santri_name: c.santri_name,
            date: date_label(&c.paid_on),
            amount: format_rupiah(c.amount + c.rounding),
            reason: c.reason.unwrap_or_default(),
        })
        .collect();
    let overpayments = reports::overpayments(&state.pool, range.from, range.to).await?;
    let csv = match range.year {
        Some(year) => format!("tahun={year}&format=csv"),
        None => format!("dari={}&sampai={}&format=csv", range.from, range.to),
    };
    render(RecapPage {
        user: Some(&user),
        from: range.from.to_string(),
        to: range.to.to_string(),
        year: range.year.unwrap_or(today.year()).to_string(),
        error: None,
        recap: Some(Recap {
            rows,
            sum: sums("Jumlah".to_owned(), all),
            cancelled,
            overpayments: overpayment_groups(&overpayments),
            csv,
        }),
    })
}

/// A bill on the santri's page.
pub(crate) struct BillLine {
    pub id: i64,
    pub title: String,
    pub status: &'static str,
    pub amount: String,
    pub remaining: String,
}

pub(crate) struct ReturnLine {
    pub amount: String,
    pub date: String,
    pub status: &'static str,
}

/// The finance part of a santri's page.
pub(crate) struct FinanceSection {
    /// Whether any bill is still to be paid.
    pub owes: bool,
    pub bills: Vec<BillLine>,
    pub payments: Vec<PaymentLine>,
    pub overpayments: Vec<ReturnLine>,
    pub discounts: Vec<Discount>,
}

fn return_status(returned: bool) -> &'static str {
    if returned {
        "Sudah dikembalikan"
    } else {
        "Belum dikembalikan"
    }
}

/// What is left to pay of a bill; nothing of a cancelled one.
fn owed(status: BillStatus, remaining: i64) -> i64 {
    if status.is_open() { remaining } else { 0 }
}

/// The caller checks that the user may see money.
pub(crate) async fn santri_section(pool: &SqlitePool, id: i64) -> anyhow::Result<FinanceSection> {
    let (bills, payments) = reports::santri_history(pool, id).await?;
    Ok(FinanceSection {
        owes: bills.iter().any(|bill| bill.status.is_open()),
        bills: bills
            .into_iter()
            .map(|bill| BillLine {
                id: bill.id,
                status: bill.status.label(),
                amount: format_rupiah(bill.amount),
                remaining: format_rupiah(owed(bill.status, bill.remaining())),
                title: bill.title,
            })
            .collect(),
        payments: payments.into_iter().map(payment_line).collect(),
        overpayments: reports::overpayments_of(pool, id)
            .await?
            .into_iter()
            .map(|o| ReturnLine {
                amount: format_rupiah(o.amount),
                date: date_label(&o.received_on),
                status: return_status(o.returned),
            })
            .collect(),
        discounts: fees::discounts_for(pool, id).await?,
    })
}

/// The statement of one santri: bills, payments and overpayments.
async fn santri_csv(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    let santri = santri::find(&state.pool, id)
        .await?
        .ok_or(AppError::NotFound)?;
    let (bills, payments) = reports::santri_history(&state.pool, id).await?;
    let none = || text("");
    let mut rows = Vec::new();
    for bill in bills {
        rows.push(vec![
            text("Tagihan"),
            none(),
            text(bill.title.clone()),
            none(),
            Cell::Number(bill.amount),
            Cell::Number(bill.paid_amount),
            Cell::Number(owed(bill.status, bill.remaining())),
            none(),
            none(),
            text(bill.status.label()),
        ]);
    }
    for payment in payments {
        rows.push(vec![
            text("Pembayaran"),
            text(payment.receipt_no),
            text(payment.bill_title),
            text(payment.paid_on),
            Cell::Number(payment.amount),
            none(),
            none(),
            Cell::Number(payment.rounding_amount),
            text(payment.method.label()),
            text(if payment.cancelled {
                "Dibatalkan"
            } else {
                "Sah"
            }),
        ]);
    }
    for over in reports::overpayments_of(&state.pool, id).await? {
        rows.push(vec![
            text("Kelebihan bayar"),
            none(),
            none(),
            text(over.received_on),
            Cell::Number(over.amount),
            none(),
            none(),
            none(),
            none(),
            text(return_status(over.returned)),
        ]);
    }
    // The NIS is typed by people; only plain characters go into the file name.
    let mut nis: String = santri
        .nis
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect();
    if nis.is_empty() {
        nis = id.to_string();
    }
    let headers = [
        "Jenis",
        "Nomor kuitansi",
        "Keterangan",
        "Tanggal",
        "Nominal",
        "Sudah dibayar",
        "Sisa",
        "Selisih kode unik",
        "Metode",
        "Status",
    ];
    let name = format!("keuangan-santri-{nis}");
    download(&state.pool, &name, &headers, &rows).await
}
