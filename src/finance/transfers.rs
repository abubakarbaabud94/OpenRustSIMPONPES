//! Transfer proofs: photos of bank transfers waiting to be checked, the matcher
//! that finds which bill an amount belongs to, and the money that has to be
//! given back when more was transferred than was owed.
//!
//! A proof is decided once: accepted, which records the payments, or rejected.

use std::path::{Path, PathBuf};

use serde_json::json;
use sqlx::{AssertSqlSafe, SqliteConnection, SqlitePool};
use time::{Date, Month, OffsetDateTime};

use super::bills::{self, Bill, BillStatus};
use super::payments::{self, Method, NewPayment, PaymentError};
use super::{clock, money, settings};
use crate::app::AppState;
use crate::santri::PAGE_SIZE;
use crate::{audit, db, wa::notify};

const ENTITY: &str = "transfer_proof";
/// The largest photo, in bytes.
pub const MAX_PHOTO_BYTES: usize = 5 * 1024 * 1024;
/// The most that can be recorded as a rounding (unique-code) difference.
pub const MAX_ROUNDING: i64 = 9999;
/// The largest amount that can be received, as for every amount that is typed.
const MAX_AMOUNT: i64 = 1_000_000_000;
/// The longest reason of a rejection, in characters.
const MAX_REASON_CHARS: usize = 200;
/// The folder of the photos, below `uploads`.
pub(crate) const FOLDER: &str = "bukti";

/// The image types that are accepted: file extension and `Content-Type`.
const TYPES: [(&str, &str); 3] = [
    ("jpg", "image/jpeg"),
    ("png", "image/png"),
    ("webp", "image/webp"),
];

/// The extension for the content of a file, told by its first bytes.
fn extension_of(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpg")
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("webp")
    } else {
        None
    }
}

/// Why a photo was not stored.
#[derive(Debug)]
pub enum ProofError {
    TooLarge,
    NotImage,
    Internal(anyhow::Error),
}

impl ProofError {
    /// The message for the form, if there is one.
    pub fn message(&self) -> Option<&'static str> {
        match self {
            ProofError::TooLarge => Some("Foto terlalu besar (maksimal 5 MB)"),
            ProofError::NotImage => Some("File harus berupa foto (JPG, PNG, atau WebP)"),
            ProofError::Internal(_) => None,
        }
    }
}

impl From<sqlx::Error> for ProofError {
    fn from(error: sqlx::Error) -> Self {
        ProofError::Internal(error.into())
    }
}

impl From<anyhow::Error> for ProofError {
    fn from(error: anyhow::Error) -> Self {
        ProofError::Internal(error)
    }
}

impl From<std::io::Error> for ProofError {
    fn from(error: std::io::Error) -> Self {
        ProofError::Internal(anyhow::Error::from(error).context("gagal menyimpan foto bukti"))
    }
}

/// The extension of a photo that may be stored, or why it may not.
pub(crate) fn check_photo(bytes: &[u8]) -> Result<&'static str, ProofError> {
    if bytes.len() > MAX_PHOTO_BYTES {
        return Err(ProofError::TooLarge);
    }
    extension_of(bytes).ok_or(ProofError::NotImage)
}

/// Stores the photo of a transfer as a proof waiting to be checked, and returns
/// its id. `source` is `manual` or `wa`; `actor` is `None` when no user sent it.
pub async fn store_proof(
    state: &AppState,
    actor: Option<i64>,
    santri_id: Option<i64>,
    guardian_id: Option<i64>,
    source: &str,
    bytes: &[u8],
) -> Result<i64, ProofError> {
    let extension = check_photo(bytes)?;
    let folder = state.data_dir.uploads.join(FOLDER);
    tokio::fs::create_dir_all(&folder).await?;
    // The name is made here, so nothing a sender says ends up in a path.
    let id = format!("{:032x}", rand::random::<u128>());
    let file_name = format!("{id}.{extension}");
    let path = folder.join(&file_name);
    // Renamed only when complete, so that no half-written photo is ever shown.
    let temporary = folder.join(format!("{id}.tmp"));
    let written = async {
        tokio::fs::write(&temporary, bytes).await?;
        tokio::fs::rename(&temporary, &path).await
    }
    .await;
    if let Err(error) = written {
        remove(&temporary).await;
        return Err(error.into());
    }
    let stored = insert(
        &state.pool,
        actor,
        santri_id,
        guardian_id,
        source,
        &file_name,
    )
    .await;
    if stored.is_err() {
        remove(&path).await;
    }
    Ok(stored?)
}

/// Removes a file that is not wanted after all; a failure is only reported.
async fn remove(path: &Path) {
    if let Err(error) = tokio::fs::remove_file(path).await
        && error.kind() != std::io::ErrorKind::NotFound
    {
        say_error!("failed to delete {}: {error}", path.display());
    }
}

async fn insert(
    pool: &SqlitePool,
    actor: Option<i64>,
    santri_id: Option<i64>,
    guardian_id: Option<i64>,
    source: &str,
    file_name: &str,
) -> anyhow::Result<i64> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let id = sqlx::query(
        "INSERT INTO transfer_proofs(santri_id, guardian_id, file_name, source, uploaded_by, \
         created_at) VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(santri_id)
    .bind(guardian_id)
    .bind(file_name)
    .bind(source)
    .bind(actor)
    .bind(db::timestamp(OffsetDateTime::now_utc())?)
    .execute(&mut *tx)
    .await?
    .last_insert_rowid();
    let detail = json!({ "santri_id": santri_id, "source": source });
    audit::log(&mut *tx, actor, "create", ENTITY, Some(id), detail).await?;
    tx.commit().await?;
    Ok(id)
}

/// Where the photo of a proof is and its `Content-Type`. `None` if there is no
/// such proof, or its stored name is not one that [`store_proof`] gives.
pub async fn photo(state: &AppState, id: i64) -> anyhow::Result<Option<(PathBuf, &'static str)>> {
    let name: Option<String> =
        sqlx::query_scalar("SELECT file_name FROM transfer_proofs WHERE id = ?")
            .bind(id)
            .fetch_optional(&state.pool)
            .await?;
    let Some(name) = name else {
        return Ok(None);
    };
    let Some((stem, extension)) = name.split_once('.') else {
        return Ok(None);
    };
    let hex = stem.len() == 32 && stem.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    let found = TYPES.into_iter().find(|(known, _)| *known == extension);
    Ok(found
        .filter(|_| hex)
        .map(|(_, kind)| (state.data_dir.uploads.join(FOLDER).join(&name), kind)))
}

/// The open bills that a transfer of `received` pays exactly: what remains plus
/// the unique code.
pub async fn matches(pool: &SqlitePool, received: i64) -> anyhow::Result<Vec<Bill>> {
    bills::open_by_transfer_amount(pool, received).await
}

/// What to do with the part of a transfer that no bill takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leftover {
    /// The unique-code difference, kept with the first payment.
    Rounding,
    /// To be given back.
    Refund,
}

/// The decision to accept a proof.
#[derive(Debug, Clone)]
pub struct Acceptance {
    pub received_amount: i64,
    pub santri_id: i64,
    /// (bill id, how much it takes off that bill). Zero amounts are left out.
    /// None at all is only possible with [`Leftover::Refund`].
    pub allocations: Vec<(i64, i64)>,
    /// Only matters when the allocations leave something over.
    pub leftover: Leftover,
    /// The local date of the transfer; today when `None`.
    pub paid_on: Option<Date>,
}

/// Why a proof was not decided, or a refund not marked. Nothing has changed.
#[derive(Debug)]
pub enum TransferError {
    /// No such proof or refund.
    NotFound,
    /// The proof was accepted or rejected before.
    Processed,
    /// The message is shown to the user.
    Refused(String),
    Internal(anyhow::Error),
}

impl TransferError {
    /// The message for the form, if there is one.
    pub fn message(&self) -> Option<&str> {
        match self {
            TransferError::Processed => Some("Bukti ini sudah diproses"),
            TransferError::Refused(message) => Some(message),
            TransferError::NotFound | TransferError::Internal(_) => None,
        }
    }
}

impl From<sqlx::Error> for TransferError {
    fn from(error: sqlx::Error) -> Self {
        TransferError::Internal(error.into())
    }
}

impl From<anyhow::Error> for TransferError {
    fn from(error: anyhow::Error) -> Self {
        TransferError::Internal(error)
    }
}

impl From<PaymentError> for TransferError {
    fn from(error: PaymentError) -> Self {
        match (error.message(), error) {
            (Some(message), _) => TransferError::Refused(message),
            (None, PaymentError::Internal(error)) => TransferError::Internal(error),
            (None, error) => TransferError::Internal(anyhow::anyhow!("payment refused: {error:?}")),
        }
    }
}

fn refused(message: impl Into<String>) -> TransferError {
    TransferError::Refused(message.into())
}

/// A date that money changed hands: not after today and not absurdly old.
fn check_date(date: Date, today: Date, what: &str) -> Result<(), TransferError> {
    if date > today {
        return Err(refused(format!("{what} tidak boleh setelah hari ini")));
    }
    if Date::from_calendar_date(2000, Month::January, 1).is_ok_and(|first| date < first) {
        return Err(refused(format!(
            "{what} tidak boleh sebelum 1 Januari 2000"
        )));
    }
    Ok(())
}

/// Fails unless the proof exists and waits to be decided.
async fn require_waiting(conn: &mut SqliteConnection, id: i64) -> Result<(), TransferError> {
    let status: String = sqlx::query_scalar("SELECT status FROM transfer_proofs WHERE id = ?")
        .bind(id)
        .fetch_optional(conn)
        .await?
        .ok_or(TransferError::NotFound)?;
    if status == ProofStatus::Menunggu.as_str() {
        Ok(())
    } else {
        Err(TransferError::Processed)
    }
}

/// Checks the allocations against the bills and returns their sum.
async fn check_allocations(
    conn: &mut SqliteConnection,
    santri_id: i64,
    allocations: &[(i64, i64)],
) -> Result<i64, TransferError> {
    let mut sum: i64 = 0;
    for (index, &(bill_id, amount)) in allocations.iter().enumerate() {
        if amount < 0 {
            return Err(refused("Nominal alokasi tidak boleh kurang dari nol"));
        }
        if allocations[..index].iter().any(|&(id, _)| id == bill_id) {
            return Err(refused("Satu tagihan hanya boleh diisi sekali"));
        }
        let (owner, title, remaining, status): (i64, String, i64, String) = sqlx::query_as(
            "SELECT santri_id, title, amount - paid_amount, status FROM bills WHERE id = ?",
        )
        .bind(bill_id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or_else(|| refused("Tagihan tidak ditemukan"))?;
        if owner != santri_id {
            return Err(refused(format!("Tagihan {title} bukan milik santri ini")));
        }
        if !status.parse().is_ok_and(BillStatus::is_open) {
            return Err(refused(format!(
                "Tagihan {title} sudah lunas atau dibatalkan"
            )));
        }
        if amount > remaining {
            return Err(refused(format!(
                "Alokasi melebihi sisa tagihan {title} ({})",
                money::format_rupiah(remaining)
            )));
        }
        sum = sum.saturating_add(amount);
    }
    Ok(sum)
}

/// Accepts a waiting proof: records one transfer payment per allocation, and
/// puts what is left over on the first payment as rounding or notes it to be
/// given back. Without any allocation, the whole amount is noted to be given
/// back. All or nothing. Returns the ids of the payments.
pub async fn accept(
    pool: &SqlitePool,
    actor: i64,
    proof_id: i64,
    acceptance: Acceptance,
) -> Result<Vec<i64>, TransferError> {
    let today = clock::local_today(settings::zone(pool).await?);
    accept_on(pool, actor, proof_id, acceptance, today).await
}

/// [`accept`] as if it were done on `today`.
pub(crate) async fn accept_on(
    pool: &SqlitePool,
    actor: i64,
    proof_id: i64,
    acceptance: Acceptance,
    today: Date,
) -> Result<Vec<i64>, TransferError> {
    let Acceptance {
        received_amount,
        santri_id,
        mut allocations,
        leftover,
        paid_on,
    } = acceptance;
    // The write lock is taken first: nobody else can decide this proof or pay
    // these bills before this is stored.
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    require_waiting(&mut tx, proof_id).await?;
    if !(1..=MAX_AMOUNT).contains(&received_amount) {
        return Err(refused("Nominal diterima tidak valid"));
    }
    let paid_on = paid_on.unwrap_or(today);
    check_date(paid_on, today, "Tanggal transfer")?;
    let known: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM santri WHERE id = ?)")
        .bind(santri_id)
        .fetch_one(&mut *tx)
        .await?;
    if !known {
        return Err(refused("Pilih santri dulu"));
    }
    allocations.retain(|&(_, amount)| amount != 0);
    // Without a bill there is no payment that could carry a rounding.
    if allocations.is_empty() && leftover == Leftover::Rounding {
        return Err(refused(
            "Pilih tagihan, atau catat seluruhnya sebagai kelebihan bayar",
        ));
    }
    let allocated = check_allocations(&mut tx, santri_id, &allocations).await?;
    if allocated > received_amount {
        return Err(refused("Jumlah alokasi melebihi nominal diterima"));
    }
    let rest = received_amount - allocated;
    let (rounding, refund) = match leftover {
        Leftover::Rounding if rest > MAX_ROUNDING => {
            return Err(refused(
                "Selisih lebih dari Rp 9.999 tidak bisa dicatat sebagai pembulatan",
            ));
        }
        Leftover::Rounding => (rest, 0),
        Leftover::Refund => (0, rest),
    };

    let mut ids = Vec::with_capacity(allocations.len());
    for (index, &(bill_id, amount)) in allocations.iter().enumerate() {
        let new = NewPayment {
            bill_id,
            amount,
            rounding_amount: if index == 0 { rounding } else { 0 },
            method: Method::Transfer,
            paid_on,
            proof_id: Some(proof_id),
            form_token: None,
            note: None,
        };
        ids.push(payments::record_in(&mut tx, actor, new).await?);
    }
    let now = db::timestamp(OffsetDateTime::now_utc())?;
    if refund > 0 {
        sqlx::query(
            "INSERT INTO refunds(santri_id, proof_id, amount, created_by, created_at) \
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(santri_id)
        .bind(proof_id)
        .bind(refund)
        .bind(actor)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "UPDATE transfer_proofs SET status = 'diterima', received_amount = ?, santri_id = ?, \
         decided_by = ?, decided_at = ? WHERE id = ?",
    )
    .bind(received_amount)
    .bind(santri_id)
    .bind(actor)
    .bind(&now)
    .bind(proof_id)
    .execute(&mut *tx)
    .await?;
    let allocations: Vec<serde_json::Value> = allocations
        .iter()
        .map(|&(bill_id, amount)| json!({ "bill_id": bill_id, "amount": amount }))
        .collect();
    let detail = json!({
        "santri_id": santri_id,
        "received_amount": received_amount,
        "allocations": allocations,
        "rounding": rounding,
        "refund": refund,
    });
    audit::log(
        &mut *tx,
        Some(actor),
        "accept",
        ENTITY,
        Some(proof_id),
        detail,
    )
    .await?;
    tx.commit().await?;
    Ok(ids)
}

/// Rejects a waiting proof; no money is recorded.
pub async fn reject(
    pool: &SqlitePool,
    actor: i64,
    proof_id: i64,
    reason: &str,
) -> Result<(), TransferError> {
    let reason = reason.trim();
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    require_waiting(&mut tx, proof_id).await?;
    if reason.is_empty() {
        return Err(refused("Alasan penolakan wajib diisi"));
    }
    if reason.chars().count() > MAX_REASON_CHARS {
        return Err(refused("Alasan penolakan maksimal 200 karakter"));
    }
    sqlx::query(
        "UPDATE transfer_proofs SET status = 'ditolak', reject_reason = ?, decided_by = ?, \
         decided_at = ? WHERE id = ?",
    )
    .bind(reason)
    .bind(actor)
    .bind(db::timestamp(OffsetDateTime::now_utc())?)
    .bind(proof_id)
    .execute(&mut *tx)
    .await?;
    let detail = json!({ "reason": reason });
    audit::log(
        &mut *tx,
        Some(actor),
        "reject",
        ENTITY,
        Some(proof_id),
        detail,
    )
    .await?;
    notify::proof_rejected_in(&mut tx, proof_id).await?;
    tx.commit().await?;
    Ok(())
}

/// Notes that the money of a refund was given back on `returned_on`.
pub async fn mark_returned(
    pool: &SqlitePool,
    actor: i64,
    refund_id: i64,
    returned_on: Date,
) -> Result<(), TransferError> {
    let today = clock::local_today(settings::zone(pool).await?);
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let (amount, status): (i64, String) =
        sqlx::query_as("SELECT amount, status FROM refunds WHERE id = ?")
            .bind(refund_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(TransferError::NotFound)?;
    if status == "sudah_dikembalikan" {
        return Err(refused("Kelebihan ini sudah ditandai dikembalikan"));
    }
    check_date(returned_on, today, "Tanggal pengembalian")?;
    sqlx::query(
        "UPDATE refunds SET status = 'sudah_dikembalikan', returned_on = ?, returned_by = ? \
         WHERE id = ?",
    )
    .bind(returned_on.to_string())
    .bind(actor)
    .bind(refund_id)
    .execute(&mut *tx)
    .await?;
    let detail = json!({ "amount": amount, "returned_on": returned_on.to_string() });
    audit::log(
        &mut *tx,
        Some(actor),
        "return",
        "refund",
        Some(refund_id),
        detail,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProofStatus {
    Menunggu,
    Diterima,
    Ditolak,
}

impl ProofStatus {
    pub const ALL: [ProofStatus; 3] = [
        ProofStatus::Menunggu,
        ProofStatus::Diterima,
        ProofStatus::Ditolak,
    ];

    /// The value stored in `transfer_proofs.status`.
    pub fn as_str(self) -> &'static str {
        match self {
            ProofStatus::Menunggu => "menunggu",
            ProofStatus::Diterima => "diterima",
            ProofStatus::Ditolak => "ditolak",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ProofStatus::Menunggu => "Menunggu verifikasi",
            ProofStatus::Diterima => "Diterima",
            ProofStatus::Ditolak => "Ditolak",
        }
    }
}

/// A stored proof with the name of its santri, if one is known.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Proof {
    pub id: i64,
    pub santri_id: Option<i64>,
    pub santri_name: Option<String>,
    pub nis: Option<String>,
    pub source: String,
    /// See [`ProofStatus::as_str`].
    pub status: String,
    pub received_amount: Option<i64>,
    pub reject_reason: Option<String>,
    /// RFC 3339.
    pub created_at: String,
}

const SELECT: &str = "SELECT t.id, t.santri_id, s.full_name AS santri_name, s.nis, t.source, \
    t.status, t.received_amount, t.reject_reason, t.created_at \
    FROM transfer_proofs t LEFT JOIN santri s ON s.id = t.santri_id";

pub async fn find(pool: &SqlitePool, id: i64) -> anyhow::Result<Option<Proof>> {
    let sql = format!("{SELECT} WHERE t.id = ?");
    Ok(sqlx::query_as(AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(pool)
        .await?)
}

/// The offset of a page counted from 1; 0 means the first page too.
fn offset(page: u32) -> i64 {
    i64::from(page.max(1) - 1) * i64::from(PAGE_SIZE)
}

/// One page of the proofs with a status, and how many there are: waiting ones
/// oldest first, decided ones newest first.
pub async fn list(
    pool: &SqlitePool,
    status: ProofStatus,
    page: u32,
) -> anyhow::Result<(Vec<Proof>, u64)> {
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM transfer_proofs WHERE status = ?")
        .bind(status.as_str())
        .fetch_one(pool)
        .await?;
    let order = match status {
        ProofStatus::Menunggu => "t.created_at, t.id",
        ProofStatus::Diterima | ProofStatus::Ditolak => "t.decided_at DESC, t.id DESC",
    };
    let sql = format!("{SELECT} WHERE t.status = ? ORDER BY {order} LIMIT ? OFFSET ?");
    let rows = sqlx::query_as(AssertSqlSafe(sql))
        .bind(status.as_str())
        .bind(PAGE_SIZE)
        .bind(offset(page))
        .fetch_all(pool)
        .await?;
    Ok((rows, total.try_into()?))
}

/// Money to be given back, or that has been.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Refund {
    pub id: i64,
    pub santri_name: String,
    pub nis: String,
    pub proof_id: Option<i64>,
    pub amount: i64,
    pub returned: bool,
    /// `YYYY-MM-DD`.
    pub returned_on: Option<String>,
}

const REFUND_SELECT: &str = "SELECT r.id, s.full_name AS santri_name, s.nis, r.proof_id, \
    r.amount, r.status = 'sudah_dikembalikan' AS returned, r.returned_on \
    FROM refunds r JOIN santri s ON s.id = r.santri_id";

/// How many proofs nobody has decided on yet.
pub async fn waiting_count(pool: &SqlitePool) -> anyhow::Result<i64> {
    let count =
        sqlx::query_scalar("SELECT COUNT(*) FROM transfer_proofs WHERE status = 'menunggu'")
            .fetch_one(pool)
            .await?;
    Ok(count)
}

/// One page of the refunds, those still to be returned first and then newest
/// first, and how many there are.
pub async fn refunds(pool: &SqlitePool, page: u32) -> anyhow::Result<(Vec<Refund>, u64)> {
    let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM refunds")
        .fetch_one(pool)
        .await?;
    let sql = format!("{REFUND_SELECT} ORDER BY returned, r.id DESC LIMIT ? OFFSET ?");
    let rows = sqlx::query_as(AssertSqlSafe(sql))
        .bind(PAGE_SIZE)
        .bind(offset(page))
        .fetch_all(pool)
        .await?;
    Ok((rows, total.try_into()?))
}

/// The refunds that came from a proof.
pub async fn refunds_of(pool: &SqlitePool, proof_id: i64) -> anyhow::Result<Vec<Refund>> {
    let sql = format!("{REFUND_SELECT} WHERE r.proof_id = ? ORDER BY r.id");
    Ok(sqlx::query_as(AssertSqlSafe(sql))
        .bind(proof_id)
        .fetch_all(pool)
        .await?)
}
