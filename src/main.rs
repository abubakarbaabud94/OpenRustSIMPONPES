//! Command line entry point.

use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use clap::{Args, Parser, Subcommand};
use openrustsimponpes::app::{AppState, build_router};
use openrustsimponpes::config::{self, DataDir};
use openrustsimponpes::finance::scheduler;
use openrustsimponpes::setup::code::SetupCode;
use openrustsimponpes::wa::transport::GraphTransport;
use openrustsimponpes::wa::worker;
use openrustsimponpes::{db, setup};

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
}

#[derive(Args)]
struct ServeArgs {
    /// Folder data (bawaan: folder "data" di samping file program)
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    /// Port server (bawaan: isi config.toml, awalnya 8080)
    #[arg(long, global = true)]
    port: Option<u16>,
    /// Jangan membuka browser saat server dijalankan
    #[arg(long, global = true)]
    no_browser: bool,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    match cli.command.unwrap_or(Command::Serve) {
        Command::Serve => serve(cli.serve).await,
    }
}

async fn serve(args: ServeArgs) -> anyhow::Result<()> {
    let root = match args.data_dir {
        Some(path) => path,
        None => default_data_dir()?,
    };
    let data_dir = DataDir::new(root);
    data_dir.ensure()?;
    let config = config::load_or_create(&data_dir)?;
    let port = args.port.unwrap_or(config.port);
    let pool = db::connect(&data_dir.db_path).await?;

    let setup_code = if setup::is_done(&pool).await? {
        SetupCode::none()
    } else {
        SetupCode::generate()
    };

    let listener = tokio::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))
        .await
        .with_context(|| format!("port {port} tidak bisa dipakai"))?;
    let local_url = format!("http://127.0.0.1:{port}/");
    println!("OpenRustSIMPONPES berjalan.");
    println!("Folder data : {}", data_dir.root.display());
    println!("Di PC ini   : {local_url}");
    match local_ip_address::local_ip() {
        Ok(ip) => println!("Dari HP/LAN : http://{}/", SocketAddr::new(ip, port)),
        Err(_) => println!("Alamat LAN tidak ditemukan. Periksa sambungan jaringan."),
    }
    if let Some(code) = setup_code.current() {
        println!("Kode pengaturan awal: {code}");
    }

    if !args.no_browser {
        // Some browser launchers block until closed, so do not wait for them.
        std::thread::spawn(move || {
            if let Err(error) = webbrowser::open(&local_url) {
                eprintln!("Browser tidak bisa dibuka otomatis: {error}");
            }
        });
    }

    // Monthly bills, including those missed while the program was not running.
    scheduler::spawn(pool.clone());

    let state = AppState {
        wa: Arc::new(GraphTransport::new(pool.clone())),
        pool,
        data_dir: Arc::new(data_dir),
        port,
        setup_code: Arc::new(setup_code),
    };
    // Sends the WhatsApp queue while the mode is API.
    worker::spawn(state.clone());

    let router = build_router(state);
    axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}

/// The `data` folder next to the program file.
fn default_data_dir() -> anyhow::Result<PathBuf> {
    let exe = std::env::current_exe().context("lokasi program tidak diketahui")?;
    let dir = exe.parent().context("lokasi program tidak diketahui")?;
    Ok(dir.join("data"))
}
