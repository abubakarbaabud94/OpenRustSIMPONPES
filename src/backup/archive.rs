//! The files of a backup: the copy of the database, the zip around it and the
//! copies of the photos. Everything here but [`snapshot`] blocks, so call it
//! from `spawn_blocking`.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use anyhow::Context;
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::{Connection, SqlitePool};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

/// Photos in imports are not photos: they are uploads still being looked at.
const IMPORT_PREFIX: &str = "import-";
/// Deeper folders than this are a link that leads back into itself.
const MAX_DEPTH: usize = 8;
/// Entries from this size on need the large zip format. Kept below 4 GiB, as
/// compressing may make a file a little bigger.
const LARGE: u64 = 0xF000_0000;

/// A file that is removed when this is dropped, however the work on it ended.
pub(super) struct Scratch(pub PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        // Nothing to do if it was never made, or has been renamed.
        let _ = fs::remove_file(&self.0);
    }
}

/// Writes a consistent copy of the database to `target`, which must not exist,
/// checks it and returns its latest migration.
pub(super) async fn snapshot(pool: &SqlitePool, target: &Path) -> anyhow::Result<i64> {
    let path = target
        .to_str()
        .context("jalur folder data tidak didukung")?;
    sqlx::query("VACUUM INTO ?")
        .bind(path)
        .execute(pool)
        .await
        .context("gagal menyalin database")?;
    let options = SqliteConnectOptions::new().filename(target).read_only(true);
    let mut copy = SqliteConnection::connect_with(&options).await?;
    let problems: Vec<String> = sqlx::query_scalar("PRAGMA quick_check")
        .fetch_all(&mut copy)
        .await?;
    anyhow::ensure!(problems == ["ok"], "salinan database rusak: {problems:?}");
    let migration: Option<i64> =
        sqlx::query_scalar("SELECT MAX(version) FROM _sqlx_migrations WHERE success")
            .fetch_one(&mut copy)
            .await?;
    copy.close().await?;
    Ok(migration.unwrap_or(0))
}

/// Writes the zip of a backup to `target` and syncs it. With `uploads`, the
/// photos in there go in too.
pub(super) fn write_zip(
    target: &Path,
    database: &Path,
    manifest: &[u8],
    uploads: Option<&Path>,
) -> anyhow::Result<()> {
    let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    // Photos are compressed already.
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let mut zip = ZipWriter::new(File::create(target)?);
    add(&mut zip, "data.db", database, deflated)?;
    zip.start_file("manifest.json", deflated)?;
    io::Write::write_all(&mut zip, manifest)?;
    if let Some(uploads) = uploads {
        for relative in photos(uploads)? {
            let parts: Vec<_> = relative.iter().map(|part| part.to_string_lossy()).collect();
            let name = format!("uploads/{}", parts.join("/"));
            add(&mut zip, &name, &uploads.join(&relative), stored)?;
        }
    }
    zip.finish()?.sync_all()?;
    Ok(())
}

fn add(
    zip: &mut ZipWriter<File>,
    name: &str,
    source: &Path,
    options: SimpleFileOptions,
) -> anyhow::Result<()> {
    let mut file =
        File::open(source).with_context(|| format!("gagal membaca {}", source.display()))?;
    let large = file.metadata()?.len() >= LARGE;
    zip.start_file(name, options.large_file(large))?;
    io::copy(&mut file, zip)?;
    Ok(())
}

/// The photos below `uploads`, relative to it.
fn photos(uploads: &Path) -> anyhow::Result<Vec<PathBuf>> {
    fn walk(
        root: &Path,
        below: &Path,
        depth: usize,
        found: &mut Vec<PathBuf>,
    ) -> anyhow::Result<()> {
        let folder = root.join(below);
        let entries =
            fs::read_dir(&folder).with_context(|| format!("gagal membaca {}", folder.display()))?;
        for entry in entries {
            let name = entry?.file_name();
            let text = name.to_string_lossy();
            // `*.tmp` is a photo that is still being written.
            if text.starts_with(IMPORT_PREFIX) || text.ends_with(".tmp") {
                continue;
            }
            let relative = below.join(&name);
            // Follows links, so that a folder moved to another disk is included.
            let metadata = match fs::metadata(root.join(&relative)) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error.into()),
            };
            if metadata.is_file() {
                found.push(relative);
            } else if metadata.is_dir() && depth < MAX_DEPTH {
                walk(root, &relative, depth + 1, found)?;
            }
        }
        Ok(())
    }
    let mut found = Vec::new();
    walk(uploads, Path::new(""), 0, &mut found)?;
    found.sort();
    Ok(found)
}

/// Copies the photos that `folder/uploads` does not have yet. Nothing there is
/// removed. `folder` itself is never created, so that a drive that was pulled
/// out is not replaced by a folder on this disk.
pub(super) fn mirror(uploads: &Path, folder: &Path) -> anyhow::Result<()> {
    let target = folder.join("uploads");
    let mut changed = BTreeSet::new();
    make_dir(&target, &mut changed)?;
    for relative in photos(uploads)? {
        let source = uploads.join(&relative);
        let copy = target.join(&relative);
        // Photos never change, so only a copy that was cut short is made again.
        let size = fs::metadata(&source)?.len();
        if fs::metadata(&copy).is_ok_and(|metadata| metadata.len() >= size) {
            continue;
        }
        let mut below = target.clone();
        for part in relative.parent().into_iter().flatten() {
            below.push(part);
            make_dir(&below, &mut changed)?;
        }
        let mut name = copy.clone().into_os_string();
        name.push(".tmp");
        copy_file(&source, &copy, &Scratch(name.into()))
            .with_context(|| format!("gagal menyalin foto ke {}", copy.display()))?;
        changed.extend(copy.parent().map(Path::to_path_buf));
    }
    for folder in changed {
        sync_folder(&folder)?;
    }
    Ok(())
}

/// Creates one folder, whose parent must exist.
fn make_dir(path: &Path, changed: &mut BTreeSet<PathBuf>) -> anyhow::Result<()> {
    match fs::create_dir(path) {
        Ok(()) => {
            changed.extend(path.parent().map(Path::to_path_buf));
            Ok(())
        }
        Err(_) if path.is_dir() => Ok(()),
        Err(error) => Err(error).with_context(|| format!("gagal membuat {}", path.display())),
    }
}

/// Copies `source` to `target` by way of `temporary`, so that `target` is never
/// half written. The caller syncs the folder.
pub(super) fn copy_file(source: &Path, target: &Path, temporary: &Scratch) -> anyhow::Result<()> {
    let mut from = File::open(source)?;
    let mut to = File::create(&temporary.0)?;
    io::copy(&mut from, &mut to)?;
    to.sync_all()?;
    drop(to);
    fs::rename(&temporary.0, target)?;
    Ok(())
}

/// Makes the names in a folder survive a power cut. Windows has no such call.
pub(super) fn sync_folder(folder: &Path) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        let synced = File::open(folder).and_then(|folder| folder.sync_all());
        match synced {
            // Some filesystems of network drives cannot do this.
            Err(error)
                if !matches!(
                    error.kind(),
                    io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
                ) =>
            {
                Err(error).with_context(|| format!("gagal menyimpan {}", folder.display()))
            }
            _ => Ok(()),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = folder;
        Ok(())
    }
}
