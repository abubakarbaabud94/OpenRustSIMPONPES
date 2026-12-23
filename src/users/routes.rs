//! The user pages under `/pengguna`, for admins only.

use askama::Template;
use axum::Form;
use axum::extract::{Path, State};
use axum::response::{Html, IntoResponse, Redirect, Response};
use serde::Deserialize;

use super::{BAD_USERNAME, ChangeError, User};
use crate::app::AppState;
use crate::auth::{self, CurrentUser, Role, password};
use crate::error::AppError;
use crate::users;

const MIN_PASSWORD_CHARS: usize = 8;
const SHORT_PASSWORD: &str = "Password minimal 8 karakter";
const NAME_REQUIRED: &str = "Nama lengkap wajib diisi";
const USERNAME_TAKEN: &str = "Username sudah dipakai";
const LAST_ADMIN: &str = "Minimal harus ada satu admin aktif";
const ROLE_REQUIRED: &str = "Pilih minimal satu peran";

#[derive(Template)]
#[template(path = "users/list.html")]
struct ListPage<'a> {
    user: Option<&'a CurrentUser>,
    users: &'a [User],
}

#[derive(Template)]
#[template(path = "users/form.html")]
struct FormPage<'a> {
    user: Option<&'a CurrentUser>,
    /// The edited user; `None` when adding one.
    target: Option<&'a User>,
    fields: &'a Fields,
    error: Option<&'a str>,
}

/// The new and edit forms. A checkbox is only sent when ticked.
#[derive(Default, Deserialize)]
pub struct Fields {
    #[serde(default)]
    username: String,
    #[serde(default)]
    full_name: String,
    /// Never put back into the page.
    #[serde(default)]
    password: String,
    role_admin: Option<String>,
    role_bendahara: Option<String>,
    role_ustadz: Option<String>,
}

impl Fields {
    fn of(target: &User) -> Fields {
        let tick = |role| target.roles.contains(&role).then(String::new);
        Fields {
            username: target.username.clone(),
            full_name: target.full_name.clone(),
            password: String::new(),
            role_admin: tick(Role::Admin),
            role_bendahara: tick(Role::Bendahara),
            role_ustadz: tick(Role::Ustadz),
        }
    }

    fn roles(&self) -> Vec<Role> {
        [
            (&self.role_admin, Role::Admin),
            (&self.role_bendahara, Role::Bendahara),
            (&self.role_ustadz, Role::Ustadz),
        ]
        .into_iter()
        .filter_map(|(ticked, role)| ticked.as_ref().map(|_| role))
        .collect()
    }
}

#[derive(Deserialize)]
pub struct PasswordForm {
    password: String,
}

fn render(page: impl Template) -> Result<Response, AppError> {
    let html = page.render().map_err(anyhow::Error::from)?;
    Ok(Html(html).into_response())
}

async fn find(state: &AppState, id: i64) -> Result<User, AppError> {
    users::find(&state.pool, id)
        .await?
        .ok_or(AppError::NotFound)
}

/// The edit page as stored, with a message.
async fn refused(
    state: &AppState,
    user: &CurrentUser,
    id: i64,
    error: &str,
) -> Result<Response, AppError> {
    let target = find(state, id).await?;
    render(FormPage {
        user: Some(user),
        target: Some(&target),
        fields: &Fields::of(&target),
        error: Some(error),
    })
}

/// The message for the form, or the error page.
fn message(error: ChangeError) -> Result<&'static str, AppError> {
    match error {
        ChangeError::UsernameTaken => Ok(USERNAME_TAKEN),
        ChangeError::LastAdmin => Ok(LAST_ADMIN),
        ChangeError::NotFound => Err(AppError::NotFound),
        ChangeError::Internal(error) => Err(error.into()),
    }
}

async fn hash(password: String) -> Result<String, AppError> {
    let hash = tokio::task::spawn_blocking(move || password::hash(&password))
        .await
        .map_err(anyhow::Error::from)??;
    Ok(hash)
}

pub async fn list(State(state): State<AppState>, user: CurrentUser) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    let users = users::list(&state.pool).await?;
    render(ListPage {
        user: Some(&user),
        users: &users,
    })
}

pub async fn new_page(user: CurrentUser) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    render(FormPage {
        user: Some(&user),
        target: None,
        fields: &Fields::default(),
        error: None,
    })
}

pub async fn create(
    State(state): State<AppState>,
    user: CurrentUser,
    Form(mut fields): Form<Fields>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    // ASCII only, so that no other letter can turn into an allowed one.
    fields.username = fields.username.trim().to_ascii_lowercase();
    fields.full_name = fields.full_name.trim().to_owned();
    let show = |fields: &Fields, error| {
        render(FormPage {
            user: Some(&user),
            target: None,
            fields,
            error: Some(error),
        })
    };
    if !users::valid_username(&fields.username) {
        return show(&fields, BAD_USERNAME);
    }
    if fields.full_name.is_empty() {
        return show(&fields, NAME_REQUIRED);
    }
    if fields.password.chars().count() < MIN_PASSWORD_CHARS {
        return show(&fields, SHORT_PASSWORD);
    }
    if fields.password.len() > password::MAX_BYTES {
        return show(&fields, password::TOO_LONG);
    }
    if fields.roles().is_empty() {
        return show(&fields, ROLE_REQUIRED);
    }
    let password_hash = hash(std::mem::take(&mut fields.password)).await?;
    let created = users::create(
        &state.pool,
        user.id,
        &fields.username,
        &fields.full_name,
        &password_hash,
        &fields.roles(),
    )
    .await;
    match created {
        Ok(_) => Ok(Redirect::to("/pengguna").into_response()),
        Err(error) => show(&fields, message(error)?),
    }
}

pub async fn edit_page(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    let target = find(&state, id).await?;
    render(FormPage {
        user: Some(&user),
        target: Some(&target),
        fields: &Fields::of(&target),
        error: None,
    })
}

pub async fn update(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Form(fields): Form<Fields>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    let full_name = fields.full_name.trim();
    if full_name.is_empty() {
        return refused(&state, &user, id, NAME_REQUIRED).await;
    }
    let roles = fields.roles();
    if roles.is_empty() {
        return refused(&state, &user, id, ROLE_REQUIRED).await;
    }
    match users::update(&state.pool, user.id, id, full_name, &roles).await {
        // Who gave up their own admin role may no longer see the list.
        Ok(()) if id == user.id && !roles.contains(&Role::Admin) => {
            Ok(Redirect::to("/").into_response())
        }
        Ok(()) => Ok(Redirect::to("/pengguna").into_response()),
        Err(error) => refused(&state, &user, id, message(error)?).await,
    }
}

pub async fn reset_password(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Form(form): Form<PasswordForm>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    if form.password.chars().count() < MIN_PASSWORD_CHARS {
        return refused(&state, &user, id, SHORT_PASSWORD).await;
    }
    if form.password.len() > password::MAX_BYTES {
        return refused(&state, &user, id, password::TOO_LONG).await;
    }
    let password_hash = hash(form.password).await?;
    match users::reset_password(&state.pool, user.id, id, &password_hash).await {
        Ok(()) => Ok(Redirect::to("/pengguna").into_response()),
        Err(error) => refused(&state, &user, id, message(error)?).await,
    }
}

pub async fn deactivate(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    // Deactivating oneself ends the session, so the list redirects to the login.
    match users::deactivate(&state.pool, user.id, id).await {
        Ok(()) => Ok(Redirect::to("/pengguna").into_response()),
        Err(error) => refused(&state, &user, id, message(error)?).await,
    }
}

pub async fn activate(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    match users::activate(&state.pool, user.id, id).await {
        Ok(()) => Ok(Redirect::to("/pengguna").into_response()),
        Err(error) => refused(&state, &user, id, message(error)?).await,
    }
}
