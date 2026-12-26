//! Authentication: roles, the logged-in user and role guards.

pub mod password;
pub mod rate_limit;
pub mod routes;
pub mod session;

use std::str::FromStr;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Redirect, Response};

use crate::absensi::Part;
use crate::app::AppState;
use crate::error::AppError;

const MAX_TARGET_BYTES: usize = 2000;

/// The name of the session cookie. Browsers do not keep the cookies of two ports
/// apart, so that the demo beside the real program needs another one.
fn session_cookie(state: &AppState) -> &'static str {
    match state.demo {
        Some(_) => "sid_demo",
        None => "sid",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Admin,
    Bendahara,
    Ustadz,
}

impl Role {
    /// The value stored in `user_roles.role`.
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Admin => "admin",
            Role::Bendahara => "bendahara",
            Role::Ustadz => "ustadz",
        }
    }
}

impl FromStr for Role {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        [Role::Admin, Role::Bendahara, Role::Ustadz]
            .into_iter()
            .find(|role| role.as_str() == value)
            .ok_or_else(|| anyhow::anyhow!("unknown role: {value}"))
    }
}

/// The logged-in user. Adding it as a handler argument requires a session.
#[derive(Debug, Clone)]
pub struct CurrentUser {
    pub id: i64,
    pub username: String,
    pub full_name: String,
    pub roles: Vec<Role>,
    /// The parts whose attendance they may take and see.
    pub attendance: Vec<Part>,
}

impl CurrentUser {
    pub fn has(&self, role: Role) -> bool {
        self.roles.contains(&role)
    }

    /// For templates.
    pub fn is_admin(&self) -> bool {
        self.has(Role::Admin)
    }

    /// Whether the finance pages and figures are open to the user.
    pub fn is_finance(&self) -> bool {
        self.has(Role::Admin) || self.has(Role::Bendahara)
    }

    /// Whether the attendance pages are open to the user.
    pub fn is_attendance(&self) -> bool {
        !self.attendance.is_empty()
    }

    /// Whether the hafalan pages are open to the user.
    pub fn is_hafalan(&self) -> bool {
        self.has(Role::Admin) || self.has(Role::Ustadz)
    }
}

/// Fails with `Forbidden` unless the user has at least one of the roles.
pub fn require(user: &CurrentUser, any_of: &[Role]) -> Result<(), AppError> {
    if any_of.iter().any(|role| user.has(*role)) {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

/// The session token sent by the browser, if any.
fn session_token<'a>(state: &AppState, headers: &'a HeaderMap) -> Option<&'a str> {
    let cookie = session_cookie(state);
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find_map(|(name, value)| (name == cookie).then_some(value))
}

impl FromRequestParts<AppState> for CurrentUser {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        if let Some(token) = session_token(state, &parts.headers) {
            let user = session::lookup(&state.pool, token)
                .await
                .map_err(|error| AppError::from(error).into_response())?;
            if let Some(user) = user {
                return Ok(user);
            }
        }
        // htmx would swap a redirected login page into the current one.
        Err(if parts.headers.contains_key("HX-Request") {
            // Tells htmx to load the login page itself.
            (StatusCode::UNAUTHORIZED, [("HX-Redirect", "/login")]).into_response()
        } else {
            Redirect::to(&login_for(parts)).into_response()
        })
    }
}

/// The login page, which leads back to the page that was asked for.
fn login_for(parts: &Parts) -> String {
    let asked = parts.uri.path_and_query().map_or("/", |uri| uri.as_str());
    if parts.method != Method::GET || is_download(&parts.uri) || page_after_login(asked) == "/" {
        return "/login".to_owned();
    }
    match serde_urlencoded::to_string([("tujuan", asked)]) {
        Ok(query) => format!("/login?{query}"),
        Err(_) => "/login".to_owned(),
    }
}

/// A download would leave the browser on the login page.
fn is_download(uri: &Uri) -> bool {
    let path = uri.path();
    path.ends_with(".csv")
        || path == "/backup/lengkap"
        || path.starts_with("/backup/file/")
        || uri
            .query()
            .is_some_and(|query| query.split('&').any(|pair| pair == "format=csv"))
}

/// Where a login leads: `target` if it is a page of this program, or the home
/// page. Browsers read `//` and `/\` as another site, and skip tabs and line
/// ends, so that only visible ASCII passes, as in every address they ask for.
fn page_after_login(target: &str) -> &str {
    let is_page = target.starts_with('/')
        && !target.starts_with("//")
        && target.len() <= MAX_TARGET_BYTES
        && target.bytes().all(|b| b.is_ascii_graphic() && b != b'\\');
    let path = target.split('?').next().unwrap_or_default();
    if is_page && path != "/login" {
        target
    } else {
        "/"
    }
}
