//! The pages under `/hafalan`: the list of santri, recording setoran and the
//! recaps for admins and ustadz, the settings pages for admins only.

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use serde::Deserialize;
use time::format_description::well_known::Iso8601;
use time::{Date, Duration};

use super::rekap::{self, IdleRow, Total};
use super::require_hafalan;
use super::setoran::{self, NewSetoran, Setoran, SetoranError};
use super::settings::{self, Grade, Preset, SetoranType, SettingsError};
use crate::app::AppState;
use crate::auth::{self, CurrentUser, Role};
use crate::db;
use crate::error::AppError;
use crate::finance::{clock, date_label, settings as app_settings};
use crate::quran::{self, Ayah, Order, Surah};
use crate::santri::{self, Santri};

const SETTINGS_PATH: &str = "/hafalan/pengaturan";
const BAD_PRESET: &str = "Pilih susunan jenis dari daftar";
const BAD_ORDER: &str = "Pilih urutan hafalan dari daftar";
const ORDERS: [Order; 2] = [Order::Maju, Order::Juz30];
const BAD_DATE: &str = "Tanggal setoran tidak valid";
/// The most santri listed at once.
const MAX_LISTED: usize = 100;
/// Stands for "no halaqah" in the picker and the address.
const NO_HALAQAH: i64 = 0;
/// The weeks in a santri's chart.
const CHART_WEEKS: u8 = 12;
const DEFAULT_DAYS: u16 = 3;
const MAX_DAYS: u16 = 60;
const BAD_DAYS: &str = "Jumlah hari 1 sampai 60";

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/hafalan", get(home))
        .route("/hafalan/halaqah", get(idle_page))
        .route("/hafalan/santri/{id}", get(santri_page))
        .route(
            "/hafalan/santri/{id}/setor",
            get(setor_page).post(submit_setoran),
        )
        .route("/hafalan/surah/", get(no_surah_hint))
        .route("/hafalan/surah/{n}", get(surah_hint))
        .route("/hafalan/surah-akhir", get(end_surah))
        .route("/hafalan/setoran/{id}", get(detail_page))
        .route("/hafalan/setoran/{id}/batal", post(cancel_setoran))
        .route(SETTINGS_PATH, get(settings_page))
        .route("/hafalan/pengaturan/preset", post(choose_preset))
        .route("/hafalan/pengaturan/urutan", post(save_order))
        .route("/hafalan/jenis/baru", get(new_type_page).post(create_type))
        .route("/hafalan/jenis/{id}", get(edit_type_page).post(update_type))
        .route(
            "/hafalan/nilai/baru",
            get(new_grade_page).post(create_grade),
        )
        .route(
            "/hafalan/nilai/{id}",
            get(edit_grade_page).post(update_grade),
        )
}

#[derive(Template)]
#[template(path = "hafalan/pengaturan.html")]
struct SettingsPage<'a> {
    user: Option<&'a CurrentUser>,
    types: &'a [SetoranType],
    grades: &'a [Grade],
    orders: &'a [Order],
    order: Order,
    error: Option<&'a str>,
}

#[derive(Template)]
#[template(path = "hafalan/jenis_form.html")]
struct TypePage<'a> {
    user: Option<&'a CurrentUser>,
    /// The edited type; `None` when adding one.
    id: Option<i64>,
    fields: &'a ItemFields,
    error: Option<&'a str>,
}

#[derive(Template)]
#[template(path = "hafalan/nilai_form.html")]
struct GradePage<'a> {
    user: Option<&'a CurrentUser>,
    /// The edited grade; `None` when adding one.
    id: Option<i64>,
    fields: &'a ItemFields,
    error: Option<&'a str>,
}

/// The forms of a type and of a grade. Unticked boxes are not sent.
#[derive(Default, Deserialize)]
struct ItemFields {
    #[serde(default)]
    name: String,
    /// Types only.
    adds: Option<String>,
    /// Grades only.
    counts: Option<String>,
    active: Option<String>,
}

fn ticked(on: bool) -> Option<String> {
    on.then(|| "on".to_owned())
}

#[derive(Deserialize)]
struct PresetFields {
    #[serde(default)]
    preset: String,
}

#[derive(Deserialize)]
struct OrderFields {
    #[serde(default)]
    order: String,
}

fn require_admin(user: &CurrentUser) -> Result<(), AppError> {
    auth::require(user, &[Role::Admin])
}

fn render(page: impl Template) -> Result<Response, AppError> {
    let html = page.render().map_err(anyhow::Error::from)?;
    Ok(Html(html).into_response())
}

/// The message to show on the form, or the error page for anything else.
fn form_message(error: SettingsError) -> Result<&'static str, AppError> {
    match error.message() {
        Some(message) => Ok(message),
        None => match error {
            SettingsError::Internal(error) => Err(error.into()),
            _ => Err(AppError::NotFound),
        },
    }
}

/// One santri in the list.
struct Line {
    santri: Santri,
    /// The date of the latest setoran.
    last: Option<String>,
}

struct Group {
    name: String,
    lines: Vec<Line>,
}

/// A halaqah in the admin's picker.
struct Choice {
    id: i64,
    name: String,
}

/// The setoran just recorded.
struct Saved {
    id: i64,
    santri_name: String,
    range: String,
}

#[derive(Template)]
#[template(path = "hafalan/beranda.html", blocks = ["results"])]
struct HomePage<'a> {
    user: Option<&'a CurrentUser>,
    q: &'a str,
    groups: &'a [Group],
    saved: Option<&'a Saved>,
    /// Whether the setoran types have been chosen.
    ready: bool,
    admin: bool,
    /// The admin's picker; empty for an ustadz.
    halaqahs: &'a [Choice],
    picked: i64,
    /// More santri match than are listed.
    truncated: bool,
}

#[derive(Deserialize)]
struct HomeQuery {
    #[serde(default)]
    q: String,
    #[serde(default)]
    disimpan: String,
    #[serde(default)]
    halaqah: String,
}

/// The setoran named in the address, if the user may see it.
async fn saved(state: &AppState, user: &CurrentUser, id: &str) -> Result<Option<Saved>, AppError> {
    let Ok(id) = id.parse() else {
        return Ok(None);
    };
    let Some(found) = setoran::find(&state.pool, id).await? else {
        return Ok(None);
    };
    let visible = santri::visible_for_hafalan(&state.pool, user, found.santri_id).await?;
    Ok(visible.then(|| Saved {
        id,
        range: found.range.label(),
        santri_name: found.santri_name,
    }))
}

fn halaqah_of(members: &[Santri]) -> i64 {
    members
        .first()
        .and_then(|s| s.halaqah_id)
        .unwrap_or(NO_HALAQAH)
}

/// The halaqah the admin asked for; else their own, else the first.
async fn pick_halaqah(
    state: &AppState,
    user: &CurrentUser,
    halaqahs: &[Choice],
    asked: &str,
) -> Result<i64, AppError> {
    let listed = |id: &i64| halaqahs.iter().any(|h| h.id == *id);
    if let Some(id) = asked.parse().ok().filter(listed) {
        return Ok(id);
    }
    let own = if user.has(Role::Ustadz) {
        santri::halaqah_ids_of(&state.pool, user.id).await?
    } else {
        Vec::new()
    };
    let chosen = halaqahs
        .iter()
        .find(|h| own.contains(&h.id))
        .or_else(|| halaqahs.first());
    Ok(chosen.map_or(NO_HALAQAH, |h| h.id))
}

async fn home(
    State(state): State<AppState>,
    user: CurrentUser,
    headers: HeaderMap,
    Query(query): Query<HomeQuery>,
) -> Result<Response, AppError> {
    require_hafalan(&user)?;
    // When restoring its history htmx wants the whole page.
    let partial =
        headers.contains_key("HX-Request") && !headers.contains_key("HX-History-Restore-Request");
    let q = query.q.trim();
    let wanted = q.to_lowercase();
    let mut found = santri::in_halaqahs_of(&state.pool, &user).await?;
    let halaqahs: Vec<Choice> = if user.is_admin() {
        found
            .iter()
            .map(|(name, members)| Choice {
                id: halaqah_of(members),
                name: name.clone().unwrap_or_else(|| "Tanpa halaqah".to_owned()),
            })
            .collect()
    } else {
        Vec::new()
    };
    let picked = pick_halaqah(&state, &user, &halaqahs, &query.halaqah).await?;
    // An admin sees one halaqah at a time; a search looks through all of them.
    let one_halaqah = user.is_admin() && q.is_empty();
    let mut room = MAX_LISTED;
    let mut truncated = false;
    for (_, members) in &mut found {
        if one_halaqah && halaqah_of(members) != picked {
            members.clear();
        }
        members.retain(|s| {
            s.full_name.to_lowercase().contains(&wanted) || s.nis.to_lowercase().contains(&wanted)
        });
        truncated |= members.len() > room;
        members.truncate(room);
        room -= members.len();
    }
    let ids: Vec<i64> = found.iter().flat_map(|(_, m)| m).map(|s| s.id).collect();
    let mut dates = setoran::last_dates(&state.pool, &ids).await?;
    let groups: Vec<Group> = found
        .into_iter()
        .filter(|(_, members)| !members.is_empty())
        .map(|(name, members)| Group {
            name: name.unwrap_or_else(|| "Tanpa halaqah".to_owned()),
            lines: members
                .into_iter()
                .map(|santri| Line {
                    last: dates.remove(&santri.id).map(|date| date_label(&date)),
                    santri,
                })
                .collect(),
        })
        .collect();
    let saved = saved(&state, &user, &query.disimpan).await?;
    let view = HomePage {
        user: Some(&user),
        q,
        groups: &groups,
        saved: saved.as_ref(),
        ready: !settings::types(&state.pool, false).await?.is_empty(),
        admin: user.is_admin(),
        halaqahs: &halaqahs,
        picked,
        truncated,
    };
    let mut response = if partial {
        render(view.as_results())?
    } else {
        render(view)?
    };
    // Keeps the browser from showing a cached fragment as the whole page.
    response
        .headers_mut()
        .insert(header::VARY, HeaderValue::from_static("HX-Request"));
    Ok(response)
}

/// The setoran form: all text, so that nonsense gets a message on the form.
#[derive(Default, Deserialize)]
struct SetorFields {
    #[serde(default)]
    type_id: String,
    #[serde(default)]
    start_surah: String,
    #[serde(default)]
    start_ayah: String,
    #[serde(default)]
    end_surah: String,
    #[serde(default)]
    end_ayah: String,
    #[serde(default)]
    grade_id: String,
    #[serde(default)]
    note: String,
    #[serde(default)]
    recorded_on: String,
    #[serde(default)]
    form_token: String,
}

/// Text that is not a number becomes a surah or ayah that does not exist, and
/// an ayah too large for any surah stays too large.
fn read_ayah(surah: &str, ayah: &str) -> Ayah {
    Ayah {
        surah: surah.parse().unwrap_or(0),
        ayah: ayah
            .trim()
            .parse::<u64>()
            .map_or(0, |n| n.try_into().unwrap_or(u16::MAX)),
    }
}

/// What the form asks for, checked as far as it can be without the database.
fn read_form(santri_id: i64, fields: &SetorFields) -> Result<NewSetoran, String> {
    // 0 is no type and no grade; `record` refuses it.
    let type_id = fields.type_id.parse().unwrap_or(0);
    let grade_id = fields.grade_id.parse().unwrap_or(0);
    let range = quran::range(
        read_ayah(&fields.start_surah, &fields.start_ayah),
        read_ayah(&fields.end_surah, &fields.end_ayah),
    )?;
    let recorded_on = Some(fields.recorded_on.as_str())
        .filter(|date| db::valid_date(date))
        .and_then(|date| Date::parse(date, &Iso8601::DATE).ok())
        .ok_or(BAD_DATE)?;
    Ok(NewSetoran {
        santri_id,
        recorded_on,
        type_id,
        range,
        grade_id,
        note: Some(fields.note.clone()),
        form_token: Some(fields.form_token.clone()).filter(|token| !token.is_empty()),
    })
}

fn surah_text(surah: &Surah) -> String {
    format!("Surah {}: {} ayat", surah.name, surah.ayat)
}

#[derive(Template)]
#[template(path = "hafalan/setor.html")]
struct SetorPage<'a> {
    user: Option<&'a CurrentUser>,
    santri: &'a Santri,
    types: &'a [SetoranType],
    grades: &'a [Grade],
    surahs: &'a [Surah],
    fields: &'a SetorFields,
    hint: String,
    today: String,
    finished: bool,
    admin: bool,
    error: Option<&'a str>,
}

/// The santri, if the user may record for them: 404 if there is none, 403 if
/// they are someone else's.
async fn open_santri(state: &AppState, user: &CurrentUser, id: i64) -> Result<Santri, AppError> {
    require_hafalan(user)?;
    let found = santri::find(&state.pool, id)
        .await?
        .ok_or(AppError::NotFound)?;
    if !santri::visible_for_hafalan(&state.pool, user, id).await? {
        return Err(AppError::Forbidden);
    }
    Ok(found)
}

async fn today(state: &AppState) -> Result<Date, AppError> {
    Ok(clock::local_today(app_settings::zone(&state.pool).await?))
}

async fn show_setor(
    state: &AppState,
    user: &CurrentUser,
    santri: &Santri,
    fields: &SetorFields,
    finished: bool,
    error: Option<&str>,
) -> Result<Response, AppError> {
    let hint = fields
        .end_surah
        .parse()
        .ok()
        .and_then(quran::surah)
        .map(surah_text)
        .unwrap_or_default();
    let mut response = render(SetorPage {
        user: Some(user),
        santri,
        types: &settings::types(&state.pool, false).await?,
        grades: &settings::grades(&state.pool, false).await?,
        surahs: quran::surahs(),
        fields,
        hint,
        today: today(state).await?.to_string(),
        finished,
        admin: user.is_admin(),
        error,
    })?;
    // With Back a cached form would return with its used token, and the next
    // setoran typed into it would not be stored.
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

async fn setor_page(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    let santri = open_santri(&state, &user, id).await?;
    let suggestion = setoran::suggestion(&state.pool, id).await?;
    let surah = suggestion.start.map(|at| at.surah.to_string());
    let surah = surah.unwrap_or_default();
    let fields = SetorFields {
        type_id: suggestion
            .type_id
            .map_or_else(String::new, |t| t.to_string()),
        start_surah: surah.clone(),
        start_ayah: suggestion
            .start
            .map_or_else(String::new, |at| at.ayah.to_string()),
        end_surah: surah,
        recorded_on: today(&state).await?.to_string(),
        form_token: format!("{:032x}", rand::random::<u128>()),
        ..SetorFields::default()
    };
    show_setor(&state, &user, &santri, &fields, suggestion.finished, None).await
}

async fn submit_setoran(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Form(fields): Form<SetorFields>,
) -> Result<Response, AppError> {
    let santri = open_santri(&state, &user, id).await?;
    let message = match read_form(id, &fields) {
        Err(message) => message,
        Ok(new) => match setoran::record(&state.pool, &user, new).await {
            Ok(saved) => {
                let mut to = format!("/hafalan?disimpan={saved}");
                if user.is_admin() {
                    let halaqah = santri.halaqah_id.unwrap_or(NO_HALAQAH);
                    to.push_str(&format!("&halaqah={halaqah}"));
                }
                return Ok(Redirect::to(&to).into_response());
            }
            Err(SetoranError::Duplicate(saved)) => {
                let to = format!("/hafalan/setoran/{saved}?ulang=1");
                return Ok(Redirect::to(&to).into_response());
            }
            Err(error) => setoran_message(error)?.to_owned(),
        },
    };
    show_setor(&state, &user, &santri, &fields, false, Some(&message)).await
}

/// The message to show on the page, or the error page for anything else.
fn setoran_message(error: SetoranError) -> Result<&'static str, AppError> {
    match error.message() {
        Some(message) => Ok(message),
        None => Err(match error {
            SetoranError::Forbidden => AppError::Forbidden,
            SetoranError::Internal(error) => error.into(),
            _ => AppError::NotFound,
        }),
    }
}

async fn surah_hint(user: CurrentUser, Path(n): Path<String>) -> Result<Response, AppError> {
    require_hafalan(&user)?;
    let surah = n
        .parse()
        .ok()
        .and_then(quran::surah)
        .ok_or(AppError::NotFound)?;
    // Only embedded surah names and numbers: nothing to escape.
    Ok(Html(surah_text(surah)).into_response())
}

/// The hint once no surah is chosen.
async fn no_surah_hint(user: CurrentUser) -> Result<Response, AppError> {
    require_hafalan(&user)?;
    Ok(Html("").into_response())
}

#[derive(Template)]
#[template(path = "hafalan/surah_akhir_swap.html")]
struct EndSurah<'a> {
    surahs: &'a [Surah],
    selected: &'a str,
    hint: String,
}

#[derive(Deserialize)]
struct StartQuery {
    #[serde(default)]
    start_surah: String,
}

/// The end surah field and its hint, set to the start surah just chosen, so that
/// an earlier choice is never stored by accident.
async fn end_surah(
    user: CurrentUser,
    Query(query): Query<StartQuery>,
) -> Result<Response, AppError> {
    require_hafalan(&user)?;
    let chosen = query.start_surah.parse().ok().and_then(quran::surah);
    let selected = chosen.map_or_else(String::new, |s| s.number.to_string());
    render(EndSurah {
        surahs: quran::surahs(),
        selected: &selected,
        hint: chosen.map(surah_text).unwrap_or_default(),
    })
}

#[derive(Template)]
#[template(path = "hafalan/setoran_detail.html")]
struct DetailPage<'a> {
    user: Option<&'a CurrentUser>,
    setoran: &'a Setoran,
    range: String,
    date: String,
    /// The form of this setoran was sent again.
    repeated: bool,
    may_cancel: bool,
    error: Option<&'a str>,
}

async fn show_detail(
    state: &AppState,
    user: &CurrentUser,
    id: i64,
    repeated: bool,
    error: Option<&str>,
) -> Result<Response, AppError> {
    require_hafalan(user)?;
    let found = setoran::find(&state.pool, id)
        .await?
        .ok_or(AppError::NotFound)?;
    if !santri::visible_for_hafalan(&state.pool, user, found.santri_id).await? {
        return Err(AppError::Forbidden);
    }
    render(DetailPage {
        user: Some(user),
        setoran: &found,
        range: found.range.label(),
        date: date_label(&found.recorded_on),
        repeated,
        may_cancel: !found.cancelled && (user.is_admin() || user.id == found.ustadz_user_id),
        error,
    })
}

#[derive(Deserialize)]
struct DetailQuery {
    #[serde(default)]
    ulang: String,
}

async fn detail_page(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Query(query): Query<DetailQuery>,
) -> Result<Response, AppError> {
    show_detail(&state, &user, id, query.ulang == "1", None).await
}

#[derive(Deserialize)]
struct CancelFields {
    #[serde(default)]
    reason: String,
}

async fn cancel_setoran(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Form(fields): Form<CancelFields>,
) -> Result<Response, AppError> {
    require_hafalan(&user)?;
    match setoran::cancel(&state.pool, &user, id, &fields.reason).await {
        Ok(()) => Ok(Redirect::to(&format!("/hafalan/setoran/{id}")).into_response()),
        Err(error) => {
            let message = setoran_message(error)?;
            show_detail(&state, &user, id, false, Some(message)).await
        }
    }
}

/// One week's bar, placed in a chart of 360 by 160 units.
struct Bar {
    x: u32,
    y: u32,
    height: u32,
    middle: u32,
    count_y: u32,
    count: u32,
    /// The Monday, as day/month.
    label: String,
    /// The Monday in full.
    date: String,
}

/// Where the bars stand, and how tall the tallest is.
const BASE: u32 = 140;
const TALLEST: u32 = 120;

fn bars(weeks: &[rekap::Week]) -> Vec<Bar> {
    let most = weeks.iter().map(|w| w.setoran).max().unwrap_or(0).max(1);
    weeks
        .iter()
        .zip((0u32..).map(|i| i * 30))
        .map(|(week, slot)| {
            let height = (week.setoran * TALLEST).div_ceil(most);
            Bar {
                x: slot + 4,
                y: BASE - height,
                height,
                middle: slot + 15,
                count_y: BASE - height - 4,
                count: week.setoran,
                label: format!("{}/{}", week.monday.day(), u8::from(week.monday.month())),
                date: date_label(&week.monday.to_string()),
            }
        })
        .collect()
}

/// One setoran in the history.
struct Entry {
    setoran: Setoran,
    date: String,
    range: String,
}

#[derive(Template)]
#[template(path = "hafalan/rekap_santri.html")]
struct SantriPage<'a> {
    user: Option<&'a CurrentUser>,
    santri: &'a Santri,
    total: &'a Total,
    /// The completed juz, highest first.
    completed: String,
    bars: &'a [Bar],
    entries: &'a [Entry],
    previous: Option<u32>,
    next: Option<u32>,
    /// Whether the setoran types have been chosen.
    ready: bool,
}

#[derive(Deserialize)]
struct PageQuery {
    #[serde(default)]
    page: String,
}

async fn santri_page(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Query(query): Query<PageQuery>,
) -> Result<Response, AppError> {
    let santri = open_santri(&state, &user, id).await?;
    let page: u32 = query.page.parse().unwrap_or(1).max(1);
    let total = rekap::total(&state.pool, id).await?;
    let completed: Vec<String> = total
        .completed_juz
        .iter()
        .rev()
        .map(ToString::to_string)
        .collect();
    let weeks = rekap::weekly(&state.pool, id, today(&state).await?, CHART_WEEKS).await?;
    let (found, count) = setoran::for_santri(&state.pool, id, page).await?;
    let entries: Vec<Entry> = found
        .into_iter()
        .map(|setoran| Entry {
            date: date_label(&setoran.recorded_on),
            range: setoran.range.label(),
            setoran,
        })
        .collect();
    let more = u64::from(page) * u64::from(setoran::PAGE_SIZE) < count;
    render(SantriPage {
        user: Some(&user),
        santri: &santri,
        total: &total,
        completed: completed.join(", "),
        bars: &bars(&weeks),
        entries: &entries,
        previous: (page > 1).then(|| page - 1),
        next: more.then(|| page.saturating_add(1)),
        ready: !settings::types(&state.pool, false).await?.is_empty(),
    })
}

struct IdleLine {
    row: IdleRow,
    last: Option<String>,
}

#[derive(Template)]
#[template(path = "hafalan/rekap_halaqah.html")]
struct IdlePage<'a> {
    user: Option<&'a CurrentUser>,
    lines: &'a [IdleLine],
    /// The halaqahs to choose from.
    halaqahs: &'a [(i64, String)],
    picked: Option<i64>,
    admin: bool,
    days: u16,
    since: String,
    ready: bool,
    error: Option<&'a str>,
}

#[derive(Deserialize)]
struct IdleQuery {
    #[serde(default)]
    id: String,
    #[serde(default)]
    hari: String,
}

/// The number of days asked for, brought within bounds, and whether it had to be.
fn read_days(text: &str) -> (u16, Option<&'static str>) {
    let text = text.trim();
    if text.is_empty() {
        return (DEFAULT_DAYS, None);
    }
    let Ok(asked) = text.parse::<i64>() else {
        return (DEFAULT_DAYS, Some(BAD_DAYS));
    };
    let days = asked.clamp(1, i64::from(MAX_DAYS));
    let error = (days != asked).then_some(BAD_DAYS);
    (u16::try_from(days).unwrap_or(DEFAULT_DAYS), error)
}

async fn idle_page(
    State(state): State<AppState>,
    user: CurrentUser,
    Query(query): Query<IdleQuery>,
) -> Result<Response, AppError> {
    require_hafalan(&user)?;
    let mut halaqahs: Vec<(i64, String)> =
        sqlx::query_as("SELECT id, name FROM halaqahs ORDER BY name COLLATE NOCASE, id")
            .fetch_all(&state.pool)
            .await
            .map_err(anyhow::Error::from)?;
    if !user.is_admin() {
        let own = santri::halaqah_ids_of(&state.pool, user.id).await?;
        halaqahs.retain(|(id, _)| own.contains(id));
    }
    // No number means all of them, and so does the list page's "no halaqah".
    let picked: Option<i64> = query.id.parse().ok().filter(|id| *id != NO_HALAQAH);
    if let Some(id) = picked
        && !halaqahs.iter().any(|(known, _)| *known == id)
    {
        return Err(if user.is_admin() {
            AppError::NotFound
        } else {
            AppError::Forbidden
        });
    }
    let (days, error) = read_days(&query.hari);
    let today = today(&state).await?;
    let lines: Vec<IdleLine> = rekap::halaqah_idle(&state.pool, &user, picked, today, days)
        .await?
        .into_iter()
        .map(|row| IdleLine {
            last: row.last.map(|date| date_label(&date.to_string())),
            row,
        })
        .collect();
    let since = today - Duration::days(i64::from(days) - 1);
    render(IdlePage {
        user: Some(&user),
        lines: &lines,
        halaqahs: &halaqahs,
        picked,
        admin: user.is_admin(),
        days,
        since: date_label(&since.to_string()),
        ready: !settings::types(&state.pool, false).await?.is_empty(),
        error,
    })
}

async fn show_settings(
    state: &AppState,
    user: &CurrentUser,
    error: Option<&str>,
) -> Result<Response, AppError> {
    render(SettingsPage {
        user: Some(user),
        types: &settings::types(&state.pool, true).await?,
        grades: &settings::grades(&state.pool, true).await?,
        orders: &ORDERS,
        order: settings::order(&state.pool).await?,
        error,
    })
}

async fn settings_page(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Response, AppError> {
    require_admin(&user)?;
    show_settings(&state, &user, None).await
}

async fn choose_preset(
    State(state): State<AppState>,
    user: CurrentUser,
    Form(fields): Form<PresetFields>,
) -> Result<Response, AppError> {
    require_admin(&user)?;
    let error = match Preset::parse(&fields.preset) {
        Some(preset) => match settings::apply_preset(&state.pool, user.id, preset).await {
            Ok(()) => return Ok(Redirect::to(SETTINGS_PATH).into_response()),
            Err(error) => form_message(error)?,
        },
        None => BAD_PRESET,
    };
    show_settings(&state, &user, Some(error)).await
}

async fn save_order(
    State(state): State<AppState>,
    user: CurrentUser,
    Form(fields): Form<OrderFields>,
) -> Result<Response, AppError> {
    require_admin(&user)?;
    let Some(order) = Order::parse(&fields.order) else {
        return show_settings(&state, &user, Some(BAD_ORDER)).await;
    };
    settings::set_order(&state.pool, user.id, order).await?;
    Ok(Redirect::to(SETTINGS_PATH).into_response())
}

async fn type_fields(state: &AppState, id: i64) -> Result<ItemFields, AppError> {
    let found = settings::types(&state.pool, true)
        .await?
        .into_iter()
        .find(|item| item.id == id)
        .ok_or(AppError::NotFound)?;
    Ok(ItemFields {
        name: found.name,
        adds: ticked(found.adds),
        active: ticked(found.active),
        ..ItemFields::default()
    })
}

/// Stores the form, or shows it again with a message.
async fn submit_type(
    state: &AppState,
    user: &CurrentUser,
    id: Option<i64>,
    fields: &ItemFields,
) -> Result<Response, AppError> {
    // A new type is always active; the form has no box for it.
    let active = id.is_none() || fields.active.is_some();
    let adds = fields.adds.is_some();
    let error =
        match settings::save_type(&state.pool, user.id, id, &fields.name, adds, active).await {
            Ok(_) => return Ok(Redirect::to(SETTINGS_PATH).into_response()),
            Err(error) => form_message(error)?,
        };
    render(TypePage {
        user: Some(user),
        id,
        fields,
        error: Some(error),
    })
}

async fn new_type_page(user: CurrentUser) -> Result<Response, AppError> {
    require_admin(&user)?;
    render(TypePage {
        user: Some(&user),
        id: None,
        fields: &ItemFields::default(),
        error: None,
    })
}

async fn create_type(
    State(state): State<AppState>,
    user: CurrentUser,
    Form(fields): Form<ItemFields>,
) -> Result<Response, AppError> {
    require_admin(&user)?;
    submit_type(&state, &user, None, &fields).await
}

async fn edit_type_page(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    require_admin(&user)?;
    let fields = type_fields(&state, id).await?;
    render(TypePage {
        user: Some(&user),
        id: Some(id),
        fields: &fields,
        error: None,
    })
}

async fn update_type(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Form(fields): Form<ItemFields>,
) -> Result<Response, AppError> {
    require_admin(&user)?;
    type_fields(&state, id).await?;
    submit_type(&state, &user, Some(id), &fields).await
}

async fn grade_fields(state: &AppState, id: i64) -> Result<ItemFields, AppError> {
    let found = settings::grades(&state.pool, true)
        .await?
        .into_iter()
        .find(|item| item.id == id)
        .ok_or(AppError::NotFound)?;
    Ok(ItemFields {
        name: found.name,
        counts: ticked(found.counts),
        active: ticked(found.active),
        ..ItemFields::default()
    })
}

/// Stores the form, or shows it again with a message.
async fn submit_grade(
    state: &AppState,
    user: &CurrentUser,
    id: Option<i64>,
    fields: &ItemFields,
) -> Result<Response, AppError> {
    // A new grade is always active; the form has no box for it.
    let active = id.is_none() || fields.active.is_some();
    let counts = fields.counts.is_some();
    let saved = settings::save_grade(&state.pool, user.id, id, &fields.name, counts, active).await;
    let error = match saved {
        Ok(_) => return Ok(Redirect::to(SETTINGS_PATH).into_response()),
        Err(error) => form_message(error)?,
    };
    render(GradePage {
        user: Some(user),
        id,
        fields,
        error: Some(error),
    })
}

async fn new_grade_page(user: CurrentUser) -> Result<Response, AppError> {
    require_admin(&user)?;
    let fields = ItemFields {
        counts: ticked(true),
        ..ItemFields::default()
    };
    render(GradePage {
        user: Some(&user),
        id: None,
        fields: &fields,
        error: None,
    })
}

async fn create_grade(
    State(state): State<AppState>,
    user: CurrentUser,
    Form(fields): Form<ItemFields>,
) -> Result<Response, AppError> {
    require_admin(&user)?;
    submit_grade(&state, &user, None, &fields).await
}

async fn edit_grade_page(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    require_admin(&user)?;
    let fields = grade_fields(&state, id).await?;
    render(GradePage {
        user: Some(&user),
        id: Some(id),
        fields: &fields,
        error: None,
    })
}

async fn update_grade(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Form(fields): Form<ItemFields>,
) -> Result<Response, AppError> {
    require_admin(&user)?;
    grade_fields(&state, id).await?;
    submit_grade(&state, &user, Some(id), &fields).await
}
