//! Data folder layout and the `config.toml` file inside it.

use std::fs;
use std::path::PathBuf;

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
        for dir in [&self.root, &self.uploads, &self.backups, &self.tmp] {
            fs::create_dir_all(dir)
                .with_context(|| format!("gagal membuat folder {}", dir.display()))?;
        }
        Ok(())
    }

    /// Removes what an earlier run left in the temporary folder. Only for the
    /// program that holds the lock on the data folder.
    pub fn clear_tmp(&self) -> anyhow::Result<()> {
        match fs::remove_dir_all(&self.tmp) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                // Not worth refusing to start for.
                eprintln!("failed to empty {}: {error}", self.tmp.display());
            }
            _ => {}
        }
        self.ensure()
    }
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
    let path = &data_dir.config_file;
    if path.exists() {
        return load(data_dir);
    }
    let config = Config::default();
    fs::write(path, toml::to_string(&config)?)
        .with_context(|| format!("gagal menulis {}", path.display()))?;
    Ok(config)
}
