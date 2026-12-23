//! The pages under `/hafalan`. The settings pages are for admins only.

use askama::Template;
use axum::extract::{Path, State};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use serde::Deserialize;

use super::require_hafalan;
use super::settings::{self, Grade, Preset, SetoranType, SettingsError};
use crate::app::AppState;
use crate::auth::{self, CurrentUser, Role};
use crate::error::AppError;
use crate::quran::Order;

const SETTINGS_PATH: &str = "/hafalan/pengaturan";
const BAD_PRESET: &str = "Pilih susunan jenis dari daftar";
const BAD_ORDER: &str = "Pilih urutan hafalan dari daftar";
const ORDERS: [Order; 2] = [Order::Maju, Order::Juz30];

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/hafalan", get(home))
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
#[template(path = "hafalan/beranda.html")]
struct HomePage<'a> {
    user: Option<&'a CurrentUser>,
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

/// A placeholder until there is a list of santri here.
async fn home(user: CurrentUser) -> Result<Response, AppError> {
    require_hafalan(&user)?;
    if user.is_admin() {
        return Ok(Redirect::to(SETTINGS_PATH).into_response());
    }
    render(HomePage { user: Some(&user) })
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
