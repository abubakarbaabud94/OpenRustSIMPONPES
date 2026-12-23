//! Application state and routing.

use std::sync::Arc;

use axum::Router;
use axum::routing::{get, post};
use sqlx::SqlitePool;

use crate::assets;
use crate::auth::routes as auth_routes;
use crate::config::DataDir;
use crate::error::AppError;

#[derive(Clone)]
pub struct AppState {
    pub pool: SqlitePool,
    pub data_dir: Arc<DataDir>,
}

pub fn build_router(state: AppState) -> Router {
    Router::new()
        .route("/", get(auth_routes::home))
        .route(
            "/login",
            get(auth_routes::login_page).post(auth_routes::login),
        )
        .route("/logout", post(auth_routes::logout))
        .route("/health", get(health))
        .route("/static/{*path}", get(assets::serve))
        .fallback(not_found)
        .with_state(state)
}

async fn health() -> &'static str {
    "ok"
}

async fn not_found() -> AppError {
    AppError::NotFound
}
