//! Command line entry point.

use std::io::Write;
use std::path::PathBuf;

use anyhow::Context;
use clap::{Args, Parser, Subcommand};
use openrustsimponpes::server::{self, ServeOptions};
use openrustsimponpes::service;
use tokio_util::sync::CancellationToken;

/// Sistem informasi pesantren.
#[derive(Parser)]
#[command(version, about)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    #[command(flatten)]
    serve: ServeArgs,
}

#[derive(Subcommand)]
enum Command {
    /// Menjalankan server (perintah bawaan)
    Serve,
    /// Memasang program sebagai layanan, supaya menyala sendiri bersama PC
    InstallService,
    /// Menghapus layanan; folder data tidak diubah
    UninstallService,
    /// Dijalankan oleh Windows, bukan oleh pengguna
    #[cfg(windows)]
    #[command(hide = true)]
    RunService,
}

#[derive(Args)]
struct ServeArgs {
    /// Mencoba program dengan data contoh, di folder data sendiri
    #[arg(long, global = true)]
    demo: bool,
    /// Folder data (bawaan: folder "data", atau "data-demo" dengan --demo, di
    /// samping file program)
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    /// Port server (bawaan: isi config.toml, awalnya 8080, atau 8081 dengan
    /// --demo)
    #[arg(long, global = true)]
    port: Option<u16>,
    /// Jangan membuka browser saat server dijalankan
    #[arg(long, global = true)]
    no_browser: bool,
    /// Dipakai oleh layanan, bukan oleh pengguna
    #[arg(long, global = true, hide = true)]
    as_service: bool,
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let command = cli.command.unwrap_or(Command::Serve);
    if cli.serve.demo {
        // It would remove the service of the real program.
        anyhow::ensure!(
            !matches!(command, Command::UninstallService),
            "Mode demo tidak punya layanan. Untuk menghapus layanan program biasa, jalankan \
             uninstall-service tanpa --demo."
        );
        anyhow::ensure!(
            matches!(command, Command::Serve) && !cli.serve.as_service,
            "Mode demo tidak bisa dipasang sebagai layanan."
        );
    }
    match command {
        Command::Serve => serve(cli.serve),
        Command::InstallService => {
            service::install(&data_dir(cli.serve.data_dir, false)?, cli.serve.port)
        }
        Command::UninstallService => service::uninstall(),
        #[cfg(windows)]
        Command::RunService => service::windows::scm::run(data_dir(cli.serve.data_dir, false)?),
    }
}

fn data_dir(given: Option<PathBuf>, demo: bool) -> anyhow::Result<PathBuf> {
    match given {
        Some(path) => Ok(path),
        None => default_data_dir(if demo { "data-demo" } else { "data" }),
    }
}

fn serve(args: ServeArgs) -> anyhow::Result<()> {
    let data_dir = data_dir(args.data_dir, args.demo)?;
    let options = ServeOptions {
        data_dir,
        port: args.port,
        open_browser: !args.no_browser,
        as_service: args.as_service,
        demo: args.demo,
    };
    let stop = CancellationToken::new();
    stop_on_signal(stop.clone())?;
    server::block_on(server::run(options, stop))?
}

/// Cancels `stop` at Ctrl+C, and at SIGTERM on Unix. A second signal ends the
/// program at once. It listens on a thread of its own, which is there until the
/// program has ended.
fn stop_on_signal(stop: CancellationToken) -> anyhow::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut signals = {
        let _inside = runtime.enter();
        Signals::new()?
    };
    std::thread::spawn(move || {
        runtime.block_on(async move {
            signals.next().await;
            stop.cancel();
            // Not `println!`, which panics if the output is closed: then a second
            // signal would do nothing.
            let _ = writeln!(
                std::io::stdout(),
                "Menghentikan program. Tekan Ctrl+C sekali lagi untuk mematikan langsung."
            );
            signals.next().await;
            std::process::exit(1);
        });
    });
    Ok(())
}

#[cfg(unix)]
struct Signals {
    interrupt: tokio::signal::unix::Signal,
    terminate: tokio::signal::unix::Signal,
}

#[cfg(unix)]
impl Signals {
    fn new() -> std::io::Result<Signals> {
        use tokio::signal::unix::{SignalKind, signal};
        Ok(Signals {
            interrupt: signal(SignalKind::interrupt())?,
            terminate: signal(SignalKind::terminate())?,
        })
    }

    async fn next(&mut self) {
        tokio::select! {
            _ = self.interrupt.recv() => {}
            _ = self.terminate.recv() => {}
        }
    }
}

#[cfg(windows)]
struct Signals(tokio::signal::windows::CtrlC);

#[cfg(windows)]
impl Signals {
    fn new() -> std::io::Result<Signals> {
        Ok(Signals(tokio::signal::windows::ctrl_c()?))
    }

    async fn next(&mut self) {
        self.0.recv().await;
    }
}

/// The folder called `name` next to the program file.
fn default_data_dir(name: &str) -> anyhow::Result<PathBuf> {
    let exe = std::env::current_exe().context("lokasi program tidak diketahui")?;
    let dir = exe.parent().context("lokasi program tidak diketahui")?;
    Ok(dir.join(name))
}
