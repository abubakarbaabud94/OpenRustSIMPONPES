//! What keeps the demo from harming the PC, which also runs the real program.
//! Everybody on the Wi-Fi can use the demo, so all it stores and all it holds in
//! memory has a bound. The real program has none of this.

use std::fs;
use std::future::poll_fn;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, Method, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use futures_core::Stream;
use sqlx::SqlitePool;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};
use tokio::time::timeout;

use super::routes::RESET_PATH;
use crate::app::AppState;
use crate::config::DataDir;
use crate::error::AppError;

const MB: u64 = 1024 * 1024;
/// What the data folder may hold before nothing more is stored: some 2 MB of
/// example data and 40 photos straight from a phone, each also in the backups.
const MAX_FOLDER: u64 = 300 * MB;
/// What a file or folder counts at least, as it takes room and time however
/// little is in it.
pub(crate) const MIN_FILE: u64 = 16 * 1024;
/// The most that a backup may unpack to.
pub(crate) const MAX_UNPACKED: u64 = 100 * MB;
/// The largest request with a file. A page may allow less.
const MAX_UPLOAD: usize = 25 * MB as usize;
/// The largest of all others: the longest message of the simulator, with every
/// byte written as three, is a fifth of it.
const MAX_FORM: usize = 256 * 1024;
/// How many requests with a file are served at once.
pub(super) const MAX_UPLOADS: usize = 4;
/// How long one more of them, or a second one about backups, waits for its turn.
const TURN_WAIT: Duration = Duration::from_secs(5);
/// How long a request may take to arrive.
const READ_WAIT: Duration = Duration::from_secs(60);
/// How many logins are kept when the folder is full.
const KEEP_LOGINS: i64 = 50;

const FULL: &str = "Demo sudah penuh, jadi tidak ada lagi yang bisa disimpan. Masuk sebagai admin, \
     tekan Tentang demo di garis kuning, lalu tekan Kembalikan data contoh.";
const BUSY: &str = "Demo sedang sibuk dengan file lain. Tunggu sebentar, lalu coba lagi.";
const TOO_LARGE: &str = "Di mode demo, file yang dikirim paling besar 25 MB.";
const FORM_TOO_LARGE: &str = "Isian ini terlalu panjang untuk mode demo.";
const TOO_SLOW: &str = "Kiriman tidak selesai dalam satu menit. Periksa sambungan, lalu coba lagi.";

/// Serves each request of the demo within its limits, and lets a reset wait for
/// it, and it for a reset that takes over the data. The reset itself has no
/// limits, so that it always works.
pub async fn guard(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Result<Response, AppError> {
    let path = request.uri().path().to_owned();
    if path == RESET_PATH {
        return Ok(next.run(request).await);
    }
    let demo = state.demo.clone().context("bukan mode demo")?;
    let sends = !matches!(*request.method(), Method::GET | Method::HEAD);
    let upload = sends && is_upload(request.headers());
    // Some of these make files although they only read.
    let backup = path.starts_with("/backup/");

    let Some(upload_turn) = turn(upload, &demo.uploads).await else {
        // Browsers show no answer that comes before all is sent.
        let _ = read(request.into_body(), 0, READ_WAIT).await;
        return Err(refused(BUSY));
    };
    // Read before anything else is taken, so that no reset waits for somebody
    // who never sends the rest.
    if sends {
        let (parts, body) = request.into_parts();
        let (most, too_large) = match upload {
            true => (MAX_UPLOAD, TOO_LARGE),
            false => (MAX_FORM, FORM_TOO_LARGE),
        };
        let body = match read(body, most, READ_WAIT).await {
            Ok(body) => body,
            Err(Unread::TooLarge) => return Err(refused(too_large)),
            Err(Unread::TooSlow) => return Err(refused(TOO_SLOW)),
            Err(Unread::Broken) => return Err(refused("Formulir tidak bisa dibaca.")),
        };
        request = Request::from_parts(parts, Body::from(body));
    }
    // One at a time, as each may add as much as there is. Those who click often
    // must neither add it many times nor keep a reset waiting.
    let Some(backup_turn) = turn(backup, &demo.backups).await else {
        return Err(refused(BUSY));
    };

    // Work of its own: a browser that gives up must not free its place while the
    // work it asked for goes on.
    let (sender, receiver) = oneshot::channel();
    let lifecycle = state.lifecycle.clone();
    lifecycle.spawn(async move {
        let _turns = (upload_turn, backup_turn);
        let _in_use = demo.in_use().await;
        let full = (sends || backup) && is_full(&state.data_dir).await;
        let answer = match path.as_str() {
            "/login" if full => match forget_logins(&state.pool).await {
                Ok(()) => next.run(request).await,
                Err(error) => AppError::from(error).into_response(),
            },
            "/logout" => next.run(request).await,
            _ if full => refused(FULL).into_response(),
            _ => next.run(request).await,
        };
        // Nobody may be left to hear it.
        let _ = sender.send(answer);
    });
    Ok(receiver.await.context("permintaan terhenti")?)
}

/// A place among those that `places` allows at once, if one is `needed`; `None`
/// if none gets free in time.
async fn turn(needed: bool, places: &Arc<Semaphore>) -> Option<Option<OwnedSemaphorePermit>> {
    if !needed {
        return Some(None);
    }
    let turn = timeout(TURN_WAIT, places.clone().acquire_owned()).await;
    // It is never closed.
    turn.ok()?.ok().map(Some)
}

fn refused(message: &str) -> AppError {
    AppError::BadRequest(message.to_owned())
}

fn is_upload(headers: &HeaderMap) -> bool {
    const KIND: &[u8] = b"multipart/form-data";
    headers.get(header::CONTENT_TYPE).is_some_and(|kind| {
        let start = kind.as_bytes().get(..KIND.len());
        start.is_some_and(|start| start.eq_ignore_ascii_case(KIND))
    })
}

#[derive(Debug, PartialEq)]
enum Unread {
    TooLarge,
    TooSlow,
    Broken,
}

/// The whole body, if it holds at most `most` bytes. Of a larger one the rest is
/// taken in but not kept.
async fn read(body: Body, most: usize, wait: Duration) -> Result<Bytes, Unread> {
    let mut body = body.into_data_stream();
    let reading = async {
        let (mut all, mut too_large) = (Vec::new(), false);
        while let Some(data) = poll_fn(|context| Pin::new(&mut body).poll_next(context)).await {
            let data = data.map_err(|_| Unread::Broken)?;
            too_large |= data.len() > most - all.len();
            if too_large {
                all = Vec::new();
            } else {
                all.extend_from_slice(&data);
            }
        }
        match too_large {
            true => Err(Unread::TooLarge),
            false => Ok(all.into()),
        }
    };
    timeout(wait, reading).await.unwrap_or(Err(Unread::TooSlow))
}

/// Whether the folder holds as much as it may.
pub(crate) async fn is_full(data_dir: &DataDir) -> bool {
    let root = data_dir.root.clone();
    let size = tokio::task::spawn_blocking(move || size(&root)).await;
    // If it cannot be told, nothing is added.
    size.map_or(true, |size| size >= MAX_FOLDER)
}

/// What is in a folder, links not followed. Files come and go meanwhile, so one
/// that cannot be looked at does not count.
fn size(root: &Path) -> u64 {
    let (mut total, mut folders) = (0, vec![root.to_path_buf()]);
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let Ok(file) = entry.metadata() else { continue };
            if file.is_dir() {
                folders.push(entry.path());
            }
            total += file.len().max(MIN_FILE);
        }
    }
    total
}

/// Makes room for one more login, which must stay possible for a reset. Those
/// before the last few are logged out.
async fn forget_logins(pool: &SqlitePool) -> anyhow::Result<()> {
    sqlx::query(
        "DELETE FROM sessions WHERE rowid <= \
         (SELECT rowid FROM sessions ORDER BY rowid DESC LIMIT 1 OFFSET ?)",
    )
    .bind(KEEP_LOGINS)
    .execute(pool)
    .await?;
    sqlx::query(
        "DELETE FROM login_attempts WHERE id <= \
         (SELECT id FROM login_attempts ORDER BY id DESC LIMIT 1 OFFSET ?)",
    )
    .bind(KEEP_LOGINS)
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use futures_util::{StreamExt, stream};

    use super::*;

    #[tokio::test]
    async fn a_request_is_counted_and_not_waited_for_without_end() {
        let long = Duration::from_secs(60);
        let pieces = || stream::iter(["123", "45"].map(Ok::<_, std::io::Error>));
        let body = || Body::from_stream(pieces());
        assert_eq!(read(body(), 5, long).await.unwrap(), "12345");
        assert_eq!(read(body(), 4, long).await, Err(Unread::TooLarge));
        assert_eq!(read(body(), 0, long).await, Err(Unread::TooLarge));
        assert_eq!(read(Body::empty(), 0, long).await.unwrap(), "");

        // However often it brings a little.
        let slow = stream::unfold((), async |()| {
            tokio::time::sleep(Duration::from_millis(10)).await;
            Some((Ok::<_, std::io::Error>("1"), ()))
        });
        let read = read(
            Body::from_stream(slow.boxed()),
            5,
            Duration::from_millis(50),
        );
        assert_eq!(read.await, Err(Unread::TooSlow));
    }

    #[test]
    fn small_files_and_folders_count_too() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir(tmp.path().join("a")).unwrap();
        fs::write(tmp.path().join("a/b"), "x").unwrap();
        fs::write(tmp.path().join("c"), vec![0; 20_000]).unwrap();
        // Folders have a size of their own on some systems.
        let folder = fs::metadata(tmp.path().join("a")).unwrap().len();
        let expected = folder.max(MIN_FILE) + MIN_FILE + 20_000;
        assert_eq!(size(tmp.path()), expected);
        assert_eq!(size(&tmp.path().join("tidak-ada")), 0);
    }
}
