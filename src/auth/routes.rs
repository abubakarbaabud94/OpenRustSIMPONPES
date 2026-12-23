//! Login, logout and the home page.

use std::net::SocketAddr;
use std::sync::LazyLock;

use askama::Template;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::{Extension, Form};
use serde::Deserialize;

use super::{CurrentUser, Role, SESSION_COOKIE, password, rate_limit, session, session_token};
use crate::app::AppState;
use crate::error::AppError;

const WRONG_CREDENTIALS: &str = "Username atau password salah";
const TOO_MANY_ATTEMPTS: &str = "Terlalu banyak percobaan. Coba lagi dalam 15 menit.";

/// Verified against when the username is unknown, so that the response time
/// does not reveal which usernames exist.
static DUMMY_HASH: LazyLock<String> =
    LazyLock::new(|| password::hash("dummy password").expect("argon2 default parameters"));

#[derive(Template)]
#[template(path = "login.html")]
struct LoginPage<'a> {
    username: &'a str,
    error: Option<&'a str>,
}

#[derive(Template)]
#[template(path = "home.html")]
struct HomePage<'a> {
    full_name: &'a str,
    is_admin: bool,
}

#[derive(Deserialize)]
pub struct LoginForm {
    username: String,
    password: String,
}

fn render(page: impl Template) -> Result<Response, AppError> {
    let html = page.render().map_err(anyhow::Error::from)?;
    Ok(Html(html).into_response())
}

pub async fn login_page() -> Result<Response, AppError> {
    render(LoginPage {
        username: "",
        error: None,
    })
}

pub async fn login(
    State(state): State<AppState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Form(form): Form<LoginForm>,
) -> Result<Response, AppError> {
    let username = form.username.trim();
    let ip = rate_limit::client_ip(peer.map(|Extension(ConnectInfo(addr))| addr), &headers);
    // Before the password check, which is expensive.
    if !rate_limit::check(&state.pool, username, &ip).await? {
        return render(LoginPage {
            username,
            error: Some(TOO_MANY_ATTEMPTS),
        });
    }
    let found: Option<(i64, String)> =
        sqlx::query_as("SELECT id, password_hash FROM users WHERE username = ? AND active = 1")
            .bind(username)
            .fetch_optional(&state.pool)
            .await?;

    let password = form.password;
    let user_id = tokio::task::spawn_blocking(move || match found {
        Some((id, hash)) => password::verify(&password, &hash).then_some(id),
        None => {
            password::verify(&password, &DUMMY_HASH);
            None
        }
    })
    .await
    .map_err(anyhow::Error::from)?;

    rate_limit::record(&state.pool, username, &ip, user_id.is_some()).await?;
    let Some(user_id) = user_id else {
        return render(LoginPage {
            username,
            error: Some(WRONG_CREDENTIALS),
        });
    };
    session::purge_expired(&state.pool).await?;
    let token = session::create(&state.pool, user_id).await?;
    // No `Secure`: the LAN is served over plain HTTP.
    // Max-Age keeps the session across browser restarts; the server still
    // enforces both of its own limits.
    let max_age = session::ABSOLUTE_LIMIT.whole_seconds();
    let cookie =
        format!("{SESSION_COOKIE}={token}; HttpOnly; SameSite=Lax; Path=/; Max-Age={max_age}");
    Ok(([(header::SET_COOKIE, cookie)], Redirect::to("/")).into_response())
}

pub async fn logout(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    if let Some(token) = session_token(&headers) {
        session::destroy(&state.pool, token).await?;
    }
    let cookie = format!("{SESSION_COOKIE}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0");
    Ok(([(header::SET_COOKIE, cookie)], Redirect::to("/login")).into_response())
}

pub async fn home(user: CurrentUser) -> Result<Response, AppError> {
    render(HomePage {
        full_name: &user.full_name,
        is_admin: user.has(Role::Admin),
    })
}
