//! What the sheets add up to. Izin, sakit and haid are only given together, as
//! `uzur`: the rest would tell who had her period.

use sqlx::{QueryBuilder, SqlitePool};
use time::Date;

use super::{Part, Prayer, Status};

/// How many santri were what.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, sqlx::FromRow)]
pub struct Counts {
    pub hadir: i64,
    pub masbuk: i64,
    pub uzur: i64,
    pub alpa: i64,
}

impl Counts {
    /// The share of the prayers that a santri came to, late or not, of those
    /// they had to come to. Rounded down, so that 100% means every one.
    pub fn percent(&self) -> Option<i64> {
        let came = self.hadir + self.masbuk;
        let all = came + self.alpa;
        (all > 0).then(|| came * 100 / all)
    }

    pub fn percent_label(&self) -> String {
        self.percent()
            .map_or_else(|| "-".to_owned(), |percent| format!("{percent}%"))
    }
}

/// Selects the columns of [`Counts`] from `attendance_entries e`.
const COUNTS: &str = "COALESCE(SUM(e.status = 0), 0) AS hadir, \
     COALESCE(SUM(e.status = 1), 0) AS masbuk, \
     COALESCE(SUM(e.status IN (2, 3, 4)), 0) AS uzur, \
     COALESCE(SUM(e.status = 5), 0) AS alpa";

/// The sheets of a day.
pub async fn day(pool: &SqlitePool, date: Date) -> anyhow::Result<Vec<(Prayer, Part, Counts)>> {
    #[derive(sqlx::FromRow)]
    struct Row {
        prayer: String,
        part: String,
        #[sqlx(flatten)]
        counts: Counts,
    }
    let mut query = QueryBuilder::new("SELECT h.prayer, h.part, ");
    query
        .push(COUNTS)
        .push(
            " FROM attendance_sheets h JOIN attendance_entries e ON e.sheet_id = h.id \
             WHERE h.held_on = ",
        )
        .push_bind(date.to_string())
        .push(" GROUP BY h.id");
    let rows: Vec<Row> = query.build_query_as().fetch_all(pool).await?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            Some((
                Prayer::parse(&row.prayer)?,
                Part::from_db(&row.part)?,
                row.counts,
            ))
        })
        .collect())
}

#[derive(sqlx::FromRow)]
pub struct Total {
    pub santri_id: i64,
    pub nis: String,
    pub name: String,
    /// Where they live now.
    pub room: Option<String>,
    #[sqlx(flatten)]
    pub counts: Counts,
}

/// Everybody on the sheets of a period, those with the most alpa first.
pub async fn totals(
    pool: &SqlitePool,
    part: Part,
    from: Date,
    to: Date,
    room: Option<i64>,
) -> anyhow::Result<Vec<Total>> {
    let mut query =
        QueryBuilder::new("SELECT s.id AS santri_id, s.nis, s.full_name AS name, r.name AS room, ");
    query
        .push(COUNTS)
        .push(
            " FROM attendance_sheets h JOIN attendance_entries e ON e.sheet_id = h.id \
             JOIN santri s ON s.id = e.santri_id LEFT JOIN rooms r ON r.id = s.room_id \
             WHERE h.part = ",
        )
        .push_bind(part.as_str())
        .push(" AND h.held_on BETWEEN ")
        .push_bind(from.to_string())
        .push(" AND ")
        .push_bind(to.to_string());
    if let Some(room) = room {
        query.push(" AND s.room_id = ").push_bind(room);
    }
    query.push(" GROUP BY s.id ORDER BY alpa DESC, s.full_name COLLATE NOCASE, s.id");
    Ok(query.build_query_as().fetch_all(pool).await?)
}

/// How many sheets a period has.
pub async fn sheets(pool: &SqlitePool, part: Part, from: Date, to: Date) -> anyhow::Result<i64> {
    Ok(sqlx::query_scalar(
        "SELECT COUNT(*) FROM attendance_sheets WHERE part = ? AND held_on BETWEEN ? AND ?",
    )
    .bind(part.as_str())
    .bind(from.to_string())
    .bind(to.to_string())
    .fetch_one(pool)
    .await?)
}

/// A prayer of a santri.
pub struct Attended {
    /// `YYYY-MM-DD`.
    pub date: String,
    pub prayer: Prayer,
    pub part: Part,
    pub status: Status,
}

/// The prayers of a santri in a period, on the sheets of the given parts, the
/// latest first.
pub async fn of_santri(
    pool: &SqlitePool,
    santri_id: i64,
    parts: &[Part],
    from: Date,
    to: Date,
) -> anyhow::Result<Vec<Attended>> {
    let rows: Vec<(String, String, String, i64)> = sqlx::query_as(
        "SELECT h.held_on, h.prayer, h.part, e.status \
         FROM attendance_sheets h JOIN attendance_entries e ON e.sheet_id = h.id \
         WHERE e.santri_id = ? AND h.held_on BETWEEN ? AND ?",
    )
    .bind(santri_id)
    .bind(from.to_string())
    .bind(to.to_string())
    .fetch_all(pool)
    .await?;
    let mut found: Vec<Attended> = rows
        .into_iter()
        .filter_map(|(date, prayer, part, status)| {
            Some(Attended {
                date,
                prayer: Prayer::parse(&prayer)?,
                part: Part::from_db(&part)?,
                status: Status::from_i64(status)?,
            })
        })
        .filter(|item| parts.contains(&item.part))
        .collect();
    found.sort_by(|a, b| (&b.date, b.prayer).cmp(&(&a.date, a.prayer)));
    Ok(found)
}

pub fn count(items: &[Attended]) -> Counts {
    let mut counts = Counts::default();
    for item in items {
        *match item.status {
            Status::Hadir => &mut counts.hadir,
            Status::Masbuk => &mut counts.masbuk,
            Status::Alpa => &mut counts.alpa,
            _ => &mut counts.uzur,
        } += 1;
    }
    counts
}
