//! The service on Windows. The parts that only decide something are compiled
//! everywhere, so that they are tested everywhere.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::Path;

use time::OffsetDateTime;

use super::NAME;
use crate::db;

#[cfg(windows)]
pub mod scm;

/// `NT AUTHORITY\LocalService`, whose name differs between languages.
const LOCAL_SERVICE: &str = "*S-1-5-19";

/// What the service may do in a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rights {
    Read,
    Modify,
    /// Also given to each file by itself, for files that take no rights over
    /// from their folder.
    ModifyAll,
}

/// The arguments the service starts the program with.
pub fn launch_arguments(data_dir: &Path) -> Vec<OsString> {
    vec!["run-service".into(), "--data-dir".into(), data_dir.into()]
}

/// The whole command of the service, with [`launch_arguments`]. The paths are
/// always quoted: Windows would try `C:\Pondok.exe` for an unquoted
/// `C:\Pondok Kita\program.exe`.
pub fn command_line(exe: &str, data_dir: &str) -> String {
    format!(
        "{} run-service --data-dir {}",
        quoted(exe),
        quoted(data_dir)
    )
}

/// A path cannot hold a quote, but a backslash before the last quote would make
/// it part of the path.
fn quoted(path: &str) -> String {
    let end = if path.ends_with('\\') { "\\" } else { "" };
    format!("\"{path}{end}\"")
}

/// Arguments of `netsh` that delete all incoming rules for exactly this program.
/// A question of Windows that was answered with "Cancel" leaves one that blocks,
/// which counts more than one that allows.
pub fn firewall_cleanup_arguments(exe: &Path) -> Vec<OsString> {
    let mut arguments: Vec<OsString> = [
        "advfirewall",
        "firewall",
        "delete",
        "rule",
        "name=all",
        "dir=in",
    ]
    .map(OsString::from)
    .to_vec();
    arguments.push(program_filter(exe));
    arguments
}

fn program_filter(exe: &Path) -> OsString {
    let mut filter = OsString::from("program=");
    filter.push(exe);
    filter
}

/// Arguments of `netsh` that let the devices in the same network reach the program.
pub fn firewall_arguments(port: u16, exe: &Path) -> Vec<OsString> {
    let mut arguments = firewall_rule("add");
    arguments.extend(
        [
            "dir=in",
            "action=allow",
            "protocol=TCP",
            &format!("localport={port}"),
            "remoteip=localsubnet",
            "profile=any",
        ]
        .map(OsString::from),
    );
    arguments.push(program_filter(exe));
    arguments
}

/// Arguments of `netsh` for `verb` on our firewall rule.
pub fn firewall_rule(verb: &str) -> Vec<OsString> {
    let name = format!("name={NAME}");
    ["advfirewall", "firewall", verb, "rule", &name]
        .map(OsString::from)
        .to_vec()
}

/// Arguments of `icacls` that give the service rights in a folder and in what
/// will be made there.
pub fn grant_arguments(folder: &Path, rights: Rights) -> Vec<OsString> {
    let letters = match rights {
        Rights::Read => "RX",
        Rights::Modify | Rights::ModifyAll => "M",
    };
    let mut arguments: Vec<OsString> = vec![
        folder.into(),
        "/grant".into(),
        format!("{LOCAL_SERVICE}:(OI)(CI){letters}").into(),
    ];
    if rights == Rights::ModifyAll {
        arguments.push("/T".into());
    }
    arguments.push("/Q".into());
    arguments
}

/// The usual form of a canonical path, if it is on a disk of this PC. A network
/// drive is not: its letter belongs to the user, not to the service.
pub fn local_path(canonical: &str) -> Option<&str> {
    let path = canonical.strip_prefix(r"\\?\").unwrap_or(canonical);
    let mut start = path.chars();
    let on_disk = start
        .next()
        .is_some_and(|letter| letter.is_ascii_alphabetic())
        && start.as_str().starts_with(":\\");
    on_disk.then_some(path)
}

/// Whether a [`local_path`] is a whole disk.
pub fn is_drive_root(path: &str) -> bool {
    path.len() == r"C:\".len()
}

/// Whether a [`local_path`] is a whole folder that belongs to Windows or to all
/// programs or users, or lies inside Windows or the programs. `windows` is where
/// Windows is.
pub fn is_system_folder(path: &str, windows: &str) -> bool {
    let plain = |path: &str| path.trim_end_matches('\\').to_lowercase();
    let (path, windows) = (plain(path), plain(windows));
    let Some((disk, inside)) = path.split_once('\\') else {
        return windows.starts_with(&path);
    };
    let is_or_in = |folder: &str| {
        path.strip_prefix(folder)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('\\'))
    };
    // These names are the same in every language of Windows.
    matches!(inside, "programdata" | "users")
        || is_or_in(&windows)
        || is_or_in(&format!("{disk}\\program files"))
        || is_or_in(&format!("{disk}\\program files (x86)"))
}

/// Adds a line to a log of at most `max` bytes. When it is full, the older half
/// goes.
pub fn append_log(file: &Path, message: &str, max: usize) -> anyhow::Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut log = match fs::read(file) {
        Ok(log) => String::from_utf8_lossy(&log).into_owned(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.into()),
    };
    let mut line = format!("{} {message}", db::timestamp(OffsetDateTime::now_utc())?);
    line.truncate(line.floor_char_boundary(max / 2 - 1));
    line.push('\n');
    if log.len() + line.len() > max {
        let half = log.ceil_char_boundary(log.len().saturating_sub(max / 2));
        // From the start of a line.
        let start = log[half..]
            .find('\n')
            .map_or(log.len(), |end| half + end + 1);
        log.drain(..start);
    }
    log.push_str(&line);
    fs::write(file, log)?;
    Ok(())
}
