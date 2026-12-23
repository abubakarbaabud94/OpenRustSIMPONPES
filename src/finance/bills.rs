//! Bills (tagihan): what a santri owes for one fee in one period.
//!
//! Every open bill has a unique code, added to the amount of a bank transfer so
//! that the transfer can be told apart. No two open bills share a code.

use std::collections::HashSet;
use std::str::FromStr;

use serde_json::json;
use sqlx::{AssertSqlSafe, QueryBuilder, Sqlite, SqliteConnection, SqlitePool};
use time::OffsetDateTime;

use super::fees;
use crate::santri::{PAGE_SIZE, contains_pattern};
use crate::{audit, db};

/// The highest unique code: 4 digits.
const MAX_CODE: i64 = 9999;
/// The longest reason of a cancellation, in characters.
const MAX_REASON_CHARS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BillStatus {
    Belum,
    Sebagian,
    Lunas,
    Batal,
}

impl BillStatus {
    pub const ALL: [BillStatus; 4] = [
        BillStatus::Belum,
        BillStatus::Sebagian,
        BillStatus::Lunas,
        BillStatus::Batal,
    ];

    /// The value stored in `bills.status`.
    pub fn as_str(self) -> &'static str {
        match self {
            BillStatus::Belum => "belum",
            BillStatus::Sebagian => "sebagian",
            BillStatus::Lunas => "lunas",
            BillStatus::Batal => "batal",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            BillStatus::Belum => "Belum bayar",
            BillStatus::Sebagian => "Sebagian",
            BillStatus::Lunas => "Lunas",
            BillStatus::Batal => "Dibatalkan",
        }
    }

    /// Still to be paid, so the unique code is in use.
    pub fn is_open(self) -> bool {
        matches!(self, BillStatus::Belum | BillStatus::Sebagian)
    }
}

impl FromStr for BillStatus {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        BillStatus::ALL
            .into_iter()
            .find(|status| status.as_str() == value)
            .ok_or(())
    }
}

/// How a bill came to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BillSource {
    Otomatis,
    Manual,
}

impl BillSource {
    pub fn as_str(self) -> &'static str {
        match self {
            BillSource::Otomatis => "otomatis",
            BillSource::Manual => "manual",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            BillSource::Otomatis => "Otomatis",
            BillSource::Manual => "Manual",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Bill {
    pub id: i64,
    pub santri_id: i64,
    pub santri_name: String,
    pub nis: String,
    pub fee_type_id: i64,
    /// `YYYY-MM`.
    pub period: String,
    pub title: String,
    pub gross_amount: i64,
    pub discount_amount: i64,
    pub discount_reason: Option<String>,
    /// What has to be paid: gross minus discount.
    pub amount: i64,
    pub paid_amount: i64,
    pub status: BillStatus,
    pub unique_code: i64,
    pub source: BillSource,
}

impl Bill {
    pub fn remaining(&self) -> i64 {
        self.amount - self.paid_amount
    }

    /// The amount to transfer: what remains plus the unique code.
    pub fn transfer_amount(&self) -> i64 {
        self.remaining() + self.unique_code
    }

    /// `007`, or 4 digits from 1000 on.
    pub fn code_label(&self) -> String {
        format!("{:03}", self.unique_code)
    }
}

/// A bill to be made by [`create_in`].
#[derive(Debug)]
pub struct NewBill {
    pub santri_id: i64,
    pub fee_type_id: i64,
    pub period: String,
    pub title: String,
    /// Before the discount; more than 0.
    pub gross_amount: i64,
    pub source: BillSource,
    /// Bill the santri again although their bill for this fee type and period
    /// was cancelled. Only for one santri chosen by hand: a cancellation has to
    /// stick for group and automatic runs.
    pub reissue_cancelled: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CreateOutcome {
    Created(i64),
    /// The santri already has a bill for this fee type and period. A cancelled
    /// one counts too, unless [`NewBill::reissue_cancelled`] is set.
    AlreadyExists,
    /// The discount covers everything, so there is nothing to bill.
    Exempt,
}

/// Hands out unique codes for many new bills without reading the open bills
/// again for each. Only valid inside the `BEGIN IMMEDIATE` transaction it was
/// loaded in, and only while that transaction does nothing but add bills with
/// its codes.
#[derive(Debug)]
pub struct CodeAllocator {
    /// The codes of the bills that were open when it was loaded.
    used: HashSet<i64>,
    /// No free code below this one is left.
    next: i64,
}

impl CodeAllocator {
    pub async fn load(conn: &mut SqliteConnection) -> anyhow::Result<Self> {
        let used: Vec<i64> = sqlx::query_scalar(
            "SELECT unique_code FROM bills WHERE status IN ('belum','sebagian')",
        )
        .fetch_all(conn)
        .await?;
        Ok(Self {
            used: used.into_iter().collect(),
            next: 1,
        })
    }

    /// The smallest free code: 3 digits while there are any left.
    pub fn take(&mut self) -> anyhow::Result<i64> {
        while self.used.contains(&self.next) {
            self.next += 1;
        }
        if self.next > MAX_CODE {
            return Err(Refused("Kode unik habis").into());
        }
        let code = self.next;
        self.next += 1;
        Ok(code)
    }
}

/// The smallest code that no open bill uses. For many bills at once, use a
/// [`CodeAllocator`].
pub async fn next_code_in(conn: &mut SqliteConnection) -> anyhow::Result<i64> {
    CodeAllocator::load(conn).await?.take()
}

/// A refusal whose message is meant for the user.
#[derive(Debug)]
pub struct Refused(pub &'static str);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Refused {}

/// The statuses of the earlier bills of the same santri, fee type and period.
pub const DUPLICATE_CHECK: &str =
    "SELECT status FROM bills WHERE santri_id = ? AND fee_type_id = ? AND period = ?";

/// Adds a bill, with the santri's discount on the fee type taken off and a
/// unique code. `actor` is `None` for bills made by the program itself. Runs in
/// the caller's transaction, which must be started with `BEGIN IMMEDIATE`; the
/// caller checks the fee type's scope and writes the activity log entry.
pub async fn create_in(
    conn: &mut SqliteConnection,
    actor: Option<i64>,
    new: NewBill,
) -> anyhow::Result<CreateOutcome> {
    create(conn, actor, new, None).await
}

/// [`create_in`] for a run that makes many bills, taking the codes from `codes`.
pub async fn create_with_codes_in(
    conn: &mut SqliteConnection,
    actor: Option<i64>,
    new: NewBill,
    codes: &mut CodeAllocator,
) -> anyhow::Result<CreateOutcome> {
    create(conn, actor, new, Some(codes)).await
}

async fn create(
    conn: &mut SqliteConnection,
    actor: Option<i64>,
    new: NewBill,
    codes: Option<&mut CodeAllocator>,
) -> anyhow::Result<CreateOutcome> {
    let earlier: Vec<String> = sqlx::query_scalar(DUPLICATE_CHECK)
        .bind(new.santri_id)
        .bind(new.fee_type_id)
        .bind(&new.period)
        .fetch_all(&mut *conn)
        .await?;
    let cancelled = BillStatus::Batal.as_str();
    if earlier
        .iter()
        .any(|status| status != cancelled || !new.reissue_cancelled)
    {
        return Ok(CreateOutcome::AlreadyExists);
    }
    let discount = fees::discount_for_in(conn, new.santri_id, new.fee_type_id).await?;
    let (off, reason) = match discount {
        Some(d) => (
            fees::discount_amount(new.gross_amount, d.kind, d.value),
            Some(d.reason),
        ),
        None => (0, None),
    };
    // A percentage of a small amount can round to nothing.
    let reason = reason.filter(|_| off > 0);
    let amount = new.gross_amount - off;
    if amount == 0 {
        return Ok(CreateOutcome::Exempt);
    }
    let code = match codes {
        Some(codes) => codes.take()?,
        None => next_code_in(conn).await?,
    };
    let id = sqlx::query(
        "INSERT INTO bills(santri_id, fee_type_id, period, title, gross_amount, \
         discount_amount, discount_reason, amount, status, unique_code, source, created_by, \
         created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'belum', ?, ?, ?, ?)",
    )
    .bind(new.santri_id)
    .bind(new.fee_type_id)
    .bind(&new.period)
    .bind(&new.title)
    .bind(new.gross_amount)
    .bind(off)
    .bind(reason)
    .bind(amount)
    .bind(code)
    .bind(new.source.as_str())
    .bind(actor)
    .bind(db::timestamp(OffsetDateTime::now_utc())?)
    .execute(conn)
    .await?
    .last_insert_rowid();
    Ok(CreateOutcome::Created(id))
}

/// Works out `paid_amount` and the status again from the valid payments. A bill
/// that is open again while another open bill has taken its code gets a new one.
/// A cancelled bill stays cancelled. Runs in the caller's transaction, which must
/// be started with `BEGIN IMMEDIATE`.
pub async fn refresh_status_in(conn: &mut SqliteConnection, bill_id: i64) -> anyhow::Result<()> {
    let (amount, status, code): (i64, String, i64) =
        sqlx::query_as("SELECT amount, status, unique_code FROM bills WHERE id = ?")
            .bind(bill_id)
            .fetch_one(&mut *conn)
            .await?;
    if status == BillStatus::Batal.as_str() {
        return Ok(());
    }
    let paid: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(amount), 0) FROM payments WHERE bill_id = ? AND status = 'sah'",
    )
    .bind(bill_id)
    .fetch_one(&mut *conn)
    .await?;
    let status = if paid == 0 {
        BillStatus::Belum
    } else if paid < amount {
        BillStatus::Sebagian
    } else {
        BillStatus::Lunas
    };
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM bills \
         WHERE unique_code = ? AND status IN ('belum','sebagian') AND id <> ?)",
    )
    .bind(code)
    .bind(bill_id)
    .fetch_one(&mut *conn)
    .await?;
    let code = if status.is_open() && taken {
        next_code_in(conn).await?
    } else {
        code
    };
    // One statement, so that the bill never is open with a code in use.
    sqlx::query("UPDATE bills SET paid_amount = ?, status = ?, unique_code = ? WHERE id = ?")
        .bind(paid)
        .bind(status.as_str())
        .bind(code)
        .bind(bill_id)
        .execute(conn)
        .await?;
    Ok(())
}

/// Why a bill was not cancelled.
#[derive(Debug)]
pub enum BillError {
    NotFound,
    ReasonRequired,
    ReasonTooLong,
    AlreadyCancelled,
    /// It has valid payments.
    Paid,
    Internal(anyhow::Error),
}

impl BillError {
    /// The message for the form, if there is one.
    pub fn message(&self) -> Option<&'static str> {
        match self {
            BillError::ReasonRequired => Some("Alasan pembatalan wajib diisi"),
            BillError::ReasonTooLong => Some("Alasan pembatalan maksimal 200 karakter"),
            BillError::AlreadyCancelled => Some("Tagihan ini sudah dibatalkan"),
            BillError::Paid => Some(
                "Tagihan yang sudah dibayar tidak bisa dibatalkan. \
                 Batalkan pembayarannya dulu.",
            ),
            BillError::NotFound | BillError::Internal(_) => None,
        }
    }
}

impl From<sqlx::Error> for BillError {
    fn from(error: sqlx::Error) -> Self {
        BillError::Internal(error.into())
    }
}

impl From<anyhow::Error> for BillError {
    fn from(error: anyhow::Error) -> Self {
        BillError::Internal(error)
    }
}

/// Cancels a bill that has no valid payment.
pub async fn cancel(pool: &SqlitePool, actor: i64, id: i64, reason: &str) -> Result<(), BillError> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(BillError::ReasonRequired);
    }
    if reason.chars().count() > MAX_REASON_CHARS {
        return Err(BillError::ReasonTooLong);
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let status: String = sqlx::query_scalar("SELECT status FROM bills WHERE id = ?")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(BillError::NotFound)?;
    if status == BillStatus::Batal.as_str() {
        return Err(BillError::AlreadyCancelled);
    }
    let paid: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM payments WHERE bill_id = ? AND status = 'sah')",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    if paid {
        return Err(BillError::Paid);
    }
    sqlx::query("UPDATE bills SET status = 'batal', cancel_reason = ? WHERE id = ?")
        .bind(reason)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let detail = json!({ "reason": reason });
    audit::log(&mut *tx, Some(actor), "cancel", "bill", Some(id), detail).await?;
    tx.commit().await?;
    Ok(())
}

#[derive(sqlx::FromRow)]
struct BillRow {
    id: i64,
    santri_id: i64,
    santri_name: String,
    nis: String,
    fee_type_id: i64,
    period: String,
    title: String,
    gross_amount: i64,
    discount_amount: i64,
    discount_reason: Option<String>,
    amount: i64,
    paid_amount: i64,
    status: String,
    unique_code: i64,
    source: String,
}

impl TryFrom<BillRow> for Bill {
    type Error = anyhow::Error;

    fn try_from(row: BillRow) -> anyhow::Result<Self> {
        let status = row
            .status
            .parse()
            .map_err(|_| anyhow::anyhow!("unknown bill status: {}", row.status))?;
        let source = match row.source.as_str() {
            "otomatis" => BillSource::Otomatis,
            "manual" => BillSource::Manual,
            other => anyhow::bail!("unknown bill source: {other}"),
        };
        Ok(Bill {
            id: row.id,
            santri_id: row.santri_id,
            santri_name: row.santri_name,
            nis: row.nis,
            fee_type_id: row.fee_type_id,
            period: row.period,
            title: row.title,
            gross_amount: row.gross_amount,
            discount_amount: row.discount_amount,
            discount_reason: row.discount_reason,
            amount: row.amount,
            paid_amount: row.paid_amount,
            status,
            unique_code: row.unique_code,
            source,
        })
    }
}

const SELECT: &str = "SELECT b.id, b.santri_id, s.full_name AS santri_name, s.nis, \
    b.fee_type_id, b.period, b.title, b.gross_amount, b.discount_amount, b.discount_reason, \
    b.amount, b.paid_amount, b.status, b.unique_code, b.source \
    FROM bills b JOIN santri s ON s.id = b.santri_id";

pub async fn find(pool: &SqlitePool, id: i64) -> anyhow::Result<Option<Bill>> {
    let sql = format!("{SELECT} WHERE b.id = ?");
    let row: Option<BillRow> = sqlx::query_as(AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(pool)
        .await?;
    row.map(Bill::try_from).transpose()
}

/// Why a cancelled bill was cancelled.
pub async fn cancel_reason(pool: &SqlitePool, id: i64) -> anyhow::Result<Option<String>> {
    let reason: Option<Option<String>> =
        sqlx::query_scalar("SELECT cancel_reason FROM bills WHERE id = ?")
            .bind(id)
            .fetch_optional(pool)
            .await?;
    Ok(reason.flatten())
}

/// What [`list`] looks for. An absent or empty value does not filter.
#[derive(Debug, Clone, Default)]
pub struct BillFilter {
    /// Part of the santri's name (ignoring case) or NIS.
    pub q: Option<String>,
    /// The class the santri is in now.
    pub class_id: Option<i64>,
    pub fee_type_id: Option<i64>,
    pub period: Option<String>,
    pub status: Option<BillStatus>,
    /// Counted from 1; 0 means the first page too.
    pub page: u32,
}

fn push_conditions(query: &mut QueryBuilder<Sqlite>, filter: &BillFilter) {
    query.push(" WHERE 1");
    let q = filter.q.as_deref().map(str::trim).unwrap_or_default();
    if !q.is_empty() {
        let pattern = contains_pattern(q);
        query
            .push(" AND (s.full_name LIKE ")
            .push_bind(pattern.clone())
            .push(" ESCAPE '\\' OR s.nis LIKE ")
            .push_bind(pattern)
            .push(" ESCAPE '\\')");
    }
    for (column, id) in [
        (" AND s.class_id = ", filter.class_id),
        (" AND b.fee_type_id = ", filter.fee_type_id),
    ] {
        if let Some(id) = id {
            query.push(column).push_bind(id);
        }
    }
    if let Some(period) = filter.period.as_deref().filter(|p| !p.is_empty()) {
        query.push(" AND b.period = ").push_bind(period.to_owned());
    }
    if let Some(status) = filter.status {
        query.push(" AND b.status = ").push_bind(status.as_str());
    }
}

/// One page of bills, newest period first and then by name, and how many match
/// in all.
pub async fn list(pool: &SqlitePool, filter: &BillFilter) -> anyhow::Result<(Vec<Bill>, u64)> {
    let mut count =
        QueryBuilder::new("SELECT COUNT(*) FROM bills b JOIN santri s ON s.id = b.santri_id");
    push_conditions(&mut count, filter);
    let total: i64 = count.build_query_scalar().fetch_one(pool).await?;

    let mut query = QueryBuilder::new(SELECT);
    push_conditions(&mut query, filter);
    let offset = i64::from(filter.page.max(1) - 1) * i64::from(PAGE_SIZE);
    query
        .push(" ORDER BY b.period DESC, s.full_name COLLATE NOCASE, b.id LIMIT ")
        .push_bind(PAGE_SIZE)
        .push(" OFFSET ")
        .push_bind(offset);
    let rows: Vec<BillRow> = query.build_query_as().fetch_all(pool).await?;
    let bills = rows
        .into_iter()
        .map(Bill::try_from)
        .collect::<anyhow::Result<_>>()?;
    Ok((bills, total.try_into()?))
}

/// The bills a santri still has to pay, oldest first.
pub async fn open_for_santri(pool: &SqlitePool, santri_id: i64) -> anyhow::Result<Vec<Bill>> {
    open_for_santri_in(&mut *pool.acquire().await?, santri_id).await
}

/// [`open_for_santri`] on a connection, so that it can be part of a transaction.
pub async fn open_for_santri_in(
    conn: &mut SqliteConnection,
    santri_id: i64,
) -> anyhow::Result<Vec<Bill>> {
    let sql = format!(
        "{SELECT} WHERE b.santri_id = ? AND b.status IN ('belum','sebagian') \
         ORDER BY b.period, b.id"
    );
    let rows: Vec<BillRow> = sqlx::query_as(AssertSqlSafe(sql))
        .bind(santri_id)
        .fetch_all(conn)
        .await?;
    rows.into_iter().map(Bill::try_from).collect()
}

/// These bills, those of one santri together and then in id order.
pub async fn by_ids_in(conn: &mut SqliteConnection, ids: &[i64]) -> anyhow::Result<Vec<Bill>> {
    // One parameter however many ids there are.
    let sql = format!(
        "{SELECT} WHERE b.id IN (SELECT value FROM json_each(?)) ORDER BY b.santri_id, b.id"
    );
    let rows: Vec<BillRow> = sqlx::query_as(AssertSqlSafe(sql))
        .bind(serde_json::to_string(ids)?)
        .fetch_all(conn)
        .await?;
    rows.into_iter().map(Bill::try_from).collect()
}

/// Every bill of a santri, cancelled ones too, oldest first.
pub async fn all_for_santri(pool: &SqlitePool, santri_id: i64) -> anyhow::Result<Vec<Bill>> {
    let sql = format!("{SELECT} WHERE b.santri_id = ? ORDER BY b.period, b.id");
    let rows: Vec<BillRow> = sqlx::query_as(AssertSqlSafe(sql))
        .bind(santri_id)
        .fetch_all(pool)
        .await?;
    rows.into_iter().map(Bill::try_from).collect()
}

/// The open bills that a transfer of `received` pays exactly, see
/// [`Bill::transfer_amount`].
pub async fn open_by_transfer_amount(
    pool: &SqlitePool,
    received: i64,
) -> anyhow::Result<Vec<Bill>> {
    let sql = format!(
        "{SELECT} WHERE b.status IN ('belum','sebagian') \
         AND b.amount - b.paid_amount + b.unique_code = ? \
         ORDER BY s.full_name COLLATE NOCASE, b.period, b.id"
    );
    let rows: Vec<BillRow> = sqlx::query_as(AssertSqlSafe(sql))
        .bind(received)
        .fetch_all(pool)
        .await?;
    rows.into_iter().map(Bill::try_from).collect()
}

/// The title of the santri's bill for a fee type and period that is not
/// cancelled, if there is one.
pub async fn title_of(
    pool: &SqlitePool,
    santri_id: i64,
    fee_type_id: i64,
    period: &str,
) -> anyhow::Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "SELECT title FROM bills \
         WHERE santri_id = ? AND fee_type_id = ? AND period = ? AND status <> 'batal'",
    )
    .bind(santri_id)
    .bind(fee_type_id)
    .bind(period)
    .fetch_optional(pool)
    .await?)
}
