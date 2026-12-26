//! The pages under `/absensi`: the sheets and the recaps for admins and the
//! officers of a part, the settings for admins only.

use std::collections::HashMap;

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use serde::Deserialize;
use sqlx::SqlitePool;
use time::format_description::well_known::{Iso8601, Rfc3339};
use time::{Date, Duration, OffsetDateTime, Weekday};

use super::lembar::{self, Key, Line, Sheet, SheetError};
use super::rekap::{self, Counts, Total};
use super::settings::{self, Officer};
use super::{Part, Prayer, Status, require_attendance, require_part};
use crate::app::AppState;
use crate::auth::{self, CurrentUser, Role};
use crate::error::AppError;
use crate::finance::clock::{self, Zone};
use crate::finance::reports::Cell;
use crate::finance::{self, date_label, settings as app_settings};
use crate::{db, master, santri};

const BAD_DATE: &str = "Tanggal tidak valid";
const DATES_REVERSED: &str = "Tanggal awal tidak boleh setelah tanggal akhir";
const NO_PRAYER: &str = "Pilih minimal satu salat";
/// The days of a recap, today included, when no dates are asked for.
const RECAP_DAYS: i64 = 30;
const NO_ROOM: &str = "Tanpa kamar";

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/absensi", get(home))
        .route("/absensi/rekap", get(recap))
        .route("/absensi/santri/{id}", get(santri_page))
        .route(
            "/absensi/pengaturan",
            get(settings_page).post(save_settings),
        )
        .route(
            "/absensi/{date}/{prayer}/{part}",
            get(sheet_page).post(save_sheet),
        )
        .route("/absensi/{date}/{prayer}/{part}/hapus", post(delete_sheet))
}

/// Not kept by the browser: a sheet shown again must be the present one, and
/// others may use the phone later.
fn render(page: impl Template) -> Result<Response, AppError> {
    let html = page.render().map_err(anyhow::Error::from)?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Html(html)).into_response())
}

async fn today(pool: &SqlitePool) -> anyhow::Result<Date> {
    Ok(clock::local_today(app_settings::zone(pool).await?))
}

fn parse_date(text: &str) -> Option<Date> {
    db::valid_date(text)
        .then(|| Date::parse(text, &Iso8601::DATE).ok())
        .flatten()
}

/// `Sabtu, 26 Desember 2026`
fn day_label(date: Date) -> String {
    let day = match date.weekday() {
        Weekday::Monday => "Senin",
        Weekday::Tuesday => "Selasa",
        Weekday::Wednesday => "Rabu",
        Weekday::Thursday => "Kamis",
        Weekday::Friday => "Jumat",
        Weekday::Saturday => "Sabtu",
        Weekday::Sunday => "Ahad",
    };
    format!("{day}, {}", date_label(&date.to_string()))
}

/// `26 Desember 2026 19.05` in the zone.
fn time_label(stored: &str, zone: Zone) -> String {
    match OffsetDateTime::parse(stored, &Rfc3339) {
        Ok(at) => {
            let at = at.to_offset(zone.offset());
            let date = date_label(&at.date().to_string());
            format!("{date} {:02}.{:02}", at.hour(), at.minute())
        }
        Err(_) => stored.to_owned(),
    }
}

fn path(key: Key) -> String {
    format!(
        "/absensi/{}/{}/{}",
        key.date,
        key.prayer.as_str(),
        key.part.slug()
    )
}

/// `2 masbuk, 3 alpa, 1 uzur`, without what nobody was.
fn counts_label(counts: Counts) -> String {
    let parts: Vec<String> = [
        (counts.alpa, "alpa"),
        (counts.masbuk, "masbuk"),
        (counts.uzur, "uzur"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, name)| format!("{count} {name}"))
    .collect();
    if parts.is_empty() {
        "Semua hadir".to_owned()
    } else {
        parts.join(", ")
    }
}

// --- The day ------------------------------------------------------------------

struct Square {
    part: &'static str,
    /// `None` where there is nothing to open.
    link: Option<String>,
    /// `None` while nobody took it.
    counts: Option<String>,
}

struct PrayerRow {
    prayer: &'static str,
    squares: Vec<Square>,
}

#[derive(Template)]
#[template(path = "absensi/beranda.html")]
struct HomePage<'a> {
    user: Option<&'a CurrentUser>,
    admin: bool,
    date: String,
    label: String,
    today: String,
    previous: Option<String>,
    next: Option<String>,
    parts: &'a [Part],
    rows: Vec<PrayerRow>,
    saved: Option<String>,
    error: Option<&'static str>,
    /// Nobody was appointed yet; for admins.
    no_officers: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct DayQuery {
    tanggal: String,
    /// `<prayer>-<part>` of the sheet just stored.
    disimpan: String,
}

async fn home(
    State(state): State<AppState>,
    user: CurrentUser,
    Query(query): Query<DayQuery>,
) -> Result<Response, AppError> {
    require_attendance(&user)?;
    let pool = &state.pool;
    let today = today(pool).await?;
    let (date, error) = match query.tanggal.as_str() {
        "" => (today, None),
        typed => match parse_date(typed) {
            Some(date) if date <= today => (date, None),
            Some(_) => (today, SheetError::Future.message()),
            None => (today, Some(BAD_DATE)),
        },
    };
    let sheets = rekap::day(pool, date).await?;
    let taken = settings::prayers(pool).await?;
    let rows = Prayer::ALL
        .into_iter()
        .filter_map(|prayer| {
            let squares: Vec<Square> = user
                .attendance
                .iter()
                .map(|&part| {
                    let key = Key { date, prayer, part };
                    let found = sheets
                        .iter()
                        .find(|(p, of, _)| *p == prayer && *of == part)
                        .map(|(_, _, counts)| counts_label(*counts));
                    let open = found.is_some()
                        || (taken.contains(&prayer) && lembar::check(&user, key, today).is_ok());
                    Square {
                        part: part.label(),
                        link: open.then(|| path(key)),
                        counts: found,
                    }
                })
                .collect();
            let shown = taken.contains(&prayer) || squares.iter().any(|s| s.counts.is_some());
            shown.then(|| PrayerRow {
                prayer: prayer.label(),
                squares,
            })
        })
        .collect();
    let saved = query.disimpan.split_once('-').and_then(|(prayer, part)| {
        let (prayer, part) = (Prayer::parse(prayer)?, Part::from_slug(part)?);
        Some(format!("{} {}", prayer.label(), part.label()))
    });
    let no_officers = user.is_admin()
        && settings::officers(pool)
            .await?
            .iter()
            .all(|officer| officer.parts.is_empty());
    render(HomePage {
        user: Some(&user),
        admin: user.is_admin(),
        date: date.to_string(),
        label: day_label(date),
        today: today.to_string(),
        previous: date.previous_day().map(|date| date.to_string()),
        next: date
            .next_day()
            .filter(|next| *next <= today)
            .map(|date| date.to_string()),
        parts: &user.attendance,
        rows,
        saved,
        error,
        no_officers,
    })
}

// --- A sheet ------------------------------------------------------------------

struct Room {
    name: String,
    lines: Vec<Line>,
    away: usize,
}

/// What the button that copies the excused offers.
struct Copy {
    label: String,
    marks: HashMap<i64, Status>,
}

impl Copy {
    fn mark(&self, santri_id: &i64) -> &'static str {
        self.marks.get(santri_id).map_or("", |mark| mark.as_str())
    }
}

#[derive(Template)]
#[template(path = "absensi/lembar.html")]
struct SheetPage<'a> {
    user: Option<&'a CurrentUser>,
    title: String,
    label: String,
    path: String,
    back: String,
    version: i64,
    saved: Option<String>,
    choices: Vec<Status>,
    rooms: Vec<Room>,
    total: usize,
    away: usize,
    late: usize,
    copy: Option<Copy>,
    /// Whether the user may still store it.
    editable: bool,
    error: Option<&'static str>,
    may_delete: bool,
}

fn key_of((date, prayer, part): (String, String, String)) -> Result<Key, AppError> {
    let key = || {
        Some(Key {
            date: parse_date(&date)?,
            prayer: Prayer::parse(&prayer)?,
            part: Part::from_slug(&part)?,
        })
    };
    key().ok_or(AppError::NotFound)
}

fn by_room(lines: Vec<Line>) -> Vec<Room> {
    let mut rooms: Vec<Room> = Vec::new();
    let mut current: Option<Option<String>> = None;
    for line in lines {
        if current.as_ref() != Some(&line.room) {
            current = Some(line.room.clone());
            rooms.push(Room {
                name: line.room.clone().unwrap_or_else(|| NO_ROOM.to_owned()),
                lines: Vec::new(),
                away: 0,
            });
        }
        if let Some(room) = rooms.last_mut() {
            room.away += usize::from(line.status.is_away());
            room.lines.push(line);
        }
    }
    rooms
}

async fn show_sheet(
    state: &AppState,
    user: &CurrentUser,
    key: Key,
    sheet: Sheet,
    error: Option<&'static str>,
) -> Result<Response, AppError> {
    let pool = &state.pool;
    let allowed = lembar::check(user, key, today(pool).await?);
    let editable = allowed.is_ok();
    let copy = if editable {
        lembar::excused_before(pool, key).await?
    } else {
        None
    };
    let zone = app_settings::zone(pool).await?;
    let is = |test: fn(Status) -> bool| sheet.lines.iter().filter(|l| test(l.status)).count();
    render(SheetPage {
        user: Some(user),
        title: format!("{} {}", key.prayer.label(), key.part.label()),
        label: day_label(key.date),
        path: path(key),
        back: format!("/absensi?tanggal={}", key.date),
        version: sheet.version,
        saved: sheet
            .saved
            .map(|(name, at)| format!("{name}, {}", time_label(&at, zone))),
        choices: Status::choices(key.part).collect(),
        total: sheet.lines.len(),
        away: is(Status::is_away),
        late: is(|status| status == Status::Masbuk),
        rooms: by_room(sheet.lines),
        copy: copy.map(|before| Copy {
            label: format!(
                "{} {}",
                before.prayer.label(),
                date_label(&before.date.to_string())
            ),
            marks: before.marks,
        }),
        editable,
        error: error.or_else(|| allowed.err().and_then(|error| error.message())),
        may_delete: user.is_admin() && sheet.version > 0,
    })
}

async fn sheet_page(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(parts): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    let key = key_of(parts)?;
    require_part(&user, key.part)?;
    let sheet = lembar::open(&state.pool, key).await?;
    if sheet.version == 0 {
        // There is nothing to see on it either.
        let refused = match lembar::check(&user, key, today(&state.pool).await?) {
            Err(error) => error.message(),
            Ok(()) if !settings::prayers(&state.pool).await?.contains(&key.prayer) => {
                SheetError::NotTaken.message()
            }
            Ok(()) => None,
        };
        if let Some(message) = refused {
            return Err(AppError::BadRequest(message.to_owned()));
        }
    }
    show_sheet(&state, &user, key, sheet, None).await
}

/// The fields are `versi`, and `s<id>` with the mark of each santri.
async fn save_sheet(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(parts): Path<(String, String, String)>,
    headers: HeaderMap,
    Form(fields): Form<Vec<(String, String)>>,
) -> Result<Response, AppError> {
    let key = key_of(parts)?;
    require_part(&user, key.part)?;
    let bad = || AppError::BadRequest("Isi lembar tidak bisa dibaca".to_owned());
    let mut version = 0;
    let mut marks = HashMap::new();
    for (name, value) in &fields {
        if name == "versi" {
            version = value.parse().map_err(|_| bad())?;
        } else if let Some(id) = name.strip_prefix('s') {
            let id: i64 = id.parse().map_err(|_| bad())?;
            marks.insert(id, Status::parse(value).ok_or_else(bad)?);
        }
    }
    let partial = headers.contains_key("HX-Request");
    let today = today(&state.pool).await?;
    let error = match lembar::save(&state.pool, &user, key, version, &marks, today).await {
        Ok(()) => {
            let to = format!(
                "/absensi?tanggal={}&disimpan={}-{}",
                key.date,
                key.prayer.as_str(),
                key.part.slug()
            );
            return Ok(if partial {
                ([("HX-Redirect", to)], ()).into_response()
            } else {
                Redirect::to(&to).into_response()
            });
        }
        Err(error) => error,
    };
    let message = match error {
        SheetError::NotAllowed => return Err(AppError::Forbidden),
        SheetError::NotFound => return Err(AppError::NotFound),
        SheetError::BadMark => return Err(bad()),
        SheetError::Internal(error) => return Err(error.into()),
        error => error.message().unwrap_or_default(),
    };
    if partial {
        // Into the open page, which keeps its marks.
        return Ok(Html(message).into_response());
    }
    let mut sheet = lembar::open(&state.pool, key).await?;
    // Saving again must not get past a change that was not looked at.
    sheet.version = version;
    for line in &mut sheet.lines {
        if let Some(mark) = marks.get(&line.santri_id) {
            line.status = *mark;
        }
    }
    let page = show_sheet(&state, &user, key, sheet, Some(message)).await?;
    Ok((StatusCode::CONFLICT, page).into_response())
}

async fn delete_sheet(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(parts): Path<(String, String, String)>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    let key = key_of(parts)?;
    match lembar::delete(&state.pool, &user, key).await {
        // It may be the second click.
        Ok(()) | Err(SheetError::NotFound) => {
            Ok(Redirect::to(&format!("/absensi?tanggal={}", key.date)).into_response())
        }
        Err(SheetError::Internal(error)) => Err(error.into()),
        Err(_) => Err(AppError::Forbidden),
    }
}

// --- The recaps ---------------------------------------------------------------

#[derive(Default, Deserialize)]
#[serde(default)]
struct RangeQuery {
    dari: String,
    sampai: String,
    bagian: String,
    kamar: String,
    format: String,
}

/// The dates asked for, by default the last [`RECAP_DAYS`] days, and what is
/// wrong with them.
fn range(query: &RangeQuery, today: Date) -> (Date, Date, Option<&'static str>) {
    let before = |to: Date| to - Duration::days(RECAP_DAYS - 1);
    let date = |typed: &str, other: Date| match typed {
        "" => Some(other),
        // The first and last years leave no room to count from.
        typed => parse_date(typed).filter(|date| (2000..=9000).contains(&date.year())),
    };
    let found =
        date(&query.sampai, today).and_then(|to| Some((date(&query.dari, before(to))?, to)));
    match found {
        None => (before(today), today, Some(BAD_DATE)),
        Some((from, to)) if from > to => (before(today), today, Some(DATES_REVERSED)),
        Some((from, to)) => (from, to, None),
    }
}

#[derive(Template)]
#[template(path = "absensi/rekap.html")]
struct RecapPage<'a> {
    user: Option<&'a CurrentUser>,
    parts: &'a [Part],
    part: Part,
    from: String,
    to: String,
    rooms: Vec<(i64, String)>,
    room: Option<i64>,
    sheets: i64,
    rows: Vec<Total>,
    csv: String,
    error: Option<&'static str>,
}

async fn recap(
    State(state): State<AppState>,
    user: CurrentUser,
    Query(query): Query<RangeQuery>,
) -> Result<Response, AppError> {
    require_attendance(&user)?;
    let pool = &state.pool;
    let part = match query.bagian.as_str() {
        "" => user.attendance[0],
        typed => Part::from_slug(typed).ok_or(AppError::NotFound)?,
    };
    require_part(&user, part)?;
    let (from, to, error) = range(&query, today(pool).await?);
    let room = query.kamar.parse().ok();
    let rows = rekap::totals(pool, part, from, to, room).await?;
    if query.format == "csv" && error.is_none() {
        let headers = [
            "NIS",
            "Nama",
            "Kamar",
            "Hadir",
            "Masbuk",
            "Uzur",
            "Alpa",
            "Kehadiran",
        ];
        let cells: Vec<Vec<Cell>> = rows
            .into_iter()
            .map(|row| {
                vec![
                    finance::text(row.nis),
                    finance::text(row.name),
                    finance::text(row.room.unwrap_or_default()),
                    Cell::Number(row.counts.hadir),
                    Cell::Number(row.counts.masbuk),
                    Cell::Number(row.counts.uzur),
                    Cell::Number(row.counts.alpa),
                    finance::text(
                        // A dash alone would look like a formula.
                        row.counts
                            .percent()
                            .map_or_else(String::new, |p| format!("{p}%")),
                    ),
                ]
            })
            .collect();
        let name = format!("absensi-{}", part.slug());
        return finance::download(pool, &name, &headers, &cells).await;
    }
    let room_text = room.map(|id: i64| id.to_string()).unwrap_or_default();
    let csv = serde_urlencoded::to_string([
        ("dari", from.to_string().as_str()),
        ("sampai", to.to_string().as_str()),
        ("bagian", part.slug()),
        ("kamar", room_text.as_str()),
        ("format", "csv"),
    ])
    .map_err(anyhow::Error::from)?;
    render(RecapPage {
        user: Some(&user),
        parts: &user.attendance,
        part,
        from: from.to_string(),
        to: to.to_string(),
        rooms: master::list_rooms(pool).await?,
        room,
        sheets: rekap::sheets(pool, part, from, to).await?,
        rows,
        csv,
        error,
    })
}

struct Event {
    date: String,
    prayer: &'static str,
    status: &'static str,
}

#[derive(Template)]
#[template(path = "absensi/santri.html")]
struct SantriPage<'a> {
    user: Option<&'a CurrentUser>,
    id: i64,
    name: &'a str,
    nis: &'a str,
    room: &'a str,
    from: String,
    to: String,
    counts: Counts,
    /// All but those on time.
    events: Vec<Event>,
    back: String,
    error: Option<&'static str>,
}

async fn santri_page(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Query(query): Query<RangeQuery>,
) -> Result<Response, AppError> {
    require_attendance(&user)?;
    let pool = &state.pool;
    let santri = santri::find(pool, id).await?.ok_or(AppError::NotFound)?;
    let part = Part::from_db(&santri.gender).ok_or(AppError::NotFound)?;
    require_part(&user, part)?;
    let (from, to, error) = range(&query, today(pool).await?);
    let items = rekap::of_santri(pool, id, &user.attendance, from, to).await?;
    render(SantriPage {
        user: Some(&user),
        id,
        name: &santri.full_name,
        nis: &santri.nis,
        room: santri.room_name.as_deref().unwrap_or(NO_ROOM),
        from: from.to_string(),
        to: to.to_string(),
        counts: rekap::count(&items),
        events: items
            .iter()
            .filter(|item| item.status != Status::Hadir)
            .map(|item| Event {
                date: date_label(&item.date),
                prayer: item.prayer.label(),
                status: item.status.label(),
            })
            .collect(),
        back: format!("dari={from}&sampai={to}&bagian={}", part.slug()),
        error,
    })
}

// --- The settings -------------------------------------------------------------

#[derive(Template)]
#[template(path = "absensi/pengaturan.html")]
struct SettingsPage<'a> {
    user: Option<&'a CurrentUser>,
    prayers: Vec<(Prayer, bool)>,
    officers: Vec<Officer>,
    saved: bool,
    error: Option<&'static str>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct SavedQuery {
    disimpan: String,
}

async fn show_settings(
    state: &AppState,
    user: &CurrentUser,
    saved: bool,
    error: Option<&'static str>,
) -> Result<Response, AppError> {
    let taken = settings::prayers(&state.pool).await?;
    render(SettingsPage {
        user: Some(user),
        prayers: Prayer::ALL
            .into_iter()
            .map(|prayer| (prayer, taken.contains(&prayer)))
            .collect(),
        officers: settings::officers(&state.pool).await?,
        saved,
        error,
    })
}

async fn settings_page(
    State(state): State<AppState>,
    user: CurrentUser,
    Query(query): Query<SavedQuery>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    show_settings(&state, &user, !query.disimpan.is_empty(), None).await
}

/// The ticked boxes: `salat` with a prayer, `putra` and `putri` with a user.
async fn save_settings(
    State(state): State<AppState>,
    user: CurrentUser,
    Form(fields): Form<Vec<(String, String)>>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    let chosen = |prayer: &Prayer| {
        fields
            .iter()
            .any(|(name, value)| name == "salat" && value == prayer.as_str())
    };
    let prayers: Vec<Prayer> = Prayer::ALL.into_iter().filter(chosen).collect();
    if prayers.is_empty() {
        return show_settings(&state, &user, false, Some(NO_PRAYER)).await;
    }
    let officers: Vec<(i64, Part)> = fields
        .iter()
        .filter_map(|(name, value)| Some((value.parse().ok()?, Part::from_slug(name)?)))
        .collect();
    settings::save(&state.pool, user.id, &prayers, &officers).await?;
    Ok(Redirect::to("/absensi/pengaturan?disimpan=1").into_response())
}
