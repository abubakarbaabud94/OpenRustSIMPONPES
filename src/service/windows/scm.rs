//! Talks to the Service Control Manager: installs, removes and is the service.

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::ptr;
use std::sync::{LazyLock, OnceLock};
use std::time::{Duration, Instant};

use anyhow::Context;
use tokio_util::sync::CancellationToken;
use windows_service::service::{
    Service, ServiceAccess, ServiceAction, ServiceActionType, ServiceControl, ServiceControlAccept,
    ServiceErrorControl, ServiceExitCode, ServiceFailureActions, ServiceFailureResetPeriod,
    ServiceInfo, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{
    self, ServiceControlHandlerResult, ServiceStatusHandle,
};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_service::{define_windows_service, service_dispatcher};
use windows_sys::Win32::System::Services::{ChangeServiceConfigW, SERVICE_NO_CHANGE};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

use super::{
    Rights, append_log, command_line, firewall_arguments, firewall_cleanup_arguments,
    firewall_rule, grant_arguments, is_drive_root, is_system_folder, launch_arguments, local_path,
};
use crate::backup;
use crate::config::DataDir;
use crate::server::{self, ServeOptions};
use crate::service::{
    NAME, Undo, check_outside_data, check_program_folder, check_ready_to_serve, finish, real_path,
};

const DISPLAY_NAME: &str = "OpenRustSIMPONPES";
const DESCRIPTION: &str = "Sistem informasi pesantren";
/// Not translated by Windows, unlike the name that it shows.
const ACCOUNT: &str = r"NT AUTHORITY\LocalService";
const RESTART_DELAY: Duration = Duration::from_secs(5);
/// Longer than the server takes to stop at most.
const STOP_WAIT: Duration = Duration::from_secs(75);
/// How long a deleted service may take to be gone.
const GONE_WAIT: Duration = Duration::from_secs(10);
const LOG_MAX: usize = 1_000_000;

const ERROR_ACCESS_DENIED: i32 = 5;
const ERROR_SERVICE_DOES_NOT_EXIST: i32 = 1060;
const ERROR_SERVICE_MARKED_FOR_DELETE: i32 = 1072;

const BEING_DELETED: &str = "Layanan yang lama masih dalam proses dihapus oleh Windows. Hidupkan \
     ulang PC ini dulu, lalu coba lagi.";

pub(in crate::service) fn install(exe: &Path, data_dir: &Path) -> anyhow::Result<()> {
    let manager = manager()?;
    if let Some(service) = open(&manager, ServiceAccess::CHANGE_CONFIG)? {
        // Changes nothing, but fails for one that is only waiting to be gone.
        let changed = change_command(&service, None);
        anyhow::ensure!(
            changed.err().and_then(|error| error.raw_os_error())
                != Some(ERROR_SERVICE_MARKED_FOR_DELETE),
            BEING_DELETED
        );
        anyhow::bail!(
            "Layanan sudah terpasang. Jalankan uninstall-service dulu, lalu pasang lagi."
        );
    }
    let exe = on_this_pc(exe)?;
    check_program_folder(Path::new(&exe), &real_path(&std::env::temp_dir())?)?;
    let program = Path::new(&exe)
        .parent()
        .and_then(Path::to_str)
        .context("lokasi program tidak diketahui")?;
    let data = on_this_pc(data_dir)?;
    for folder in [program, &data] {
        // The rights given below would hold for the whole disk.
        anyhow::ensure!(
            !is_drive_root(folder),
            "Program dan folder data harus berada di dalam folder sendiri, bukan langsung di {folder}"
        );
    }
    let data_dir = DataDir::new(PathBuf::from(&data));
    check_outside_data(Path::new(&exe), &data_dir.root)?;
    let port = check_ready_to_serve(&data_dir)?;
    data_dir.ensure()?;

    println!("Memberi hak akses folder kepada layanan...");
    run_tool(
        "icacls.exe",
        &grant_arguments(Path::new(program), Rights::Read),
    )?;
    grant_second_folder(&data_dir);
    run_tool(
        "icacls.exe",
        &grant_arguments(&data_dir.root, Rights::ModifyAll),
    )?;

    // Who can really change it takes a lot to find out on Windows.
    println!(
        "Saran: pastikan hanya administrator yang bisa mengubah isi folder program {program}, \
         karena siapa pun yang bisa mengubah program ini bisa membuka data pondok."
    );

    let mut undo = Undo::default();
    match add(&manager, &exe, &data_dir, port, &mut undo) {
        Ok(told) => told,
        Err(error) => Err(undo.run(error)),
    }
}

/// Makes and starts the service. What it made is in `undo`, for when it fails.
/// The inner result is that of [`finish`].
fn add(
    manager: &ServiceManager,
    exe: &str,
    data_dir: &DataDir,
    port: u16,
    undo: &mut Undo,
) -> anyhow::Result<anyhow::Result<()>> {
    let info = ServiceInfo {
        name: NAME.into(),
        display_name: DISPLAY_NAME.into(),
        service_type: ServiceType::OWN_PROCESS,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: exe.into(),
        launch_arguments: launch_arguments(&data_dir.root),
        dependencies: Vec::new(),
        account_name: Some(ACCOUNT.into()),
        account_password: None,
    };
    let access = ServiceAccess::QUERY_STATUS
        | ServiceAccess::QUERY_CONFIG
        | ServiceAccess::CHANGE_CONFIG
        | ServiceAccess::START;
    let service = manager
        .create_service(&info, access)
        .map_err(|error| explain(error, "Layanan tidak bisa dibuat"))?;
    undo.add("layanan", || remove_service(&self::manager()?).map(drop));
    configure(&service, exe, &data_dir.root).context("Layanan tidak bisa diatur")?;

    // One that was left behind may be for another port.
    remove_firewall_rule()?;
    // Also fails if there is none; a real problem shows when ours is added.
    let cleaned = tool("netsh.exe", &firewall_cleanup_arguments(Path::new(exe)))?;
    if cleaned.status.success() {
        println!("Aturan firewall lama untuk program ini dihapus dan diganti dengan yang baru.");
    }
    undo.add("aturan firewall", || remove_firewall_rule().map(drop));
    run_tool("netsh.exe", &firewall_arguments(port, Path::new(exe)))
        .context("Aturan firewall tidak bisa dibuat")?;

    let log = log_file(&data_dir.root);
    let reason = format!("Lihat penyebabnya di {}", log.display());
    service
        .start::<&OsStr>(&[])
        .with_context(|| format!("Layanan tidak bisa dimulai. {reason}"))?;
    finish(data_dir, port, &reason, || {
        let state = service.query_status()?.current_state;
        Ok(matches!(
            state,
            ServiceState::Running | ServiceState::StartPending
        ))
    })
}

fn configure(service: &Service, exe: &str, data_dir: &Path) -> anyhow::Result<()> {
    let data_dir = data_dir
        .to_str()
        .context("jalur folder data tidak dikenal")?;
    let command = command_line(exe, data_dir);
    change_command(service, Some(&command))?;
    anyhow::ensure!(
        service.query_config()?.executable_path.as_os_str() == OsStr::new(&command),
        "perintah layanan tidak tersimpan dengan benar"
    );
    service.set_description(DESCRIPTION)?;
    service.set_delayed_auto_start(true)?;
    service.set_preshutdown_timeout(STOP_WAIT)?;
    service.update_failure_actions(ServiceFailureActions {
        reset_period: ServiceFailureResetPeriod::After(Duration::from_secs(24 * 60 * 60)),
        reboot_msg: None,
        command: None,
        // The last action is also for every failure after it.
        actions: Some(vec![ServiceAction {
            action_type: ServiceActionType::Restart,
            delay: RESTART_DELAY,
        }]),
    })?;
    // Also when it ends with an error by itself.
    service.set_failure_actions_on_non_crash_failures(true)?;
    Ok(())
}

/// Stores the command as it is, or changes nothing without one. The library
/// quotes paths only if they have spaces.
fn change_command(service: &Service, command: Option<&str>) -> std::io::Result<()> {
    let command: Option<Vec<u16>> =
        command.map(|command| OsStr::new(command).encode_wide().chain([0]).collect());
    // SAFETY: the handle lives as long as `service`, `command` ends with a zero
    // and outlives the call, and null means that a value stays as it is.
    let changed = unsafe {
        ChangeServiceConfigW(
            service.raw_handle(),
            SERVICE_NO_CHANGE,
            SERVICE_NO_CHANGE,
            SERVICE_NO_CHANGE,
            command.as_ref().map_or(ptr::null(), |text| text.as_ptr()),
            ptr::null(),
            ptr::null_mut(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
        )
    };
    if changed == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

pub(in crate::service) fn uninstall() -> anyhow::Result<()> {
    let manager = manager()?;
    let service = remove_service(&manager)?;
    let rule = remove_firewall_rule()?;
    anyhow::ensure!(service || rule, "Layanan belum terpasang.");
    if service {
        println!("Layanan sudah dihapus. Isi folder data tidak diubah.");
    } else {
        println!("Layanan belum terpasang. Aturan firewall yang tersisa sudah dihapus.");
    }
    Ok(())
}

/// Stops the service, waits until it has ended and deletes it. Returns whether
/// there was one.
fn remove_service(manager: &ServiceManager) -> anyhow::Result<bool> {
    let access = ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::DELETE;
    let Some(service) = open(manager, access)? else {
        return Ok(false);
    };
    println!("Menghentikan layanan...");
    let deadline = Instant::now() + STOP_WAIT;
    loop {
        match service.query_status()?.current_state {
            ServiceState::Stopped => break,
            // It may just have ended, which the next look tells.
            ServiceState::Running => drop(service.stop()),
            _ => {}
        }
        anyhow::ensure!(
            Instant::now() < deadline,
            "Layanan tidak mau berhenti, jadi belum dihapus. Coba lagi, atau hidupkan ulang PC dulu."
        );
        std::thread::sleep(Duration::from_millis(500));
    }
    service
        .delete()
        .map_err(|error| explain(error, "Layanan tidak bisa dihapus"))?;
    drop(service);
    // It is gone once nobody has it open any more.
    let deadline = Instant::now() + GONE_WAIT;
    while open(manager, ServiceAccess::QUERY_STATUS)?.is_some() {
        if Instant::now() >= deadline {
            println!(
                "Layanan baru hilang setelah jendela Services ditutup atau PC dihidupkan ulang."
            );
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Ok(true)
}

/// The Service Control Manager, with the rights of an administrator.
fn manager() -> anyhow::Result<ServiceManager> {
    let access = ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE;
    ServiceManager::local_computer(None::<&OsStr>, access).map_err(|error| {
        if code(&error) == Some(ERROR_ACCESS_DENIED) {
            anyhow::anyhow!(
                "Perintah ini butuh hak administrator. Klik kanan Command Prompt, pilih \
                 \"Jalankan sebagai Administrator\", lalu coba lagi."
            )
        } else {
            anyhow::Error::new(error).context("Pengatur layanan Windows tidak bisa dibuka")
        }
    })
}

/// Our service, if there is one.
fn open(manager: &ServiceManager, access: ServiceAccess) -> anyhow::Result<Option<Service>> {
    match manager.open_service(NAME, access) {
        Ok(service) => Ok(Some(service)),
        Err(error) if code(&error) == Some(ERROR_SERVICE_DOES_NOT_EXIST) => Ok(None),
        Err(error) => Err(error).context("Layanan tidak bisa diperiksa"),
    }
}

fn code(error: &windows_service::Error) -> Option<i32> {
    match error {
        windows_service::Error::Winapi(error) => error.raw_os_error(),
        _ => None,
    }
}

/// `failed`, unless it is because the service is waiting to be gone.
fn explain(error: windows_service::Error, failed: &'static str) -> anyhow::Error {
    if code(&error) == Some(ERROR_SERVICE_MARKED_FOR_DELETE) {
        anyhow::anyhow!(BEING_DELETED)
    } else {
        anyhow::Error::new(error).context(failed)
    }
}

/// Returns whether there was one.
fn remove_firewall_rule() -> anyhow::Result<bool> {
    // Fails if there is none, which deleting does not tell from other failures.
    if !tool("netsh.exe", &firewall_rule("show"))?.status.success() {
        return Ok(false);
    }
    run_tool("netsh.exe", &firewall_rule("delete"))
        .context("Aturan firewall tidak bisa dihapus")?;
    Ok(true)
}

/// Lets the service write to the second backup folder. Without that the service
/// works too, so a failure is only told.
fn grant_second_folder(data_dir: &DataDir) {
    let second = tokio::runtime::Runtime::new()
        .map_err(anyhow::Error::from)
        .and_then(|runtime| runtime.block_on(backup::configured_second_folder(data_dir)));
    let second = match second {
        Ok(Some(second)) => second,
        Ok(None) => return,
        Err(error) => {
            println!("Peringatan: pengaturan folder backup kedua tidak bisa dibaca: {error:#}");
            return;
        }
    };
    let grant = || -> anyhow::Result<()> {
        // First as written: looking for a server that is off takes long.
        let written = second.path().to_str().and_then(local_path);
        anyhow::ensure!(written.is_some(), "folder ini tidak ada di disk PC ini");
        // The setting may come from another PC, by a restore.
        let local = on_this_pc(&second.verified()?)?;
        let system = system_folder()?;
        let windows = system.parent().and_then(Path::to_str);
        let windows = windows.context("folder Windows tidak diketahui")?;
        anyhow::ensure!(
            !is_system_folder(&local, windows),
            "ini folder milik Windows, pilih folder lain"
        );
        println!("Layanan diberi hak menulis ke folder backup kedua: {local}");
        let arguments = grant_arguments(Path::new(&local), Rights::Modify);
        run_tool("icacls.exe", &arguments)
    };
    if let Err(error) = grant() {
        println!(
            "Peringatan: layanan mungkin tidak bisa menulis ke folder backup kedua {}: {error:#}",
            second.path().display()
        );
    }
}

/// The real place of a path. Refuses network drives, which the service has not.
fn on_this_pc(path: &Path) -> anyhow::Result<String> {
    let real = real_path(path)?;
    real.to_str()
        .and_then(local_path)
        .map(str::to_owned)
        .with_context(|| {
            format!(
                "{} tidak bisa dipakai layanan. Pakai folder di disk PC ini, bukan drive jaringan.",
                path.display()
            )
        })
}

/// Where the tools of Windows are, asked of Windows itself: a variable or the
/// search path could lead to another program.
fn system_folder() -> anyhow::Result<PathBuf> {
    let mut buffer = [0_u16; 260];
    // SAFETY: the length given is that of the buffer.
    let length = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    anyhow::ensure!(
        length > 0 && length < buffer.len(),
        "folder sistem Windows tidak diketahui"
    );
    Ok(OsString::from_wide(&buffer[..length]).into())
}

fn tool(name: &str, arguments: &[OsString]) -> anyhow::Result<std::process::Output> {
    Command::new(system_folder()?.join(name))
        .args(arguments)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("{name} tidak bisa dijalankan"))
}

fn run_tool(name: &str, arguments: &[OsString]) -> anyhow::Result<()> {
    let output = tool(name, arguments)?;
    // `netsh` writes its errors to the normal output.
    let told = [output.stdout, output.stderr].concat();
    anyhow::ensure!(
        output.status.success(),
        "{name} {arguments:?} gagal: {}",
        String::from_utf8_lossy(&told).trim()
    );
    Ok(())
}

fn log_file(data_dir: &Path) -> PathBuf {
    data_dir.join("log").join("layanan.log")
}

/// Cancelled when Windows wants the service to end. Static, so that the handler
/// below holds nothing: the library frees it at the first stop, but Windows may
/// still call it after that.
static STOP: LazyLock<CancellationToken> = LazyLock::new(CancellationToken::new);
static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Is the service. Only works when Windows started this program as one.
pub fn run(data_dir: PathBuf) -> anyhow::Result<()> {
    DATA_DIR.get_or_init(|| data_dir);
    service_dispatcher::start(NAME, ffi_service_main).context(
        "Perintah ini hanya untuk Windows sendiri. Untuk memasang layanan, pakai install-service.",
    )
}

define_windows_service!(ffi_service_main, service_main);

fn service_main(_arguments: Vec<OsString>) {
    // Nobody sees what a service prints.
    std::panic::set_hook(Box::new(|panic| log(&panic.to_string())));
    if let Err(error) = serve() {
        log(&format!("{error:#}"));
    }
}

fn log(message: &str) {
    if let Some(data_dir) = DATA_DIR.get() {
        let line = message.replace(['\r', '\n'], " ");
        // There is nowhere left to tell a failure.
        let _ = append_log(&log_file(data_dir), &line, LOG_MAX);
    }
}

fn serve() -> anyhow::Result<()> {
    let handle = service_control_handler::register(NAME, |control| match control {
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        ServiceControl::Stop | ServiceControl::Preshutdown => {
            STOP.cancel();
            ServiceControlHandlerResult::NoError
        }
        _ => ServiceControlHandlerResult::NotImplemented,
    })?;
    // Running already now, before the port is open: a backup or a restore before
    // that takes as long as the database is large, so no wait hint would be
    // right, and Windows cannot stop a service that is still starting.
    // `install-service` asks `/health` whether it really works.
    report(&handle, ServiceState::Running, 0)?;
    let served = serve_until_stopped(&handle);
    let exit_code = u32::from(served.is_err());
    if let Err(error) = &served {
        // Before the end is reported, after which this process may be ended.
        log(&format!("{error:#}"));
    }
    report(&handle, ServiceState::Stopped, exit_code)?;
    Ok(())
}

fn serve_until_stopped(handle: &ServiceStatusHandle) -> anyhow::Result<()> {
    let options = ServeOptions {
        data_dir: DATA_DIR
            .get()
            .context("folder data tidak diketahui")?
            .clone(),
        port: None,
        open_browser: false,
        as_service: true,
    };
    let runtime = tokio::runtime::Runtime::new()?;
    let served = runtime.block_on(async {
        let mut server = std::pin::pin!(server::run(options, STOP.clone()));
        tokio::select! {
            served = &mut server => return served,
            () = STOP.cancelled() => {}
        }
        report(handle, ServiceState::StopPending, 0)?;
        server.await
    });
    runtime.shutdown_timeout(Duration::from_secs(5));
    served
}

/// Tells Windows how the service is doing. An exit code other than 0 makes
/// Windows start it again.
fn report(
    handle: &ServiceStatusHandle,
    state: ServiceState,
    exit_code: u32,
) -> windows_service::Result<()> {
    let running = state == ServiceState::Running;
    handle.set_service_status(ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: state,
        controls_accepted: if running {
            ServiceControlAccept::STOP | ServiceControlAccept::PRESHUTDOWN
        } else {
            ServiceControlAccept::empty()
        },
        exit_code: match exit_code {
            0 => ServiceExitCode::Win32(0),
            code => ServiceExitCode::ServiceSpecific(code),
        },
        checkpoint: 0,
        wait_hint: if state == ServiceState::StopPending {
            STOP_WAIT
        } else {
            Duration::ZERO
        },
        process_id: None,
    })
}
