//! The service on Linux: a systemd unit that runs the program as the user who
//! installed it.

use std::fs::{self, File, Metadata};
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::Context;

use super::{NAME, Undo, check_program_folder, check_ready_to_serve, finish, real_path};
use crate::config::{self, DataDir};

const REASON: &str = "Lihat penyebabnya dengan: sudo journalctl -u openrustsimponpes -n 30";
const NEEDS_USER: &str = "Jalankan dengan sudo dari akun biasa, bukan langsung dari akun root. Layanan berjalan \
     memakai akun itu.";

/// The user that the service runs as.
struct Account {
    name: String,
    uid: u32,
    gid: u32,
}

pub(super) fn install(exe: &Path, data_dir: &Path) -> anyhow::Result<()> {
    require_root()?;
    require_systemd()?;
    let systemd = Systemd::of_this_pc();
    systemd.require_missing()?;
    let account = account(&std::env::var("SUDO_USER").unwrap_or_default())?;
    let exe = real_path(exe)?;
    check_program_folder(&exe, &std::env::temp_dir())?;
    let data_dir = DataDir::new(real_path(data_dir)?);
    let unit = unit(&exe, &data_dir.root, &account.name)?;
    let port = config::load(&data_dir)?.port;
    // The service does not run as root, and only root may take these.
    anyhow::ensure!(
        port >= 1024,
        "Port {port} tidak bisa dipakai layanan. Isi port 1024 atau lebih di {}, misalnya 8080.",
        data_dir.config_file.display()
    );
    check_ready_to_serve(&data_dir)?;
    prepare_data_folder(&data_dir.root, &account)?;

    let undo = systemd.add(&unit)?;
    match finish(&data_dir, port, REASON, || systemd.is_running()) {
        Ok(told) => told,
        Err(error) => Err(undo.run(error)),
    }
}

pub(super) fn uninstall() -> anyhow::Result<()> {
    require_root()?;
    require_systemd()?;
    println!("Menghentikan layanan...");
    Systemd::of_this_pc().remove()?;
    println!("Layanan sudah dihapus. Isi folder data tidak diubah.");
    Ok(())
}

/// The unit file. Refuses paths and users that it cannot hold.
pub fn unit(exe: &Path, data_dir: &Path, user: &str) -> anyhow::Result<String> {
    anyhow::ensure!(!user.is_empty() && user != "root", NEEDS_USER);
    let plain = |c: char| c.is_alphanumeric() || "_-.@$".contains(c);
    anyhow::ensure!(
        !user.starts_with('-') && user.chars().all(plain),
        "Nama akun {user:?} tidak bisa dipakai untuk layanan."
    );
    // Refused by systemd itself, also when escaped.
    anyhow::ensure!(
        !exe.to_string_lossy().contains(['"', '\'', '\\']),
        "Lokasi program tidak boleh berisi tanda kutip atau garis miring terbalik: {}\n\
         Pindahkan program ke folder lain dulu.",
        exe.display()
    );
    let exe = quoted(exe)?;
    // Variables are replaced in the arguments, but not in the program.
    let data_dir = quoted(data_dir)?.replace('$', "$$");
    Ok(format!(
        "[Unit]
Description=OpenRustSIMPONPES
After=network-online.target

[Service]
Type=exec
User={user}
ExecStart={exe} --data-dir {data_dir} --no-browser serve
Restart=on-failure
RestartSec=5
TimeoutStopSec=60
NoNewPrivileges=yes

[Install]
WantedBy=multi-user.target
"
    ))
}

/// A path as one word of a command in a unit file.
fn quoted(path: &Path) -> anyhow::Result<String> {
    let text = path
        .to_str()
        .filter(|text| path.is_absolute() && !text.contains(char::is_control))
        .with_context(|| format!("Jalur {path:?} tidak bisa dipakai untuk layanan."))?;
    let escaped = text
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    Ok(format!("\"{escaped}\""))
}

fn require_root() -> anyhow::Result<()> {
    anyhow::ensure!(
        id("-u", None)? == 0,
        "Perintah ini butuh hak administrator. Jalankan dengan sudo."
    );
    Ok(())
}

fn require_systemd() -> anyhow::Result<()> {
    anyhow::ensure!(
        Path::new("/run/systemd/system").is_dir(),
        "PC ini tidak memakai systemd, jadi layanan tidak bisa diatur dengan perintah ini."
    );
    Ok(())
}

fn account(name: &str) -> anyhow::Result<Account> {
    anyhow::ensure!(!name.is_empty() && name != "root", NEEDS_USER);
    let account = Account {
        name: name.to_owned(),
        uid: id("-u", Some(name))?,
        gid: id("-g", Some(name))?,
    };
    anyhow::ensure!(account.uid != 0, NEEDS_USER);
    Ok(account)
}

/// A number of a user, or of the one who runs this program.
fn id(which: &str, user: Option<&str>) -> anyhow::Result<u32> {
    let mut command = Command::new("id");
    command.arg(which);
    if let Some(user) = user {
        command.arg("--").arg(user);
    }
    run(&mut command)?
        .trim()
        .parse()
        .context("jawaban perintah id tidak dikenal")
}

/// Runs a command that asks nothing, and returns what it wrote.
fn run(command: &mut Command) -> anyhow::Result<String> {
    let name = format!("{command:?}");
    let output = command
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("Perintah {name} tidak bisa dijalankan"))?;
    anyhow::ensure!(
        output.status.success(),
        "Perintah {name} gagal: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Makes the data folder for the account, or checks that all of an existing one
/// is of that account. Owners of existing files are never changed.
fn prepare_data_folder(folder: &Path, account: &Account) -> anyhow::Result<()> {
    match fs::metadata(folder) {
        Ok(found) => check_owner(folder, &found, account),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            let make = || {
                if let Some(parent) = folder.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::create_dir(folder)?;
                std::os::unix::fs::lchown(folder, Some(account.uid), Some(account.gid))
            };
            make().with_context(|| format!("gagal membuat folder {}", folder.display()))
        }
        Err(error) => {
            Err(error).with_context(|| format!("folder {} tidak bisa dibuka", folder.display()))
        }
    }
}

fn check_owner(path: &Path, found: &Metadata, account: &Account) -> anyhow::Result<()> {
    anyhow::ensure!(
        found.uid() == account.uid,
        "{} bukan milik akun {user}, jadi layanan tidak bisa memakainya. Jalankan dengan sudo \
         dari akun pemiliknya, atau kalau folder data ini memang untuk {user}, ubah pemilik \
         seluruh isinya dulu dengan chown.",
        path.display(),
        user = account.name
    );
    // Not into linked folders, which may lead back here.
    if !fs::symlink_metadata(path)?.is_dir() {
        return Ok(());
    }
    let entries =
        fs::read_dir(path).with_context(|| format!("gagal membaca {}", path.display()))?;
    for entry in entries {
        let path = entry?.path();
        // Of what a link leads to, or of the link if that is nothing.
        let found = fs::metadata(&path).or_else(|_| fs::symlink_metadata(&path))?;
        check_owner(&path, &found, account)?;
    }
    Ok(())
}

/// Where the unit goes and what controls it; other ones in tests.
#[derive(Clone)]
struct Systemd {
    unit: PathBuf,
    systemctl: PathBuf,
}

impl Systemd {
    fn of_this_pc() -> Systemd {
        Systemd {
            unit: format!("/etc/systemd/system/{NAME}.service").into(),
            systemctl: "systemctl".into(),
        }
    }

    fn control(&self, arguments: &[&str]) -> anyhow::Result<()> {
        run(Command::new(&self.systemctl).args(arguments)).map(drop)
    }

    fn is_installed(&self) -> anyhow::Result<bool> {
        match fs::symlink_metadata(&self.unit) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => {
                Err(error).with_context(|| format!("{} tidak bisa diperiksa", self.unit.display()))
            }
        }
    }

    fn require_missing(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.is_installed()?,
            "Layanan sudah terpasang. Jalankan uninstall-service dulu, lalu pasang lagi."
        );
        Ok(())
    }

    /// Writes the unit and starts it. Returns how to undo that; if it fails, it
    /// is undone already.
    fn add(&self, unit: &str) -> anyhow::Result<Undo> {
        // Fails if there is one, so that only our own is ever undone.
        let mut file = File::create_new(&self.unit)
            .with_context(|| format!("gagal membuat {}", self.unit.display()))?;
        let mut undo = Undo::default();
        let systemd = self.clone();
        undo.add("layanan", move || systemd.remove());
        let mut start = || {
            file.write_all(unit.as_bytes())?;
            // Whatever the umask of root is.
            file.set_permissions(fs::Permissions::from_mode(0o644))?;
            file.sync_all()?;
            self.control(&["daemon-reload"])?;
            self.control(&["enable", "--now", NAME])
        };
        match start() {
            Ok(()) => Ok(undo),
            Err(error) => Err(undo.run(error.context(format!("Layanan gagal dimulai. {REASON}")))),
        }
    }

    /// Stops the service, which waits until it has ended, and removes it.
    fn remove(&self) -> anyhow::Result<()> {
        anyhow::ensure!(self.is_installed()?, "Layanan belum terpasang.");
        // The unit stays if this fails, as it is needed to try again.
        self.control(&["disable", "--now", NAME])?;
        fs::remove_file(&self.unit)
            .with_context(|| format!("gagal menghapus {}", self.unit.display()))?;
        self.control(&["daemon-reload"])?;
        // Only forgets an earlier failure, and fails if there was none.
        let _ = self.control(&["reset-failed", NAME]);
        Ok(())
    }

    /// Not while it waits to be started again after a failure.
    fn is_running(&self) -> anyhow::Result<bool> {
        let status = Command::new(&self.systemctl)
            .args(["is-active", "--quiet", NAME])
            .stdin(Stdio::null())
            .status()
            .context("systemctl tidak bisa dijalankan")?;
        Ok(status.success())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in for systemd: a folder for the unit, and a script that notes
    /// how it was called and fails when its first argument is `failing`.
    fn stand_in(folder: &Path, failing: &str) -> Systemd {
        let systemctl = folder.join("systemctl");
        let script = format!(
            "#!/bin/sh\necho \"$@\" >> '{}'\n[ \"$1\" != '{failing}' ] || {{ echo rusak >&2; exit 1; }}\n",
            folder.join("calls").display()
        );
        fs::write(&systemctl, script).unwrap();
        fs::set_permissions(&systemctl, fs::Permissions::from_mode(0o755)).unwrap();
        Systemd {
            unit: folder.join("x.service"),
            systemctl,
        }
    }

    fn calls(folder: &Path) -> Vec<String> {
        let calls = fs::read_to_string(folder.join("calls")).unwrap_or_default();
        calls.lines().map(str::to_owned).collect()
    }

    fn me(folder: &Path) -> Account {
        let found = fs::metadata(folder).unwrap();
        Account {
            name: "saya".into(),
            uid: found.uid(),
            gid: found.gid(),
        }
    }

    #[test]
    fn a_service_is_added_and_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let systemd = stand_in(tmp.path(), "none");
        systemd.require_missing().unwrap();
        systemd.add("isi").unwrap();
        assert_eq!(fs::read_to_string(&systemd.unit).unwrap(), "isi");
        let mode = fs::metadata(&systemd.unit).unwrap().mode() & 0o777;
        assert_eq!(mode, 0o644);
        assert_eq!(
            calls(tmp.path()),
            ["daemon-reload", "enable --now openrustsimponpes"]
        );
        let error = systemd.require_missing().unwrap_err().to_string();
        assert!(error.contains("uninstall-service"), "{error}");

        fs::remove_file(tmp.path().join("calls")).unwrap();
        systemd.remove().unwrap();
        assert!(!systemd.unit.exists());
        assert_eq!(
            calls(tmp.path()),
            [
                "disable --now openrustsimponpes",
                "daemon-reload",
                "reset-failed openrustsimponpes"
            ]
        );
        let error = systemd.remove().unwrap_err().to_string();
        assert_eq!(error, "Layanan belum terpasang.");
    }

    #[test]
    fn a_failed_start_is_undone_and_explained() {
        for failing in ["enable", "daemon-reload"] {
            let tmp = tempfile::tempdir().unwrap();
            let systemd = stand_in(tmp.path(), failing);
            let Err(error) = systemd.add("isi") else {
                panic!("it cannot start");
            };
            assert!(!systemd.unit.exists());
            let error = format!("{error:#}");
            assert!(error.contains("rusak"), "{error}");
            assert!(error.contains("journalctl"), "{error}");
            assert!(calls(tmp.path()).contains(&"disable --now openrustsimponpes".to_owned()));
        }
    }

    #[test]
    fn the_unit_of_someone_else_is_not_undone() {
        let tmp = tempfile::tempdir().unwrap();
        let systemd = stand_in(tmp.path(), "none");
        fs::write(&systemd.unit, "lain").unwrap();
        assert!(systemd.add("isi").is_err());
        assert_eq!(fs::read_to_string(&systemd.unit).unwrap(), "lain");
        assert!(calls(tmp.path()).is_empty());
    }

    #[test]
    fn a_service_that_does_not_stop_stays_installed() {
        let tmp = tempfile::tempdir().unwrap();
        let systemd = stand_in(tmp.path(), "disable");
        fs::write(&systemd.unit, "isi").unwrap();
        assert!(systemd.remove().is_err());
        assert!(systemd.unit.exists());
    }

    #[test]
    fn data_of_another_account_is_refused_and_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let mut account = me(tmp.path());
        let folder = tmp.path().join("baru").join("data");
        prepare_data_folder(&folder, &account).unwrap();
        assert!(folder.is_dir());
        fs::create_dir(folder.join("uploads")).unwrap();
        fs::write(folder.join("uploads/foto"), "x").unwrap();
        // A link back must not go round for ever.
        std::os::unix::fs::symlink(&folder, folder.join("uploads/balik")).unwrap();
        prepare_data_folder(&folder, &account).unwrap();

        let owner = account.uid;
        account.uid += 1;
        let error = prepare_data_folder(&folder, &account).unwrap_err();
        assert!(error.to_string().contains("bukan milik akun saya"));
        let photo = folder.join("uploads/foto");
        assert!(check_owner(&photo, &fs::metadata(&photo).unwrap(), &account).is_err());
        assert_eq!(fs::metadata(photo).unwrap().uid(), owner);
    }

    #[test]
    fn one_file_of_another_account_is_enough_to_refuse() {
        let tmp = tempfile::tempdir().unwrap();
        let account = me(tmp.path());
        let file = tmp.path().join("data.db");
        fs::write(&file, "x").unwrap();
        if std::os::unix::fs::chown(&file, Some(account.uid + 1), None).is_err() {
            eprintln!("skipped, only root can give a file away");
            return;
        }
        let error = prepare_data_folder(tmp.path(), &account).unwrap_err();
        assert!(error.to_string().contains("data.db"), "{error}");
    }
}
