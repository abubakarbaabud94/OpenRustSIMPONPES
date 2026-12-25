//! Fee types (jenis tagihan) and the discounts that santri get on them. Every
//! change is stored together with its activity log entry.

use std::str::FromStr;

use serde_json::json;
use sqlx::{AssertSqlSafe, SqliteConnection, SqlitePool};
use time::{Date, OffsetDateTime};

use super::billing::{self, YEARS};
use super::money::{self, parse_rupiah};
use super::{clock, settings};
use crate::{audit, db, wa::outbox};

/// The longest fee type name, in characters.
const MAX_NAME_CHARS: usize = 100;
/// The longest reason of a discount, in characters.
const MAX_REASON_CHARS: usize = 200;

/// How often a fee is billed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recurrence {
    Bulanan,
    Sekali,
}

impl Recurrence {
    pub fn as_str(self) -> &'static str {
        match self {
            Recurrence::Bulanan => "bulanan",
            Recurrence::Sekali => "sekali",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Recurrence::Bulanan => "Bulanan",
            Recurrence::Sekali => "Sekali",
        }
    }
}

impl FromStr for Recurrence {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "bulanan" => Ok(Recurrence::Bulanan),
            "sekali" => Ok(Recurrence::Sekali),
            _ => Err(()),
        }
    }
}

#[derive(Debug, Clone)]
pub struct FeeType {
    pub id: i64,
    pub name: String,
    pub default_amount: i64,
    pub recurrence: Recurrence,
    /// `L` or `P`; `None` for everyone.
    pub gender: Option<String>,
    /// The classes it applies to; empty for all of them.
    pub class_ids: Vec<i64>,
    pub active: bool,
}

/// A checked fee type, ready to be stored. The classes are checked by [`save`].
#[derive(Debug)]
pub struct FeeInput {
    name: String,
    default_amount: i64,
    recurrence: Recurrence,
    gender: Option<&'static str>,
    class_ids: Vec<i64>,
    active: bool,
}

impl FeeInput {
    /// Checks the typed values, or returns the message for the user. An empty
    /// `gender` means everyone, no `class_ids` means all classes.
    pub fn new(
        name: &str,
        default_amount: &str,
        recurrence: &str,
        gender: &str,
        mut class_ids: Vec<i64>,
        active: bool,
    ) -> Result<Self, &'static str> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Nama jenis tagihan wajib diisi");
        }
        if name.chars().count() > MAX_NAME_CHARS {
            return Err("Nama jenis tagihan maksimal 100 karakter");
        }
        let default_amount = parse_rupiah(default_amount)?;
        let recurrence = recurrence
            .parse()
            .map_err(|_| "Pilih pengulangan dari daftar")?;
        let gender = match gender {
            "" => None,
            "L" => Some("L"),
            "P" => Some("P"),
            _ => return Err("Pilih jenis kelamin dari daftar"),
        };
        class_ids.sort_unstable();
        class_ids.dedup();
        Ok(Self {
            name: name.to_owned(),
            default_amount,
            recurrence,
            gender,
            class_ids,
            active,
        })
    }

    fn detail(&self) -> serde_json::Value {
        json!({
            "name": self.name,
            "default_amount": self.default_amount,
            "recurrence": self.recurrence.as_str(),
            "gender": self.gender,
            "class_ids": self.class_ids,
            "active": self.active,
        })
    }
}

/// Why a fee type was not stored.
#[derive(Debug)]
pub enum FeeError {
    NotFound,
    NameTaken,
    UnknownClass,
    /// The first monthly fee, and nobody chose when to begin with it.
    ChooseStart,
    /// An answer to that, from a form that was still open, against what is set.
    StartIsSet,
    /// The clock of the PC cannot be right, so no month can be named.
    ClockWrong,
    Internal(anyhow::Error),
}

impl From<sqlx::Error> for FeeError {
    fn from(error: sqlx::Error) -> Self {
        // The name is the only unique column that can clash: the classes are
        // deduplicated and replaced as a whole.
        match error.as_database_error() {
            Some(db) if db.is_unique_violation() => FeeError::NameTaken,
            _ => FeeError::Internal(error.into()),
        }
    }
}

impl From<anyhow::Error> for FeeError {
    fn from(error: anyhow::Error) -> Self {
        FeeError::Internal(error)
    }
}

#[derive(sqlx::FromRow)]
struct FeeRow {
    id: i64,
    name: String,
    default_amount: i64,
    recurrence: String,
    gender: Option<String>,
    active: bool,
}

const SELECT_FEE: &str =
    "SELECT id, name, default_amount, recurrence, gender, active FROM fee_types";

async fn with_classes(conn: &mut SqliteConnection, row: FeeRow) -> anyhow::Result<FeeType> {
    let class_ids = sqlx::query_scalar(
        "SELECT class_id FROM fee_type_classes WHERE fee_type_id = ? ORDER BY class_id",
    )
    .bind(row.id)
    .fetch_all(conn)
    .await?;
    let recurrence = row
        .recurrence
        .parse()
        .map_err(|_| anyhow::anyhow!("unknown recurrence: {}", row.recurrence))?;
    Ok(FeeType {
        id: row.id,
        name: row.name,
        default_amount: row.default_amount,
        recurrence,
        gender: row.gender,
        class_ids,
        active: row.active,
    })
}

/// All fee types: active ones first, then by name.
pub async fn list(pool: &SqlitePool) -> anyhow::Result<Vec<FeeType>> {
    let sql = format!("{SELECT_FEE} ORDER BY active DESC, name");
    let rows: Vec<FeeRow> = sqlx::query_as(AssertSqlSafe(sql)).fetch_all(pool).await?;
    let mut conn = pool.acquire().await?;
    let mut fees = Vec::with_capacity(rows.len());
    for row in rows {
        fees.push(with_classes(&mut conn, row).await?);
    }
    Ok(fees)
}

pub async fn find(pool: &SqlitePool, id: i64) -> anyhow::Result<Option<FeeType>> {
    let mut conn = pool.acquire().await?;
    find_in(&mut conn, id).await
}

/// [`find`] on the caller's connection, to read inside a transaction.
pub async fn find_in(conn: &mut SqliteConnection, id: i64) -> anyhow::Result<Option<FeeType>> {
    let sql = format!("{SELECT_FEE} WHERE id = ?");
    let row: Option<FeeRow> = sqlx::query_as(AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?;
    match row {
        Some(row) => Ok(Some(with_classes(conn, row).await?)),
        None => Ok(None),
    }
}

async fn write_classes(
    conn: &mut SqliteConnection,
    fee_type_id: i64,
    class_ids: &[i64],
) -> Result<(), FeeError> {
    sqlx::query("DELETE FROM fee_type_classes WHERE fee_type_id = ?")
        .bind(fee_type_id)
        .execute(&mut *conn)
        .await?;
    for &class_id in class_ids {
        let added = sqlx::query(
            "INSERT INTO fee_type_classes(fee_type_id, class_id) \
             SELECT ?, id FROM classes WHERE id = ?",
        )
        .bind(fee_type_id)
        .bind(class_id)
        .execute(&mut *conn)
        .await?
        .rows_affected();
        if added == 0 {
            return Err(FeeError::UnknownClass);
        }
    }
    Ok(())
}

/// What the form asks before the first monthly fee: whether its bills begin this
/// month or the next. Months are periods, `YYYY-MM`.
#[derive(Debug)]
pub struct StartQuestion {
    pub this_month: String,
    pub next_month: String,
    /// How many active santri have nobody who would get a message about a bill.
    pub unregistered: usize,
}

/// Whether the next active monthly fee is the first one: without the question its
/// bills would come within the hour, or on the billing day.
async fn none_yet_in(conn: &mut SqliteConnection) -> anyhow::Result<bool> {
    let any: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM fee_types WHERE active = 1 AND recurrence = 'bulanan')",
    )
    .fetch_one(&mut *conn)
    .await?;
    Ok(!any && !billing::has_begun_in(conn).await?)
}

/// The question, while it has to be asked.
pub async fn start_question(pool: &SqlitePool) -> anyhow::Result<Option<StartQuestion>> {
    let conn = &mut *pool.acquire().await?;
    if !none_yet_in(conn).await? {
        return Ok(None);
    }
    let this_month = clock::period_of(clock::local_today(settings::zone_in(conn).await?));
    let active: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM santri WHERE status = 'aktif'")
        .fetch_one(&mut *conn)
        .await?;
    let reached = outbox::active_recipients_in(conn).await?.len();
    Ok(Some(StartQuestion {
        next_month: clock::next_period(&this_month),
        this_month,
        unregistered: usize::try_from(active).unwrap_or(0).saturating_sub(reached),
    }))
}

/// Whether the automatic bills begin the month after `today`. `start` is the month
/// chosen on the form; one that is over by now is asked again.
fn begins_next_month(start: Option<&str>, today: Date) -> Result<bool, FeeError> {
    if !YEARS.contains(&today.year()) {
        return Err(FeeError::ClockWrong);
    }
    let this_month = clock::period_of(today);
    match start {
        Some(start) if start == this_month => Ok(false),
        Some(start) if start == clock::next_period(&this_month) => Ok(true),
        _ => Err(FeeError::ChooseStart),
    }
}

/// Adds a fee type (`id` is `None`) or changes one, and returns its id. `start`
/// answers the [`StartQuestion`]; when that is not asked it may only say the same.
pub async fn save(
    pool: &SqlitePool,
    actor: i64,
    id: Option<i64>,
    input: FeeInput,
    start: Option<&str>,
) -> Result<i64, FeeError> {
    let today = clock::local_today(settings::zone(pool).await?);
    save_on(pool, actor, id, input, start, today).await
}

/// [`save`] as on the day `today`, also for the demo.
pub(crate) async fn save_on(
    pool: &SqlitePool,
    actor: i64,
    id: Option<i64>,
    input: FeeInput,
    start: Option<&str>,
    today: Date,
) -> Result<i64, FeeError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let mut detail = input.detail();
    if input.active && input.recurrence == Recurrence::Bulanan {
        if none_yet_in(&mut tx).await? {
            let this_month = clock::period_of(today);
            if begins_next_month(start, today)? {
                billing::begin_after_in(&mut tx, &this_month).await?;
            } else {
                billing::begin_with_in(&mut tx, &this_month).await?;
            }
            detail["start"] = json!(start);
        } else if let Some(start) = start.filter(|start| !start.is_empty())
            && billing::next_automatic_in(&mut tx, today).await?.as_deref() != Some(start)
        {
            return Err(FeeError::StartIsSet);
        }
    }
    let (action, id) = match id {
        None => {
            let id = sqlx::query(
                "INSERT INTO fee_types(name, default_amount, recurrence, gender, active, \
                 created_at) VALUES (?, ?, ?, ?, ?, ?)",
            )
            .bind(&input.name)
            .bind(input.default_amount)
            .bind(input.recurrence.as_str())
            .bind(input.gender)
            .bind(input.active)
            .bind(db::timestamp(OffsetDateTime::now_utc())?)
            .execute(&mut *tx)
            .await?
            .last_insert_rowid();
            ("create", id)
        }
        Some(id) => {
            let changed = sqlx::query(
                "UPDATE fee_types SET name = ?, default_amount = ?, recurrence = ?, \
                 gender = ?, active = ? WHERE id = ?",
            )
            .bind(&input.name)
            .bind(input.default_amount)
            .bind(input.recurrence.as_str())
            .bind(input.gender)
            .bind(input.active)
            .bind(id)
            .execute(&mut *tx)
            .await?
            .rows_affected();
            if changed == 0 {
                return Err(FeeError::NotFound);
            }
            ("update", id)
        }
    };
    write_classes(&mut tx, id, &input.class_ids).await?;
    audit::log(&mut *tx, Some(actor), action, "fee_type", Some(id), detail).await?;
    tx.commit().await?;
    Ok(id)
}

/// Whether a santri of this gender and class is billed the fee. Does not look at
/// `active`.
pub fn applies_to(fee: &FeeType, santri_gender: &str, santri_class: Option<i64>) -> bool {
    let gender_fits = fee
        .gender
        .as_deref()
        .is_none_or(|gender| gender == santri_gender);
    let class_fits =
        fee.class_ids.is_empty() || santri_class.is_some_and(|id| fee.class_ids.contains(&id));
    gender_fits && class_fits
}

/// How `value` of a discount is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscountKind {
    /// Rupiah.
    Nominal,
    /// Percent, 1-100.
    Persen,
}

impl DiscountKind {
    pub fn as_str(self) -> &'static str {
        match self {
            DiscountKind::Nominal => "nominal",
            DiscountKind::Persen => "persen",
        }
    }
}

impl FromStr for DiscountKind {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "nominal" => Ok(DiscountKind::Nominal),
            "persen" => Ok(DiscountKind::Persen),
            _ => Err(()),
        }
    }
}

/// The rupiah taken off `gross`: never more than `gross`, percentages rounded
/// half up.
pub fn discount_amount(gross: i64, kind: DiscountKind, value: i64) -> i64 {
    let off = match kind {
        DiscountKind::Nominal => value,
        DiscountKind::Persen => (gross * value + 50) / 100,
    };
    off.min(gross)
}

#[derive(Debug, Clone)]
pub struct Discount {
    pub id: i64,
    pub santri_id: i64,
    pub fee_type_id: i64,
    pub kind: DiscountKind,
    pub value: i64,
    pub reason: String,
    pub fee_name: String,
}

impl Discount {
    /// `50%` or `Rp 25.000`.
    pub fn value_label(&self) -> String {
        match self.kind {
            DiscountKind::Nominal => money::format_rupiah(self.value),
            DiscountKind::Persen => format!("{}%", self.value),
        }
    }
}

const BAD_FEE_TYPE: &str = "Pilih jenis tagihan dari daftar";

/// A checked discount, ready to be stored. The fee type is checked by
/// [`save_discount`].
#[derive(Debug)]
pub struct DiscountInput {
    fee_type_id: i64,
    kind: DiscountKind,
    value: i64,
    reason: String,
}

impl DiscountInput {
    /// Checks the typed values, or returns the message for the user.
    pub fn new(
        fee_type_id: &str,
        kind: &str,
        value: &str,
        reason: &str,
    ) -> Result<Self, &'static str> {
        let fee_type_id = fee_type_id.parse().map_err(|_| BAD_FEE_TYPE)?;
        let kind = kind.parse().map_err(|_| "Pilih bentuk potongan")?;
        let value = match kind {
            DiscountKind::Nominal => parse_rupiah(value)?,
            DiscountKind::Persen => value
                .trim()
                .parse()
                .ok()
                .filter(|percent| (1..=100).contains(percent))
                .ok_or("Persen potongan harus 1 sampai 100")?,
        };
        let reason = reason.trim();
        if reason.is_empty() {
            return Err("Alasan potongan wajib diisi");
        }
        if reason.chars().count() > MAX_REASON_CHARS {
            return Err("Alasan potongan maksimal 200 karakter");
        }
        Ok(Self {
            fee_type_id,
            kind,
            value,
            reason: reason.to_owned(),
        })
    }
}

/// Why a discount was not stored.
#[derive(Debug)]
pub enum DiscountError {
    SantriNotFound,
    /// No active fee type with that id.
    UnknownFeeType,
    /// The santri already has a discount on that fee type.
    Duplicate,
    Internal(anyhow::Error),
}

impl DiscountError {
    /// The message for the form, if the form can fix it.
    pub fn message(&self) -> Option<&'static str> {
        match self {
            DiscountError::UnknownFeeType => Some(BAD_FEE_TYPE),
            DiscountError::Duplicate => {
                Some("Santri ini sudah punya potongan untuk jenis tagihan ini")
            }
            DiscountError::SantriNotFound | DiscountError::Internal(_) => None,
        }
    }
}

impl From<sqlx::Error> for DiscountError {
    fn from(error: sqlx::Error) -> Self {
        // (santri, fee type) is the only unique constraint.
        match error.as_database_error() {
            Some(db) if db.is_unique_violation() => DiscountError::Duplicate,
            _ => DiscountError::Internal(error.into()),
        }
    }
}

impl From<anyhow::Error> for DiscountError {
    fn from(error: anyhow::Error) -> Self {
        DiscountError::Internal(error)
    }
}

#[derive(sqlx::FromRow)]
struct DiscountRow {
    id: i64,
    santri_id: i64,
    fee_type_id: i64,
    kind: String,
    value: i64,
    reason: String,
    fee_name: String,
}

const SELECT_DISCOUNT: &str = "SELECT d.id, d.santri_id, d.fee_type_id, d.kind, d.value, \
    d.reason, f.name AS fee_name FROM discounts d JOIN fee_types f ON f.id = d.fee_type_id";

impl TryFrom<DiscountRow> for Discount {
    type Error = anyhow::Error;

    fn try_from(row: DiscountRow) -> anyhow::Result<Self> {
        let kind = row
            .kind
            .parse()
            .map_err(|_| anyhow::anyhow!("unknown discount kind: {}", row.kind))?;
        Ok(Discount {
            id: row.id,
            santri_id: row.santri_id,
            fee_type_id: row.fee_type_id,
            kind,
            value: row.value,
            reason: row.reason,
            fee_name: row.fee_name,
        })
    }
}

/// The discount of one santri on one fee type, read on the caller's connection.
pub async fn discount_for_in(
    conn: &mut SqliteConnection,
    santri_id: i64,
    fee_type_id: i64,
) -> anyhow::Result<Option<Discount>> {
    let sql = format!("{SELECT_DISCOUNT} WHERE d.santri_id = ? AND d.fee_type_id = ?");
    let row: Option<DiscountRow> = sqlx::query_as(AssertSqlSafe(sql))
        .bind(santri_id)
        .bind(fee_type_id)
        .fetch_optional(conn)
        .await?;
    row.map(Discount::try_from).transpose()
}

/// The discounts of one santri, by fee type name.
pub async fn discounts_for(pool: &SqlitePool, santri_id: i64) -> anyhow::Result<Vec<Discount>> {
    let sql = format!("{SELECT_DISCOUNT} WHERE d.santri_id = ? ORDER BY f.name");
    let rows: Vec<DiscountRow> = sqlx::query_as(AssertSqlSafe(sql))
        .bind(santri_id)
        .fetch_all(pool)
        .await?;
    rows.into_iter().map(Discount::try_from).collect()
}

/// Gives a santri a discount on an active fee type and returns its id.
pub async fn save_discount(
    pool: &SqlitePool,
    actor: i64,
    santri_id: i64,
    input: DiscountInput,
) -> Result<i64, DiscountError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let santri: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM santri WHERE id = ?)")
        .bind(santri_id)
        .fetch_one(&mut *tx)
        .await?;
    if !santri {
        return Err(DiscountError::SantriNotFound);
    }
    let fee: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM fee_types WHERE id = ? AND active = 1)")
            .bind(input.fee_type_id)
            .fetch_one(&mut *tx)
            .await?;
    if !fee {
        return Err(DiscountError::UnknownFeeType);
    }
    let id = sqlx::query(
        "INSERT INTO discounts(santri_id, fee_type_id, kind, value, reason, created_at) \
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(santri_id)
    .bind(input.fee_type_id)
    .bind(input.kind.as_str())
    .bind(input.value)
    .bind(&input.reason)
    .bind(db::timestamp(OffsetDateTime::now_utc())?)
    .execute(&mut *tx)
    .await?
    .last_insert_rowid();
    let detail = json!({
        "santri_id": santri_id,
        "fee_type_id": input.fee_type_id,
        "kind": input.kind.as_str(),
        "value": input.value,
        "reason": input.reason,
    });
    audit::log(
        &mut *tx,
        Some(actor),
        "create",
        "discount",
        Some(id),
        detail,
    )
    .await?;
    tx.commit().await?;
    Ok(id)
}

/// Removes a discount. Returns `false` if there is none with that id.
pub async fn delete_discount(pool: &SqlitePool, actor: i64, id: i64) -> anyhow::Result<bool> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let row: Option<(i64, i64, String, i64, String)> = sqlx::query_as(
        "DELETE FROM discounts WHERE id = ? \
         RETURNING santri_id, fee_type_id, kind, value, reason",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((santri_id, fee_type_id, kind, value, reason)) = row else {
        return Ok(false);
    };
    let detail = json!({
        "santri_id": santri_id,
        "fee_type_id": fee_type_id,
        "kind": kind,
        "value": value,
        "reason": reason,
    });
    audit::log(
        &mut *tx,
        Some(actor),
        "delete",
        "discount",
        Some(id),
        detail,
    )
    .await?;
    tx.commit().await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use time::Month;

    use super::*;

    #[test]
    fn the_month_chosen_is_the_month_billed_first() {
        let day = |year, month, day| Date::from_calendar_date(year, month, day).unwrap();
        let shown_on = day(2026, Month::December, 31);
        let begins = |start, today| begins_next_month(Some(start), today);
        assert!(matches!(begins("2026-12", shown_on), Ok(false)));
        assert!(matches!(begins("2027-01", shown_on), Ok(true)));
        // Sent after midnight: January is this month now, December is over.
        let sent_on = day(2027, Month::January, 1);
        assert!(matches!(begins("2027-01", sent_on), Ok(false)));
        assert!(matches!(
            begins("2026-12", sent_on),
            Err(FeeError::ChooseStart)
        ));
        assert!(matches!(
            begins_next_month(None, sent_on),
            Err(FeeError::ChooseStart)
        ));
        assert!(matches!(
            begins("1970-01", day(1970, Month::January, 1)),
            Err(FeeError::ClockWrong)
        ));
    }
}
