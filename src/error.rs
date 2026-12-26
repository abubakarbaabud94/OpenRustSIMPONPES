//! Application errors, rendered as HTML pages in Indonesian.

use askama::Template;
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};

use crate::auth::CurrentUser;

#[derive(Debug)]
pub enum AppError {
    NotFound,
    Forbidden,
    /// A state-changing request sent from another site.
    CrossSite,
    /// The message is shown to the user, so write it in Indonesian.
    BadRequest(String),
    /// Details are logged to the console, never shown to the user.
    Internal(anyhow::Error),
}

impl From<sqlx::Error> for AppError {
    fn from(error: sqlx::Error) -> Self {
        AppError::Internal(error.into())
    }
}

impl From<anyhow::Error> for AppError {
    fn from(error: anyhow::Error) -> Self {
        AppError::Internal(error)
    }
}

#[derive(Template)]
#[template(path = "error.html")]
struct ErrorPage<'a> {
    user: Option<&'a CurrentUser>,
    title: &'a str,
    message: &'a str,
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (status, title, message) = match &self {
            AppError::NotFound => (
                StatusCode::NOT_FOUND,
                "Halaman tidak ditemukan",
                "Alamat yang dibuka tidak ada.",
            ),
            AppError::Forbidden => (
                StatusCode::FORBIDDEN,
                "Akses ditolak",
                "Anda tidak punya izin untuk membuka halaman ini.",
            ),
            AppError::CrossSite => (
                StatusCode::FORBIDDEN,
                "Akses ditolak",
                "Permintaan ditolak karena berasal dari situs lain. \
                 Muat ulang halaman lalu coba lagi.",
            ),
            AppError::BadRequest(message) => (
                StatusCode::BAD_REQUEST,
                "Permintaan tidak bisa diproses",
                message.as_str(),
            ),
            AppError::Internal(error) => {
                say_error!("internal error: {error:?}");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Terjadi kesalahan",
                    "Terjadi kesalahan di server. Silakan coba lagi.",
                )
            }
        };
        let page = ErrorPage {
            user: None,
            title,
            message,
        };
        match page.render() {
            Ok(html) => (status, Html(html)).into_response(),
            Err(error) => {
                say_error!("failed to render error page: {error}");
                (status, title).into_response()
            }
        }
    }
}
