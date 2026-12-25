//! Installs the program as a service of the operating system, so that it runs
//! from the start of the PC without anybody logged in.

use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::Context;

use crate::config::{self, DataDir};
use crate::{demo, lock, server};

#[cfg(unix)]
pub mod linux;
pub mod windows;

#[cfg(unix)]
use linux as system;
#[cfg(windows)]
use windows::scm as system;

/// The name of the service, and of its firewall rule on Windows.
pub const NAME: &str = "openrustsimponpes";
/// How long a new service may take to answer.
const READY_WAIT: Duration = Duration::from_secs(30);
/// Names of folders that are emptied now and then, or are full of other files.
const PASSING_FOLDERS: [&str; 5] = ["tmp", "temp", "download", "downloads", "unduhan"];

/// Installs and starts the service. `port` is what was asked for on the command
/// line, which is refused: the service reads it from `config.toml`.
pub fn install(data_dir: &Path, port: Option<u16>) -> anyhow::Result<()> {
    anyhow::ensure!(
        port.is_none(),
        "Port layanan tidak diatur dengan --port. Ubah isi config.toml di folder data ({}), \
         lalu jalankan perintah ini lagi tanpa --port.",
        data_dir.display()
    );
    demo::check_folder(data_dir, false)?;
    let exe = std::env::current_exe().context("lokasi program tidak diketahui")?;
    system::install(&exe, data_dir)
}

/// Stops and removes the service. The data folder stays as it is.
pub fn uninstall() -> anyhow::Result<()> {
    system::uninstall()
}

/// Refuses a program in a temporary folder or among the downloads, where it may
/// be deleted. `temp` is the temporary folder of this user.
pub fn check_program_folder(exe: &Path, temp: &Path) -> anyhow::Result<()> {
    let text = exe.to_string_lossy();
    let mut folders = text.split(['/', '\\']);
    folders.next_back();
    let passing = folders.any(|folder| PASSING_FOLDERS.contains(&folder.to_lowercase().as_str()));
    anyhow::ensure!(
        !passing && !exe.starts_with(temp),
        "Program ada di folder sementara atau folder unduhan: {}\n\
         Pindahkan program ke folder tetap, lalu jalankan perintah ini lagi dari sana.",
        exe.display()
    );
    Ok(())
}

/// Refuses a program in the data folder. The service may change everything in
/// there, but the program is also run by the administrator.
pub fn check_outside_data(exe: &Path, data_dir: &Path) -> anyhow::Result<()> {
    anyhow::ensure!(
        !exe.starts_with(data_dir),
        "Program ada di dalam folder data: {}\n\
         Pindahkan program ke luar folder data, lalu jalankan perintah ini lagi dari sana.",
        exe.display()
    );
    Ok(())
}

/// Refuses a port that a program listens on.
pub fn check_port_free(port: u16) -> anyhow::Result<()> {
    match TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)) {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
            anyhow::bail!("Port {port} sedang dipakai. Tutup program yang sedang berjalan dulu.")
        }
        Err(error) => Err(error).with_context(|| format!("port {port} tidak bisa dipakai")),
    }
}

/// The port in `config.toml`, once it is known that the service can take it and
/// the data folder. Changes nothing.
fn check_ready_to_serve(data_dir: &DataDir) -> anyhow::Result<u16> {
    let port = config::load(data_dir)?.port;
    anyhow::ensure!(
        !lock::is_held(data_dir).context("Folder data tidak bisa diperiksa.")?,
        "Folder data sedang dipakai. Tutup program yang sedang berjalan dulu."
    );
    check_port_free(port)?;
    Ok(port)
}

/// `path` without links in it. The last folders of it need not exist yet.
pub(crate) fn real_path(path: &Path) -> anyhow::Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    let mut missing = Vec::new();
    let mut existing = absolute.as_path();
    loop {
        match existing.canonicalize() {
            Ok(real) => {
                return Ok(missing
                    .iter()
                    .rev()
                    .fold(real, |path, name| path.join(name)));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let (Some(parent), Some(name)) = (existing.parent(), existing.file_name()) else {
                    return Err(error).context(format!("folder {} tidak ada", absolute.display()));
                };
                missing.push(name);
                existing = parent;
            }
            Err(error) => {
                return Err(error)
                    .context(format!("folder {} tidak bisa dibuka", absolute.display()));
            }
        }
    }
}

/// What to take back if installing fails halfway.
#[derive(Default)]
pub struct Undo(Vec<Step>);

/// What was made, and how it is removed.
type Step = (&'static str, Box<dyn FnOnce() -> anyhow::Result<()>>);

impl Undo {
    pub fn add(
        &mut self,
        made: &'static str,
        remove: impl FnOnce() -> anyhow::Result<()> + 'static,
    ) {
        self.0.push((made, Box::new(remove)));
    }

    /// Removes the latest first. Returns `cause`, with what could not be removed.
    pub fn run(self, cause: anyhow::Error) -> anyhow::Error {
        let mut left = String::new();
        for (made, remove) in self.0.into_iter().rev() {
            if let Err(error) = remove() {
                left.push_str(&format!("\nBelum terhapus: {made} ({error:#})."));
            }
        }
        if left.is_empty() {
            cause.context("Pemasangan dibatalkan. Data tidak dihapus.")
        } else {
            cause.context(format!(
                "Pemasangan gagal dan belum bersih. Jalankan uninstall-service.{left}"
            ))
        }
    }
}

/// How a service that was just started is doing.
#[derive(Debug, PartialEq, Eq)]
pub enum Start {
    /// It answers.
    Ready,
    /// It runs, but does not answer yet.
    Slow,
    /// It ended by itself.
    Ended,
}

/// Waits until the program answers on `port`, at most `limit`. `running` tells
/// whether the service still runs.
pub fn wait_until_ready(
    port: u16,
    limit: Duration,
    mut running: impl FnMut() -> anyhow::Result<bool>,
) -> anyhow::Result<Start> {
    let deadline = Instant::now() + limit;
    loop {
        if !running()? {
            return Ok(Start::Ended);
        }
        if server::answers_health(port, false) {
            return Ok(Start::Ready);
        }
        if Instant::now() >= deadline {
            return Ok(Start::Slow);
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// Waits for the new service and tells how it went; `reason` says where to find
/// out why it failed. A service that ended is an error in the outer result, for
/// the caller to undo. One that is only slow is an error in the inner one: it
/// may be making a backup of a large database, which must not be cut off.
fn finish(
    data_dir: &DataDir,
    port: u16,
    reason: &str,
    running: impl FnMut() -> anyhow::Result<bool>,
) -> anyhow::Result<anyhow::Result<()>> {
    println!("Menunggu program siap...");
    match wait_until_ready(port, READY_WAIT, running)? {
        Start::Ready => {
            println!("Layanan terpasang. Program ikut menyala setiap PC dihidupkan.");
            let local_url = format!("http://127.0.0.1:{port}/");
            server::print_addresses(data_dir, port, &local_url);
            println!("Kalau pondok belum diatur, buka {local_url} dari browser di PC ini.");
            Ok(Ok(()))
        }
        Start::Slow => Ok(Err(anyhow::anyhow!(
            "Layanan terpasang dan berjalan, tetapi belum menjawab setelah {} detik. Mungkin \
             database besar sedang disiapkan. Coba buka http://127.0.0.1:{port}/ beberapa menit \
             lagi. Kalau tetap tidak bisa: {reason}",
            READY_WAIT.as_secs()
        ))),
        Start::Ended => {
            anyhow::bail!("Program berhenti sendiri setelah dimulai. {reason}")
        }
    }
}
