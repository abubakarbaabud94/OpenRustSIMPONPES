//! The pages that only the demo has.

use anyhow::Context;
use askama::Template;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use tokio::sync::oneshot;

use super::reset;
use crate::app::AppState;
use crate::auth::{self, CurrentUser, Role};
use crate::error::AppError;
use crate::finance::bills::Refused;
use crate::finance::clock::{self, Zone};

pub(super) const RESET_PATH: &str = "/demo/reset";

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/demo", get(about))
        .route(RESET_PATH, post(reset_data))
}

#[derive(Template)]
#[template(path = "demo/index.html")]
struct AboutPage<'a> {
    user: Option<&'a CurrentUser>,
    error: Option<&'a str>,
}

fn page(user: Option<&CurrentUser>, error: Option<&str>) -> Result<Html<String>, AppError> {
    let page = AboutPage { user, error };
    Ok(Html(page.render().map_err(anyhow::Error::from)?))
}

/// Open to everyone: it tells how to log in.
async fn about(user: Result<CurrentUser, Response>) -> Result<Html<String>, AppError> {
    page(user.ok().as_ref(), None)
}

/// Also logs out whoever asked for it.
async fn reset_data(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    // Work of its own, which goes on if the browser gives up.
    let (sender, receiver) = oneshot::channel();
    let lifecycle = state.lifecycle.clone();
    lifecycle.spawn(async move {
        let today = clock::local_today(Zone::Wib);
        // Nobody may be left to hear it.
        let _ = sender.send(reset::reset(&state, today).await);
    });
    let done = receiver.await.context("reset terhenti").flatten();
    let Err(error) = done else {
        return Ok(Redirect::to("/login").into_response());
    };
    if let Some(Refused(message)) = error.downcast_ref() {
        return Ok(page(Some(&user), Some(message))?.into_response());
    }
    say_error!("failed to reset the demo: {error:?}");
    let page = page(
        Some(&user),
        Some("Reset gagal, jadi data tidak berubah. Coba lagi."),
    )?;
    Ok((StatusCode::INTERNAL_SERVER_ERROR, page).into_response())
}
