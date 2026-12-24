//! Refuses state-changing requests that another site made the browser send.
//!
//! `SameSite=Lax` on the session cookie does not cover the setup wizard or the
//! login, which need no cookie, nor other hosts under the same domain.

use axum::extract::Request;
use axum::http::{HeaderMap, Method, header};
use axum::middleware::Next;
use axum::response::Response;

use crate::error::AppError;

pub async fn refuse_cross_site(request: Request, next: Next) -> Result<Response, AppError> {
    let reading = [Method::GET, Method::HEAD, Method::OPTIONS].contains(request.method());
    if !reading && is_cross_site(request.headers()) {
        return Err(AppError::CrossSite);
    }
    Ok(next.run(request).await)
}

/// Browsers name the page a request comes from. Clients that send none of these
/// headers are not browsers, so no other site can be steering them.
///
/// Also for the few reads that cost much, such as the full backup.
pub fn is_cross_site(headers: &HeaderMap) -> bool {
    if headers
        .get("Sec-Fetch-Site")
        .is_some_and(|site| site == "cross-site")
    {
        return true;
    }
    let Some(source) = headers
        .get(header::ORIGIN)
        .or_else(|| headers.get(header::REFERER))
    else {
        return false;
    };
    let host = headers
        .get(header::HOST)
        .and_then(|host| host.to_str().ok());
    match (source.to_str().ok().and_then(authority), host) {
        (Some(source), Some(host)) => !source.eq_ignore_ascii_case(host),
        _ => true,
    }
}

/// The `host[:port]` of an absolute URL or an origin; `None` for `null`.
fn authority(url: &str) -> Option<&str> {
    let (_, rest) = url.split_once("://")?;
    rest.split(['/', '?', '#']).next()
}
