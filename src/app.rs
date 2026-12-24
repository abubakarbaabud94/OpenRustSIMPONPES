//! Application state and routing.

use std::sync::Arc;

use axum::Router;
use axum::extract::{DefaultBodyLimit, RawQuery, State};
use axum::middleware;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use sqlx::SqlitePool;
use tokio::sync::Mutex;

use crate::assets;
use crate::auth::routes as auth_routes;
use crate::backup::routes as backup_routes;
use crate::config::DataDir;
use crate::csrf;
use crate::error::AppError;
use crate::finance::routes as finance_routes;
use crate::hafalan::routes as hafalan_routes;
use crate::import::routes as import_routes;
use crate::master::routes as master_routes;
use crate::santri::routes as santri_routes;
use crate::server::Lifecycle;
use crate::setup::code::SetupCode;
use crate::setup::routes as setup_routes;
use crate::tunnel::{Probe, routes as tunnel_routes};
use crate::users::routes as user_routes;
use crate::wa::routes as wa_routes;
use crate::wa::routes::MetaClicks;
use crate::wa::transport::Transport;
use crate::wali::routes as wali_routes;

#[derive(Clone)]
pub struct AppState {
    pub pool: SqlitePool,
    pub data_dir: Arc<DataDir>,
    /// The port the server listens on, for the address shown to users.
    pub port: u16,
    /// Asked from other devices by the setup wizard.
    pub setup_code: Arc<SetupCode>,
    /// Sends the WhatsApp messages in API mode.
    pub wa: Arc<dyn Transport>,
    /// Held while a full backup is made and downloaded.
    pub full_backup: Arc<Mutex<()>>,
    /// Tells the server cycle that serves this state to stop or restart.
    pub lifecycle: Lifecycle,
    /// The nonce of the latest check of the tunnel.
    pub tunnel: Arc<Probe>,
    /// The latest clicks that asked Meta to register or subscribe.
    pub meta_clicks: Arc<MetaClicks>,
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/", get(auth_routes::home))
        .route(
            "/login",
            get(auth_routes::login_page).post(auth_routes::login),
        )
        .route("/logout", post(auth_routes::logout))
        .route(
            "/setup",
            get(setup_routes::setup_page)
                .post(setup_routes::submit)
                .layer(DefaultBodyLimit::max(setup_routes::MAX_BODY_BYTES)),
        )
        .route("/pengguna", get(user_routes::list))
        .route(
            "/pengguna/baru",
            get(user_routes::new_page).post(user_routes::create),
        )
        .route(
            "/pengguna/{id}",
            get(user_routes::edit_page).post(user_routes::update),
        )
        .route(
            "/pengguna/{id}/reset-password",
            post(user_routes::reset_password),
        )
        .route("/pengguna/{id}/nonaktifkan", post(user_routes::deactivate))
        .route("/pengguna/{id}/aktifkan", post(user_routes::activate))
        .merge(master_routes::router())
        .merge(santri_routes::router())
        .merge(wali_routes::router())
        .merge(import_routes::router())
        .merge(finance_routes::router())
        .merge(hafalan_routes::router())
        .merge(wa_routes::router())
        .merge(backup_routes::router())
        .merge(tunnel_routes::router())
        .route("/health", get(health))
        .route("/static/{*path}", get(assets::serve))
        .fallback(not_found)
        // After the fallback, so that unknown paths are covered too.
        .layer(middleware::from_fn_with_state(
            state.clone(),
            setup_routes::require_setup,
        ))
        // Outermost: a refused request reaches nothing else.
        .layer(middleware::from_fn(csrf::refuse_cross_site))
        .with_state(state)
}

/// `ok`, which a second start of the program and the service installer look
/// for; the check of the tunnel gets an answer of its own.
async fn health(State(state): State<AppState>, RawQuery(query): RawQuery) -> Response {
    state
        .tunnel
        .answer(query.as_deref())
        .unwrap_or_else(|| "ok".into_response())
}

async fn not_found() -> AppError {
    AppError::NotFound
}
