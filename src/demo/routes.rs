//! The pages that only the demo has.

use askama::Template;
use axum::Router;
use axum::response::Html;
use axum::routing::get;

use crate::app::AppState;
use crate::auth::CurrentUser;
use crate::error::AppError;

pub fn router() -> Router<AppState> {
    Router::new().route("/demo", get(about))
}

#[derive(Template)]
#[template(path = "demo/index.html")]
struct AboutPage<'a> {
    user: Option<&'a CurrentUser>,
}

/// Open to everyone: it tells how to log in.
async fn about() -> Result<Html<String>, AppError> {
    let page = AboutPage { user: None };
    Ok(Html(page.render().map_err(anyhow::Error::from)?))
}
