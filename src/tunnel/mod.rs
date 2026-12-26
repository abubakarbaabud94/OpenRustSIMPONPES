//! Access from outside the pondok: the public address that a tunnel serves, and
//! the check of what can be opened through it.
//!
//! The check asks the public address with a nonce that only this program knows,
//! so that an answer proves who gave it. The nonce is never shown or logged.

pub mod routes;

use std::fmt;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use axum::http::header;
use axum::response::{IntoResponse, Response};
use reqwest::{Client, Response as Answer, StatusCode, Url};
use sqlx::SqlitePool;

use crate::audit;
use crate::finance::settings as app_settings;
use crate::wa::transport::tls_config;
use crate::wa::webhook::same_token;

const ADDRESS_KEY: &str = "public_url";
/// What `/wa/webhook` and `/health` answer to the live nonce.
const REPLY: &str = "openrustsimponpes";
/// What `/health` answers to everyone else.
const HEALTHY: &str = "ok";
const NONCE_LIFE: Duration = Duration::from_secs(60);
const TIMEOUT: Duration = Duration::from_secs(10);
/// The most of an answer that is read.
const MAX_ANSWER_BYTES: usize = 1024;
/// Cloudflare may refuse a request that does not say who makes it.
const USER_AGENT: &str = concat!("OpenRustSIMPONPES/", env!("CARGO_PKG_VERSION"));
/// Set by Cloudflare on the answers its protection gives itself.
const MITIGATED: &str = "cf-mitigated";
/// The end of the addresses of Cloudflare's quick tunnels, which do not last.
const QUICK_TUNNEL: &str = ".trycloudflare.com";

const TIMED_OUT: &str = "Alamat tidak menjawab (waktu habis). Periksa apakah tunnel berjalan.";
const NO_CONNECTION: &str = "Alamat tidak bisa dihubungi. Periksa ejaan alamat, sambungan internet \
     PC server, dan apakah tunnel berjalan.";
const UNFINISHED: &str = "Pemeriksaan tidak bisa diselesaikan. Webhook menjawab, tetapi belum \
     bisa dipastikan apakah halaman lain tertutup. Coba periksa lagi.";

/// 128 random bits in hex. No `Debug`, so that it does not reach a log.
pub struct Nonce(String);

impl Nonce {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The nonce of the latest check, and when it was made. Kept in memory only.
#[derive(Default)]
pub struct Probe {
    nonce: Mutex<Option<(String, Instant)>>,
    /// Held during a check, so that no other one replaces its nonce.
    turn: tokio::sync::Mutex<()>,
}

impl Probe {
    fn live(&self) -> MutexGuard<'_, Option<(String, Instant)>> {
        self.nonce.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A whole check of `base`: one at a time, so that a second one waits. Its
    /// nonce is dead once it is over.
    pub async fn run(&self, client: &Client, base: &str) -> Reach {
        let _turn = self.turn.lock().await;
        let nonce = self.issue();
        let reach = check(client, base, &nonce).await;
        self.end(&nonce);
        reach
    }

    /// A new nonce, which replaces the one before it.
    pub fn issue(&self) -> Nonce {
        self.issue_at(Instant::now())
    }

    pub fn issue_at(&self, now: Instant) -> Nonce {
        let nonce = format!("{:032x}", rand::random::<u128>());
        *self.live() = Some((nonce.clone(), now));
        Nonce(nonce)
    }

    pub fn matches_at(&self, given: &str, now: Instant) -> bool {
        self.live().as_ref().is_some_and(|(nonce, issued)| {
            now.saturating_duration_since(*issued) < NONCE_LIFE && same_token(given, nonce)
        })
    }

    /// Forgets `nonce`, unless a newer one has taken its place.
    pub fn end(&self, nonce: &Nonce) {
        let mut live = self.live();
        if live.as_ref().is_some_and(|(latest, _)| *latest == nonce.0) {
            *live = None;
        }
    }

    /// The reply to a request whose query holds the live nonce in `cek`.
    pub fn answer(&self, query: Option<&str>) -> Option<Response> {
        let now = Instant::now();
        query?
            .split('&')
            .filter_map(|pair| pair.strip_prefix("cek="))
            .any(|given| self.matches_at(given, now))
            // Nothing on the way may give this answer to a later request.
            .then(|| ([(header::CACHE_CONTROL, "no-store")], REPLY).into_response())
    }
}

/// Why a typed address is not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UrlError {
    NotHttps,
    /// An IP address, `localhost`, or a name without a domain.
    NotADomain,
    /// Meant as a domain name, but not one that can be used.
    BadName,
    HasPath,
    HasPort,
    HasUser,
}

impl fmt::Display for UrlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            UrlError::NotHttps => "Alamat harus diawali https://",
            UrlError::NotADomain => {
                "Pakai nama domain, misalnya sim.pondok.id, bukan alamat IP atau localhost"
            }
            UrlError::BadName => {
                "Nama domain tidak valid. Contoh: sim.pondok.id (huruf, angka, dan tanda \
                 hubung saja)"
            }
            UrlError::HasPath => "Tulis alamatnya saja, tanpa apa pun setelah nama domain",
            UrlError::HasPort => "Alamat tidak boleh berisi nomor port",
            UrlError::HasUser => "Alamat tidak boleh berisi nama pengguna atau kata sandi",
        })
    }
}

/// Whether it is a name such as `sim.pondok.id`, which no IP address is.
fn domain_name(host: &str) -> Result<(), UrlError> {
    let label = |label: &str| {
        (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    // As a browser reads it, which takes `0x7f.0x1` for an IP address.
    let parsed = Url::parse(&format!("https://{host}"));
    let ip = parsed.as_ref().is_ok_and(|url| url.domain().is_none());
    if host.is_empty() || ip || host == "localhost" || host.ends_with(".localhost") {
        return Err(UrlError::NotADomain);
    }
    if host.len() > 253 || !host.split('.').all(label) {
        return Err(UrlError::BadName);
    }
    let named = parsed.is_ok_and(|url| url.domain() == Some(host));
    if !host.contains('.') || !named {
        return Err(UrlError::NotADomain);
    }
    Ok(())
}

/// The address as it is stored: `https://` and a domain name, nothing else.
pub fn parse_public_url(value: &str) -> Result<String, UrlError> {
    const SCHEME: &str = "https://";
    let value = value.trim();
    let rest = value
        .get(..SCHEME.len())
        .filter(|start| start.eq_ignore_ascii_case(SCHEME))
        .map(|_| &value[SCHEME.len()..])
        .ok_or(UrlError::NotHttps)?;
    let host = rest.strip_suffix('/').unwrap_or(rest);
    if host.contains(['/', '?', '#', '\\']) {
        return Err(UrlError::HasPath);
    }
    if host.contains('@') {
        return Err(UrlError::HasUser);
    }
    // An IPv6 address has colons that are not a port.
    if host.starts_with('[') {
        return Err(UrlError::NotADomain);
    }
    if host.contains(':') {
        return Err(UrlError::HasPort);
    }
    let host = host.to_ascii_lowercase();
    domain_name(&host)?;
    Ok(format!("{SCHEME}{host}"))
}

/// The saved public address.
pub async fn public_url(pool: &SqlitePool) -> anyhow::Result<Option<String>> {
    app_settings::get(pool, ADDRESS_KEY).await
}

/// Whether `address` changes every time its tunnel is started.
pub fn is_quick_tunnel(address: &str) -> bool {
    address.ends_with(QUICK_TUNNEL)
}

/// What is given to Meta.
pub fn webhook_url(address: &str) -> String {
    format!("{address}/wa/webhook")
}

/// Stores `address`, or removes the saved one if it is `None`, with a log entry
/// if that changes anything.
async fn set_public_url(
    pool: &SqlitePool,
    actor: i64,
    address: Option<&str>,
) -> anyhow::Result<()> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    if app_settings::get_in(&mut tx, ADDRESS_KEY).await?.as_deref() == address {
        return Ok(());
    }
    match address {
        Some(address) => app_settings::set_in(&mut tx, ADDRESS_KEY, address).await?,
        None => {
            sqlx::query("DELETE FROM app_settings WHERE key = ?")
                .bind(ADDRESS_KEY)
                .execute(&mut *tx)
                .await?;
        }
    }
    let detail = serde_json::json!({ ADDRESS_KEY: address.unwrap_or_default() });
    audit::log(&mut *tx, Some(actor), "update", "setting", None, detail).await?;
    tx.commit().await?;
    Ok(())
}

/// What the public address was found to lead to.
#[derive(Debug, PartialEq, Eq)]
pub enum Reach {
    /// The check could not be made or finished; why, for the admin.
    Unreachable(String),
    /// Something else answers there.
    OtherSite,
    WebhookOnly,
    WholeProgram,
}

/// The client that makes the check of `base`. It follows no redirect: the
/// login page it would lead to is not an answer of this program.
pub fn client(base: &str) -> Client {
    let mut client = Client::builder()
        .timeout(TIMEOUT)
        .user_agent(USER_AGENT)
        .redirect(reqwest::redirect::Policy::none())
        .tls_backend_preconfigured(tls_config());
    let loopback = Url::parse(base)
        .is_ok_and(|url| matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]")));
    if loopback {
        client = client.no_proxy();
    }
    client.build().expect("the HTTP client settings are fixed")
}

/// What an answer says about who gave it.
#[derive(PartialEq)]
enum Said {
    Reply,
    Healthy,
    Other,
    /// Trouble or protection on the way, which says nothing about what is
    /// behind it.
    Unsure,
}

async fn ask(client: &Client, url: String) -> Result<Said, reqwest::Error> {
    let mut response = client.get(url).send().await?;
    let status = response.status();
    let mitigated = response.headers().contains_key(MITIGATED);
    let not_ours = if mitigated { Said::Unsure } else { Said::Other };
    // The program answers both with 200, so nothing else needs to be read.
    if status != StatusCode::OK {
        let trouble = status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS;
        return Ok(if trouble { Said::Unsure } else { not_ours });
    }
    Ok(match body_of(&mut response).await? {
        Some(body) if body == REPLY.as_bytes() => Said::Reply,
        Some(body) if body == HEALTHY.as_bytes() => Said::Healthy,
        _ => not_ours,
    })
}

/// The body, or `None` if it is longer than what is read of an answer.
async fn body_of(response: &mut Answer) -> Result<Option<Vec<u8>>, reqwest::Error> {
    let mut body = Vec::new();
    while let Some(piece) = response.chunk().await? {
        if body.len() + piece.len() > MAX_ANSWER_BYTES {
            return Ok(None);
        }
        body.extend_from_slice(&piece);
    }
    Ok(Some(body))
}

/// For the server log, without the address: its query holds the nonce.
fn note(error: reqwest::Error) -> bool {
    let timed_out = error.is_timeout();
    say_error!("the tunnel check got no answer: {:?}", error.without_url());
    timed_out
}

/// Asks `base` for the webhook, and then for a page that a tunnel for the
/// webhook alone does not serve.
pub async fn check(client: &Client, base: &str, nonce: &Nonce) -> Reach {
    let cek = nonce.as_str();
    match ask(client, format!("{}?cek={cek}", webhook_url(base))).await {
        Ok(Said::Reply) => {}
        Ok(_) => return Reach::OtherSite,
        Err(error) => {
            let text = if note(error) {
                TIMED_OUT
            } else {
                NO_CONNECTION
            };
            return Reach::Unreachable(text.to_owned());
        }
    }
    match ask(client, format!("{base}/health?cek={cek}")).await {
        // A plain `ok` is this program too, with the nonce lost on the way.
        Ok(Said::Reply | Said::Healthy) => Reach::WholeProgram,
        // Only an answer shows that the rest is closed.
        Ok(Said::Other) => Reach::WebhookOnly,
        Ok(Said::Unsure) => Reach::Unreachable(UNFINISHED.to_owned()),
        Err(error) => {
            note(error);
            Reach::Unreachable(UNFINISHED.to_owned())
        }
    }
}
