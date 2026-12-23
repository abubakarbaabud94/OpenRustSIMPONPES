//! Report figures and CSV files.
//!
//! Money received counts valid payments only, by the local date on which it was
//! received (`paid_on`): the amount that went to the bill plus the unique-code
//! rounding. Money to be given back is not income and is listed on its own.

use std::cmp::Reverse;

use sqlx::{AssertSqlSafe, QueryBuilder, SqlitePool};
use time::Date;

use super::bills::{self, Bill};
use super::payments::{self, Payment};
use super::{clock, settings};

/// An absent value does not filter.
#[derive(Debug, Clone, Default)]
pub struct ArrearsFilter {
    /// The class the santri is in now.
    pub class_id: Option<i64>,
    /// The room the santri is in now.
    pub room_id: Option<i64>,
    pub fee_type_id: Option<i64>,
    /// The last billing period to include; the current local one when absent.
    pub up_to_period: Option<String>,
}

/// One bill that is not paid in full.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ArrearsRow {
    pub santri_id: i64,
    pub nis: String,
    pub name: String,
    pub class: Option<String>,
    pub room: Option<String>,
    pub bill_title: String,
    /// `YYYY-MM`.
    pub period: String,
    pub remaining: i64,
}

/// The rows of one santri.
#[derive(Debug)]
pub struct ArrearsGroup<'a> {
    pub rows: &'a [ArrearsRow],
    pub remaining: i64,
}

/// The rows of [`arrears`] per santri, in the same order.
pub fn by_santri(rows: &[ArrearsRow]) -> Vec<ArrearsGroup<'_>> {
    rows.chunk_by(|a, b| a.santri_id == b.santri_id)
        .map(|rows| ArrearsGroup {
            rows,
            remaining: rows.iter().map(|row| row.remaining).sum(),
        })
        .collect()
}

/// Every open bill that matches, and what remains of all of them together. The
/// bills of a santri are next to each other, oldest first; the santri who owes
/// the most comes first, then by name.
///
/// Not paged here: open bills have distinct unique codes, so there are never
/// more than 9.999 of them.
pub async fn arrears(
    pool: &SqlitePool,
    filter: &ArrearsFilter,
) -> anyhow::Result<(Vec<ArrearsRow>, i64)> {
    let up_to = match &filter.up_to_period {
        Some(period) => period.clone(),
        None => clock::period_of(clock::local_today(settings::zone(pool).await?)),
    };
    let mut query = QueryBuilder::new(
        "SELECT b.santri_id, s.nis, s.full_name AS name, c.name AS class, r.name AS room, \
         b.title AS bill_title, b.period, b.amount - b.paid_amount AS remaining \
         FROM bills b JOIN santri s ON s.id = b.santri_id \
         LEFT JOIN classes c ON c.id = s.class_id \
         LEFT JOIN rooms r ON r.id = s.room_id \
         WHERE b.status IN ('belum','sebagian') AND b.amount > b.paid_amount AND b.period <= ",
    );
    query.push_bind(up_to);
    for (column, id) in [
        (" AND s.class_id = ", filter.class_id),
        (" AND s.room_id = ", filter.room_id),
        (" AND b.fee_type_id = ", filter.fee_type_id),
    ] {
        if let Some(id) = id {
            query.push(column).push_bind(id);
        }
    }
    query.push(" ORDER BY b.santri_id, b.period, b.id");
    let rows: Vec<ArrearsRow> = query.build_query_as().fetch_all(pool).await?;

    let mut groups = by_santri(&rows);
    groups.sort_by_cached_key(|group| {
        let first = &group.rows[0];
        (
            Reverse(group.remaining),
            first.name.to_lowercase(),
            first.santri_id,
        )
    });
    let total = groups.iter().map(|group| group.remaining).sum();
    let sorted = groups
        .iter()
        .flat_map(|group| group.rows.iter().cloned())
        .collect();
    Ok((sorted, total))
}

/// The money received on one day.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct DayTotal {
    /// `YYYY-MM-DD`.
    pub date: String,
    pub cash: i64,
    /// Without the rounding.
    pub transfer: i64,
    pub rounding: i64,
    /// Cash, transfer and rounding together.
    pub total: i64,
}

/// The money received in one month.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct MonthTotal {
    /// `YYYY-MM`.
    pub period: String,
    pub cash: i64,
    pub transfer: i64,
    pub rounding: i64,
    pub total: i64,
}

const SUMS: &str = "SUM(CASE WHEN method = 'tunai' THEN amount ELSE 0 END) AS cash, \
    SUM(CASE WHEN method = 'transfer' THEN amount ELSE 0 END) AS transfer, \
    SUM(rounding_amount) AS rounding, SUM(amount + rounding_amount) AS total \
    FROM payments WHERE status = 'sah' AND paid_on BETWEEN ? AND ?";

/// The days from `from` to `to` on which money was received, oldest first.
pub async fn daily(pool: &SqlitePool, from: Date, to: Date) -> anyhow::Result<Vec<DayTotal>> {
    let sql = format!("SELECT paid_on AS date, {SUMS} GROUP BY paid_on ORDER BY paid_on");
    Ok(sqlx::query_as(AssertSqlSafe(sql))
        .bind(from.to_string())
        .bind(to.to_string())
        .fetch_all(pool)
        .await?)
}

/// The months of a year in which money was received, oldest first.
pub async fn monthly(pool: &SqlitePool, year: i32) -> anyhow::Result<Vec<MonthTotal>> {
    let sql = format!("SELECT substr(paid_on, 1, 7) AS period, {SUMS} GROUP BY 1 ORDER BY 1");
    Ok(sqlx::query_as(AssertSqlSafe(sql))
        .bind(format!("{year:04}-01-01"))
        .bind(format!("{year:04}-12-31"))
        .fetch_all(pool)
        .await?)
}

/// A cancelled payment, shown next to the recap but never counted.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct CancelledPayment {
    pub id: i64,
    pub receipt_no: String,
    pub santri_name: String,
    /// `YYYY-MM-DD`.
    pub paid_on: String,
    pub amount: i64,
    pub rounding: i64,
    pub reason: Option<String>,
}

/// The cancelled payments that were dated from `from` to `to`, oldest first.
pub async fn cancelled(
    pool: &SqlitePool,
    from: Date,
    to: Date,
) -> anyhow::Result<Vec<CancelledPayment>> {
    Ok(sqlx::query_as(
        "SELECT p.id, p.receipt_no, s.full_name AS santri_name, p.paid_on, p.amount, \
         p.rounding_amount AS rounding, p.cancel_reason AS reason \
         FROM payments p JOIN bills b ON b.id = p.bill_id JOIN santri s ON s.id = b.santri_id \
         WHERE p.status = 'batal' AND p.paid_on BETWEEN ? AND ? ORDER BY p.paid_on, p.id",
    )
    .bind(from.to_string())
    .bind(to.to_string())
    .fetch_all(pool)
    .await?)
}

/// Money that was transferred on top of what was owed.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Overpayment {
    pub santri_name: String,
    pub nis: String,
    pub amount: i64,
    /// The date of the transfer it came with, `YYYY-MM-DD`.
    pub received_on: String,
    pub returned: bool,
    /// `YYYY-MM-DD`.
    pub returned_on: Option<String>,
}

/// A refund has no date of its own: it has that of the payments of its proof, or
/// without any payment the local date it was recorded on. The first parameter is
/// the zone's offset, such as `+7 hours`.
const OVERPAYMENTS: &str = "SELECT * FROM (SELECT r.id, r.santri_id, s.full_name AS santri_name, \
    s.nis, r.amount, \
    COALESCE((SELECT MIN(p.paid_on) FROM payments p WHERE p.proof_id = r.proof_id), \
        date(r.created_at, ?)) AS received_on, \
    r.status = 'sudah_dikembalikan' AS returned, r.returned_on \
    FROM refunds r JOIN santri s ON s.id = r.santri_id)";

/// The offset of the pondok's zone as SQLite's `date()` takes it.
async fn zone_modifier(pool: &SqlitePool) -> anyhow::Result<String> {
    let offset = settings::zone(pool).await?.offset();
    Ok(format!("+{} hours", offset.whole_hours()))
}

/// The overpayments that came in from `from` to `to`, oldest first.
pub async fn overpayments(
    pool: &SqlitePool,
    from: Date,
    to: Date,
) -> anyhow::Result<Vec<Overpayment>> {
    let sql = format!("{OVERPAYMENTS} WHERE received_on BETWEEN ? AND ? ORDER BY received_on, id");
    Ok(sqlx::query_as(AssertSqlSafe(sql))
        .bind(zone_modifier(pool).await?)
        .bind(from.to_string())
        .bind(to.to_string())
        .fetch_all(pool)
        .await?)
}

pub async fn overpayments_of(
    pool: &SqlitePool,
    santri_id: i64,
) -> anyhow::Result<Vec<Overpayment>> {
    let sql = format!("{OVERPAYMENTS} WHERE santri_id = ? ORDER BY received_on, id");
    Ok(sqlx::query_as(AssertSqlSafe(sql))
        .bind(zone_modifier(pool).await?)
        .bind(santri_id)
        .fetch_all(pool)
        .await?)
}

/// All bills of a santri (oldest period first) and all their payments (newest
/// first), cancelled ones too.
pub async fn santri_history(
    pool: &SqlitePool,
    santri_id: i64,
) -> anyhow::Result<(Vec<Bill>, Vec<Payment>)> {
    Ok((
        bills::all_for_santri(pool, santri_id).await?,
        payments::for_santri(pool, santri_id).await?,
    ))
}

/// The figures on the finance home page.
#[derive(Debug, sqlx::FromRow)]
pub struct Summary {
    pub received_today: i64,
    pub received_this_month: i64,
    /// As [`arrears`] up to the current period.
    pub arrears: i64,
    pub santri_in_arrears: i64,
    pub waiting_transfers: i64,
    pub to_return: i64,
}

pub async fn summary(pool: &SqlitePool, today: Date) -> anyhow::Result<Summary> {
    let period = clock::period_of(today);
    Ok(sqlx::query_as(
        "SELECT \
         (SELECT COALESCE(SUM(amount + rounding_amount), 0) FROM payments \
            WHERE status = 'sah' AND paid_on = ?1) AS received_today, \
         (SELECT COALESCE(SUM(amount + rounding_amount), 0) FROM payments \
            WHERE status = 'sah' AND paid_on BETWEEN ?2 || '-01' AND ?2 || '-31') \
            AS received_this_month, \
         o.arrears, o.santri_in_arrears, \
         (SELECT COUNT(*) FROM transfer_proofs WHERE status = 'menunggu') AS waiting_transfers, \
         (SELECT COALESCE(SUM(amount), 0) FROM refunds WHERE status = 'harus_dikembalikan') \
            AS to_return \
         FROM (SELECT COALESCE(SUM(amount - paid_amount), 0) AS arrears, \
            COUNT(DISTINCT santri_id) AS santri_in_arrears FROM bills \
            WHERE status IN ('belum','sebagian') AND amount > paid_amount AND period <= ?2) o",
    )
    .bind(today.to_string())
    .bind(period)
    .fetch_one(pool)
    .await?)
}

/// One CSV field.
#[derive(Debug, Clone)]
pub enum Cell {
    Text(String),
    /// Written as plain digits.
    Number(i64),
}

/// Appends a text field. A leading `'` keeps a spreadsheet from reading typed
/// text as a formula.
fn push_text(out: &mut String, text: &str) {
    let formula = text.starts_with(['=', '+', '-', '@', '\t', '\r']);
    let guard = if formula { "'" } else { "" };
    if text.contains([';', '"', '\r', '\n']) {
        let doubled = text.replace('"', "\"\"");
        out.push_str(&format!("\"{guard}{doubled}\""));
    } else {
        out.push_str(guard);
        out.push_str(text);
    }
}

/// A CSV file as spreadsheets in Indonesia open it: UTF-8 with BOM, `;` between
/// fields and CRLF line ends.
pub fn to_csv(headers: &[&str], rows: &[Vec<Cell>]) -> Vec<u8> {
    let mut out = String::from('\u{feff}');
    for (index, header) in headers.iter().enumerate() {
        if index > 0 {
            out.push(';');
        }
        push_text(&mut out, header);
    }
    out.push_str("\r\n");
    for row in rows {
        for (index, cell) in row.iter().enumerate() {
            if index > 0 {
                out.push(';');
            }
            match cell {
                Cell::Text(text) => push_text(&mut out, text),
                Cell::Number(number) => out.push_str(&number.to_string()),
            }
        }
        out.push_str("\r\n");
    }
    out.into_bytes()
}
