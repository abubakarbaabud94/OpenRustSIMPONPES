//! The demo: the whole program with example data, to try it out. It works in a
//! data folder of its own, which the file `demo` marks; its database says so as
//! well. Neither the demo nor the real program starts on what is the other's.

pub(crate) mod limits;
mod photo;
pub mod reset;
pub mod routes;
pub mod seed;
pub mod sim;

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::Path;
use std::sync::Arc;

use anyhow::Context;
use axum::body::{Body, to_bytes};
use axum::extract::Request;
use axum::http::{HeaderMap, header};
use axum::middleware::Next;
use axum::response::Response;
use sqlx::{SqliteConnection, SqlitePool};
use tokio::sync::{Mutex, Notify, RwLock, RwLockReadGuard, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::backup::{SECOND_FOLDER_KEY, archive};
use crate::config::DataDir;
use crate::error::AppError;
use crate::finance::{clock, settings, transfers};
use crate::service::real_path;
use crate::{db, lock, setup};
use sim::SimTransport;

/// Not that of the real program, which may run beside it.
pub const DEFAULT_PORT: u16 = 8081;

pub struct Account {
    pub username: &'static str,
    pub role: &'static str,
}

/// Of every account.
pub const PASSWORD: &str = "demo12345";
pub const ACCOUNTS: [Account; 3] = [
    Account {
        username: "admin",
        role: "admin",
    },
    Account {
        username: "bendahara",
        role: "bendahara",
    },
    Account {
        username: "ustadz",
        role: "ustadz",
    },
];

/// On every page and in the console.
pub const NOTICE: &str = "MODE DEMO: data contoh, tidak ada pesan yang benar-benar dikirim.";
/// What a page says of a button that the demo does not have.
pub const UNAVAILABLE: &str = "Tidak tersedia di mode demo.";
/// On the answer of `/health`, only in the demo.
pub const HEALTH_HEADER: &str = "x-openrustsimponpes-demo";

/// The file in the data folder that makes it one of the demo. Only its being
/// there counts.
const MARKER: &str = "demo";
/// The setting that is `1` in every database of the demo.
const KEY: &str = "demo";
const NOT_DEMO: &str = "Folder ini bukan folder demo. Mode demo tidak menyentuh data asli.";
const IS_DEMO: &str =
    "Folder ini berisi data demo. Jalankan dengan --demo, atau pilih folder lain.";
const INSIDE_DEMO: &str = "Folder ini berada di dalam folder demo. Pilih folder lain.";
const UNCHECKED: &str = "Database di folder ini tidak bisa diperiksa, jadi mode demo tidak \
     membukanya. Tutup program lain yang memakainya lalu coba lagi, atau pilih folder lain.";

/// What only the demo has.
pub struct Demo {
    pub sim: Arc<SimTransport>,
    /// Held by a reset while it takes over the data, and shared by all who read
    /// or change it. The reset never queues for it, so whoever has a share may
    /// take another.
    using: RwLock<()>,
    /// Held by a reset from its beginning to its end.
    resetting: Mutex<()>,
    /// Told by a reset, again and again, while it waits for others.
    waiting: Notify,
    /// The places for requests with a file, see [`limits::guard`].
    uploads: Arc<Semaphore>,
    /// The place for a request about backups.
    backups: Arc<Semaphore>,
}

impl Default for Demo {
    fn default() -> Self {
        Self {
            sim: Arc::default(),
            using: RwLock::default(),
            resetting: Mutex::default(),
            waiting: Notify::new(),
            uploads: Arc::new(Semaphore::new(limits::MAX_UPLOADS)),
            backups: Arc::new(Semaphore::new(1)),
        }
    }
}

impl Demo {
    /// Keeps a reset from replacing the data while the result is held.
    pub async fn in_use(&self) -> RwLockReadGuard<'_, ()> {
        self.using.read().await
    }

    /// Does `work`, which may take long, and cancels `end` once a reset waits.
    /// `work` must look at `end` now and then.
    pub(crate) async fn unless_reset<T>(
        &self,
        end: &CancellationToken,
        work: impl Future<Output = T>,
    ) -> T {
        let mut work = std::pin::pin!(work);
        tokio::select! {
            done = &mut work => done,
            () = self.waiting.notified() => {
                end.cancel();
                work.await
            }
        }
    }
}

/// Refuses a folder of the other kind, before anything is written. The demo only
/// takes a folder that is marked, empty or missing: whatever else is in one may
/// belong to a real installation, also one that was only begun.
pub fn check_folder(root: &Path, demo: bool) -> anyhow::Result<()> {
    let own = is_marked(root).and_then(|marked| match demo {
        true => may_be_demo(root, marked),
        false => Ok(!marked),
    });
    let own = own.with_context(|| format!("folder {} tidak bisa dibuka", root.display()))?;
    anyhow::ensure!(own, if demo { NOT_DEMO } else { IS_DEMO });

    // An empty folder may still be one inside a data folder, such as `uploads`.
    let real = match real_path(root) {
        Ok(real) => real,
        Err(error) if demo => return Err(error),
        // The real program starts wherever it did before there was a demo.
        Err(_) => std::path::absolute(root)?,
    };
    let inside = real
        .ancestors()
        .skip(1)
        .any(|folder| is_data_folder(folder, !demo));
    anyhow::ensure!(!inside, if demo { NOT_DEMO } else { INSIDE_DEMO });
    Ok(())
}

/// Whether a folder is, or lies in, a data folder of the demo. `folder` must
/// have no links in it.
pub(crate) fn holds(folder: &Path) -> bool {
    folder
        .ancestors()
        .any(|folder| is_data_folder(folder, true))
}

/// Whether a folder is a data folder of the demo, or else of the real program.
/// One that cannot be looked at counts as real.
fn is_data_folder(folder: &Path, demo: bool) -> bool {
    // A file called `demo` alone may be anybody's.
    [lock::FILE, "data.db"]
        .iter()
        .any(|name| match fs::metadata(folder.join(name)) {
            Ok(file) => file.is_file(),
            Err(error) => !demo && error.kind() != ErrorKind::NotFound,
        })
        && is_marked(folder).unwrap_or(false) == demo
}

fn is_marked(root: &Path) -> std::io::Result<bool> {
    match fs::metadata(root.join(MARKER)) {
        Ok(marker) => Ok(marker.is_file()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Whether the demo may work in a folder. Not if something in it is a link,
/// which could lead into real data.
fn may_be_demo(root: &Path, marked: bool) -> std::io::Result<bool> {
    let entries = match fs::read_dir(root) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(true),
        entries => entries?,
    };
    for entry in entries {
        if !marked || entry?.file_type()?.is_symlink() {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Creates the folder of the demo and marks it, before anything else is in it,
/// so that a power cut never leaves one that looks like real data. Only after
/// [`check_folder`].
pub fn mark_folder(data_dir: &DataDir) -> anyhow::Result<()> {
    data_dir.ensure_root()?;
    if is_marked(&data_dir.root)? {
        return Ok(());
    }
    let path = data_dir.root.join(MARKER);
    let write = || {
        let mut file = File::create(&path)?;
        file.write_all(
            b"Folder ini berisi data demo OpenRustSIMPONPES. Jangan hapus berkas ini.\n",
        )?;
        file.sync_all()
    };
    write().with_context(|| format!("gagal menulis {}", path.display()))?;
    archive::sync_folder(&data_dir.root)
}

/// Refuses a database of the other kind, whatever the marker says: files may
/// have been copied or removed by hand. Changes nothing. One that cannot be read
/// may be real, so the demo refuses it; the real program leaves it to those who
/// open it next, and starts or fails as it did before there was a demo.
pub async fn check_database(data_dir: &DataDir, demo: bool) -> anyhow::Result<()> {
    let kind = kind_of(data_dir).await;
    if demo {
        anyhow::ensure!(kind.context(UNCHECKED)? != Kind::Real, NOT_DEMO);
    } else {
        anyhow::ensure!(
            !matches!(kind, Ok(Kind::Demo)),
            "Database di folder ini berasal dari mode demo. Pilih folder lain."
        );
    }
    Ok(())
}

#[derive(PartialEq)]
enum Kind {
    Demo,
    Real,
    /// Missing, or without a profile: a start that was not finished.
    New,
}

async fn kind_of(data_dir: &DataDir) -> anyhow::Result<Kind> {
    if !data_dir.db_path.try_exists()? {
        return Ok(Kind::New);
    }
    let pool = db::open_read_only(data_dir).await?;
    let kind = async {
        let mut conn = pool.acquire().await?;
        // Asked for, as a missing table must not look like one that cannot be
        // read.
        if has_table(&mut conn, "app_settings").await? && is_marked_in(&mut conn).await? {
            return Ok(Kind::Demo);
        }
        let in_use =
            has_table(&mut conn, "pondok_profile").await? && setup::is_done(&mut *conn).await?;
        Ok(if in_use { Kind::Real } else { Kind::New })
    }
    .await;
    pool.close().await;
    kind
}

async fn has_table(conn: &mut SqliteConnection, name: &str) -> anyhow::Result<bool> {
    let there = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?)",
    )
    .bind(name)
    .fetch_one(conn)
    .await?;
    Ok(there)
}

/// Whether a database is one of the demo.
pub(crate) async fn is_marked_in(conn: &mut SqliteConnection) -> anyhow::Result<bool> {
    Ok(settings::get_in(conn, KEY).await?.as_deref() == Some("1"))
}

/// As [`archive::sync_folder`].
type SyncFolder = fn(&Path) -> anyhow::Result<()>;

/// A folder below `tmp` that goes away again, with the paths of a data folder.
struct Work(DataDir);

impl Work {
    fn new(data_dir: &DataDir) -> Self {
        let name = format!("contoh-{:032x}", rand::random::<u128>());
        Self(DataDir::new(data_dir.tmp.join(name)))
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        match fs::remove_dir_all(&self.0.root) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                say_error!("failed to delete {}: {error}", self.0.root.display());
            }
            _ => {}
        }
    }
}

/// Puts the example data in a folder that has none, before the database is
/// opened. It is made elsewhere and gets its name last of all, so that a start
/// that was broken off is simply begun again. Only after [`check_database`], by
/// the program that holds the folder.
pub async fn prepare(data_dir: &DataDir) -> anyhow::Result<()> {
    if kind_of(data_dir).await.context(UNCHECKED)? != Kind::New {
        return Ok(());
    }
    say!("Menyiapkan data contoh. Ini hanya sekali, tunggu sebentar...");
    let work = Work::new(data_dir);
    seed::build(&work.0, clock::local_today(clock::Zone::Wib)).await?;
    let data_dir = data_dir.clone();
    tokio::task::spawn_blocking(move || {
        // What an unfinished start left. Its log would be taken for that of the
        // new database.
        for end in ["", "-wal", "-shm", "-journal"] {
            let mut path = data_dir.db_path.clone().into_os_string();
            path.push(end);
            match fs::remove_file(&path) {
                Err(error) if error.kind() != ErrorKind::NotFound => {
                    return Err(error).context("gagal menghapus database yang belum selesai");
                }
                _ => {}
            }
        }
        reset::remove_photos(&data_dir.uploads, |_| true);
        move_photos(&work.0.uploads, &data_dir.uploads, archive::sync_folder).1?;
        // Written without waiting for the disk so far.
        File::options()
            .write(true)
            .open(&work.0.db_path)?
            .sync_all()?;
        fs::rename(&work.0.db_path, &data_dir.db_path).context("gagal menyimpan data contoh")?;
        archive::sync_folder(&data_dir.root)
    })
    .await?
}

/// Moves the photos of the example to `uploads`, and with `sync_folder` makes
/// them survive a power cut, so that no database ever names a photo that is
/// not there. Returns the names of those that are to go there, also if that
/// fails halfway.
fn move_photos(
    from: &Path,
    uploads: &Path,
    sync_folder: SyncFolder,
) -> (HashSet<OsString>, anyhow::Result<()>) {
    let mut names = HashSet::new();
    let mut work = || {
        let (from, to) = (
            from.join(transfers::FOLDER),
            uploads.join(transfers::FOLDER),
        );
        fs::create_dir_all(&to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            names.insert(entry.file_name());
            // Windows only does this for a file that is open for writing.
            File::options().write(true).open(entry.path())?.sync_all()?;
            fs::rename(entry.path(), to.join(entry.file_name()))?;
        }
        sync_folder(&to)?;
        // The folder itself may be new.
        sync_folder(uploads)
    };
    let moved = work().context("gagal menyimpan foto contoh");
    (names, moved)
}

/// Fails for a real database, which may have come after [`check_database`], as
/// by a restore.
pub async fn check_open(pool: &SqlitePool) -> anyhow::Result<()> {
    let marked = is_marked_in(&mut *pool.acquire().await?).await?;
    anyhow::ensure!(marked, NOT_DEMO);
    // The page does not take one, but a backup may bring it along.
    sqlx::query("DELETE FROM app_settings WHERE key = ?")
        .bind(SECOND_FOLDER_KEY)
        .execute(pool)
        .await?;
    Ok(())
}

/// Puts [`NOTICE`] at the top of every whole page. Only HTML is read into
/// memory; parts of pages, downloads and files pass as they are.
pub async fn add_banner(request: Request, next: Next) -> Result<Response, AppError> {
    let (mut parts, body) = next.run(request).await.into_parts();
    if !is_html(&parts.headers) {
        return Ok(Response::from_parts(parts, body));
    }
    let page = to_bytes(body, usize::MAX)
        .await
        .map_err(anyhow::Error::from)?;
    const START: &[u8] = b"<body>";
    let Some(at) = page.windows(START.len()).position(|part| part == START) else {
        return Ok(Response::from_parts(parts, Body::from(page)));
    };
    let (before, after) = page.split_at(at + START.len());
    // Styled here, as the page shown during a restore loads no style sheet; and
    // printed, so that no receipt passes for a real one.
    let banner = format!(
        "\n<div role=\"note\" style=\"padding: 0.5rem 1rem; text-align: center; color: #1c1c1c; \
         background: #ffd54a; border: 2px solid #7a4b00\"><strong>{NOTICE}</strong> \
         <a href=\"/demo\">Tentang demo</a></div>"
    );
    // That of the page before; the server sets the new one.
    parts.headers.remove(header::CONTENT_LENGTH);
    let page = [before, banner.as_bytes(), after].concat();
    Ok(Response::from_parts(parts, Body::from(page)))
}

fn is_html(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .is_some_and(|kind| kind.as_bytes().starts_with(b"text/html"))
}
