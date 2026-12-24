//! The backup page under `/backup`, for admins.

use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::task::{Context, Poll};

use anyhow::Context as _;
use askama::Template;
use axum::body::{Body, Bytes};
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderMap, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use futures_core::Stream;
use serde::Deserialize;
use serde_json::json;
use sqlx::SqlitePool;
use time::{OffsetDateTime, PrimitiveDateTime};
use tokio::fs::File;
use tokio::sync::oneshot;
use tokio_util::io::ReaderStream;

use super::archive::Scratch;
use super::{FolderError, Kind, Status};
use crate::app::AppState;
use crate::auth::CurrentUser;
use crate::error::AppError;
use crate::finance::date_label;
use crate::{audit, csrf};

const PAGE_PATH: &str = "/backup";

pub fn router() -> Router<AppState> {
    Router::new()
        .route(PAGE_PATH, get(index))
        .route("/backup/lengkap", get(download_full))
        .route("/backup/file/{name}", get(download_file))
        .route("/backup/sekarang", post(make_now))
        .route("/backup/folder", post(save_folder))
}

/// What is wrong with the backups, for the home page and this one.
pub struct Health {
    pub overdue_since: Option<String>,
    pub clock_wrong: bool,
    pub last_error: Option<String>,
    pub second_error: Option<String>,
    pub photo_error: Option<String>,
}

impl Health {
    pub async fn read(pool: &SqlitePool) -> anyhow::Result<Health> {
        Ok(Health::of(super::status(pool).await?))
    }

    fn of(status: Status) -> Health {
        Health {
            overdue_since: status
                .overdue_since
                .map(|date| date_label(&date.to_string())),
            clock_wrong: status.clock_wrong,
            last_error: status.last_error,
            second_error: status.second_error,
            photo_error: status.photo_error,
        }
    }

    pub fn has_warnings(&self) -> bool {
        self.overdue_since.is_some()
            || self.clock_wrong
            || self.last_error.is_some()
            || self.second_error.is_some()
            || self.photo_error.is_some()
    }
}

/// A backup file as the list shows it.
struct Line {
    name: String,
    made: String,
    kind: &'static str,
    size: String,
    /// Made by the program, without the photos in it.
    automatic: bool,
}

#[derive(Template)]
#[template(path = "backup/index.html")]
struct Page<'a> {
    user: Option<&'a CurrentUser>,
    backup: Health,
    last_ok: Option<String>,
    /// The second folder, as saved or as just typed.
    folder: &'a str,
    files: Vec<Line>,
    error: Option<&'a str>,
    notice: Option<&'a str>,
}

fn require_admin(user: &CurrentUser) -> Result<(), AppError> {
    if user.is_admin() {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

fn time_label(at: PrimitiveDateTime) -> String {
    format!(
        "{} {:02}.{:02}",
        date_label(&at.date().to_string()),
        at.hour(),
        at.minute()
    )
}

fn size_label(bytes: u64) -> String {
    const MB: u64 = 1024 * 1024;
    if bytes < MB {
        format!("{} KB", bytes.div_ceil(1024))
    } else {
        format!("{},{} MB", bytes / MB, bytes % MB * 10 / MB)
    }
}

fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::Harian => "Harian",
        Kind::Migrasi => "Sebelum pembaruan",
        Kind::Pemulihan => "Sebelum pemulihan",
        Kind::Lengkap => "Lengkap",
    }
}

/// The page. `typed` is a folder that was refused, shown again in its field.
async fn page(
    state: &AppState,
    user: &CurrentUser,
    typed: Option<&str>,
    error: Option<&str>,
    notice: Option<&str>,
) -> Result<Response, AppError> {
    let status = super::status(&state.pool).await?;
    let data_dir = state.data_dir.clone();
    // A folder that cannot be listed is told by the status.
    let entries = tokio::task::spawn_blocking(move || super::list(&data_dir))
        .await
        .map_err(anyhow::Error::from)?
        .unwrap_or_default();
    let files = entries
        .into_iter()
        .map(|entry| Line {
            name: entry.name,
            made: time_label(entry.created),
            kind: kind_label(entry.kind),
            size: size_label(entry.bytes),
            automatic: entry.kind != Kind::Lengkap,
        })
        .collect();
    let last_ok = status.last_ok.map(time_label);
    let saved = status.second_folder.clone().unwrap_or_default();
    let html = Page {
        user: Some(user),
        backup: Health::of(status),
        last_ok,
        folder: typed.unwrap_or(&saved),
        files,
        error,
        notice,
    }
    .render()
    .map_err(anyhow::Error::from)?;
    Ok(Html(html).into_response())
}

#[derive(Default, Deserialize)]
struct Done {
    #[serde(default)]
    dibuat: String,
    #[serde(default)]
    folder: String,
}

async fn index(
    State(state): State<AppState>,
    user: CurrentUser,
    Query(done): Query<Done>,
) -> Result<Response, AppError> {
    require_admin(&user)?;
    let notice = if !done.dibuat.is_empty() {
        Some("Backup dibuat.")
    } else if !done.folder.is_empty() {
        Some("Folder disimpan.")
    } else {
        None
    };
    page(&state, &user, None, None, notice).await
}

/// [`super::create`] as work of its own, which goes on if the browser gives up.
/// `keep` turns the path into what is handed back; if nobody waits for that
/// any more, it is dropped.
async fn create<T: Send + 'static>(
    state: &AppState,
    kind: Kind,
    keep: fn(PathBuf) -> T,
) -> anyhow::Result<T> {
    let (sender, receiver) = oneshot::channel();
    let (pool, data_dir) = (state.pool.clone(), state.data_dir.clone());
    state.lifecycle.spawn(async move {
        let made = super::create(&pool, &data_dir, kind, OffsetDateTime::now_utc()).await;
        // Refused when the request is gone; what was made is dropped with it.
        let _ = sender.send(made.map(keep));
    });
    receiver.await.context("pembuatan backup terhenti")?
}

async fn failed(
    state: &AppState,
    user: &CurrentUser,
    error: anyhow::Error,
) -> Result<Response, AppError> {
    eprintln!("failed to make a backup: {error:?}");
    let message = format!("Backup gagal dibuat: {error:#}");
    page(state, user, None, Some(&message), None).await
}

async fn make_now(State(state): State<AppState>, user: CurrentUser) -> Result<Response, AppError> {
    require_admin(&user)?;
    match create(&state, Kind::Harian, drop).await {
        Ok(()) => Ok(Redirect::to("/backup?dibuat=1").into_response()),
        Err(error) => failed(&state, &user, error).await,
    }
}

#[derive(Deserialize)]
struct FolderForm {
    folder: String,
}

async fn save_folder(
    State(state): State<AppState>,
    user: CurrentUser,
    Form(form): Form<FolderForm>,
) -> Result<Response, AppError> {
    require_admin(&user)?;
    let error = match super::set_second_folder(&state.pool, user.id, &form.folder).await {
        Ok(()) => return Ok(Redirect::to("/backup?folder=1").into_response()),
        Err(FolderError::Internal(error)) => return Err(error.into()),
        Err(error) => error.to_string(),
    };
    page(&state, &user, Some(&form.folder), Some(&error), None).await
}

/// The bytes of a file, and what is to be removed once they are sent or the
/// download is given up.
struct Download {
    // Before `scratch`: Windows cannot remove a file that is still open.
    bytes: ReaderStream<File>,
    _scratch: Option<Scratch>,
}

impl Stream for Download {
    type Item = std::io::Result<Bytes>;

    fn poll_next(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Pin::new(&mut self.bytes).poll_next(context)
    }
}

/// Sends a backup file as an attachment, a piece at a time, and logs it.
/// `name` must be a name that the program gives: it goes into a header as is.
async fn attachment(
    state: &AppState,
    user: &CurrentUser,
    path: &Path,
    name: &str,
    scratch: Option<Scratch>,
) -> Result<Response, AppError> {
    let file = match File::open(path).await {
        Ok(file) => file,
        // Removed as an old one since it was listed.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(AppError::NotFound);
        }
        Err(error) => return Err(anyhow::Error::from(error).into()),
    };
    let length = file.metadata().await.map_err(anyhow::Error::from)?.len();
    let detail = json!({ "file": name });
    audit::log(
        &state.pool,
        Some(user.id),
        "download",
        "backup",
        None,
        detail,
    )
    .await?;
    let headers = [
        (header::CONTENT_TYPE, "application/zip".to_owned()),
        (
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{name}\""),
        ),
        (header::CONTENT_LENGTH, length.to_string()),
        (header::CACHE_CONTROL, "no-store".to_owned()),
    ];
    let body = Body::from_stream(Download {
        bytes: ReaderStream::new(file),
        _scratch: scratch,
    });
    Ok((headers, body).into_response())
}

/// Reading changes nothing, so it is a GET; but making the file takes time and
/// disk space, so another site must not be able to ask for it.
async fn download_full(
    State(state): State<AppState>,
    user: CurrentUser,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    require_admin(&user)?;
    if csrf::is_cross_site(&headers) {
        return Err(AppError::CrossSite);
    }
    // Removed when dropped, from the moment it is made.
    let made = create(&state, Kind::Lengkap, Scratch).await;
    let scratch = match made {
        Ok(scratch) => scratch,
        Err(error) => return failed(&state, &user, error).await,
    };
    let path = scratch.0.clone();
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .context("nama file backup tidak diketahui")?;
    attachment(&state, &user, &path, name, Some(scratch)).await
}

async fn download_file(
    State(state): State<AppState>,
    user: CurrentUser,
    UrlPath(name): UrlPath<String>,
) -> Result<Response, AppError> {
    require_admin(&user)?;
    let data_dir = state.data_dir.clone();
    // Only a name in the list is opened, so none can lead elsewhere.
    let entry = tokio::task::spawn_blocking(move || super::list(&data_dir))
        .await
        .map_err(anyhow::Error::from)??
        .into_iter()
        .find(|entry| entry.name == name)
        .ok_or(AppError::NotFound)?;
    let path = state.data_dir.backups.join(&entry.name);
    attachment(&state, &user, &path, &entry.name, None).await
}
