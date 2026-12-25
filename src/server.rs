//! The life of the server. It takes the data folder and the port once, then
//! runs a cycle: put a backup in place if one is to be restored, open the
//! database, start the background work, serve, and stop cleanly. A restart runs
//! the cycle again without ending the program, so it works the same however the
//! program was started.

use std::future::IntoFuture;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::Context;
use sqlx::SqlitePool;
use time::OffsetDateTime;
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::app::{AppState, build_router};
use crate::backup::restore;
use crate::config::{self, Config, DataDir};
use crate::demo::{self, Demo};
use crate::finance::scheduler;
use crate::lock::{self, LockError};
use crate::setup::code::SetupCode;
use crate::wa::transport::{GraphTransport, Transport};
use crate::wa::worker;
use crate::{db, setup};

/// How long requests being answered may still take when the server stops.
const REQUESTS_WAIT: Duration = Duration::from_secs(10);
/// How long background work may still take; longer than a request to Meta.
const TASKS_WAIT: Duration = Duration::from_secs(45);
/// How long the database may take to close.
const CLOSE_WAIT: Duration = Duration::from_secs(5);
/// How long file work that was left behind may still take at the very end.
const LEFTOVER_WAIT: Duration = Duration::from_secs(5);
/// How long one request to a program that holds the data folder may take.
const HEALTH_WAIT: Duration = Duration::from_secs(2);
/// How long such a program is given to answer: it may still be starting, as
/// after a double click.
const START_WAIT: Duration = Duration::from_secs(10);

pub struct ServeOptions {
    pub data_dir: PathBuf,
    /// Instead of the port in `config.toml`.
    pub port: Option<u16>,
    /// Open the browser once the server is up.
    pub open_browser: bool,
    /// Run by a service manager, which starts the program again only after a
    /// failure: a data folder that is in use is one then.
    pub as_service: bool,
    /// With example data, in a data folder of its own.
    pub demo: bool,
}

/// What stays the same in every cycle.
struct Site {
    data_dir: Arc<DataDir>,
    port: u16,
    listener: TcpListener,
    demo: bool,
}

/// One cycle of the server, as seen by what runs in it.
#[derive(Clone, Default)]
pub struct Lifecycle {
    stop: CancellationToken,
    restart: Arc<AtomicBool>,
    tasks: TaskTracker,
}

impl Lifecycle {
    /// Cancelled when this cycle is to end.
    pub fn stopping(&self) -> &CancellationToken {
        &self.stop
    }

    /// Ends this cycle and starts another one.
    pub fn request_restart(&self) {
        self.restart.store(true, Ordering::SeqCst);
        self.stop.cancel();
    }

    /// Runs work that the cycle waits for before it ends.
    pub fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) {
        self.tasks.spawn(task);
    }

    /// Waits until the work given to [`Lifecycle::spawn`] is done.
    pub async fn finish_tasks(&self) {
        self.tasks.close();
        self.tasks.wait().await;
    }
}

/// Runs the program's own async work to its end. File work that is left behind
/// then, as when a drive hangs, holds up the end of the program only briefly.
pub fn block_on<F: Future>(work: F) -> anyhow::Result<F::Output> {
    let runtime = tokio::runtime::Runtime::new()?;
    let ended = runtime.block_on(work);
    // Dropped, it would wait for that file work without end.
    runtime.shutdown_timeout(LEFTOVER_WAIT);
    Ok(ended)
}

/// Serves until `stop` is cancelled. Runs the cycle again when a restart is
/// requested. If the program already runs on this data folder, this only opens
/// the browser there, or fails if it is a service.
///
/// Boxed, so that the server is compiled here only. As an `async fn` it would be
/// compiled into the program again, which makes that much larger.
pub fn run(
    options: ServeOptions,
    stop: CancellationToken,
) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
    Box::pin(run_observed(options, stop, |_| {}))
}

/// [`run`], telling `observe` about each cycle once it serves, for tests.
#[doc(hidden)]
pub async fn run_observed(
    options: ServeOptions,
    stop: CancellationToken,
    observe: impl Fn(&Lifecycle) + Send,
) -> anyhow::Result<()> {
    let data_dir = Arc::new(DataDir::new(options.data_dir));
    let demo = options.demo;
    // First of all: nothing may change in a folder of the other kind.
    demo::check_folder(&data_dir.root, demo)?;
    if demo {
        demo::mark_folder(&data_dir)?;
    }
    data_dir.ensure()?;
    let load_config = || {
        let default = if demo {
            demo::DEFAULT_PORT
        } else {
            config::DEFAULT_PORT
        };
        config::load_or_create_with(&data_dir, Config { port: default })
    };
    let _lock = match lock::acquire(&data_dir) {
        Ok(lock) => lock,
        Err(LockError::Held) if !options.as_service => {
            let port = options.port.unwrap_or(load_config()?.port);
            return point_to_running(port, demo, options.open_browser).await;
        }
        Err(error) => return Err(error.into()),
    };
    // A demo may have taken the folder while this start was on its way here.
    demo::check_folder(&data_dir.root, demo)?;
    demo::check_database(&data_dir, demo).await?;
    data_dir.clear_tmp()?;
    let port = options.port.unwrap_or(load_config()?.port);
    // Kept open across restarts; each cycle serves a copy of it.
    let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))
        .with_context(|| format!("port {port} tidak bisa dipakai"))?;
    let site = Site {
        data_dir,
        port,
        listener,
        demo,
    };

    let mut first = true;
    let mut old_pool: Option<SqlitePool> = None;
    loop {
        let lifecycle = Lifecycle {
            stop: stop.child_token(),
            ..Lifecycle::default()
        };
        let open_browser = first && options.open_browser;
        // The database in place is a whole one after this, the old one or the
        // restored one. If it fails, a restore may still come later and replace
        // what is entered until then, so nothing is served.
        let now = OffsetDateTime::now_utc();
        let applied = restore::apply_after(&site.data_dir, now, old_pool.as_ref()).await?;
        if applied.is_some() {
            say!("Backup sudah dipulihkan.");
        }
        if demo {
            tokio::select! {
                biased;
                () = stop.cancelled() => return Ok(()),
                prepared = demo::prepare(&site.data_dir) => prepared?,
            }
        }
        let pool = cycle(&site, &lifecycle, first, open_browser, &observe).await?;
        if stop.is_cancelled() || !lifecycle.restart.load(Ordering::SeqCst) {
            return Ok(());
        }
        first = false;
        old_pool = Some(pool);
    }
}

/// Returns its pool, which is closed, but may have connections that work which
/// was left behind still uses.
async fn cycle(
    site: &Site,
    lifecycle: &Lifecycle,
    first: bool,
    open_browser: bool,
    observe: &(impl Fn(&Lifecycle) + Send),
) -> anyhow::Result<SqlitePool> {
    let (data_dir, port) = (&site.data_dir, site.port);
    let pool = db::connect(data_dir).await?;
    if site.demo {
        demo::check_open(&pool).await?;
    }
    let setup_code = if setup::is_done(&pool).await? {
        SetupCode::none()
    } else {
        SetupCode::generate()
    };
    // Set on every copy: on Windows it need not have this from the original, and
    // tokio, which cannot tell there, would then block its whole thread.
    let listener = site.listener.try_clone()?;
    listener.set_nonblocking(true)?;
    let listener = tokio::net::TcpListener::from_std(listener)?;

    let local_url = format!("http://127.0.0.1:{port}/");
    if first {
        print_addresses(data_dir, port, &local_url);
        if site.demo {
            say!("{}", demo::NOTICE);
            say!("Akun contoh : {local_url}demo");
        }
    } else {
        say!("Program dimulai ulang.");
    }
    if let Some(code) = setup_code.current() {
        say!("Kode pengaturan awal: {code}");
    }
    if open_browser {
        // Some browser launchers block until closed, so do not wait for them.
        std::thread::spawn(move || open(&local_url));
    }

    // Monthly bills, including those missed while the program was not running,
    // and the daily backup.
    let scheduler = scheduler::spawn(
        pool.clone(),
        data_dir.clone(),
        site.demo,
        lifecycle.stop.clone(),
    );
    let demo = site.demo.then(|| Arc::new(Demo::default()));
    let wa: Arc<dyn Transport> = match &demo {
        Some(demo) => demo.sim.clone(),
        None => Arc::new(GraphTransport::new(pool.clone())),
    };
    let state = AppState {
        wa,
        pool: pool.clone(),
        data_dir: data_dir.clone(),
        port,
        setup_code: Arc::new(setup_code),
        lifecycle: lifecycle.clone(),
        full_backup: Arc::default(),
        tunnel: Arc::default(),
        meta_clicks: Arc::default(),
        demo,
    };
    // Sends the WhatsApp queue while the mode is API.
    let worker = worker::spawn(state.clone());

    let service = build_router(state).into_make_service_with_connect_info::<SocketAddr>();
    let server = axum::serve(listener, service)
        .with_graceful_shutdown(lifecycle.stop.clone().cancelled_owned())
        .into_future();
    let mut server = std::pin::pin!(server);
    observe(lifecycle);
    let served = tokio::select! {
        served = &mut server => served,
        () = lifecycle.stop.cancelled() => match timeout(REQUESTS_WAIT, server).await {
            Ok(served) => served,
            Err(_) => {
                say_error!("Permintaan yang belum selesai ditinggalkan.");
                Ok(())
            }
        },
    };

    // Also when serving failed: nothing may keep working on the database.
    lifecycle.stop.cancel();
    let (scheduler_abort, worker_abort) = (scheduler.abort_handle(), worker.abort_handle());
    let background = async {
        for task in [scheduler, worker] {
            if let Err(error) = task.await {
                say_error!("a background task failed: {error}");
            }
        }
        lifecycle.finish_tasks().await;
    };
    if timeout(TASKS_WAIT, background).await.is_err() {
        say_error!("Pekerjaan latar yang belum selesai ditinggalkan.");
        scheduler_abort.abort();
        worker_abort.abort();
    }
    if timeout(CLOSE_WAIT, pool.close()).await.is_err() {
        say_error!("Database belum tertutup seluruhnya.");
    }
    served?;
    Ok(pool)
}

pub(crate) fn print_addresses(data_dir: &DataDir, port: u16, local_url: &str) {
    say!("OpenRustSIMPONPES berjalan.");
    say!("Folder data : {}", data_dir.root.display());
    say!("Di PC ini   : {local_url}");
    match local_ip_address::local_ip() {
        Ok(ip) => say!("Dari HP/LAN : http://{}/", SocketAddr::new(ip, port)),
        Err(_) => say!("Alamat LAN tidak ditemukan. Periksa sambungan jaringan."),
    }
}

fn open(url: &str) {
    if let Err(error) = webbrowser::open(url) {
        say_error!("Browser tidak bisa dibuka otomatis: {error}");
    }
}

/// For a second start: if the program that holds the data folder answers on
/// `port`, shows it; otherwise the folder is in use by something else. The other
/// kind of program on that port is not the one.
async fn point_to_running(port: u16, demo: bool, open_browser: bool) -> anyhow::Result<()> {
    tokio::task::spawn_blocking(move || {
        let deadline = Instant::now() + START_WAIT;
        while !answers_health(port, demo) {
            if Instant::now() >= deadline {
                return Err(LockError::Held.into());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        // Said first, as some browser launchers block until closed.
        say!("Program sudah berjalan.");
        if open_browser {
            open(&format!("http://127.0.0.1:{port}/"));
        }
        Ok(())
    })
    .await?
}

/// Whether `GET /health` on this PC answers `ok`, as the demo or the real
/// program does. Plain sockets, so that no proxy setting gets in between.
pub(crate) fn answers_health(port: u16, demo: bool) -> bool {
    let ask = || -> std::io::Result<String> {
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let mut stream = TcpStream::connect_timeout(&address, HEALTH_WAIT)?;
        stream.set_read_timeout(Some(HEALTH_WAIT))?;
        stream
            .write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")?;
        let mut answer = String::new();
        // Whatever else may listen there is not read without end.
        stream.take(1024).read_to_string(&mut answer)?;
        Ok(answer)
    };
    ask().is_ok_and(|answer| {
        answer.starts_with("HTTP/1.1 200")
            && answer.ends_with("\r\n\r\nok")
            && answer.contains(&format!("\r\n{}: ", demo::HEALTH_HEADER)) == demo
    })
}
