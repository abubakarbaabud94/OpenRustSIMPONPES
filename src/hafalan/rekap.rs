//! Recap of hafalan: a santri's total, weeks and periods, and who in a halaqah
//! has not recited lately.
//!
//! A stored row whose ayat are not a valid Quran range is logged and skipped.

use sqlx::{QueryBuilder, SqliteConnection, SqlitePool};
use time::format_description::well_known::Iso8601;
use time::{Date, Duration};

use super::setoran::Span;
use crate::auth::CurrentUser;
use crate::finance::money;
use crate::quran::{self, Coverage};
use crate::santri;

/// Everything a santri has memorised.
pub struct Total {
    pub ayat: u16,
    pub pages: f64,
    pub juz: f64,
    pub completed_juz: Vec<u8>,
}

impl Total {
    /// `± 3,5 juz · ± 70,2 halaman · 1.234 ayat`.
    pub fn label(&self) -> String {
        format!(
            "± {} juz · ± {} halaman · {} ayat",
            quran::decimal_id(self.juz),
            quran::decimal_id(self.pages),
            money::format_number(self.ayat.into())
        )
    }
}

/// One week, from Monday to Sunday.
pub struct Week {
    pub monday: Date,
    /// Valid setoran.
    pub setoran: u32,
    /// Ayat of the setoran that count towards the total, repeats included.
    pub new_ayat: u32,
}

pub struct Summary {
    /// Over all time, not only the period.
    pub total: Total,
    /// Valid setoran in the period.
    pub setoran: u32,
    /// Ayat of the period's setoran that count, repeats included.
    pub new_ayat: u32,
    /// The date of the latest valid setoran, even one before the period.
    pub last: Option<Date>,
}

/// A santri who has not recited lately.
pub struct IdleRow {
    pub santri_id: i64,
    pub nis: String,
    pub full_name: String,
    pub halaqah: Option<String>,
    /// `None` if they never have.
    pub last: Option<Date>,
}

fn parse_date(text: &str) -> Option<Date> {
    let date = Date::parse(text, &Iso8601::DATE).ok();
    if date.is_none() {
        say_error!("setoran: invalid date {text:?}, skipped");
    }
    date
}

#[derive(sqlx::FromRow)]
struct Counted {
    id: i64,
    #[sqlx(flatten)]
    span: Span,
}

/// The ayat of the santri's valid setoran whose type adds to the hafalan and
/// whose grade counts.
pub async fn total(pool: &SqlitePool, santri_id: i64) -> anyhow::Result<Total> {
    total_in(&mut *pool.acquire().await?, santri_id).await
}

async fn total_in(conn: &mut SqliteConnection, santri_id: i64) -> anyhow::Result<Total> {
    let rows: Vec<Counted> = sqlx::query_as(
        "SELECT s.id, s.start_surah, s.start_ayah, s.end_surah, s.end_ayah \
         FROM setoran s \
         JOIN setoran_types t ON t.id = s.type_id \
         JOIN setoran_grades g ON g.id = s.grade_id \
         WHERE s.santri_id = ? AND s.status = 'sah' AND t.adds = 1 AND g.counts = 1",
    )
    .bind(santri_id)
    .fetch_all(conn)
    .await?;
    let mut coverage = Coverage::new();
    for range in rows.iter().filter_map(|row| row.span.range(row.id)) {
        coverage.add(&range);
    }
    Ok(Total {
        ayat: coverage.ayat(),
        pages: coverage.pages(),
        juz: coverage.juz(),
        completed_juz: coverage.completed_juz(),
    })
}

#[derive(sqlx::FromRow)]
struct Recorded {
    id: i64,
    recorded_on: String,
    #[sqlx(flatten)]
    span: Span,
    counted: bool,
}

/// The date of each of the santri's valid setoran from `from` to `to`, with
/// the ayat it adds to the hafalan: 0 if it does not count.
async fn recorded(
    conn: &mut SqliteConnection,
    santri_id: i64,
    from: Date,
    to: Date,
) -> anyhow::Result<Vec<(Date, u32)>> {
    let rows: Vec<Recorded> = sqlx::query_as(
        "SELECT s.id, s.recorded_on, s.start_surah, s.start_ayah, s.end_surah, s.end_ayah, \
         t.adds = 1 AND g.counts = 1 AS counted \
         FROM setoran s \
         JOIN setoran_types t ON t.id = s.type_id \
         JOIN setoran_grades g ON g.id = s.grade_id \
         WHERE s.santri_id = ? AND s.status = 'sah' AND s.recorded_on BETWEEN ? AND ?",
    )
    .bind(santri_id)
    .bind(from.to_string())
    .bind(to.to_string())
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            let range = row.span.range(row.id)?;
            let ayat = if row.counted { range.ayat_count() } else { 0 };
            Some((parse_date(&row.recorded_on)?, ayat.into()))
        })
        .collect())
}

/// The last `weeks` weeks up to the one holding `today`, oldest first.
pub async fn weekly(
    pool: &SqlitePool,
    santri_id: i64,
    today: Date,
    weeks: u8,
) -> anyhow::Result<Vec<Week>> {
    let this_monday = today - Duration::days(today.weekday().number_days_from_monday().into());
    let mut found: Vec<Week> = (0..weeks)
        .rev()
        .map(|back| Week {
            monday: this_monday - Duration::weeks(back.into()),
            setoran: 0,
            new_ayat: 0,
        })
        .collect();
    let Some(first) = found.first().map(|week| week.monday) else {
        return Ok(found);
    };
    let sunday = this_monday + Duration::days(6);
    let conn = &mut *pool.acquire().await?;
    for (date, ayat) in recorded(conn, santri_id, first, sunday).await? {
        let index = (date - first).whole_days() / 7;
        if let Some(week) = usize::try_from(index).ok().and_then(|i| found.get_mut(i)) {
            week.setoran += 1;
            week.new_ayat += ayat;
        }
    }
    Ok(found)
}

/// What a santri did from `from` on, with their total.
pub async fn summary_since(
    pool: &SqlitePool,
    santri_id: i64,
    from: Date,
) -> anyhow::Result<Summary> {
    summary_between(pool, santri_id, from, Date::MAX).await
}

/// [`summary_since`] with a period that ends with `to`, that day included. The
/// total and the latest date stay those of all time.
pub async fn summary_between(
    pool: &SqlitePool,
    santri_id: i64,
    from: Date,
    to: Date,
) -> anyhow::Result<Summary> {
    summary_between_in(&mut *pool.acquire().await?, santri_id, from, to).await
}

/// [`summary_since`] inside a transaction.
pub async fn summary_since_in(
    conn: &mut SqliteConnection,
    santri_id: i64,
    from: Date,
) -> anyhow::Result<Summary> {
    summary_between_in(conn, santri_id, from, Date::MAX).await
}

async fn summary_between_in(
    conn: &mut SqliteConnection,
    santri_id: i64,
    from: Date,
    to: Date,
) -> anyhow::Result<Summary> {
    let period = recorded(conn, santri_id, from, to).await?;
    let last: Option<String> = sqlx::query_scalar(
        "SELECT recorded_on FROM setoran WHERE santri_id = ? AND status = 'sah' \
         ORDER BY recorded_on DESC LIMIT 1",
    )
    .bind(santri_id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(Summary {
        total: total_in(conn, santri_id).await?,
        setoran: period.len().try_into()?,
        new_ayat: period.iter().map(|(_, ayat)| ayat).sum(),
        last: last.as_deref().and_then(parse_date),
    })
}

#[derive(sqlx::FromRow)]
struct Idle {
    santri_id: i64,
    nis: String,
    full_name: String,
    halaqah: Option<String>,
    last: Option<String>,
}

/// The active santri whose hafalan the user may see (of one halaqah, if given)
/// with no valid setoran in the `days` days up to `today`: the longest silent
/// first, then those who never recited, each by name.
pub async fn halaqah_idle(
    pool: &SqlitePool,
    user: &CurrentUser,
    halaqah_id: Option<i64>,
    today: Date,
    days: u16,
) -> anyhow::Result<Vec<IdleRow>> {
    let from = today - Duration::days(i64::from(days.max(1)) - 1);
    // The subquery reads the end of the santri's part of the index, not their
    // whole history.
    let mut query = QueryBuilder::new(
        "WITH found AS MATERIALIZED (SELECT s.id AS santri_id, s.nis, s.full_name, \
         h.name AS halaqah, (SELECT x.recorded_on FROM setoran x WHERE x.santri_id = s.id \
         AND x.status = 'sah' AND x.recorded_on <= ",
    );
    query.push_bind(today.to_string()).push(
        " ORDER BY x.recorded_on DESC LIMIT 1) AS last \
         FROM santri s LEFT JOIN halaqahs h ON h.id = s.halaqah_id WHERE s.status = 'aktif'",
    );
    santri::push_hafalan_access(&mut query, user);
    if let Some(id) = halaqah_id {
        query.push(" AND s.halaqah_id = ").push_bind(id);
    }
    query
        .push(") SELECT * FROM found WHERE last IS NULL OR last < ")
        .push_bind(from.to_string())
        .push(" ORDER BY last IS NULL, last, full_name COLLATE NOCASE, santri_id");
    let rows: Vec<Idle> = query.build_query_as().fetch_all(pool).await?;
    Ok(rows
        .into_iter()
        .map(|row| IdleRow {
            santri_id: row.santri_id,
            nis: row.nis,
            full_name: row.full_name,
            halaqah: row.halaqah,
            last: row.last.as_deref().and_then(parse_date),
        })
        .collect())
}
