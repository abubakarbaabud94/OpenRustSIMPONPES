//! Payments of bills: cash, and transfers recorded without a proof. A payment is
//! never deleted; a mistake is corrected by cancelling it.

use serde_json::json;
use sqlx::{AssertSqlSafe, SqliteConnection, SqlitePool};
use time::{Date, OffsetDateTime};

use super::bills::{self, BillStatus, Refused};
use super::money;
use crate::{audit, db, wa::notify};

const ENTITY: &str = "payment";
/// The longest reason of a cancellation, in characters.
const MAX_REASON_CHARS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Tunai,
    Transfer,
}

impl Method {
    /// The value stored in `payments.method`.
    pub fn as_str(self) -> &'static str {
        match self {
            Method::Tunai => "tunai",
            Method::Transfer => "transfer",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Method::Tunai => "Tunai",
            Method::Transfer => "Transfer",
        }
    }
}

/// A payment to be stored by [`record_in`].
#[derive(Debug, Clone)]
pub struct NewPayment {
    pub bill_id: i64,
    /// What it takes off the bill; more than 0.
    pub amount: i64,
    /// The unique-code difference of a transfer; does not reduce the bill.
    pub rounding_amount: i64,
    pub method: Method,
    /// The local date the money was received.
    pub paid_on: Date,
    pub proof_id: Option<i64>,
    /// Makes a form that is sent twice store one payment.
    pub form_token: Option<String>,
    pub note: Option<String>,
}

/// Why a payment was not stored or not cancelled.
#[derive(Debug)]
pub enum PaymentError {
    /// No such bill or payment.
    NotFound,
    BillPaid,
    BillCancelled,
    /// More than the bill's remaining amount, which is given.
    Overpaid(i64),
    /// The form token was used by the payment with this id.
    Duplicate(i64),
    ReasonRequired,
    ReasonTooLong,
    AlreadyCancelled,
    Internal(anyhow::Error),
}

impl PaymentError {
    /// The message for the form, if there is one.
    pub fn message(&self) -> Option<String> {
        let message = match self {
            PaymentError::BillPaid => "Tagihan ini sudah lunas",
            PaymentError::BillCancelled => "Tagihan ini sudah dibatalkan",
            PaymentError::Overpaid(remaining) => {
                return Some(format!(
                    "Nominal melebihi sisa tagihan {}",
                    money::format_rupiah(*remaining)
                ));
            }
            PaymentError::ReasonRequired => "Alasan pembatalan wajib diisi",
            PaymentError::ReasonTooLong => "Alasan pembatalan maksimal 200 karakter",
            PaymentError::AlreadyCancelled => "Pembayaran ini sudah dibatalkan",
            // A cancellation can reopen a bill when no code is left.
            PaymentError::Internal(error) => error.downcast_ref::<Refused>()?.0,
            PaymentError::NotFound | PaymentError::Duplicate(_) => return None,
        };
        Some(message.to_owned())
    }
}

impl From<sqlx::Error> for PaymentError {
    fn from(error: sqlx::Error) -> Self {
        PaymentError::Internal(error.into())
    }
}

impl From<anyhow::Error> for PaymentError {
    fn from(error: anyhow::Error) -> Self {
        PaymentError::Internal(error)
    }
}

/// The next `KW-<year>-<seq>`: one more than the highest number of that year,
/// cancelled payments included.
async fn next_receipt_in(conn: &mut SqliteConnection, year: i32) -> anyhow::Result<String> {
    let prefix = format!("KW-{year:04}-");
    // As numbers, so that the order does not depend on how they are padded.
    let last: Option<i64> = sqlx::query_scalar(
        "SELECT MAX(CAST(substr(receipt_no, length(?1) + 1) AS INTEGER)) FROM payments \
         WHERE substr(receipt_no, 1, length(?1)) = ?1",
    )
    .bind(&prefix)
    .fetch_one(conn)
    .await?;
    Ok(format!("{prefix}{:06}", last.unwrap_or(0) + 1))
}

/// Stores a payment with its receipt number, updates the bill and writes the
/// activity log entry; returns the payment id. Runs in the caller's transaction,
/// which must be started with `BEGIN IMMEDIATE`, so that nobody else can pay the
/// same bill in between. The caller rolls back on any error.
pub async fn record_in(
    conn: &mut SqliteConnection,
    actor: i64,
    new: NewPayment,
) -> Result<i64, PaymentError> {
    // Before the bill is looked at: the first sending may have paid it in full.
    if let Some(token) = &new.form_token {
        let existing: Option<i64> =
            sqlx::query_scalar("SELECT id FROM payments WHERE form_token = ?")
                .bind(token)
                .fetch_optional(&mut *conn)
                .await?;
        if let Some(id) = existing {
            return Err(PaymentError::Duplicate(id));
        }
    }
    let (amount, paid, status): (i64, i64, String) =
        sqlx::query_as("SELECT amount, paid_amount, status FROM bills WHERE id = ?")
            .bind(new.bill_id)
            .fetch_optional(&mut *conn)
            .await?
            .ok_or(PaymentError::NotFound)?;
    if status == BillStatus::Batal.as_str() {
        return Err(PaymentError::BillCancelled);
    }
    if status == BillStatus::Lunas.as_str() {
        return Err(PaymentError::BillPaid);
    }
    if new.amount > amount - paid {
        return Err(PaymentError::Overpaid(amount - paid));
    }
    let receipt_no = next_receipt_in(conn, new.paid_on.year()).await?;
    let id = sqlx::query(
        "INSERT INTO payments(receipt_no, bill_id, amount, rounding_amount, method, paid_on, \
         proof_id, form_token, note, received_by, created_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&receipt_no)
    .bind(new.bill_id)
    .bind(new.amount)
    .bind(new.rounding_amount)
    .bind(new.method.as_str())
    .bind(new.paid_on.to_string())
    .bind(new.proof_id)
    .bind(new.form_token)
    .bind(new.note)
    .bind(actor)
    .bind(db::timestamp(OffsetDateTime::now_utc())?)
    .execute(&mut *conn)
    .await?
    .last_insert_rowid();
    bills::refresh_status_in(conn, new.bill_id).await?;
    let detail = json!({
        "bill_id": new.bill_id,
        "amount": new.amount,
        "rounding": new.rounding_amount,
        "method": new.method.as_str(),
        "receipt_no": receipt_no,
    });
    audit::log(&mut *conn, Some(actor), "create", ENTITY, Some(id), detail).await?;
    notify::payment_recorded_in(conn, id).await?;
    Ok(id)
}

/// Cancels a valid payment, so that it no longer counts towards its bill.
pub async fn cancel(
    pool: &SqlitePool,
    actor: i64,
    id: i64,
    reason: &str,
) -> Result<(), PaymentError> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(PaymentError::ReasonRequired);
    }
    if reason.chars().count() > MAX_REASON_CHARS {
        return Err(PaymentError::ReasonTooLong);
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let (bill_id, receipt_no, status): (i64, String, String) =
        sqlx::query_as("SELECT bill_id, receipt_no, status FROM payments WHERE id = ?")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(PaymentError::NotFound)?;
    if status == "batal" {
        return Err(PaymentError::AlreadyCancelled);
    }
    sqlx::query(
        "UPDATE payments SET status = 'batal', cancel_reason = ?, cancelled_by = ?, \
         cancelled_at = ? WHERE id = ?",
    )
    .bind(reason)
    .bind(actor)
    .bind(db::timestamp(OffsetDateTime::now_utc())?)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    bills::refresh_status_in(&mut tx, bill_id).await?;
    let detail = json!({ "bill_id": bill_id, "receipt_no": receipt_no, "reason": reason });
    audit::log(&mut *tx, Some(actor), "cancel", ENTITY, Some(id), detail).await?;
    tx.commit().await?;
    Ok(())
}

/// A stored payment with the names that go with it.
#[derive(Debug, Clone)]
pub struct Payment {
    pub id: i64,
    pub receipt_no: String,
    pub bill_id: i64,
    pub bill_title: String,
    pub santri_id: i64,
    pub santri_name: String,
    pub nis: String,
    /// The class the santri is in now.
    pub class_name: Option<String>,
    pub amount: i64,
    pub rounding_amount: i64,
    pub method: Method,
    /// `YYYY-MM-DD`.
    pub paid_on: String,
    pub note: Option<String>,
    /// The transfer proof this payment came from.
    pub proof_id: Option<i64>,
    pub cancelled: bool,
    pub cancel_reason: Option<String>,
    pub received_by_name: String,
    /// What was left of the bill after this payment and the earlier valid ones.
    pub remaining_after: i64,
}

#[derive(sqlx::FromRow)]
struct PaymentRow {
    id: i64,
    receipt_no: String,
    bill_id: i64,
    bill_title: String,
    santri_id: i64,
    santri_name: String,
    nis: String,
    class_name: Option<String>,
    amount: i64,
    rounding_amount: i64,
    method: String,
    paid_on: String,
    note: Option<String>,
    proof_id: Option<i64>,
    status: String,
    cancel_reason: Option<String>,
    received_by_name: String,
    remaining_after: i64,
}

impl TryFrom<PaymentRow> for Payment {
    type Error = anyhow::Error;

    fn try_from(row: PaymentRow) -> anyhow::Result<Self> {
        let method = match row.method.as_str() {
            "tunai" => Method::Tunai,
            "transfer" => Method::Transfer,
            other => anyhow::bail!("unknown payment method: {other}"),
        };
        Ok(Payment {
            id: row.id,
            receipt_no: row.receipt_no,
            bill_id: row.bill_id,
            bill_title: row.bill_title,
            santri_id: row.santri_id,
            santri_name: row.santri_name,
            nis: row.nis,
            class_name: row.class_name,
            amount: row.amount,
            rounding_amount: row.rounding_amount,
            method,
            paid_on: row.paid_on,
            note: row.note,
            proof_id: row.proof_id,
            cancelled: row.status == "batal",
            cancel_reason: row.cancel_reason,
            received_by_name: row.received_by_name,
            remaining_after: row.remaining_after,
        })
    }
}

const SELECT: &str = "SELECT p.id, p.receipt_no, p.bill_id, b.title AS bill_title, \
    b.santri_id, s.full_name AS santri_name, s.nis, c.name AS class_name, p.amount, \
    p.rounding_amount, p.method, p.paid_on, p.note, p.proof_id, p.status, p.cancel_reason, \
    u.full_name AS received_by_name, \
    b.amount - (SELECT COALESCE(SUM(e.amount), 0) FROM payments e \
        WHERE e.bill_id = p.bill_id AND e.status = 'sah' AND e.id <= p.id) AS remaining_after \
    FROM payments p \
    JOIN bills b ON b.id = p.bill_id \
    JOIN santri s ON s.id = b.santri_id \
    LEFT JOIN classes c ON c.id = s.class_id \
    JOIN users u ON u.id = p.received_by";

async fn select(pool: &SqlitePool, rest: &str, id: i64) -> anyhow::Result<Vec<Payment>> {
    let sql = format!("{SELECT} {rest}");
    let rows: Vec<PaymentRow> = sqlx::query_as(AssertSqlSafe(sql))
        .bind(id)
        .fetch_all(pool)
        .await?;
    rows.into_iter().map(Payment::try_from).collect()
}

pub async fn find(pool: &SqlitePool, id: i64) -> anyhow::Result<Option<Payment>> {
    Ok(select(pool, "WHERE p.id = ?", id).await?.pop())
}

/// Every payment of a bill, cancelled ones too, oldest first.
pub async fn for_bill(pool: &SqlitePool, bill_id: i64) -> anyhow::Result<Vec<Payment>> {
    select(pool, "WHERE p.bill_id = ? ORDER BY p.id", bill_id).await
}

/// Every payment made with a transfer proof, cancelled ones too.
pub async fn for_proof(pool: &SqlitePool, proof_id: i64) -> anyhow::Result<Vec<Payment>> {
    select(pool, "WHERE p.proof_id = ? ORDER BY p.id", proof_id).await
}

/// Every payment of a santri, cancelled ones too, newest first.
pub async fn for_santri(pool: &SqlitePool, santri_id: i64) -> anyhow::Result<Vec<Payment>> {
    select(
        pool,
        "WHERE b.santri_id = ? ORDER BY p.paid_on DESC, p.id DESC",
        santri_id,
    )
    .await
}
