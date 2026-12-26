//! The backup page under `/backup`, for admins.

use std::path::Path;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use anyhow::Context as _;
use askama::Template;
use axum::body::{Body, Bytes};
use axum::extract::multipart::Multipart;
use axum::extract::{DefaultBodyLimit, Path as UrlPath, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use futures_core::Stream;
use serde::Deserialize;
use serde_json::json;
use sqlx::SqlitePool;
use time::{OffsetDateTime, PrimitiveDateTime};
use tokio::fs::File;
use tokio::io::AsyncWriteExt;
use tokio::sync::{OwnedMutexGuard, oneshot};
use tokio::time::timeout;
use tokio_util::io::ReaderStream;

use super::archive::Scratch;
use super::restore::{self, RestoreError, Staged};
use super::{Entry, FolderError, Kind, Status};
use crate::app::AppState;
use crate::auth::CurrentUser;
use crate::error::AppError;
use crate::finance::date_label;
use crate::{audit, csrf, demo};

const PAGE_PATH: &str = "/backup";
const RESTORE_PATH: &str = "/backup/pulihkan";
/// The largest backup that may be uploaded.
const MAX_UPLOAD: u64 = 20 * 1024 * 1024 * 1024;
/// An upload that brings nothing for this long is given up.
const UPLOAD_IDLE: Duration = Duration::from_secs(60);
/// What the admin types to confirm a restore.
const CONFIRM_WORD: &str = "PULIHKAN";
const FULL_BUSY: &str = "Backup lengkap sedang dibuat. Tunggu sampai selesai.";

pub fn router() -> Router<AppState> {
    Router::new()
        .route(PAGE_PATH, get(index))
        // Without its own handler HEAD would run the GET one, and make a file.
        .route(
            "/backup/lengkap",
            get(download_full).head(|| async { StatusCode::METHOD_NOT_ALLOWED }),
        )
        .route("/backup/file/{name}", get(download_file))
        .route("/backup/sekarang", post(make_now))
        .route("/backup/folder", post(save_folder))
        .route(
            RESTORE_PATH,
            get(restore_page)
                .post(upload)
                // Counted while it is written to the disk, see [`receive`].
                .layer(DefaultBodyLimit::disable()),
        )
        .route("/backup/pulihkan/{name}", post(restore_listed))
        .route("/backup/pulihkan/konfirmasi", post(confirm))
        .route("/backup/pulihkan/batal", post(discard))
        .route("/backup/pulihkan/tutup", post(dismiss))
}

/// What is wrong with the backups, for the home page and this one.
#[derive(Default)]
pub struct Health {
    /// The status, or part of it, could not be read.
    pub unreadable: bool,
    pub overdue_since: Option<String>,
    /// The backups dated in the future, in words.
    pub from_future: Option<String>,
    pub last_error: Option<String>,
    pub second_error: Option<String>,
    pub photo_error: Option<String>,
}

impl Health {
    /// Never fails: the pages that warn must still open.
    pub async fn read(pool: &SqlitePool) -> Health {
        Health::from_read(super::status(pool).await)
    }

    fn from_read(read: anyhow::Result<Status>) -> Health {
        match read {
            Ok(status) => Health::of(status),
            Err(error) => {
                say_error!("failed to read the backup status: {error:?}");
                Health {
                    unreadable: true,
                    ..Health::default()
                }
            }
        }
    }

    fn of(status: Status) -> Health {
        Health {
            unreadable: status.unreadable,
            overdue_since: status
                .overdue_since
                .map(|date| date_label(&date.to_string())),
            from_future: files_label(&status.from_future),
            last_error: status.last_error,
            second_error: status.second_error,
            photo_error: status.photo_error,
        }
    }

    pub fn has_warnings(&self) -> bool {
        self.unreadable
            || self.overdue_since.is_some()
            || self.from_future.is_some()
            || self.last_error.is_some()
            || self.second_error.is_some()
            || self.photo_error.is_some()
    }
}

/// What the latest restore did, for the home page and this one.
pub struct RestoreNotice {
    /// When the restored backup was made.
    pub restored: Option<String>,
    pub problems: Vec<String>,
}

impl RestoreNotice {
    /// Never fails, like [`Health::read`].
    pub async fn read(state: &AppState) -> RestoreNotice {
        let notice = restore::Notice::read(&state.pool, &state.data_dir).await;
        RestoreNotice {
            restored: notice.restored.map(time_label),
            problems: notice.problems,
        }
    }

    pub fn any(&self) -> bool {
        self.restored.is_some() || !self.problems.is_empty()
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
    restore: RestoreNotice,
    /// A backup waits to be confirmed.
    staged: bool,
    last_ok: Option<String>,
    /// The data comes from a backup.
    restored: bool,
    /// The second folder, as saved or as just typed.
    folder: &'a str,
    /// `None` if the backups could not be listed.
    files: Option<Vec<Line>>,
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

/// The first of these files, and how many more there are.
fn files_label(names: &[String]) -> Option<String> {
    let (first, others) = names.split_first()?;
    Some(match others.len() {
        0 => first.clone(),
        more => format!("{first} dan {more} file lain yang bertanggal setelah hari ini"),
    })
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

/// What a page says about the request that led to it.
#[derive(Default)]
struct Said<'a> {
    /// A folder that was refused, shown again in its field.
    typed: Option<&'a str>,
    error: Option<&'a str>,
    notice: Option<&'a str>,
    /// The backup just asked for has failed and `error` says so: the status
    /// must not tell the same failure again.
    just_failed: bool,
}

/// The page, with what of the status and the list can be read.
async fn page(state: &AppState, user: &CurrentUser, said: Said<'_>) -> Result<Response, AppError> {
    let status = super::status(&state.pool).await;
    let (last_ok, restored, saved) = status
        .as_ref()
        .map(|status| {
            (
                status.last_ok,
                status.restored,
                status.second_folder.clone(),
            )
        })
        .unwrap_or_default();
    let mut backup = Health::from_read(status);
    if said.just_failed {
        backup.last_error = None;
    }
    let data_dir = state.data_dir.clone();
    let listed = tokio::task::spawn_blocking(move || super::list(&data_dir))
        .await
        .map_err(anyhow::Error::from)?;
    let files = match listed {
        Ok(entries) => Some(entries.into_iter().map(line).collect()),
        Err(error) => {
            say_error!("failed to list the backups: {error:?}");
            None
        }
    };
    let saved = saved.unwrap_or_default();
    let html = Page {
        user: Some(user),
        backup,
        restore: RestoreNotice::read(state).await,
        staged: restore::staged(&state.data_dir)
            .await
            .is_ok_and(|staged| staged.is_some()),
        last_ok: last_ok.map(time_label),
        restored,
        folder: said.typed.unwrap_or(&saved),
        files,
        error: said.error,
        notice: said.notice,
    }
    .render()
    .map_err(anyhow::Error::from)?;
    Ok(Html(html).into_response())
}

fn line(entry: Entry) -> Line {
    Line {
        name: entry.name,
        made: time_label(entry.created),
        kind: kind_label(entry.kind),
        size: size_label(entry.bytes),
        automatic: entry.kind != Kind::Lengkap,
    }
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
    let said = Said {
        notice,
        ..Said::default()
    };
    page(&state, &user, said).await
}

/// Makes a backup as work of its own, which goes on if the browser gives up.
/// If nobody waits for the result any more, it is dropped.
async fn in_background<T: Send + 'static>(
    state: &AppState,
    make: impl Future<Output = anyhow::Result<T>> + Send + 'static,
) -> anyhow::Result<T> {
    let (sender, receiver) = oneshot::channel();
    state.lifecycle.spawn(async move {
        // Refused when the request is gone; what was made is dropped with it.
        let _ = sender.send(make.await);
    });
    receiver.await.context("pembuatan backup terhenti")?
}

async fn failed(
    state: &AppState,
    user: &CurrentUser,
    error: anyhow::Error,
    just_failed: bool,
) -> Result<Response, AppError> {
    say_error!("failed to make a backup: {error:?}");
    let message = format!("Backup gagal dibuat: {error:#}");
    let said = Said {
        error: Some(&message),
        just_failed,
        ..Said::default()
    };
    page(state, user, said).await
}

async fn make_now(State(state): State<AppState>, user: CurrentUser) -> Result<Response, AppError> {
    require_admin(&user)?;
    let (pool, data_dir) = (state.pool.clone(), state.data_dir.clone());
    let make = async move {
        let now = OffsetDateTime::now_utc();
        super::create(&pool, &data_dir, Kind::Harian, now)
            .await
            .map(drop)
    };
    match in_background(&state, make).await {
        Ok(()) => Ok(Redirect::to("/backup?dibuat=1").into_response()),
        Err(error) => failed(&state, &user, error, true).await,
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
    if state.demo.is_some() {
        let said = Said {
            error: Some(demo::UNAVAILABLE),
            ..Said::default()
        };
        return page(&state, &user, said).await;
    }
    let error = match super::set_second_folder(&state.pool, user.id, &form.folder).await {
        Ok(()) => return Ok(Redirect::to("/backup?folder=1").into_response()),
        Err(error) => error,
    };
    if let FolderError::Internal(cause) = &error {
        say_error!("failed to save the second backup folder: {cause:?}");
    }
    let message = error.to_string();
    let said = Said {
        typed: Some(&form.folder),
        error: Some(&message),
        ..Said::default()
    };
    page(&state, &user, said).await
}

/// The bytes of a file, and what is to be removed once they are sent or the
/// download is given up.
struct Download {
    // Before `scratch`: Windows cannot remove a file that is still open.
    bytes: ReaderStream<File>,
    _full: Option<Full>,
}

/// What a full backup holds until it is sent: its file, and the one place for
/// making such a file, so that they do not fill the disk together.
struct Full {
    scratch: Scratch,
    _slot: OwnedMutexGuard<()>,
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
    full: Option<Full>,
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
        _full: full,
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
    let Ok(slot) = state.full_backup.clone().try_lock_owned() else {
        let said = Said {
            error: Some(FULL_BUSY),
            ..Said::default()
        };
        return page(&state, &user, said).await;
    };
    let (pool, data_dir) = (state.pool.clone(), state.data_dir.clone());
    // Removed, and the slot freed, when this is dropped.
    let make = async move {
        let scratch = super::create_full(&pool, &data_dir, OffsetDateTime::now_utc()).await?;
        Ok(Full {
            scratch,
            _slot: slot,
        })
    };
    let full = match in_background(&state, make).await {
        Ok(full) => full,
        Err(error) => return failed(&state, &user, error, false).await,
    };
    let path = full.scratch.0.clone();
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .context("nama file backup tidak diketahui")?;
    attachment(&state, &user, &path, name, Some(full)).await
}

/// The backup of that name. Only one in the list is opened, so that no name can
/// lead elsewhere.
async fn listed(state: &AppState, name: &str) -> Result<Entry, AppError> {
    let data_dir = state.data_dir.clone();
    tokio::task::spawn_blocking(move || super::list(&data_dir))
        .await
        .map_err(anyhow::Error::from)??
        .into_iter()
        .find(|entry| entry.name == name)
        .ok_or(AppError::NotFound)
}

async fn download_file(
    State(state): State<AppState>,
    user: CurrentUser,
    UrlPath(name): UrlPath<String>,
) -> Result<Response, AppError> {
    require_admin(&user)?;
    let entry = listed(&state, &name).await?;
    let path = state.data_dir.backups.join(&entry.name);
    attachment(&state, &user, &path, &entry.name, None).await
}

#[derive(Template)]
#[template(path = "backup/pulihkan.html")]
struct RestorePage<'a> {
    user: Option<&'a CurrentUser>,
    staged: &'a Staged,
    /// In the time zone of the backup.
    created: String,
    error: Option<&'a str>,
}

/// Shown while the server restarts.
#[derive(Template)]
#[template(path = "backup/tunggu.html")]
struct WaitPage;

fn wait_page() -> Result<Response, AppError> {
    let html = WaitPage.render().map_err(anyhow::Error::from)?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Html(html)).into_response())
}

/// The staged backup and the form to confirm it; the list if there is none.
async fn staged_page(
    state: &AppState,
    user: &CurrentUser,
    error: Option<&str>,
) -> Result<Response, AppError> {
    if restore::is_confirmed(&state.data_dir) {
        return wait_page();
    }
    let Some(staged) = restore::staged(&state.data_dir).await? else {
        return match error {
            Some(_) => refused(state, user, &RestoreError::Gone).await,
            None => Ok(Redirect::to(PAGE_PATH).into_response()),
        };
    };
    let created = staged
        .created()
        .map(|at| time_label(super::local_time(at, staged.zone())))
        .unwrap_or_default();
    let html = RestorePage {
        user: Some(user),
        staged: &staged,
        created,
        error,
    }
    .render()
    .map_err(anyhow::Error::from)?;
    Ok(Html(html).into_response())
}

async fn restore_page(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Response, AppError> {
    require_admin(&user)?;
    staged_page(&state, &user, None).await
}

/// The backup page, saying why a backup was not accepted.
async fn refused(
    state: &AppState,
    user: &CurrentUser,
    error: &RestoreError,
) -> Result<Response, AppError> {
    if let RestoreError::Internal(cause) | RestoreError::StillConfirmed(cause) = error {
        say_error!("failed to restore a backup: {cause:?}");
    }
    let message = error.to_string();
    let said = Said {
        error: Some(&message),
        ..Said::default()
    };
    page(state, user, said).await
}

/// Work of a restore that goes on if the browser gives up, so that it never
/// stops halfway.
async fn carry_out<T: Send + 'static>(
    state: &AppState,
    work: impl Future<Output = Result<T, RestoreError>> + Send + 'static,
) -> Result<T, RestoreError> {
    in_background(state, async move { Ok(work.await) }).await?
}

/// Stages a backup file and shows what is in it. `upload` is removed after.
async fn stage(
    state: &AppState,
    user: &CurrentUser,
    path: &Path,
    name: String,
    upload: Option<Scratch>,
) -> Result<Response, AppError> {
    let (data_dir, path) = (state.data_dir.clone(), path.to_path_buf());
    let (demo, stop) = (state.demo.is_some(), state.lifecycle.stopping().clone());
    let work = async move {
        let _upload = upload;
        restore::stage_named(&data_dir, path, name, demo, stop).await
    };
    match carry_out(state, work).await {
        Ok(_) => Ok(Redirect::to(RESTORE_PATH).into_response()),
        Err(error) => refused(state, user, &error).await,
    }
}

async fn restore_listed(
    State(state): State<AppState>,
    user: CurrentUser,
    UrlPath(name): UrlPath<String>,
) -> Result<Response, AppError> {
    require_admin(&user)?;
    let entry = listed(&state, &name).await?;
    let path = state.data_dir.backups.join(&entry.name);
    stage(&state, &user, &path, entry.name, None).await
}

async fn upload(
    State(state): State<AppState>,
    user: CurrentUser,
    multipart: Multipart,
) -> Result<Response, AppError> {
    require_admin(&user)?;
    let name = format!("unggahan-{:032x}.zip", rand::random::<u128>());
    // Removed when this is dropped, also if the browser goes away meanwhile.
    let scratch = Scratch(state.data_dir.tmp.join(name));
    let received = receive(multipart, &scratch.0, MAX_UPLOAD, UPLOAD_IDLE).await;
    let message = match received {
        Ok(name) => {
            let path = scratch.0.clone();
            return stage(&state, &user, &path, name, Some(scratch)).await;
        }
        Err(UploadError::NoFile) => "Pilih file backup dulu.",
        Err(UploadError::TooLarge) => "File terlalu besar. Ukuran backup maksimal 20 GB.",
        Err(UploadError::Broken) => {
            "Unggahan terputus. Periksa sambungan, lalu unggah lagi. Lebih aman dari browser di \
             PC server."
        }
        Err(UploadError::Write(error)) => {
            return refused(&state, &user, &error.into()).await;
        }
    };
    let said = Said {
        error: Some(message),
        ..Said::default()
    };
    page(&state, &user, said).await
}

#[derive(Debug)]
enum UploadError {
    NoFile,
    TooLarge,
    /// It ended too early, or brought nothing for too long.
    Broken,
    Write(std::io::Error),
}

/// Writes the uploaded file to `path`, a piece at a time, and returns the name
/// it had.
async fn receive(
    mut multipart: Multipart,
    path: &Path,
    limit: u64,
    idle: Duration,
) -> Result<String, UploadError> {
    let mut left = limit;
    loop {
        let field = timeout(idle, multipart.next_field()).await;
        let Ok(Ok(field)) = field else {
            return Err(UploadError::Broken);
        };
        let mut field = field.ok_or(UploadError::NoFile)?;
        let wanted = field.name() == Some("file");
        let name: String = field
            .file_name()
            .unwrap_or_default()
            .chars()
            .take(200)
            .collect();
        let mut file = match wanted {
            true => Some(File::create(path).await.map_err(UploadError::Write)?),
            false => None,
        };
        let mut empty = true;
        loop {
            let chunk = timeout(idle, field.chunk()).await;
            let Ok(Ok(chunk)) = chunk else {
                return Err(UploadError::Broken);
            };
            let Some(chunk) = chunk else { break };
            empty &= chunk.is_empty();
            left = left
                .checked_sub(chunk.len() as u64)
                .ok_or(UploadError::TooLarge)?;
            if let Some(file) = &mut file {
                file.write_all(&chunk).await.map_err(UploadError::Write)?;
            }
        }
        if let Some(mut file) = file {
            file.flush().await.map_err(UploadError::Write)?;
            // Browsers send an empty, nameless part when no file is chosen.
            return if empty && name.is_empty() {
                Err(UploadError::NoFile)
            } else {
                Ok(name)
            };
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ConfirmForm {
    /// Which staging the page showed.
    id: String,
    kata: String,
}

async fn confirm(
    State(state): State<AppState>,
    user: CurrentUser,
    Form(form): Form<ConfirmForm>,
) -> Result<Response, AppError> {
    require_admin(&user)?;
    if form.kata.trim() != CONFIRM_WORD {
        let message = "Belum dipulihkan. Ketik PULIHKAN dengan huruf besar semua.";
        return staged_page(&state, &user, Some(message)).await;
    }
    let (data_dir, lifecycle) = (state.data_dir.clone(), state.lifecycle.clone());
    let username = user.username.clone();
    let work = async move {
        restore::confirm_as(&data_dir, &form.id, &username).await?;
        // Not left to the request, which may be gone by now.
        lifecycle.request_restart();
        Ok(())
    };
    match carry_out(&state, work).await {
        Ok(()) => wait_page(),
        Err(error) => refused(&state, &user, &error).await,
    }
}

async fn discard(State(state): State<AppState>, user: CurrentUser) -> Result<Response, AppError> {
    require_admin(&user)?;
    let data_dir = state.data_dir.clone();
    match carry_out(&state, async move { restore::discard(&data_dir).await }).await {
        Ok(()) => Ok(Redirect::to(PAGE_PATH).into_response()),
        Err(error) => refused(&state, &user, &error).await,
    }
}

async fn dismiss(State(state): State<AppState>, user: CurrentUser) -> Result<Response, AppError> {
    require_admin(&user)?;
    restore::dismiss(&state.pool, &state.data_dir).await?;
    Ok(Redirect::to("/").into_response())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use axum::extract::{FromRequest, Request};
    use futures_util::StreamExt;

    use super::*;

    const START: &[u8] =
        b"--b\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.zip\"\r\n\r\n12345";

    async fn upload_of(body: Body) -> Multipart {
        let request = Request::post("/")
            .header(header::CONTENT_TYPE, "multipart/form-data; boundary=b")
            .body(body)
            .unwrap();
        Multipart::from_request(request, &()).await.unwrap()
    }

    #[tokio::test]
    async fn an_upload_is_counted_and_not_waited_for_without_end() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.zip");
        let long = Duration::from_secs(60);
        let whole = [START, b"\r\n--b--\r\n"].concat();

        let upload = upload_of(Body::from(whole.clone())).await;
        let name = receive(upload, &path, 5, long).await.unwrap();
        assert_eq!(name, "a.zip");
        assert_eq!(fs::read(&path).unwrap(), b"12345");

        let upload = upload_of(Body::from(whole)).await;
        let result = receive(upload, &path, 4, long).await;
        assert!(matches!(result, Err(UploadError::TooLarge)), "{result:?}");

        let first = futures_util::stream::iter([Ok::<_, std::io::Error>(START)]);
        let silent = Body::from_stream(first.chain(futures_util::stream::pending()));
        let upload = upload_of(silent).await;
        let result = receive(upload, &path, 5, Duration::from_millis(50)).await;
        assert!(matches!(result, Err(UploadError::Broken)), "{result:?}");
    }

    /// The smaller limits of the demo are in `demo::limits`.
    #[test]
    fn the_real_program_keeps_its_limit() {
        assert_eq!(MAX_UPLOAD, 20 << 30);
        assert_eq!(UPLOAD_IDLE, Duration::from_secs(60));
    }
}
