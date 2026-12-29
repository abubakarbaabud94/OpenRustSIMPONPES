//! Login, logout and the home page.

use std::net::{IpAddr, SocketAddr};
use std::sync::LazyLock;

use anyhow::Context;
use askama::Template;
use axum::extract::{ConnectInfo, Query, State};
use axum::http::{HeaderMap, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::{Extension, Form};
use qrcode::QrCode;
use qrcode::render::svg;
use serde::Deserialize;

use super::{
    CurrentUser, page_after_login, password, rate_limit, session, session_cookie, session_token,
};
use crate::app::AppState;
use crate::backup::routes::{Health, RestoreNotice};
use crate::error::AppError;
use crate::finance::{settings, transfers};
use crate::mulai::Progress;
use crate::pondok::Profile;
use crate::wa::registration;

const WRONG_CREDENTIALS: &str = "Username atau password salah";
const TOO_MANY_ATTEMPTS: &str = "Terlalu banyak percobaan. Coba lagi dalam 15 menit.";
/// Longer than any username there can be. Without a limit, every failed login
/// could store megabytes.
const MAX_USERNAME_BYTES: usize = 64;

/// Verified against when the username is unknown, so that the response time
/// does not reveal which usernames exist.
static DUMMY_HASH: LazyLock<String> =
    LazyLock::new(|| password::hash("dummy password").expect("argon2 default parameters"));

#[derive(Template)]
#[template(path = "login.html")]
struct LoginPage<'a> {
    /// Where the login leads, if not to the home page.
    target: Option<&'a str>,
    user: Option<&'a CurrentUser>,
    pondok: Profile,
    username: &'a str,
    error: Option<&'a str>,
    /// Shows the example accounts.
    demo: bool,
}

#[derive(Template)]
#[template(path = "home.html")]
struct HomePage<'a> {
    user: Option<&'a CurrentUser>,
    full_name: &'a str,
    lan_url: &'a str,
    qr_svg: &'a str,
    /// Set for finance users while there is no active bank account.
    missing_account: bool,
    /// How many WhatsApp registrations wait for the admin; 0 for others.
    registrations: i64,
    /// How many transfer proofs wait for the treasurer; 0 for others.
    waiting_transfers: i64,
    pondok: &'a str,
    /// What is wrong with the backups; only for admins.
    backup: Option<Health>,
    /// What the latest restore did; only for admins.
    restore: Option<RestoreNotice>,
    /// The first steps, while some are left; only for admins.
    progress: Option<Progress>,
}

#[derive(Deserialize)]
pub struct LoginForm {
    username: String,
    password: String,
    /// The page to go to, not checked yet.
    #[serde(default)]
    tujuan: String,
}

#[derive(Deserialize)]
pub struct LoginQuery {
    #[serde(default)]
    tujuan: String,
}

fn render(page: impl Template) -> Result<Response, AppError> {
    let html = page.render().map_err(anyhow::Error::from)?;
    Ok(Html(html).into_response())
}

async fn login_form(
    state: &AppState,
    username: &str,
    target: &str,
    error: Option<&str>,
) -> Result<Response, AppError> {
    render(LoginPage {
        target: Some(page_after_login(target)).filter(|page| *page != "/"),
        user: None,
        pondok: Profile::read(&state.pool, &state.data_dir).await?,
        username,
        error,
        demo: state.demo.is_some(),
    })
}

pub async fn login_page(
    State(state): State<AppState>,
    Query(query): Query<LoginQuery>,
) -> Result<Response, AppError> {
    login_form(&state, "", &query.tujuan, None).await
}

pub async fn login(
    State(state): State<AppState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Form(form): Form<LoginForm>,
) -> Result<Response, AppError> {
    let username = form.username.trim();
    // Answered like any wrong login, but neither stored nor hashed.
    if username.len() > MAX_USERNAME_BYTES || form.password.len() > password::MAX_BYTES {
        return login_form(&state, username, &form.tujuan, Some(WRONG_CREDENTIALS)).await;
    }
    let ip = rate_limit::client_ip(peer.map(|Extension(ConnectInfo(addr))| addr), &headers);
    // Before the password check, which is expensive.
    if !rate_limit::check(&state.pool, username, &ip).await? {
        return login_form(&state, username, &form.tujuan, Some(TOO_MANY_ATTEMPTS)).await;
    }
    let found: Option<(i64, String)> =
        sqlx::query_as("SELECT id, password_hash FROM users WHERE username = ? AND active = 1")
            .bind(username)
            .fetch_optional(&state.pool)
            .await?;

    let password = form.password;
    let verified = tokio::task::spawn_blocking(move || match found {
        Some((id, hash)) => password::verify(&password, &hash).then_some((id, hash)),
        None => {
            password::verify(&password, &DUMMY_HASH);
            None
        }
    })
    .await
    .map_err(anyhow::Error::from)?;

    let response = match verified {
        Some((user_id, hash)) => {
            session::purge_expired(&state.pool).await?;
            // `None` if the account changed while the password was checked.
            start_session(&state, user_id, &hash, page_after_login(&form.tujuan)).await?
        }
        None => None,
    };

    rate_limit::record(&state.pool, username, &ip, response.is_some()).await?;
    match response {
        Some(response) => Ok(response),
        None => login_form(&state, username, &form.tujuan, Some(WRONG_CREDENTIALS)).await,
    }
}

/// Logs the user in: a new session, its cookie and a redirect to the page `to`.
/// `None` if the account no longer matches, see [`session::create`].
pub async fn start_session(
    state: &AppState,
    user_id: i64,
    password_hash: &str,
    to: &str,
) -> Result<Option<Response>, AppError> {
    let Some(token) = session::create(&state.pool, user_id, password_hash).await? else {
        return Ok(None);
    };
    // No `Secure`: the LAN is served over plain HTTP.
    // Max-Age keeps the session across browser restarts; the server still
    // enforces both of its own limits.
    let max_age = session::ABSOLUTE_LIMIT.whole_seconds();
    let name = session_cookie(state);
    let cookie = format!("{name}={token}; HttpOnly; SameSite=Lax; Path=/; Max-Age={max_age}");
    Ok(Some(
        ([(header::SET_COOKIE, cookie)], Redirect::to(to)).into_response(),
    ))
}

pub async fn logout(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    if let Some(token) = session_token(&state, &headers) {
        session::destroy(&state.pool, token).await?;
    }
    let name = session_cookie(&state);
    let cookie = format!("{name}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0");
    Ok(([(header::SET_COOKIE, cookie)], Redirect::to("/login")).into_response())
}

pub async fn home(State(state): State<AppState>, user: CurrentUser) -> Result<Response, AppError> {
    let lan_url = lan_url(local_ip_address::local_ip().ok(), state.port);
    let qr_svg = qr_svg(&lan_url)?;
    let missing_account =
        user.is_finance() && settings::list_accounts(&state.pool, true).await?.is_empty();
    let registrations = if user.is_admin() {
        registration::pending_count(&state.pool).await?
    } else {
        0
    };
    let waiting_transfers = if user.is_finance() {
        transfers::waiting_count(&state.pool).await?
    } else {
        0
    };
    let pondok = Profile::read(&state.pool, &state.data_dir).await?;
    let (backup, restore) = if user.is_admin() {
        let restore = RestoreNotice::read(&state).await;
        (Some(Health::read(&state.pool).await), Some(restore))
    } else {
        (None, None)
    };
    let progress = if user.is_admin() {
        Progress::read(&state.pool).await
    } else {
        None
    };
    render(HomePage {
        user: Some(&user),
        full_name: &user.full_name,
        lan_url: &lan_url,
        qr_svg: &qr_svg,
        missing_account,
        registrations,
        waiting_transfers,
        pondok: &pondok.name,
        backup,
        restore,
        progress,
    })
}

/// The address other devices on the network can open.
fn lan_url(ip: Option<IpAddr>, port: u16) -> String {
    match ip {
        Some(ip) => format!("http://{}", SocketAddr::new(ip, port)),
        None => format!("http://localhost:{port}"),
    }
}

/// An `<svg>` element that can be put straight into a page.
fn qr_svg(content: &str) -> anyhow::Result<String> {
    let document = QrCode::new(content)
        .map_err(|error| anyhow::anyhow!("failed to make QR code: {error}"))?
        .render::<svg::Color>()
        .min_dimensions(200, 200)
        .build();
    let start = document.find("<svg").context("QR code without <svg>")?;
    Ok(document[start..].to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lan_url_falls_back_to_localhost() {
        let ip = "192.168.1.10".parse().unwrap();
        assert_eq!(lan_url(Some(ip), 8080), "http://192.168.1.10:8080");
        let ip = "fd00::1".parse().unwrap();
        assert_eq!(lan_url(Some(ip), 9000), "http://[fd00::1]:9000");
        assert_eq!(lan_url(None, 9000), "http://localhost:9000");
    }
}
