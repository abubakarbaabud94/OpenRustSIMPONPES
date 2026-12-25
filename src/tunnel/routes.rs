//! The page under `/akses-luar`, for admins: the public address and the check
//! of the tunnel.

use askama::Template;
use axum::extract::{Query, State};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use serde::Deserialize;

use super::Reach;
use crate::app::AppState;
use crate::auth::{self, CurrentUser, Role};
use crate::demo;
use crate::error::AppError;

const PAGE_PATH: &str = "/akses-luar";

pub fn router() -> Router<AppState> {
    Router::new()
        .route(PAGE_PATH, get(index).post(save))
        .route("/akses-luar/periksa", post(check))
}

#[derive(Template)]
#[template(path = "tunnel/index.html")]
struct Page<'a> {
    user: Option<&'a CurrentUser>,
    /// The address as saved or as just typed.
    typed: &'a str,
    webhook_url: Option<String>,
    quick_tunnel: bool,
    port: u16,
    reach: Option<Reach>,
    error: Option<&'a str>,
    saved: bool,
}

/// What is said on the page besides the saved address.
#[derive(Default)]
struct Said<'a> {
    typed: Option<&'a str>,
    reach: Option<Reach>,
    error: Option<&'a str>,
    saved: bool,
}

async fn page(state: &AppState, user: &CurrentUser, said: Said<'_>) -> Result<Response, AppError> {
    let address = super::public_url(&state.pool).await?;
    let html = Page {
        user: Some(user),
        typed: said.typed.or(address.as_deref()).unwrap_or_default(),
        webhook_url: address.as_deref().map(super::webhook_url),
        quick_tunnel: address.as_deref().is_some_and(super::is_quick_tunnel),
        port: state.port,
        reach: said.reach,
        error: said.error,
        saved: said.saved,
    }
    .render()
    .map_err(anyhow::Error::from)?;
    Ok(Html(html).into_response())
}

/// The page, saying that the demo does not do this.
async fn unavailable(state: &AppState, user: &CurrentUser) -> Result<Response, AppError> {
    let said = Said {
        error: Some(demo::UNAVAILABLE),
        ..Said::default()
    };
    page(state, user, said).await
}

#[derive(Default, Deserialize)]
struct Done {
    #[serde(default)]
    disimpan: String,
}

async fn index(
    State(state): State<AppState>,
    user: CurrentUser,
    Query(done): Query<Done>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    let said = Said {
        saved: done.disimpan == "1",
        ..Said::default()
    };
    page(&state, &user, said).await
}

#[derive(Deserialize)]
struct AddressForm {
    address: String,
}

/// An empty address removes the saved one.
async fn save(
    State(state): State<AppState>,
    user: CurrentUser,
    Form(form): Form<AddressForm>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    if state.demo.is_some() {
        return unavailable(&state, &user).await;
    }
    let typed = form.address.trim();
    let address = match (!typed.is_empty())
        .then(|| super::parse_public_url(typed))
        .transpose()
    {
        Ok(address) => address,
        Err(error) => {
            let message = error.to_string();
            let said = Said {
                typed: Some(&form.address),
                error: Some(&message),
                ..Said::default()
            };
            return page(&state, &user, said).await;
        }
    };
    super::set_public_url(&state.pool, user.id, address.as_deref()).await?;
    Ok(Redirect::to("/akses-luar?disimpan=1").into_response())
}

/// Checks the saved address. The result is shown once and not stored.
async fn check(State(state): State<AppState>, user: CurrentUser) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    if state.demo.is_some() {
        return unavailable(&state, &user).await;
    }
    let Some(address) = super::public_url(&state.pool).await? else {
        let said = Said {
            error: Some("Simpan alamatnya dulu."),
            ..Said::default()
        };
        return page(&state, &user, said).await;
    };
    let client = super::client(&address);
    let reach = state.tunnel.run(&client, &address).await;
    let said = Said {
        reach: Some(reach),
        ..Said::default()
    };
    page(&state, &user, said).await
}
