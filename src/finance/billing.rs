//! Creating bills: by hand for one santri or a group of them, and the monthly
//! bills that are made automatically.

use std::time::Duration;

use serde_json::json;
use sqlx::{QueryBuilder, Sqlite, SqliteConnection, SqlitePool};
use time::Date;

use super::bills::{self, BillSource, CodeAllocator, CreateOutcome, NewBill, Refused};
use super::fees::{self, FeeType, Recurrence, applies_to};
use super::{clock, settings};
use crate::{audit, wa::notify};

/// The longest typed bill title, in characters.
const MAX_TITLE_CHARS: usize = 100;
/// How many months, the latest included, are made up for after the program did
/// not run.
const MAX_CATCH_UP: i32 = 12;
/// Dates outside these years mean a broken PC clock or a damaged setting.
pub(crate) const YEARS: std::ops::RangeInclusive<i32> = 2000..=2100;
/// The setting with the latest period that monthly bills were made for.
const LAST_PERIOD: &str = "last_generated_period";
/// The setting with the month chosen to begin with. It counts until the first
/// monthly bills are made.
const STARTS: &str = "billing_starts";
/// The pause between two periods of a catch-up, so that waiting writers get the
/// database.
const BETWEEN_PERIODS: Duration = Duration::from_millis(50);
pub(super) const CLOCK_WRONG: &str =
    "Tanggal di komputer server tidak wajar. Periksa jam komputer.";

/// Who is billed. Only active santri are.
#[derive(Debug, Clone)]
pub enum Target {
    /// One santri, who may be outside the fee type's scope.
    Santri(i64),
    Class(i64),
    /// `L` or `P`.
    Gender(String),
    AllActive,
}

impl Target {
    /// How the activity log records it.
    fn detail(&self) -> serde_json::Value {
        match self {
            Target::Santri(id) => json!({ "santri": id }),
            Target::Class(id) => json!({ "kelas": id }),
            Target::Gender(gender) if gender == "L" => json!("putra"),
            Target::Gender(_) => json!("putri"),
            Target::AllActive => json!("semua"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct GroupSpec {
    pub fee_type_id: i64,
    pub target: Target,
    /// `YYYY-MM`. Ignored for a fee that is billed once: see [`period_for`].
    pub period: String,
    /// Before discounts; `None` for the fee type's default amount.
    pub gross_amount: Option<i64>,
    /// `None` or blank for the usual title.
    pub title: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GenerateReport {
    pub created: u64,
    /// Santri who already had the bill.
    pub existing: u64,
    /// Santri whose discount covers the whole bill.
    pub exempt: u64,
    /// Targeted santri the fee type does not apply to.
    pub skipped_scope: u64,
}

/// The period a bill of this fee gets: a fee that is billed once always gets the
/// month the bill is made in.
pub async fn period_for(pool: &SqlitePool, fee: &FeeType, chosen: &str) -> anyhow::Result<String> {
    Ok(match fee.recurrence {
        Recurrence::Bulanan => chosen.to_owned(),
        Recurrence::Sekali => current_period(pool).await?,
    })
}

async fn current_period(pool: &SqlitePool) -> anyhow::Result<String> {
    let zone = settings::zone(pool).await?;
    Ok(clock::period_of(clock::local_today(zone)))
}

/// The id, gender and class of the active santri in the target.
async fn targeted(
    conn: &mut SqliteConnection,
    target: &Target,
) -> anyhow::Result<Vec<(i64, String, Option<i64>)>> {
    let mut query: QueryBuilder<Sqlite> =
        QueryBuilder::new("SELECT id, gender, class_id FROM santri WHERE status = 'aktif'");
    match target {
        Target::Santri(id) => {
            query.push(" AND id = ").push_bind(*id);
        }
        Target::Class(id) => {
            let found: bool =
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM classes WHERE id = ?)")
                    .bind(id)
                    .fetch_one(&mut *conn)
                    .await?;
            if !found {
                return Err(Refused("Kelas tidak ditemukan").into());
            }
            query.push(" AND class_id = ").push_bind(*id);
        }
        Target::Gender(gender) => {
            query.push(" AND gender = ").push_bind(gender.clone());
        }
        Target::AllActive => {}
    }
    query.push(" ORDER BY full_name COLLATE NOCASE, id");
    Ok(query.build_query_as().fetch_all(conn).await?)
}

/// Bills a fee to the target, all in one transaction. A [`Refused`] error holds a
/// message for the user; nothing is stored then.
pub async fn generate_for(
    pool: &SqlitePool,
    actor: i64,
    spec: GroupSpec,
) -> anyhow::Result<GenerateReport> {
    let today = clock::local_today(settings::zone(pool).await?);
    generate_for_on(pool, actor, spec, today).await
}

/// [`generate_for`] as if it were done on `today`.
pub(crate) async fn generate_for_on(
    pool: &SqlitePool,
    actor: i64,
    spec: GroupSpec,
    today: Date,
) -> anyhow::Result<GenerateReport> {
    if !clock::valid_period(&spec.period) {
        return Err(Refused("Pilih bulan tagihan").into());
    }
    let title = spec.title.as_deref().map(str::trim).unwrap_or_default();
    if title.chars().count() > MAX_TITLE_CHARS {
        return Err(Refused("Judul tagihan maksimal 100 karakter").into());
    }
    if spec.gross_amount.is_some_and(|amount| amount <= 0) {
        return Err(Refused("Nominal harus lebih dari 0").into());
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let fee = fees::find_in(&mut tx, spec.fee_type_id)
        .await?
        .ok_or(Refused("Pilih jenis tagihan dari daftar"))?;
    if !fee.active {
        return Err(Refused("Jenis tagihan ini sedang nonaktif").into());
    }
    let period = match fee.recurrence {
        Recurrence::Bulanan => spec.period,
        Recurrence::Sekali => clock::period_of(today),
    };
    let title = match (title, fee.recurrence) {
        ("", Recurrence::Bulanan) => format!("{} {}", fee.name, clock::period_label(&period)),
        ("", Recurrence::Sekali) => fee.name.clone(),
        (typed, _) => typed.to_owned(),
    };
    let santri = targeted(&mut tx, &spec.target).await?;
    let single = matches!(spec.target, Target::Santri(_));
    if single && santri.is_empty() {
        return Err(Refused("Santri tidak ditemukan atau sudah tidak aktif").into());
    }

    let mut report = GenerateReport::default();
    let mut codes = CodeAllocator::load(&mut tx).await?;
    let mut created = Vec::new();
    for (santri_id, gender, class_id) in santri {
        if !single && !applies_to(&fee, &gender, class_id) {
            report.skipped_scope += 1;
            continue;
        }
        let new = NewBill {
            santri_id,
            fee_type_id: fee.id,
            period: period.clone(),
            title: title.clone(),
            gross_amount: spec.gross_amount.unwrap_or(fee.default_amount),
            source: BillSource::Manual,
            reissue_cancelled: single,
        };
        match bills::create_with_codes_in(&mut tx, Some(actor), new, &mut codes).await? {
            CreateOutcome::Created(id) => {
                report.created += 1;
                created.push(id);
            }
            CreateOutcome::AlreadyExists => report.existing += 1,
            CreateOutcome::Exempt => report.exempt += 1,
        }
    }
    // The one santri chosen already has the bill: the caller refuses, and
    // nothing has changed that the activity log would have to show.
    if single && report.existing > 0 {
        return Ok(report);
    }
    let detail = json!({
        "fee_type_id": fee.id,
        "period": period,
        "target": spec.target.detail(),
        "title": title,
        "gross_amount": spec.gross_amount.unwrap_or(fee.default_amount),
        "created": report.created,
        "existing": report.existing,
        "exempt": report.exempt,
        "skipped_scope": report.skipped_scope,
    });
    audit::log(&mut *tx, Some(actor), "generate", "bill", None, detail).await?;
    notify::bills_created_in(&mut tx, &created).await?;
    tx.commit().await?;
    Ok(report)
}

/// Months since year 0 of a stored period, or `None` if it is not a `YYYY-MM`
/// within [`YEARS`].
fn month_index(period: &str) -> Option<i32> {
    if !clock::valid_period(period) {
        return None;
    }
    let (year, month) = period.split_once('-')?;
    let year: i32 = year.parse().ok().filter(|year| YEARS.contains(year))?;
    Some(year * 12 + month.parse::<i32>().ok()? - 1)
}

fn period_at(index: i32) -> String {
    format!("{:04}-{:02}", index / 12, index % 12 + 1)
}

/// The periods to make bills for, oldest first. A month is due from its billing
/// day on. After `last` come all due months, at most [`MAX_CATCH_UP`] of them;
/// without it only the month of `today`.
fn due_periods(last: Option<i32>, today: Date, billing_day: u8) -> Vec<String> {
    if !YEARS.contains(&today.year()) {
        return Vec::new();
    }
    let current = today.year() * 12 + i32::from(u8::from(today.month())) - 1;
    let latest = if today.day() >= billing_day {
        current
    } else {
        current - 1
    };
    let first = match last {
        Some(last) => (last + 1).max(latest - MAX_CATCH_UP + 1),
        None => current,
    };
    (first..=latest).map(period_at).collect()
}

/// Whether monthly bills were ever made automatically or with the button.
pub(super) async fn has_begun_in(conn: &mut SqliteConnection) -> anyhow::Result<bool> {
    let last = settings::get_in(conn, LAST_PERIOD).await?;
    Ok(last.as_deref().and_then(month_index).is_some())
}

/// Leaves `period` to the button: the automatic run begins with the one after it.
pub(super) async fn begin_after_in(
    conn: &mut SqliteConnection,
    period: &str,
) -> anyhow::Result<()> {
    settings::set_in(conn, LAST_PERIOD, period).await
}

/// Makes `period` the first one, also when it is over by the time of the first run.
pub(super) async fn begin_with_in(conn: &mut SqliteConnection, period: &str) -> anyhow::Result<()> {
    settings::set_in(conn, STARTS, period).await
}

/// The period after which the automatic run goes on. Before the first bills that
/// is the one before the month chosen to begin with. `None` if nothing was ever
/// chosen (older installations), or a month that is still to come: the clock was
/// ahead then, and waiting for that month could take years.
async fn last_in(conn: &mut SqliteConnection, today: Date) -> anyhow::Result<Option<i32>> {
    let stored = settings::get_in(&mut *conn, LAST_PERIOD).await?;
    if let Some(last) = stored.as_deref().and_then(month_index) {
        return Ok(Some(last));
    }
    let starts = settings::get_in(conn, STARTS).await?;
    let starts = starts.as_deref().and_then(month_index);
    let current = month_index(&clock::period_of(today));
    Ok(starts.filter(|_| starts <= current).map(|first| first - 1))
}

/// The first period from the month of `today` on that is billed automatically;
/// `None` when the year cannot be right.
pub(super) async fn next_automatic_in(
    conn: &mut SqliteConnection,
    today: Date,
) -> anyhow::Result<Option<String>> {
    let Some(current) = month_index(&clock::period_of(today)) else {
        return Ok(None);
    };
    let last = last_in(conn, today).await?;
    let next = last.map_or(current, |last| (last + 1).max(current));
    Ok(Some(period_at(next)))
}

/// Makes the monthly bills that are due on `today`, one transaction per period,
/// and returns what was done for each.
pub async fn generate_due(
    pool: &SqlitePool,
    today: Date,
) -> anyhow::Result<Vec<(String, GenerateReport)>> {
    let periods = periods_due(pool, today).await?;
    generate_automatic(pool, periods, today).await
}

/// The button: first the months that were missed, then the month of `today`
/// whatever the billing day, for santri and fee types added since the automatic
/// run. The report counts the bills made in all of these months, and the rest
/// for the month of `today`. Refuses when the year of `today` cannot be right.
pub async fn generate_current(
    pool: &SqlitePool,
    actor: i64,
    today: Date,
) -> anyhow::Result<GenerateReport> {
    if !YEARS.contains(&today.year()) {
        return Err(Refused(CLOCK_WRONG).into());
    }
    let current = clock::period_of(today);
    // The month of `today` is left to the run below, as made by the user.
    let mut missed = periods_due(pool, today).await?;
    missed.retain(|period| *period != current);
    let caught_up = generate_automatic(pool, missed, today).await?;
    if !caught_up.is_empty() {
        tokio::time::sleep(BETWEEN_PERIODS).await;
    }
    let mut report = generate_monthly(pool, Some(actor), &current, today).await?;
    report.created += caught_up.iter().map(|(_, r)| r.created).sum::<u64>();
    Ok(report)
}

/// The periods the automatic run has to make now, from the stored settings.
async fn periods_due(pool: &SqlitePool, today: Date) -> anyhow::Result<Vec<String>> {
    let billing_day = settings::billing_day(pool).await?;
    let stored = settings::get(pool, LAST_PERIOD).await?;
    let last = stored.as_deref().and_then(month_index);
    if let Some(value) = &stored {
        if last.is_none() {
            say_error!("warning: ignoring invalid {LAST_PERIOD}: {value:?}");
        } else if last > month_index(&clock::period_of(today)) {
            say_error!(
                "warning: {LAST_PERIOD} {value} is later than this month: \
                 the PC clock was ahead, or is behind now"
            );
        }
    }
    let last = last_in(&mut *pool.acquire().await?, today).await?;
    Ok(due_periods(last, today, billing_day))
}

async fn generate_automatic(
    pool: &SqlitePool,
    periods: Vec<String>,
    today: Date,
) -> anyhow::Result<Vec<(String, GenerateReport)>> {
    let mut reports = Vec::new();
    for period in periods {
        if !reports.is_empty() {
            tokio::time::sleep(BETWEEN_PERIODS).await;
        }
        let report = generate_monthly(pool, None, &period, today).await?;
        reports.push((period, report));
    }
    Ok(reports)
}

/// Bills every active monthly fee of one period to the active santri it applies
/// to. Bills that exist, cancelled ones too, are left alone. `actor` is `None`
/// for the automatic run.
async fn generate_monthly(
    pool: &SqlitePool,
    actor: Option<i64>,
    period: &str,
    today: Date,
) -> anyhow::Result<GenerateReport> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let fee_ids: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM fee_types WHERE active = 1 AND recurrence = 'bulanan' ORDER BY name",
    )
    .fetch_all(&mut *tx)
    .await?;
    // Read in this transaction, so that the setting never moves backwards.
    let last: Option<String> = sqlx::query_scalar("SELECT value FROM app_settings WHERE key = ?")
        .bind(LAST_PERIOD)
        .fetch_optional(&mut *tx)
        .await?;
    let last = last.as_deref().and_then(month_index);
    // Before the first generation a period without a monthly fee does not count,
    // so that a fee added later that month is picked up by the next run. After
    // it every period counts, so that no fee is ever billed for past months.
    if last.is_none() && fee_ids.is_empty() {
        return Ok(GenerateReport::default());
    }
    // The settings may have changed after the periods were read, by another run or
    // by the answer when to begin.
    if actor.is_none() && last_in(&mut tx, today).await? >= month_index(period) {
        return Ok(GenerateReport::default());
    }
    let santri = targeted(&mut tx, &Target::AllActive).await?;

    let mut report = GenerateReport::default();
    let mut codes = CodeAllocator::load(&mut tx).await?;
    let mut created = Vec::new();
    for fee_id in fee_ids {
        let fee = fees::find_in(&mut tx, fee_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("fee type {fee_id} disappeared"))?;
        let title = format!("{} {}", fee.name, clock::period_label(period));
        for (santri_id, gender, class_id) in &santri {
            if !applies_to(&fee, gender, *class_id) {
                report.skipped_scope += 1;
                continue;
            }
            let new = NewBill {
                santri_id: *santri_id,
                fee_type_id: fee.id,
                period: period.to_owned(),
                title: title.clone(),
                gross_amount: fee.default_amount,
                source: BillSource::Otomatis,
                reissue_cancelled: false,
            };
            match bills::create_with_codes_in(&mut tx, actor, new, &mut codes).await? {
                CreateOutcome::Created(id) => {
                    report.created += 1;
                    created.push(id);
                }
                CreateOutcome::AlreadyExists => report.existing += 1,
                CreateOutcome::Exempt => report.exempt += 1,
            }
        }
    }

    if last < month_index(period) {
        settings::set_in(&mut tx, LAST_PERIOD, period).await?;
    }
    let source = if actor.is_some() {
        "tombol"
    } else {
        "otomatis"
    };
    let detail = json!({
        "period": period,
        "source": source,
        "created": report.created,
        "existing": report.existing,
        "exempt": report.exempt,
        "skipped_scope": report.skipped_scope,
    });
    audit::log(&mut *tx, actor, "generate", "bill", None, detail).await?;
    notify::bills_created_in(&mut tx, &created).await?;
    tx.commit().await?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DataDir;
    use crate::db;

    /// The answer "Bulan depan" can come between the two halves of a run.
    #[tokio::test]
    async fn a_period_that_was_left_to_the_button_is_not_billed_automatically() {
        let tmp = tempfile::tempdir().unwrap();
        let data_dir = DataDir::new(tmp.path().join("data"));
        data_dir.ensure().unwrap();
        let pool = db::connect(&data_dir).await.unwrap();
        for sql in [
            "INSERT INTO fee_types(name, default_amount, recurrence, created_at) \
             VALUES ('SPP', 300000, 'bulanan', '2027-01-01T00:00:00Z')",
            "INSERT INTO santri(nis, full_name, gender, created_at, updated_at) \
             VALUES ('1', 'Ahmad', 'L', '2027-01-01T00:00:00Z', '2027-01-01T00:00:00Z')",
        ] {
            sqlx::query(sql).execute(&pool).await.unwrap();
        }
        let mut conn = pool.acquire().await.unwrap();
        begin_after_in(&mut conn, "2027-01").await.unwrap();
        drop(conn);

        let today = Date::from_calendar_date(2027, time::Month::February, 28).unwrap();
        let read_before = vec!["2027-01".to_owned(), "2027-02".to_owned()];
        let made = generate_automatic(&pool, read_before, today).await.unwrap();
        let made: Vec<_> = made.iter().map(|(_, report)| report.created).collect();
        assert_eq!(made, [0, 1]);
    }
}
