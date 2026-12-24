mod common;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::TestApp;
use openrustsimponpes::service::windows::{self, Rights};
use openrustsimponpes::service::{self, Start, Undo};
use openrustsimponpes::{backup, config};

fn text(arguments: &[OsString]) -> Vec<&str> {
    arguments.iter().map(|a| a.to_str().unwrap()).collect()
}

#[cfg(unix)]
mod linux_unit {
    use super::*;
    use openrustsimponpes::service::linux;

    #[test]
    fn unit_has_the_expected_lines() {
        let unit = linux::unit(
            Path::new("/opt/simponpes/openrustsimponpes"),
            Path::new("/opt/simponpes/data"),
            "pondok",
        )
        .unwrap();
        for line in [
            "[Unit]",
            "After=network-online.target",
            "[Service]",
            "User=pondok",
            "ExecStart=\"/opt/simponpes/openrustsimponpes\" --data-dir \"/opt/simponpes/data\" \
             --no-browser serve",
            "Restart=on-failure",
            "RestartSec=5",
            "TimeoutStopSec=60",
            "NoNewPrivileges=yes",
            "[Install]",
            "WantedBy=multi-user.target",
        ] {
            assert!(unit.lines().any(|l| l == line), "{line} is not in:\n{unit}");
        }
    }

    #[test]
    fn unit_escapes_paths() {
        let unit = linux::unit(
            Path::new("/srv/pondok kita/50%/a$b/program"),
            Path::new("/srv/pondok kita/50%/\"data\"\\$HOME"),
            "pondok",
        )
        .unwrap();
        // systemd replaces variables in the arguments, not in the program.
        let expected = r#"ExecStart="/srv/pondok kita/50%%/a$b/program" --data-dir "/srv/pondok kita/50%%/\"data\"\\$$HOME" --no-browser serve"#;
        assert!(unit.lines().any(|line| line == expected), "{unit}");
    }

    #[test]
    fn paths_that_a_unit_cannot_hold_are_refused() {
        let good = Path::new("/opt/program");
        for bad in ["data", "/srv/a\nExecStartPre=/bin/x", "/srv/a\tb"] {
            assert!(linux::unit(good, Path::new(bad), "pondok").is_err());
            assert!(linux::unit(Path::new(bad), good, "pondok").is_err());
        }
    }

    /// systemd does not start such a program, however it is written.
    #[test]
    fn a_program_path_with_quotes_is_refused() {
        let data = Path::new("/srv/Qur'an/data");
        assert!(linux::unit(Path::new("/srv/program"), data, "pondok").is_ok());
        for bad in ["/srv/Qur'an/program", "/srv/a\"b/program", "/srv/a\\b"] {
            let error = linux::unit(Path::new(bad), data, "pondok").unwrap_err();
            assert!(error.to_string().contains("tanda kutip"), "{error}");
        }
    }

    #[test]
    fn root_and_missing_user_are_refused() {
        let path = Path::new("/opt/program");
        for user in ["", "root"] {
            let error = linux::unit(path, path, user).unwrap_err().to_string();
            assert!(error.contains("sudo"), "{error}");
        }
        for user in ["a b", "a\nb", "%i", "-x"] {
            assert!(linux::unit(path, path, user).is_err(), "{user:?}");
        }
    }

    /// Runs the program as an ordinary user, so that it can never install.
    fn as_ordinary_user(arguments: &[&str]) -> Option<(Option<i32>, String)> {
        use std::os::unix::fs::MetadataExt;
        use std::os::unix::process::CommandExt;
        const NOBODY: u32 = 65534;

        let tmp = tempfile::tempdir().unwrap();
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_openrustsimponpes"));
        command.args(arguments).current_dir("/");
        command.arg("--data-dir").arg(tmp.path().join("data"));
        // The new folder belongs to whoever runs the test.
        if fs::metadata(tmp.path()).unwrap().uid() == 0 {
            command.uid(NOBODY).gid(NOBODY);
        }
        match command.output() {
            Ok(output) => {
                assert!(!tmp.path().join("data").exists());
                let error = String::from_utf8(output.stderr).unwrap();
                Some((output.status.code(), error))
            }
            Err(error) => {
                eprintln!("skipped, the program cannot run as another user: {error}");
                None
            }
        }
    }

    #[test]
    fn without_root_the_command_explains() {
        for command in ["install-service", "uninstall-service"] {
            let Some((code, error)) = as_ordinary_user(&[command]) else {
                return;
            };
            assert_eq!(code, Some(1), "{error}");
            assert!(error.contains("Jalankan dengan sudo"), "{error}");
        }
    }

    #[test]
    fn port_option_is_refused() {
        let Some((code, error)) = as_ordinary_user(&["install-service", "--port", "9000"]) else {
            return;
        };
        assert_eq!(code, Some(1), "{error}");
        assert!(error.contains("config.toml"), "{error}");
    }
}

#[test]
fn firewall_rule_is_local_subnet_only() {
    let arguments = windows::firewall_arguments(8080);
    let arguments = text(&arguments);
    assert_eq!(
        arguments[..5],
        [
            "advfirewall",
            "firewall",
            "add",
            "rule",
            "name=openrustsimponpes"
        ]
    );
    for wanted in [
        "dir=in",
        "action=allow",
        "protocol=TCP",
        "localport=8080",
        "remoteip=localsubnet",
    ] {
        assert!(arguments.contains(&wanted), "{wanted}");
    }
}

#[test]
fn grant_covers_data_and_program_folder() {
    let program = Path::new(r"C:\Pondok Kita");
    let data = Path::new(r"C:\Pondok Kita\data");
    // The SID of LocalService: its name differs between languages of Windows.
    assert_eq!(
        text(&windows::grant_arguments(data, Rights::ModifyAll)),
        [
            r"C:\Pondok Kita\data",
            "/grant",
            "*S-1-5-19:(OI)(CI)M",
            "/T",
            "/Q"
        ]
    );
    assert_eq!(
        text(&windows::grant_arguments(program, Rights::Read)),
        [r"C:\Pondok Kita", "/grant", "*S-1-5-19:(OI)(CI)RX", "/Q"]
    );
    assert_eq!(
        text(&windows::grant_arguments(Path::new(r"E:\"), Rights::Modify)),
        [r"E:\", "/grant", "*S-1-5-19:(OI)(CI)M", "/Q"]
    );
}

#[test]
fn service_command_line_is_quoted() {
    let arguments = windows::launch_arguments(Path::new(r"C:\Pondok Kita\data"));
    assert_eq!(
        text(&arguments),
        ["run-service", "--data-dir", r"C:\Pondok Kita\data"]
    );
    assert_eq!(
        windows::command_line(r"C:\Pondok Kita\program.exe", r"C:\Pondok Kita\data"),
        r#""C:\Pondok Kita\program.exe" run-service --data-dir "C:\Pondok Kita\data""#
    );
    // Quoted without spaces too, and a last backslash does not eat the quote.
    assert_eq!(
        windows::command_line(r"C:\p.exe", r"D:\"),
        r#""C:\p.exe" run-service --data-dir "D:\\""#
    );
}

#[test]
fn only_paths_on_a_disk_of_this_pc_are_local() {
    for (canonical, local) in [
        (r"\\?\C:\Pondok\data", Some(r"C:\Pondok\data")),
        (r"D:\", Some(r"D:\")),
        (r"\\?\UNC\server\bagian", None),
        (r"\\server\bagian", None),
        (r"\\?\Volume{12}\data", None),
        ("data", None),
        ("C:data", None),
    ] {
        assert_eq!(windows::local_path(canonical), local, "{canonical}");
    }
    assert!(windows::is_drive_root(r"C:\"));
    assert!(!windows::is_drive_root(r"C:\data"));
}

#[test]
fn temp_and_download_folders_are_refused() {
    let temp = Path::new("/var/folders/x1");
    for refused in [
        "/tmp/program",
        "/var/tmp/a/program",
        "/home/a/Downloads/program",
        "/home/a/Unduhan/simponpes/program",
        "/var/folders/x1/program",
        r"C:\Users\a\Downloads\simponpes\program.exe",
        r"C:\Users\a\AppData\Local\Temp\Temp1_x.zip\program.exe",
        r"C:\Users\a\DOWNLOADS\program.exe",
    ] {
        let error = service::check_program_folder(Path::new(refused), temp);
        let error = error.expect_err(refused).to_string();
        assert!(error.contains("Pindahkan"), "{error}");
    }
    for accepted in [
        "/opt/simponpes/program",
        "/home/a/tmpfiles/downloads",
        r"C:\Simponpes\program.exe",
        r"D:\a\_temp\program.exe",
    ] {
        service::check_program_folder(Path::new(accepted), temp).expect(accepted);
    }
}

#[test]
fn a_port_in_use_is_refused() {
    let taken = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
    let port = taken.local_addr().unwrap().port();
    let error = service::check_port_free(port).unwrap_err().to_string();
    assert!(
        error.contains("Tutup program yang sedang berjalan dulu"),
        "{error}"
    );
}

#[test]
fn undo_runs_backwards_and_tells_what_is_left() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let done = Rc::new(RefCell::new(Vec::new()));
    let mut undo = Undo::default();
    let log = done.clone();
    undo.add("layanan", move || {
        log.borrow_mut().push("layanan");
        Ok(())
    });
    let log = done.clone();
    undo.add("aturan firewall", move || {
        log.borrow_mut().push("aturan firewall");
        anyhow::bail!("ditolak")
    });
    let error = undo.run(anyhow::anyhow!("Layanan tidak bisa dimulai."));
    assert_eq!(*done.borrow(), ["aturan firewall", "layanan"]);
    let error = format!("{error:#}");
    assert!(error.contains("Layanan tidak bisa dimulai."), "{error}");
    assert!(error.contains("aturan firewall"), "{error}");
    assert!(error.contains("ditolak"), "{error}");
}

/// Answers one request after another with `ok`, as `/health` does.
fn healthy_server() -> u16 {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let _ = stream.read(&mut [0; 1024]);
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nok");
        }
    });
    port
}

#[test]
fn start_is_awaited() {
    let limit = Duration::from_secs(10);
    let port = healthy_server();
    let ready = service::wait_until_ready(port, limit, || Ok(true)).unwrap();
    assert_eq!(ready, Start::Ready);

    // A service that ended is told at once, whoever answers on the port.
    let start = Instant::now();
    let ended = service::wait_until_ready(port, limit, || Ok(false)).unwrap();
    assert_eq!(ended, Start::Ended);
    assert!(start.elapsed() < limit);

    let silent = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = silent.local_addr().unwrap().port();
    drop(silent);
    let limit = Duration::from_millis(300);
    let slow = service::wait_until_ready(port, limit, || Ok(true)).unwrap();
    assert_eq!(slow, Start::Slow);
}

#[test]
fn service_log_stays_small() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("log").join("layanan.log");
    for number in 0..100 {
        windows::append_log(&file, &format!("galat nomor {number}"), 1000).unwrap();
        assert!(fs::metadata(&file).unwrap().len() <= 1000);
    }
    let log = fs::read_to_string(&file).unwrap();
    assert!(log.ends_with("galat nomor 99\n"), "{log}");
    assert!(log.contains("galat nomor 98\n"), "{log}");
    assert!(log.lines().all(|line| line.contains("Z galat nomor")));

    // Cut between characters, not inside one.
    windows::append_log(&file, &"é".repeat(2000), 1000).unwrap();
    assert!(fs::metadata(&file).unwrap().len() <= 1000);
    fs::read_to_string(&file).unwrap();
}

fn content(folder: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let files = fs::read_dir(folder).unwrap().map(|e| e.unwrap().path());
    files
        .filter(|path| path.is_file())
        // The index of the log is made anew by whoever opens the database.
        .filter(|path| !path.to_str().unwrap().ends_with("-shm"))
        .map(|path| (path.clone(), fs::read(path).unwrap()))
        .collect()
}

#[tokio::test]
async fn second_folder_is_read_without_changing_the_database() {
    let app = TestApp::new().await;
    let data_dir = &app.state.data_dir;
    let read = async || backup::configured_second_folder(data_dir).await;
    assert_eq!(read().await.unwrap(), None);

    sqlx::query("INSERT INTO app_settings(key, value) VALUES ('backup_second_folder', '/mnt/x')")
        .execute(&app.state.pool)
        .await
        .unwrap();
    // The setting is still only in the log, as after a power cut.
    let before = content(&data_dir.root);
    let copy = tempfile::tempdir().unwrap();
    for (path, bytes) in &before {
        fs::write(copy.path().join(path.file_name().unwrap()), bytes).unwrap();
    }
    let copied = config::DataDir::new(copy.path().to_path_buf());
    let before = content(copy.path());
    assert!(before[&copy.path().join("data.db-wal")].len() > 100);
    let folder = backup::configured_second_folder(&copied).await.unwrap();
    assert_eq!(folder.as_deref(), Some(Path::new("/mnt/x")));
    assert_eq!(content(copy.path()), before);

    // An older database, closed properly: it is not migrated either.
    sqlx::query("DELETE FROM _sqlx_migrations WHERE version = 4")
        .execute(&app.state.pool)
        .await
        .unwrap();
    app.state.pool.close().await;
    let before = content(&data_dir.root);
    let folder = read().await.unwrap();
    assert_eq!(folder.as_deref(), Some(Path::new("/mnt/x")));
    assert_eq!(content(&data_dir.root), before);
    assert!(!data_dir.root.join("data.db-shm").exists());
}

#[tokio::test]
async fn a_data_folder_without_a_database_has_no_second_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = config::DataDir::new(tmp.path().to_path_buf());
    let folder = backup::configured_second_folder(&data_dir).await.unwrap();
    assert_eq!(folder, None);
    assert!(!data_dir.db_path.exists());
}
