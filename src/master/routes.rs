//! The pages under `/kelas`, `/kamar`, `/halaqah` and `/tahun-ajaran`, for
//! admins only. One set of handlers and templates serves all four.

use askama::Template;
use axum::extract::{Path, State};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Extension, Form, Router};
use serde::Deserialize;
use time::Date;
use time::format_description::well_known::Iso8601;

use super::{ChangeError, Input, Kind, MasterKind, Record};
use crate::app::AppState;
use crate::auth::{self, CurrentUser, Role};
use crate::error::AppError;
use crate::{master, users};

const NAME_REQUIRED: &str = "Nama wajib diisi";
const NAME_TAKEN: &str = "Nama sudah ada";
const DATES_REQUIRED: &str = "Tanggal mulai dan tanggal selesai wajib diisi";
const BAD_DATES: &str = "Tanggal selesai harus setelah tanggal mulai";
const BAD_USTADZ: &str = "Pilih ustadz dari daftar";

/// How one kind is shown.
#[derive(Clone, Copy)]
struct Section {
    kind: Kind,
    path: &'static str,
    title: &'static str,
    /// The title inside a sentence.
    noun: &'static str,
}

impl Section {
    fn is_halaqah(&self) -> bool {
        self.kind == Kind::Placement(MasterKind::Halaqah)
    }

    fn is_year(&self) -> bool {
        self.kind == Kind::AcademicYear
    }
}

const SECTIONS: [Section; 4] = [
    Section {
        kind: Kind::Placement(MasterKind::Class),
        path: "/kelas",
        title: "Kelas",
        noun: "kelas",
    },
    Section {
        kind: Kind::Placement(MasterKind::Room),
        path: "/kamar",
        title: "Kamar",
        noun: "kamar",
    },
    Section {
        kind: Kind::Placement(MasterKind::Halaqah),
        path: "/halaqah",
        title: "Halaqah",
        noun: "halaqah",
    },
    Section {
        kind: Kind::AcademicYear,
        path: "/tahun-ajaran",
        title: "Tahun ajaran",
        noun: "tahun ajaran",
    },
];

/// The same four routes under the path of every section.
pub fn router() -> Router<AppState> {
    SECTIONS.into_iter().fold(Router::new(), |router, section| {
        let path = section.path;
        router.merge(
            Router::new()
                .route(path, get(list))
                .route(&format!("{path}/baru"), get(new_page).post(create))
                .route(&format!("{path}/{{id}}"), get(edit_page).post(update))
                .route(&format!("{path}/{{id}}/hapus"), post(delete))
                .route_layer(Extension(section)),
        )
    })
}

#[derive(Template)]
#[template(path = "master/list.html")]
struct ListPage<'a> {
    user: Option<&'a CurrentUser>,
    section: Section,
    rows: &'a [Record],
}

#[derive(Template)]
#[template(path = "master/form.html")]
struct FormPage<'a> {
    user: Option<&'a CurrentUser>,
    section: Section,
    /// The id of the edited row; `None` when adding one.
    id: Option<i64>,
    fields: &'a Fields,
    ustadz: &'a [UstadzOption],
    error: Option<&'a str>,
}

struct UstadzOption {
    value: String,
    label: String,
}

/// The new and edit forms. A checkbox is only sent when ticked.
#[derive(Default, Deserialize)]
pub struct Fields {
    #[serde(default)]
    name: String,
    #[serde(default)]
    start_date: String,
    #[serde(default)]
    end_date: String,
    active: Option<String>,
    /// Empty for none. Text, so that nonsense gets a message on the form.
    #[serde(default)]
    ustadz_user_id: String,
}

impl Fields {
    fn of(record: &Record) -> Fields {
        Fields {
            name: record.name.clone(),
            start_date: record.start_date.clone().unwrap_or_default(),
            end_date: record.end_date.clone().unwrap_or_default(),
            active: record.active.then(String::new),
            ustadz_user_id: record
                .ustadz_user_id
                .map(|id| id.to_string())
                .unwrap_or_default(),
        }
    }

    /// What to store, or the message for the form.
    fn input(&self, section: Section) -> Result<Input, &'static str> {
        let mut input = Input {
            name: self.name.trim().to_owned(),
            ..Input::default()
        };
        if input.name.is_empty() {
            return Err(NAME_REQUIRED);
        }
        if section.is_year() {
            // Only exactly YYYY-MM-DD: the parser also knows other forms.
            let date = |value: &str| {
                Date::parse(value, &Iso8601::DATE)
                    .ok()
                    .filter(|date| date.to_string() == value)
                    .ok_or(DATES_REQUIRED)
            };
            if date(&self.end_date)? <= date(&self.start_date)? {
                return Err(BAD_DATES);
            }
            input.start_date = self.start_date.clone();
            input.end_date = self.end_date.clone();
            input.active = self.active.is_some();
        }
        if section.is_halaqah() && !self.ustadz_user_id.is_empty() {
            input.ustadz_user_id = Some(self.ustadz_user_id.parse().map_err(|_| BAD_USTADZ)?);
        }
        Ok(input)
    }
}

fn render(page: impl Template) -> Result<Response, AppError> {
    let html = page.render().map_err(anyhow::Error::from)?;
    Ok(Html(html).into_response())
}

async fn find(state: &AppState, section: Section, id: i64) -> Result<Record, AppError> {
    master::find(&state.pool, section.kind, id)
        .await?
        .ok_or(AppError::NotFound)
}

/// The active ustadz, plus the one stored on the row if no longer one, so that
/// saving the form cannot remove them unnoticed.
async fn ustadz_options(
    state: &AppState,
    section: Section,
    stored: Option<&Record>,
) -> Result<Vec<UstadzOption>, AppError> {
    if !section.is_halaqah() {
        return Ok(Vec::new());
    }
    let active = users::list_ustadz(&state.pool).await?;
    let former = stored
        .and_then(|row| Some((row.ustadz_user_id?, row.ustadz_name.as_deref()?)))
        .filter(|(id, _)| !active.iter().any(|(other, _)| other == id))
        .map(|(id, name)| UstadzOption {
            value: id.to_string(),
            label: format!("{name} (bukan ustadz aktif)"),
        });
    Ok(active
        .into_iter()
        .map(|(id, name)| UstadzOption {
            value: id.to_string(),
            label: name,
        })
        .chain(former)
        .collect())
}

/// The new form, or the edit form of the `stored` row.
async fn form(
    state: &AppState,
    user: &CurrentUser,
    section: Section,
    stored: Option<&Record>,
    fields: &Fields,
    error: Option<&str>,
) -> Result<Response, AppError> {
    let ustadz = ustadz_options(state, section, stored).await?;
    render(FormPage {
        user: Some(user),
        section,
        id: stored.map(|row| row.id),
        fields,
        ustadz: &ustadz,
        error,
    })
}

/// The message for the form, or the error page.
fn message(error: ChangeError) -> Result<String, AppError> {
    match error {
        ChangeError::NameTaken => Ok(NAME_TAKEN.to_owned()),
        ChangeError::InvalidUstadz => Ok(BAD_USTADZ.to_owned()),
        ChangeError::InUse(santri) => {
            Ok(format!("Tidak bisa dihapus: masih dipakai {santri} santri"))
        }
        ChangeError::NotFound => Err(AppError::NotFound),
        ChangeError::Internal(error) => Err(error.into()),
    }
}

async fn list(
    State(state): State<AppState>,
    user: CurrentUser,
    Extension(section): Extension<Section>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    let rows = master::list(&state.pool, section.kind).await?;
    render(ListPage {
        user: Some(&user),
        section,
        rows: &rows,
    })
}

async fn new_page(
    State(state): State<AppState>,
    user: CurrentUser,
    Extension(section): Extension<Section>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    form(&state, &user, section, None, &Fields::default(), None).await
}

async fn create(
    State(state): State<AppState>,
    user: CurrentUser,
    Extension(section): Extension<Section>,
    Form(fields): Form<Fields>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    let error = match fields.input(section) {
        Ok(input) => match master::save(&state.pool, user.id, section.kind, None, &input).await {
            Ok(_) => return Ok(Redirect::to(section.path).into_response()),
            Err(error) => message(error)?,
        },
        Err(error) => error.to_owned(),
    };
    form(&state, &user, section, None, &fields, Some(&error)).await
}

async fn edit_page(
    State(state): State<AppState>,
    user: CurrentUser,
    Extension(section): Extension<Section>,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    let stored = find(&state, section, id).await?;
    let fields = Fields::of(&stored);
    form(&state, &user, section, Some(&stored), &fields, None).await
}

async fn update(
    State(state): State<AppState>,
    user: CurrentUser,
    Extension(section): Extension<Section>,
    Path(id): Path<i64>,
    Form(fields): Form<Fields>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    let stored = find(&state, section, id).await?;
    let error = match fields.input(section) {
        Ok(input) => {
            match master::save(&state.pool, user.id, section.kind, Some(id), &input).await {
                Ok(_) => return Ok(Redirect::to(section.path).into_response()),
                Err(error) => message(error)?,
            }
        }
        Err(error) => error.to_owned(),
    };
    form(&state, &user, section, Some(&stored), &fields, Some(&error)).await
}

async fn delete(
    State(state): State<AppState>,
    user: CurrentUser,
    Extension(section): Extension<Section>,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    let error = match master::delete(&state.pool, user.id, section.kind, id).await {
        Ok(()) => return Ok(Redirect::to(section.path).into_response()),
        Err(error) => message(error)?,
    };
    let stored = find(&state, section, id).await?;
    let fields = Fields::of(&stored);
    form(&state, &user, section, Some(&stored), &fields, Some(&error)).await
}
