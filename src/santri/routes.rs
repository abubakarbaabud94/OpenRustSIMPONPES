//! The santri pages under `/santri`. Everyone with a role may look (an ustadz
//! only at their own halaqah); only admins may change.

use std::collections::HashMap;

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use serde::{Deserialize, Serialize};

use super::{ChangeError, Input, Moved, PAGE_SIZE, STATUSES, Santri, SantriFilter};
use crate::app::AppState;
use crate::auth::{self, CurrentUser, Role};
use crate::error::AppError;
use crate::finance::{self, FinanceSection};
use crate::hafalan::rekap;
use crate::{db, master, santri, wali};

pub(crate) const NIS_REQUIRED: &str = "NIS wajib diisi";
pub(crate) const NIS_TAKEN: &str = "NIS sudah dipakai";
pub(crate) const NAME_REQUIRED: &str = "Nama wajib diisi";
const GENDER_REQUIRED: &str = "Jenis kelamin wajib dipilih";
const BAD_BIRTH_DATE: &str = "Tanggal lahir tidak valid (format TTTT-BB-HH)";
const BAD_ENTRY_DATE: &str = "Tanggal masuk tidak valid (format TTTT-BB-HH)";
const BAD_STATUS: &str = "Status tidak valid";
const UNKNOWN_CLASS: &str = "Kelas tidak ditemukan";
const UNKNOWN_ROOM: &str = "Kamar tidak ditemukan";
const UNKNOWN_HALAQAH: &str = "Halaqah tidak ditemukan";
const UNKNOWN_SANTRI: &str = "Santri tidak ditemukan";
const NO_SANTRI_CHOSEN: &str = "Pilih minimal satu santri";
const NO_CLASS_CHOSEN: &str = "Pilih kelas tujuan";

const ANY_ROLE: [Role; 3] = [Role::Admin, Role::Bendahara, Role::Ustadz];

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/santri", get(list))
        .route("/santri/baru", get(new_page).post(create))
        .route("/santri/pindah-kelas", post(move_class))
        .route("/santri/{id}", get(detail))
        .route("/santri/{id}/ubah", get(edit_page).post(update))
}

/// (id, name) of everything a santri can be placed in.
struct Choices {
    classes: Vec<(i64, String)>,
    rooms: Vec<(i64, String)>,
    halaqahs: Vec<(i64, String)>,
}

async fn choices(state: &AppState) -> Result<Choices, AppError> {
    Ok(Choices {
        classes: master::list_classes(&state.pool).await?,
        rooms: master::list_rooms(&state.pool).await?,
        halaqahs: master::list_halaqahs(&state.pool).await?,
    })
}

#[derive(Template)]
#[template(path = "santri/list.html", blocks = ["results"])]
struct ListPage<'a> {
    user: Option<&'a CurrentUser>,
    filter: &'a SantriFilter,
    choices: &'a Choices,
    statuses: &'a [&'a str],
    rows: &'a [Santri],
    total: u64,
    page: u32,
    pages: u64,
    /// The query strings of the neighbouring pages.
    previous: Option<String>,
    next: Option<String>,
    /// The query string of this search, sent along by the bulk form.
    current: String,
    /// The santri to show as ticked.
    ticked: &'a [i64],
    /// What became of a move to another class.
    notice: Vec<String>,
    can_edit: bool,
    error: Option<&'a str>,
}

#[derive(Template)]
#[template(path = "santri/form.html")]
struct FormPage<'a> {
    user: Option<&'a CurrentUser>,
    /// The id of the edited santri; `None` when adding one.
    id: Option<i64>,
    fields: &'a Fields,
    choices: &'a Choices,
    statuses: &'a [&'a str],
    error: Option<&'a str>,
}

#[derive(Template)]
#[template(path = "santri/detail.html")]
struct DetailPage<'a> {
    user: Option<&'a CurrentUser>,
    santri: &'a Santri,
    guardians: &'a [wali::Linked],
    notice: Option<String>,
    can_edit: bool,
    /// `None` for those who may not see anything about money.
    finance: Option<FinanceSection>,
    /// The hafalan total; `None` for those who may not see this santri's.
    hafalan: Option<String>,
    /// What became of a payment reminder.
    reminder: Option<&'static str>,
}

/// Asks for a notice about one of the guardians, after adding them.
#[derive(Default, Deserialize)]
pub struct DetailQuery {
    #[serde(default)]
    pemberitahuan: String,
    #[serde(default)]
    wali: String,
    /// What became of a payment reminder.
    #[serde(default)]
    tagihan: String,
}

/// The filter as sent by the browser: all text, empty meaning "any".
#[derive(Default, Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    q: String,
    #[serde(default)]
    class_id: String,
    #[serde(default)]
    room_id: String,
    #[serde(default)]
    halaqah_id: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    page: String,
    #[serde(flatten)]
    result: MoveResult,
}

/// What became of a move, for the page after it. The texts are those of
/// [`MoveResult::notice`], so that a link can only name real classes.
#[derive(Default, Deserialize, Serialize)]
struct MoveResult {
    /// How many were moved.
    #[serde(default)]
    dipindah: String,
    /// The id of their new class.
    #[serde(default)]
    ke: String,
    /// How many were not, because the page was an old one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    berubah: String,
}

impl MoveResult {
    /// The lines above the list; `total` santri are in the search `filter`.
    fn notice(&self, classes: &[(i64, String)], filter: &SantriFilter, total: u64) -> Vec<String> {
        let to = self.ke.parse().unwrap_or(0);
        let class = classes.iter().find(|(id, _)| *id == to);
        let (Ok(moved), Some((_, class))) = (self.dipindah.parse::<u32>(), class) else {
            return Vec::new();
        };
        let changed: u32 = self.berubah.parse().unwrap_or(0);
        let mut lines = Vec::new();
        if moved > 0 {
            lines.push(format!("{moved} santri dipindah ke {class}."));
        } else if changed == 0 {
            lines.push(format!("Santri yang dicentang sudah ada di {class}."));
        }
        if changed > 0 {
            lines.push(format!(
                "{changed} santri tidak dipindah, karena kelasnya sudah berubah \
                 sejak daftar itu ditampilkan."
            ));
        }
        match filter.class_id {
            Some(shown) if shown == to => {}
            Some(_) => lines.push(format!("Masih ada {total} santri di pencarian ini.")),
            None => lines.push(format!(
                "Pencarian ini berisi {total} santri, termasuk yang sudah dipindah."
            )),
        }
        lines
    }
}

impl ListQuery {
    /// Values that make no sense are ignored.
    fn filter(&self) -> SantriFilter {
        let text = |value: &str| Some(value.trim().to_owned()).filter(|v| !v.is_empty());
        SantriFilter {
            q: text(&self.q),
            class_id: self.class_id.parse().ok(),
            room_id: self.room_id.parse().ok(),
            halaqah_id: self.halaqah_id.parse().ok(),
            status: text(&self.status).filter(|status| STATUSES.contains(&status.as_str())),
            page: self.page.parse().unwrap_or(1).max(1),
            active_first: false,
        }
    }
}

/// The query string of a page of the same search.
#[derive(Serialize)]
struct PageLink<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    q: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    class_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    room_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    halaqah_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<&'a str>,
    page: u32,
}

fn page_link(filter: &SantriFilter, page: u32) -> Result<String, AppError> {
    let link = PageLink {
        q: filter.q.as_deref(),
        class_id: filter.class_id,
        room_id: filter.room_id,
        halaqah_id: filter.halaqah_id,
        status: filter.status.as_deref(),
        page,
    };
    Ok(serde_urlencoded::to_string(link).map_err(anyhow::Error::from)?)
}

/// The new and edit forms.
#[derive(Default, Deserialize)]
pub struct Fields {
    #[serde(default)]
    nis: String,
    #[serde(default)]
    full_name: String,
    #[serde(default)]
    gender: String,
    #[serde(default)]
    birth_date: String,
    #[serde(default)]
    address: String,
    #[serde(default)]
    class_id: String,
    #[serde(default)]
    room_id: String,
    #[serde(default)]
    halaqah_id: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    entry_date: String,
}

impl Fields {
    fn of(santri: &Santri) -> Fields {
        let id = |id: Option<i64>| id.map(|id| id.to_string()).unwrap_or_default();
        Fields {
            nis: santri.nis.clone(),
            full_name: santri.full_name.clone(),
            gender: santri.gender.clone(),
            birth_date: santri.birth_date.clone().unwrap_or_default(),
            address: santri.address.clone().unwrap_or_default(),
            class_id: id(santri.class_id),
            room_id: id(santri.room_id),
            halaqah_id: id(santri.halaqah_id),
            status: santri.status.clone(),
            entry_date: santri.entry_date.clone().unwrap_or_default(),
        }
    }

    /// What to store, or the message for the form.
    fn input(&self) -> Result<Input, &'static str> {
        let nis = self.nis.trim();
        if nis.is_empty() {
            return Err(NIS_REQUIRED);
        }
        let full_name = self.full_name.trim();
        if full_name.is_empty() {
            return Err(NAME_REQUIRED);
        }
        if !["L", "P"].contains(&self.gender.as_str()) {
            return Err(GENDER_REQUIRED);
        }
        let date = |value: &str, message| match value.trim() {
            "" => Ok(None),
            value if db::valid_date(value) => Ok(Some(value.to_owned())),
            _ => Err(message),
        };
        let id = |value: &str, message| match value {
            "" => Ok(None),
            value => value.parse().map(Some).map_err(|_| message),
        };
        let status = match self.status.as_str() {
            "" => STATUSES[0],
            status if STATUSES.contains(&status) => status,
            _ => return Err(BAD_STATUS),
        };
        let address = self.address.trim();
        Ok(Input {
            nis: nis.to_owned(),
            full_name: full_name.to_owned(),
            gender: self.gender.clone(),
            birth_date: date(&self.birth_date, BAD_BIRTH_DATE)?,
            address: (!address.is_empty()).then(|| address.to_owned()),
            class_id: id(&self.class_id, UNKNOWN_CLASS)?,
            room_id: id(&self.room_id, UNKNOWN_ROOM)?,
            halaqah_id: id(&self.halaqah_id, UNKNOWN_HALAQAH)?,
            status: status.to_owned(),
            entry_date: date(&self.entry_date, BAD_ENTRY_DATE)?,
        })
    }
}

fn render(page: impl Template) -> Result<Response, AppError> {
    let html = page.render().map_err(anyhow::Error::from)?;
    Ok(Html(html).into_response())
}

/// The message for the form, or the error page.
fn message(error: ChangeError) -> Result<&'static str, AppError> {
    match error {
        ChangeError::NisTaken => Ok(NIS_TAKEN),
        ChangeError::UnknownClass => Ok(UNKNOWN_CLASS),
        ChangeError::UnknownRoom => Ok(UNKNOWN_ROOM),
        ChangeError::UnknownHalaqah => Ok(UNKNOWN_HALAQAH),
        ChangeError::NotFound => Err(AppError::NotFound),
        ChangeError::Internal(error) => Err(error.into()),
    }
}

async fn find(state: &AppState, id: i64) -> Result<Santri, AppError> {
    santri::find(&state.pool, id)
        .await?
        .ok_or(AppError::NotFound)
}

/// The list page, or only its results for htmx.
async fn list_page(
    state: &AppState,
    user: &CurrentUser,
    filter: &SantriFilter,
    partial: bool,
    ticked: &[i64],
    result: Option<&MoveResult>,
    error: Option<&str>,
) -> Result<Response, AppError> {
    let (rows, total) = santri::search(&state.pool, user, filter).await?;
    let choices = choices(state).await?;
    let page = filter.page.max(1);
    let pages = total.div_ceil(u64::from(PAGE_SIZE)).max(1);
    let previous = (page > 1)
        // From beyond the end, go back to the last page.
        .then(|| u64::from(page - 1).min(pages) as u32)
        .map(|page| page_link(filter, page))
        .transpose()?;
    let next = (u64::from(page) < pages)
        .then(|| page_link(filter, page + 1))
        .transpose()?;
    let view = ListPage {
        user: Some(user),
        filter,
        choices: &choices,
        statuses: &STATUSES,
        rows: &rows,
        total,
        page,
        pages,
        previous,
        next,
        current: page_link(filter, page)?,
        ticked,
        notice: result.map_or_else(Vec::new, |result| {
            result.notice(&choices.classes, filter, total)
        }),
        can_edit: user.has(Role::Admin),
        error,
    };
    let mut response = if partial {
        render(view.as_results())?
    } else {
        render(view)?
    };
    // Keeps the browser from showing a cached fragment as the whole page.
    response
        .headers_mut()
        .insert(header::VARY, header::HeaderValue::from_static("HX-Request"));
    Ok(response)
}

async fn list(
    State(state): State<AppState>,
    user: CurrentUser,
    headers: HeaderMap,
    Query(query): Query<ListQuery>,
) -> Result<Response, AppError> {
    auth::require(&user, &ANY_ROLE)?;
    // When restoring its history htmx wants the whole page.
    let partial =
        headers.contains_key("HX-Request") && !headers.contains_key("HX-History-Restore-Request");
    list_page(
        &state,
        &user,
        &query.filter(),
        partial,
        &[],
        Some(&query.result),
        None,
    )
    .await
}

async fn detail(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Query(query): Query<DetailQuery>,
) -> Result<Response, AppError> {
    auth::require(&user, &ANY_ROLE)?;
    let santri = find(&state, id).await?;
    if !santri::visible_to(&state.pool, &user, id).await? {
        return Err(AppError::Forbidden);
    }
    let guardians = wali::list_for(&state.pool, id).await?;
    // The name is looked up, so that the address cannot put words on the page.
    let notice = guardians
        .iter()
        .find(|guardian| query.wali.parse() == Ok(guardian.id))
        .and_then(|guardian| wali::routes::notice(&query.pemberitahuan, &guardian.full_name));
    let finance = if user.is_finance() {
        Some(finance::santri_section(&state.pool, id).await?)
    } else {
        None
    };
    let hafalan = if santri::visible_for_hafalan(&state.pool, &user, id).await? {
        Some(rekap::total(&state.pool, id).await?.label())
    } else {
        None
    };
    render(DetailPage {
        user: Some(&user),
        santri: &santri,
        guardians: &guardians,
        notice,
        can_edit: user.has(Role::Admin),
        finance,
        hafalan,
        reminder: match query.tagihan.as_str() {
            "antre" => Some("Pesan tagihan masuk antrean"),
            "tanpa-tagihan" => Some("Tidak ada tagihan yang belum lunas"),
            "tanpa-wali" => Some("Wali kontak utama belum terdaftar WhatsApp"),
            _ => None,
        },
    })
}

async fn form(
    state: &AppState,
    user: &CurrentUser,
    id: Option<i64>,
    fields: &Fields,
    error: Option<&str>,
) -> Result<Response, AppError> {
    let choices = choices(state).await?;
    render(FormPage {
        user: Some(user),
        id,
        fields,
        choices: &choices,
        statuses: &STATUSES,
        error,
    })
}

async fn new_page(State(state): State<AppState>, user: CurrentUser) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    let fields = Fields {
        status: STATUSES[0].to_owned(),
        ..Fields::default()
    };
    form(&state, &user, None, &fields, None).await
}

async fn edit_page(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    let fields = Fields::of(&find(&state, id).await?);
    form(&state, &user, Some(id), &fields, None).await
}

/// Saves a new (`id` is `None`) or edited santri and opens their page.
async fn submit(
    state: &AppState,
    user: &CurrentUser,
    id: Option<i64>,
    fields: &Fields,
) -> Result<Response, AppError> {
    let error = match fields.input() {
        Ok(input) => match santri::save(&state.pool, user.id, id, &input).await {
            Ok(saved) => return Ok(Redirect::to(&format!("/santri/{saved}")).into_response()),
            Err(error) => message(error)?,
        },
        Err(error) => error,
    };
    form(state, user, id, fields, Some(error)).await
}

async fn create(
    State(state): State<AppState>,
    user: CurrentUser,
    Form(fields): Form<Fields>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    submit(&state, &user, None, &fields).await
}

async fn update(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Form(fields): Form<Fields>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    find(&state, id).await?;
    submit(&state, &user, Some(id), &fields).await
}

/// Moves the ticked santri (`ids[]`) to the class `class_id`. The query string
/// holds the search they were ticked in, to show it again. `dari[]` has the class
/// each santri was shown in, as `<santri>:<class>`: after the back button or a
/// second click it is not that one any more.
async fn move_class(
    State(state): State<AppState>,
    user: CurrentUser,
    Query(query): Query<ListQuery>,
    // A list of pairs, because `ids[]` is sent once for every ticked santri.
    Form(pairs): Form<Vec<(String, String)>>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    let mut ids = Vec::new();
    let mut shown = HashMap::new();
    let mut class_id = "";
    for (name, value) in &pairs {
        match name.as_str() {
            "ids[]" => ids.push(
                value
                    .parse::<i64>()
                    .map_err(|_| AppError::BadRequest(UNKNOWN_SANTRI.to_owned()))?,
            ),
            "dari[]" => {
                if let Some((id, class)) = value.split_once(':')
                    && let Ok(id) = id.parse::<i64>()
                {
                    shown.insert(id, class.parse::<i64>().ok());
                }
            }
            "class_id" => class_id = value,
            _ => {}
        }
    }
    ids.sort_unstable();
    ids.dedup();
    let filter = query.filter();
    let error = if ids.is_empty() {
        NO_SANTRI_CHOSEN
    } else if class_id.is_empty() {
        NO_CLASS_CHOSEN
    } else if let Ok(class_id) = class_id.parse() {
        match santri::move_class(&state.pool, user.id, &ids, class_id, &shown).await {
            Ok(moved) => return moved_page(&state, &user, filter, class_id, &moved).await,
            Err(ChangeError::NotFound) => UNKNOWN_SANTRI,
            Err(error) => message(error)?,
        }
    } else {
        UNKNOWN_CLASS
    };
    list_page(&state, &user, &filter, false, &ids, None, Some(error)).await
}

/// Where a move leads: to the same search from its first page, for the santri
/// that are left, or to their new class when nobody is.
async fn moved_page(
    state: &AppState,
    user: &CurrentUser,
    mut filter: SantriFilter,
    class_id: i64,
    moved: &Moved,
) -> Result<Response, AppError> {
    filter.page = 1;
    let (_, left) = santri::search(&state.pool, user, &filter).await?;
    if left == 0 {
        filter = SantriFilter {
            class_id: Some(class_id),
            ..ListQuery::default().filter()
        };
    }
    let result = MoveResult {
        dipindah: moved.moved.to_string(),
        ke: class_id.to_string(),
        berubah: match moved.changed {
            0 => String::new(),
            changed => changed.to_string(),
        },
    };
    let result = serde_urlencoded::to_string(result).map_err(anyhow::Error::from)?;
    // On a phone the message would be out of sight, below the search form.
    let to = format!("/santri?{}&{result}#results", page_link(&filter, 1)?);
    Ok(Redirect::to(&to).into_response())
}
