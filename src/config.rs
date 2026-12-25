//! Data folder layout and the `config.toml` file inside it.

use std::fs::{self, DirBuilder};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};

pub const DEFAULT_PORT: u16 = 8080;

/// Paths inside the data folder.
#[derive(Debug, Clone)]
pub struct DataDir {
    pub root: PathBuf,
    pub db_path: PathBuf,
    pub uploads: PathBuf,
    pub backups: PathBuf,
    /// Work files; emptied when the server starts.
    pub tmp: PathBuf,
    /// The backup that is being restored; only there meanwhile.
    pub restore: PathBuf,
    pub config_file: PathBuf,
}

impl DataDir {
    pub fn new(root: PathBuf) -> DataDir {
        DataDir {
            db_path: root.join("data.db"),
            uploads: root.join("uploads"),
            backups: root.join("backups"),
            tmp: root.join("tmp"),
            restore: root.join("restore"),
            config_file: root.join("config.toml"),
            root,
        }
    }

    /// Creates the data folder and its subfolders.
    pub fn ensure(&self) -> anyhow::Result<()> {
        self.ensure_root()?;
        for dir in [&self.uploads, &self.backups, &self.tmp] {
            fs::create_dir_all(dir)
                .with_context(|| format!("gagal membuat folder {}", dir.display()))?;
        }
        Ok(())
    }

    /// Creates the data folder alone.
    pub(crate) fn ensure_root(&self) -> anyhow::Result<()> {
        // An existing one keeps the rights it has.
        if !self.root.is_dir()
            && let Err(error) = create_root(&self.root)
            // Another program may have made it just now.
            && !self.root.is_dir()
        {
            return Err(error)
                .with_context(|| format!("gagal membuat folder {}", self.root.display()));
        }
        Ok(())
    }

    /// Removes what an earlier run left in the temporary folder. Only for the
    /// program that holds the lock on the data folder.
    pub fn clear_tmp(&self) -> anyhow::Result<()> {
        match fs::remove_dir_all(&self.tmp) {
            Err(error) if error.kind() != ErrorKind::NotFound => {
                // Not worth refusing to start for.
                say_error!("failed to empty {}: {error}", self.tmp.display());
            }
            _ => {}
        }
        self.ensure()
    }
}

/// Creates the data folder, which must not exist. It holds tokens and personal
/// data, so on Unix only its owner may open it.
pub(crate) fn create_root(root: &Path) -> io::Result<()> {
    if let Some(parent) = root.parent() {
        fs::create_dir_all(parent)?;
    }
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(root)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub port: u16,
}

impl Default for Config {
    fn default() -> Self {
        Config { port: DEFAULT_PORT }
    }
}

/// Reads `config.toml`; the default one if it does not exist.
pub fn load(data_dir: &DataDir) -> anyhow::Result<Config> {
    let path = &data_dir.config_file;
    if !path.exists() {
        return Ok(Config::default());
    }
    let text =
        fs::read_to_string(path).with_context(|| format!("gagal membaca {}", path.display()))?;
    toml::from_str(&text).with_context(|| format!("isi {} tidak valid", path.display()))
}

/// Reads `config.toml`, writing the default one first if it does not exist.
pub fn load_or_create(data_dir: &DataDir) -> anyhow::Result<Config> {
    load_or_create_with(data_dir, Config::default())
}

/// [`load_or_create`] with another default.
pub fn load_or_create_with(data_dir: &DataDir, default: Config) -> anyhow::Result<Config> {
    let path = &data_dir.config_file;
    if path.exists() {
        return load(data_dir);
    }
    fs::write(path, toml::to_string(&default)?)
        .with_context(|| format!("gagal menulis {}", path.display()))?;
    Ok(default)
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// It holds tokens and personal data.
    #[test]
    fn a_new_data_folder_is_closed_to_other_accounts() {
        let tmp = tempfile::tempdir().unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let data_dir = DataDir::new(tmp.path().join("pondok/data"));
        data_dir.ensure().unwrap();
        assert_eq!(mode(&data_dir.root), 0o700);
        assert!(data_dir.uploads.is_dir());

        // Whoever opened it to others had a reason.
        fs::set_permissions(&data_dir.root, fs::Permissions::from_mode(0o750)).unwrap();
        data_dir.ensure().unwrap();
        assert_eq!(mode(&data_dir.root), 0o750);
    }
}
