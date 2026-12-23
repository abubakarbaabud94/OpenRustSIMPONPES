//! The pages under `/wa`, for admins only.

use askama::Template;
use axum::extract::State;
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::get;
use axum::{Form, Router};

use super::require_wa_admin;
use super::settings::{self, RekapFrequency, SettingsError, SettingsForm};
use super::template::Kind;
use crate::app::AppState;
use crate::auth::CurrentUser;
use crate::error::AppError;

const SETTINGS_PATH: &str = "/wa/pengaturan";

pub fn router() -> Router<AppState> {
    Router::new().route(SETTINGS_PATH, get(settings_page).post(save_settings))
}

/// The fields of one message on the settings page.
struct Message<'a> {
    kind: Kind,
    text: &'a str,
    meta: &'a str,
}

impl Message<'_> {
    /// The placeholders as they are typed, for the hint under the text.
    fn placeholders(&self) -> String {
        let names: Vec<String> = self
            .kind
            .placeholders()
            .iter()
            .map(|name| format!("{{{name}}}"))
            .collect();
        names.join(" ")
    }
}

#[derive(Template)]
#[template(path = "wa/pengaturan.html")]
struct SettingsPage<'a> {
    user: Option<&'a CurrentUser>,
    /// The secrets typed here are never put back on the page.
    fields: &'a SettingsForm,
    token_mask: Option<String>,
    secret_mask: Option<String>,
    frequencies: &'a [RekapFrequency],
    messages: Vec<Message<'a>>,
    error: Option<&'a str>,
    /// A token or app secret was typed, and is now gone from the form.
    retype_secrets: bool,
}

async fn page(
    state: &AppState,
    user: &CurrentUser,
    fields: &SettingsForm,
    error: Option<&str>,
) -> Result<Response, AppError> {
    let (token_mask, secret_mask) = settings::secret_masks(&state.pool).await?;
    let messages = Kind::ALL
        .into_iter()
        .map(|kind| {
            let (text, meta) = fields.message(kind);
            Message { kind, text, meta }
        })
        .collect();
    let html = SettingsPage {
        user: Some(user),
        fields,
        token_mask,
        secret_mask,
        frequencies: &RekapFrequency::ALL,
        messages,
        error,
        // Secrets are typed only into a form that was sent, so they are
        // present here only when that form is being refused.
        retype_secrets: [&fields.token, &fields.app_secret]
            .iter()
            .any(|secret| !secret.trim().is_empty()),
    }
    .render()
    .map_err(anyhow::Error::from)?;
    Ok(Html(html).into_response())
}

async fn settings_page(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Response, AppError> {
    require_wa_admin(&user)?;
    let fields = settings::current(&state.pool).await?;
    page(&state, &user, &fields, None).await
}

async fn save_settings(
    State(state): State<AppState>,
    user: CurrentUser,
    Form(fields): Form<SettingsForm>,
) -> Result<Response, AppError> {
    require_wa_admin(&user)?;
    let error = match settings::save(&state.pool, user.id, fields.clone()).await {
        Ok(()) => return Ok(Redirect::to(SETTINGS_PATH).into_response()),
        Err(SettingsError::Internal(error)) => return Err(error.into()),
        Err(error) => error.message(),
    };
    page(&state, &user, &fields, error).await
}
