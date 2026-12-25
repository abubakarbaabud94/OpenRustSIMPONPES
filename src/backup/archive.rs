//! The files of a backup: the copy of the database, the zip around it and the
//! copies of the photos. Everything here but [`snapshot`] blocks, so call it
//! from `spawn_blocking`.

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::Context;
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection};
use sqlx::{Connection, SqlitePool};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use super::{Kind, PREFIX};

/// Photos in imports are not photos: they are uploads still being looked at.
const IMPORT_PREFIX: &str = "import-";
/// Deeper folders than this are a link that leads back into itself.
const MAX_DEPTH: usize = 8;
/// Entries from this size on need the large zip format. Kept below 4 GiB, as
/// compressing may make a file a little bigger.
const LARGE: u64 = 0xF000_0000;
/// A temporary file older than this is no longer being written by anyone.
const LEFTOVER_AGE: Duration = Duration::from_secs(24 * 60 * 60);
/// What the temporary files are of, besides the kinds of backup.
pub(super) const PHOTO: &str = "foto";
pub(super) const MARKER: &str = "penanda";

/// Photos that could not be put in a backup, or back from one. They do not stop
/// it: the database is worth having without them.
#[derive(Debug, Default)]
pub(super) struct PhotoProblems {
    count: usize,
    first: String,
}

impl PhotoProblems {
    fn add(&mut self, path: &Path, error: impl std::fmt::Display) {
        if self.count == 0 {
            self.first = format!("{}: {error}", path.display());
        }
        self.count += 1;
        say_error!("failed to copy {}: {error}", path.display());
    }

    /// What to tell the admin, if anything.
    pub(super) fn message(&self) -> Option<String> {
        self.told("dibackup")
    }

    /// [`PhotoProblems::message`], saying what could not be done to them.
    pub(super) fn told(&self, what: &str) -> Option<String> {
        (self.count > 0).then(|| {
            format!(
                "{} foto tidak bisa {what}, misalnya {}",
                self.count, self.first
            )
        })
    }
}

/// A name no other process will write to: one that is still ending must not
/// share a file with the one that replaced it.
pub(super) fn temporary_name(what: &str) -> String {
    format!("{PREFIX}{what}-{:032x}.tmp", rand::random::<u128>())
}

/// Whether this is a name that [`temporary_name`] gives.
fn is_temporary(name: &str) -> bool {
    let parts = name
        .strip_prefix(PREFIX)
        .and_then(|rest| rest.strip_suffix(".tmp"))
        .and_then(|rest| rest.rsplit_once('-'));
    parts.is_some_and(|(what, random)| {
        let kinds = Kind::ALL.map(Kind::as_str);
        (kinds.contains(&what) || what == PHOTO || what == MARKER)
            && random.len() == 32
            && random
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// Removes what a power cut left in a folder. Younger files stay, as another
/// process may be writing them. Failures only leave the file.
pub(super) fn remove_leftovers(folder: &Path) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry.file_name().to_str().is_some_and(is_temporary) {
            continue;
        }
        let old = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .is_ok_and(|modified| {
                SystemTime::now()
                    .duration_since(modified)
                    .is_ok_and(|age| age > LEFTOVER_AGE)
            });
        if old && let Err(error) = fs::remove_file(entry.path()) {
            say_error!("failed to remove {}: {error}", entry.path().display());
        }
    }
}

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
    problems: &mut PhotoProblems,
) -> anyhow::Result<()> {
    let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    // Photos are compressed already.
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let mut zip = ZipWriter::new(File::create(target)?);
    add(&mut zip, "data.db", database, deflated)?;
    zip.start_file("manifest.json", deflated)?;
    io::Write::write_all(&mut zip, manifest)?;
    if let Some(uploads) = uploads {
        for relative in photos(uploads, problems) {
            let parts: Vec<_> = relative.iter().map(|part| part.to_string_lossy()).collect();
            let name = format!("uploads/{}", parts.join("/"));
            add_photo(&mut zip, &name, &uploads.join(&relative), stored, problems)?;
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

/// [`add`] for a photo. One that is gone by now is left out; one that cannot be
/// read is left out and told. Failing to write the zip is still an error.
fn add_photo(
    zip: &mut ZipWriter<File>,
    name: &str,
    source: &Path,
    options: SimpleFileOptions,
    problems: &mut PhotoProblems,
) -> anyhow::Result<()> {
    let opened = File::open(source).and_then(|file| Ok((file.metadata()?.len(), file)));
    let (size, mut file) = match opened {
        Ok(opened) => opened,
        Err(error) => {
            if !vanished(source) {
                problems.add(source, error);
            }
            return Ok(());
        }
    };
    zip.start_file(name, options.large_file(size >= LARGE))?;
    let mut buffer = vec![0; 64 * 1024];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(read) => zip.write_all(&buffer[..read])?,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => {
                // Half a photo is not kept.
                zip.abort_file()?;
                problems.add(source, error);
                return Ok(());
            }
        }
    }
}

/// Whether nothing is there any more. A link that leads nowhere is still there.
fn vanished(path: &Path) -> bool {
    fs::symlink_metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
}

/// The photos below `uploads`, relative to it. What cannot be looked at is
/// told and left out.
fn photos(uploads: &Path, problems: &mut PhotoProblems) -> Vec<PathBuf> {
    fn walk(
        root: &Path,
        below: &Path,
        depth: usize,
        found: &mut Vec<PathBuf>,
        problems: &mut PhotoProblems,
    ) {
        let folder = root.join(below);
        let entries = match fs::read_dir(&folder) {
            Ok(entries) => entries,
            Err(error) => {
                // `uploads` itself must be there; a folder in it may go.
                if depth == 0 || !vanished(&folder) {
                    problems.add(&folder, error);
                }
                return;
            }
        };
        for entry in entries {
            let name = match entry {
                Ok(entry) => entry.file_name(),
                Err(error) => {
                    problems.add(&folder, error);
                    continue;
                }
            };
            let text = name.to_string_lossy();
            // `*.tmp` is a photo that is still being written.
            if text.starts_with(IMPORT_PREFIX) || text.ends_with(".tmp") {
                continue;
            }
            let relative = below.join(&name);
            let path = root.join(&relative);
            // Follows links, so that a folder moved to another disk is included.
            match fs::metadata(&path) {
                Ok(metadata) if metadata.is_file() => found.push(relative),
                Ok(metadata) if metadata.is_dir() && depth < MAX_DEPTH => {
                    walk(root, &relative, depth + 1, found, problems);
                }
                Ok(_) => {}
                Err(error) => {
                    if !vanished(&path) {
                        problems.add(&path, error);
                    }
                }
            }
        }
    }
    let mut found = Vec::new();
    walk(uploads, Path::new(""), 0, &mut found, problems);
    found.sort();
    found
}

/// Copies the photos that `folder/uploads` does not have yet, and the logo if it
/// is another one now. Nothing there is removed. `folder` itself is never created, so that a drive that was pulled
/// out is not replaced by a folder on this disk.
pub(super) fn mirror(uploads: &Path, folder: &Path, problems: &mut PhotoProblems) {
    let found = photos(uploads, problems);
    copy_photos(uploads, &found, &folder.join("uploads"), problems);
}

fn copy_photos(uploads: &Path, found: &[PathBuf], target: &Path, problems: &mut PhotoProblems) {
    let mut changed = BTreeSet::new();
    if let Err(error) = make_dir(target, &mut changed) {
        problems.add(target, format!("{error:#}"));
        return;
    }
    let mut visited = BTreeSet::from([target.to_path_buf()]);
    for relative in found {
        let source = uploads.join(relative);
        let copy = target.join(relative);
        visited.extend(copy.parent().map(Path::to_path_buf));
        if let Err(error) = copy_photo(&source, &copy, relative, target, &mut changed)
            && !vanished(&source)
        {
            problems.add(&source, format!("{error:#}"));
        }
    }
    for folder in &visited {
        remove_leftovers(folder);
    }
    // The copies are there; only a power cut could still lose them.
    for folder in changed {
        if let Err(error) = sync_folder(&folder) {
            say_error!("{error:#}");
        }
    }
}

/// Puts the photos of `source` that `uploads` does not have yet there. Nothing
/// in `uploads` is replaced or removed. With `take` they are moved where that is
/// possible, which needs no room on the disk. Stops after `most` photos. Leaves
/// out every logo, also an older one that the backup still has: [`replace_logo`]
/// takes care of the one that counts.
pub(super) fn bring_back(
    source: &Path,
    uploads: &Path,
    take: bool,
    most: usize,
    problems: &mut PhotoProblems,
) {
    if !source.is_dir() {
        return;
    }
    let mut changed = BTreeSet::new();
    let missing = photos(source, problems)
        .into_iter()
        // Also a link that leads nowhere is left as it is.
        .filter(|relative| fs::symlink_metadata(uploads.join(relative)).is_err())
        .filter(|relative| !relative.to_str().is_some_and(is_logo))
        .take(most);
    for relative in missing {
        let from = source.join(&relative);
        let mut put = || {
            let folder = make_folders(uploads, &relative, &mut changed)?;
            let to = uploads.join(&relative);
            // Moving fails if `uploads` is on another disk.
            if !take || fs::rename(&from, &to).is_err() {
                let temporary = Scratch(folder.join(temporary_name(PHOTO)));
                write_synced(&from, &temporary.0)?;
                fs::rename(&temporary.0, &to)?;
            }
            changed.insert(folder);
            anyhow::Ok(())
        };
        if let Err(error) = put() {
            problems.add(&from, format!("{error:#}"));
        }
    }
    for folder in changed {
        if let Err(error) = sync_folder(&folder) {
            say_error!("{error:#}");
        }
    }
}

/// The logo that a profile names, relative to `uploads`. Only what can be one:
/// it is shown to everybody, and a restore replaces the file of that name, which
/// must not be a photo.
pub(crate) fn logo_name(path: &str) -> Option<&str> {
    path.strip_prefix("uploads/").filter(|name| is_logo(name))
}

/// Whether a name in `uploads` is that of the logo. Unlike a photo it has a fixed
/// name, so its content may change.
pub(crate) fn is_logo(name: &str) -> bool {
    name.strip_prefix("logo.").is_some_and(|extension| {
        !extension.is_empty() && extension.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

/// Puts the logo of `source` in `uploads`, in the place of the one there, which
/// may be that of another pondok. If `source` has none, that one stays. It is
/// copied, so that doing it again after a power cut gives the same.
pub(super) fn replace_logo(
    source: &Path,
    uploads: &Path,
    logo: &str,
    problems: &mut PhotoProblems,
) {
    let from = source.join(logo);
    if !from.is_file() {
        return;
    }
    let put = || {
        let temporary = Scratch(uploads.join(temporary_name(PHOTO)));
        write_synced(&from, &temporary.0)?;
        publish(&temporary.0, &uploads.join(logo), sync_folder)
    };
    if let Err(error) = put() {
        problems.add(&from, format!("{error:#}"));
    }
}

/// Removes every logo from `uploads` but the one with the name `keep`. One that
/// stays, for example because it is open, is shown nowhere and goes at the next
/// change.
pub(crate) fn remove_other_logos(uploads: &Path, keep: Option<&str>) {
    for entry in fs::read_dir(uploads).into_iter().flatten().flatten() {
        let name = entry.file_name();
        // On Windows both spellings of a name are the same file.
        let other = name.to_str().is_some_and(|name| {
            is_logo(name) && !keep.is_some_and(|keep| keep.eq_ignore_ascii_case(name))
        });
        if other && let Err(error) = fs::remove_file(entry.path()) {
            say_error!("failed to remove {}: {error}", entry.path().display());
        }
    }
}

/// Creates the folders in `root` that lead to `relative`; returns the last one.
pub(super) fn make_folders(
    root: &Path,
    relative: &Path,
    changed: &mut BTreeSet<PathBuf>,
) -> anyhow::Result<PathBuf> {
    let mut below = root.to_path_buf();
    for part in relative.parent().into_iter().flatten() {
        below.push(part);
        make_dir(&below, changed)?;
    }
    Ok(below)
}

fn copy_photo(
    source: &Path,
    copy: &Path,
    relative: &Path,
    target: &Path,
    changed: &mut BTreeSet<PathBuf>,
) -> anyhow::Result<()> {
    let have = if relative.to_str().is_some_and(is_logo) {
        // At most 1 MB, see the setup wizard.
        let content = fs::read(source)?;
        fs::read(copy).is_ok_and(|copy| copy == content)
    } else {
        // Photos never change, so only a copy that was cut short is made again.
        let size = fs::metadata(source)?.len();
        fs::metadata(copy).is_ok_and(|metadata| metadata.len() >= size)
    };
    if have {
        return Ok(());
    }
    let below = make_folders(target, relative, changed)?;
    let temporary = Scratch(below.join(temporary_name(PHOTO)));
    write_synced(source, &temporary.0)?;
    fs::rename(&temporary.0, copy)?;
    changed.insert(below);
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

/// Copies `source` to the new file `temporary` and syncs it.
pub(super) fn write_synced(source: &Path, temporary: &Path) -> anyhow::Result<()> {
    let mut from = File::open(source)?;
    let mut to = File::create(temporary)?;
    io::copy(&mut from, &mut to)?;
    to.sync_all()?;
    Ok(())
}

/// Gives a finished, synced file its name. From then on it counts: a folder
/// that cannot be synced is only logged.
pub(crate) fn publish(
    temporary: &Path,
    target: &Path,
    sync: impl FnOnce(&Path) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    fs::rename(temporary, target)?;
    if let Some(folder) = target.parent()
        && let Err(error) = sync(folder)
    {
        say_error!("{error:#}");
    }
    Ok(())
}

/// Makes the names in a folder survive a power cut. Windows has no such call.
pub(crate) fn sync_folder(folder: &Path) -> anyhow::Result<()> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_photo_that_vanished_is_no_problem() {
        let tmp = tempfile::tempdir().unwrap();
        let uploads = tmp.path().join("uploads");
        fs::create_dir(&uploads).unwrap();
        let gone = PathBuf::from("bukti/hilang.jpg");
        let mut problems = PhotoProblems::default();

        let target = tmp.path().join("cermin");
        copy_photos(
            &uploads,
            std::slice::from_ref(&gone),
            &target,
            &mut problems,
        );
        let mut zip = ZipWriter::new(File::create(tmp.path().join("a.zip")).unwrap());
        let options = SimpleFileOptions::default();
        add_photo(&mut zip, "x", &uploads.join(&gone), options, &mut problems).unwrap();

        assert_eq!(problems.message(), None);
        assert_eq!(zip.finish().unwrap().metadata().unwrap().len(), 22, "empty");
    }

    #[test]
    fn a_renamed_file_counts_even_if_the_folder_cannot_be_synced() {
        let tmp = tempfile::tempdir().unwrap();
        let temporary = tmp.path().join("a.tmp");
        let target = tmp.path().join("a.zip");
        fs::write(&temporary, "x").unwrap();

        publish(&temporary, &target, |_| anyhow::bail!("no sync")).unwrap();

        assert!(target.exists());
        assert!(!temporary.exists());
    }
}
