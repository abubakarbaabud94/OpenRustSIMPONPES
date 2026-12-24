//! How a message leaves: the WhatsApp Cloud API, or a stand-in for tests.
//!
//! The token goes into the `Authorization` header and nowhere else; no error
//! text holds it.

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::{Client, Response, StatusCode, Url};
use serde_json::{Value, json};
use sqlx::SqlitePool;

use super::settings::{self, ApiConfig};

pub const DEFAULT_GRAPH_URL: &str = "https://graph.facebook.com";
/// The environment variable that replaces [`DEFAULT_GRAPH_URL`], for tests of
/// the whole program.
pub const GRAPH_URL_VAR: &str = "OPENRUSTSIMPONPES_GRAPH_URL";
/// The largest file that is downloaded.
pub const MAX_MEDIA_BYTES: usize = 5 * 1024 * 1024;

const TIMEOUT: Duration = Duration::from_secs(20);
/// The longest error text kept, in characters.
const MAX_ERROR_CHARS: usize = 300;
/// Meta's codes for "too many messages", which come with HTTP 400.
const RATE_LIMIT_CODES: [i64; 4] = [130429, 131048, 131056, 80007];
/// Meta's codes that concern the account or the token, not the message: 10 and
/// 200 to 299 are permissions, 190 the token, 368 a block for breaking policy,
/// 131031 a locked account, 131042 a payment problem, 133010 a number of ours
/// that is not registered with the API.
fn account_code(code: i64) -> bool {
    matches!(code, 10 | 190 | 368 | 131031 | 131042 | 133010 | 200..=299)
}
const INCOMPLETE: &str = "Pengaturan API belum lengkap";

/// One message to one number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outgoing {
    pub to: String,
    pub content: Content,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    /// Free text, which Meta accepts only as an answer within 24 hours.
    Text(String),
    /// A template approved by Meta, with its body parameters in order.
    Template {
        name: String,
        lang: String,
        params: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendError {
    /// Worth trying again later: network, rate limit, trouble at Meta.
    Retry(String),
    /// Trying again would not help.
    Fatal(String),
    /// Nothing can be sent until the account or the token is put right.
    Account(String),
}

/// The id of the sent message at WhatsApp; empty when Meta accepted it but its
/// answer did not arrive whole.
pub type SendResult = Result<String, SendError>;

pub type TransportFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, SendError>> + Send + 'a>>;

pub trait Transport: Send + Sync {
    fn send<'a>(&'a self, message: &'a Outgoing) -> TransportFuture<'a, String>;

    /// The content of a file someone sent to the pondok.
    fn download_media<'a>(&'a self, media_id: &'a str) -> TransportFuture<'a, Vec<u8>>;
}

/// The body of a request to send `message`.
pub fn request_body(message: &Outgoing) -> Value {
    let mut body = json!({ "messaging_product": "whatsapp", "to": message.to });
    match &message.content {
        Content::Text(text) => {
            body["type"] = "text".into();
            body["text"] = json!({ "body": text });
        }
        Content::Template { name, lang, params } => {
            let mut template = json!({ "name": name, "language": { "code": lang } });
            if !params.is_empty() {
                let parameters: Vec<Value> = params
                    .iter()
                    .map(|text| json!({ "type": "text", "text": text }))
                    .collect();
                template["components"] = json!([{ "type": "body", "parameters": parameters }]);
            }
            body["type"] = "template".into();
            body["template"] = template;
        }
    }
    body
}

fn messages_url(base: &str, config: &ApiConfig) -> String {
    format!(
        "{base}/{}/{}/messages",
        config.graph_version, config.phone_number_id
    )
}

/// What an unsuccessful answer from Meta means.
fn error_from(status: StatusCode, body: &str, token: &str) -> SendError {
    let json: Value = serde_json::from_str(body).unwrap_or_default();
    let code = json["error"]["code"].as_i64();
    let mut text = match (json["error"]["message"].as_str(), code) {
        (Some(message), Some(code)) if !message.contains(&format!("(#{code})")) => {
            format!("(#{code}) {message}")
        }
        (Some(message), _) => message.to_owned(),
        (None, _) => format!("HTTP {} dari Meta", status.as_u16()),
    };
    if !token.is_empty() {
        text = text.replace(token, "••••");
    }
    if let Some((end, _)) = text.char_indices().nth(MAX_ERROR_CHARS) {
        text.truncate(end);
    }
    if status == StatusCode::UNAUTHORIZED || code.is_some_and(account_code) {
        return SendError::Account(text);
    }
    let limited = code.is_some_and(|code| RATE_LIMIT_CODES.contains(&code));
    let refused = status.is_client_error()
        && status != StatusCode::REQUEST_TIMEOUT
        && status != StatusCode::TOO_MANY_REQUESTS;
    if refused && !limited {
        SendError::Fatal(text)
    } else {
        SendError::Retry(text)
    }
}

/// A failure before there was an answer. The details of the library are left
/// out, as they may hold an address with a key in it.
fn unreachable(error: reqwest::Error) -> SendError {
    SendError::Retry(if error.is_timeout() {
        "Meta tidak menjawab (waktu habis)".to_owned()
    } else {
        "Tidak bisa menghubungi Meta".to_owned()
    })
}

/// The certificates to trust: Mozilla's list, built into the program, so that
/// an old Windows or a bare Linux works; and those of the operating system, so
/// that an antivirus or office proxy that inspects HTTPS works too.
pub(crate) fn tls_config() -> rustls::ClientConfig {
    let mut roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
    // rustls marks ring as deprecated for lacking post-quantum key exchange,
    // which Meta does not require. The other provider, aws-lc, is harder to
    // build for Windows and ARM.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("ring supports the default TLS versions")
        .with_root_certificates(roots)
        .with_no_client_auth()
}

/// The WhatsApp Cloud API. The credentials are read from the settings on every
/// call, so a change takes effect at once.
pub struct GraphTransport {
    pool: SqlitePool,
    base: String,
    /// Another address than Meta's, which may be plain HTTP.
    overridden: bool,
    client: Client,
}

impl GraphTransport {
    /// Talks to Meta, or to the address in [`GRAPH_URL_VAR`].
    pub fn new(pool: SqlitePool) -> Self {
        match std::env::var(GRAPH_URL_VAR) {
            Ok(base) if !base.is_empty() => Self::with_base_url(pool, &base),
            _ => Self::build(pool, DEFAULT_GRAPH_URL, false),
        }
    }

    /// Talks to `base` instead of Meta.
    pub fn with_base_url(pool: SqlitePool, base: &str) -> Self {
        Self::build(pool, base, true)
    }

    fn build(pool: SqlitePool, base: &str, overridden: bool) -> Self {
        let base = base.trim_end_matches('/').to_owned();
        let mut client = Client::builder()
            .timeout(TIMEOUT)
            // Covers redirects too. A redirect to another host does not get
            // the token: reqwest removes it.
            .https_only(!overridden)
            .tls_backend_preconfigured(tls_config());
        let loopback = Url::parse(&base)
            .is_ok_and(|url| matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]")));
        if loopback {
            client = client.no_proxy();
        }
        Self {
            pool,
            base,
            overridden,
            client: client.build().expect("the HTTP client settings are fixed"),
        }
    }

    async fn config(&self) -> Result<ApiConfig, SendError> {
        match settings::api_config(&self.pool).await {
            Ok(Some(config)) => Ok(config),
            Ok(None) => Err(SendError::Retry(INCOMPLETE.to_owned())),
            Err(_) => Err(SendError::Retry("Pengaturan tidak terbaca".to_owned())),
        }
    }

    async fn post_message(&self, message: &Outgoing) -> SendResult {
        let config = self.config().await?;
        let response = self
            .client
            .post(messages_url(&self.base, &config))
            .bearer_auth(&config.token)
            .json(&request_body(message))
            .send()
            .await
            .map_err(unreachable)?;
        let response = successful(response, &config.token).await?;
        // Meta has the message now: sending again could deliver it twice.
        let Ok(body) = response.text().await else {
            return Ok(String::new());
        };
        let Ok(json) = serde_json::from_str::<Value>(&body) else {
            return Ok(String::new());
        };
        json["messages"][0]["id"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| SendError::Fatal("Jawaban Meta tidak berisi ID pesan".to_owned()))
    }

    async fn get(&self, url: &str, token: &str) -> Result<Response, SendError> {
        let response = self
            .client
            .get(url)
            .bearer_auth(token)
            .send()
            .await
            .map_err(unreachable)?;
        successful(response, token).await
    }

    async fn fetch_media(&self, media_id: &str) -> Result<Vec<u8>, SendError> {
        // It becomes part of the address.
        let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
        if media_id.is_empty() || !media_id.bytes().all(plain) {
            return Err(SendError::Fatal("ID berkas tidak dikenali".to_owned()));
        }
        let config = self.config().await?;
        let url = format!("{}/{}/{media_id}", self.base, config.graph_version);
        let body = self
            .get(&url, &config.token)
            .await?
            .text()
            .await
            .map_err(unreachable)?;
        let json: Value = serde_json::from_str(&body).unwrap_or_default();
        let url = json["url"]
            .as_str()
            .filter(|url| self.overridden || url.starts_with("https://"))
            .ok_or_else(|| SendError::Fatal("Alamat berkas dari Meta tidak sah".to_owned()))?;

        let mut response = self.get(url, &config.token).await?;
        let too_large = || SendError::Fatal("Berkas lebih dari 5 MB".to_owned());
        let announced = response.content_length().unwrap_or(0);
        if announced > MAX_MEDIA_BYTES as u64 {
            return Err(too_large());
        }
        // The length may be missing or wrong, so count what arrives.
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(unreachable)? {
            if bytes.len() + chunk.len() > MAX_MEDIA_BYTES {
                return Err(too_large());
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }
}

/// The response, or what its status means.
async fn successful(response: Response, token: &str) -> Result<Response, SendError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    // The status says enough if the body does not arrive.
    let body = response.text().await.unwrap_or_default();
    Err(error_from(status, &body, token))
}

impl Transport for GraphTransport {
    fn send<'a>(&'a self, message: &'a Outgoing) -> TransportFuture<'a, String> {
        Box::pin(self.post_message(message))
    }

    fn download_media<'a>(&'a self, media_id: &'a str) -> TransportFuture<'a, Vec<u8>> {
        Box::pin(self.fetch_media(media_id))
    }
}

#[derive(Default)]
struct Recorded {
    sent: Vec<Outgoing>,
    failures: VecDeque<SendError>,
    media: Option<Vec<u8>>,
}

/// Sends nothing: keeps what it was given, and fails when told to.
#[derive(Default)]
pub struct FakeTransport {
    recorded: Mutex<Recorded>,
}

impl FakeTransport {
    fn recorded(&self) -> std::sync::MutexGuard<'_, Recorded> {
        self.recorded.lock().expect("no panic while locked")
    }

    /// The messages accepted so far, in order.
    pub fn sent(&self) -> Vec<Outgoing> {
        self.recorded().sent.clone()
    }

    /// Makes the next `n` sends fail with `error`.
    pub fn fail_next(&self, n: usize, error: SendError) {
        self.recorded()
            .failures
            .extend(std::iter::repeat_n(error, n));
    }

    /// Sets what every download returns.
    pub fn media(&self, bytes: Vec<u8>) {
        self.recorded().media = Some(bytes);
    }
}

impl Transport for FakeTransport {
    fn send<'a>(&'a self, message: &'a Outgoing) -> TransportFuture<'a, String> {
        Box::pin(async move {
            let mut recorded = self.recorded();
            if let Some(error) = recorded.failures.pop_front() {
                return Err(error);
            }
            recorded.sent.push(message.clone());
            Ok(format!("wamid.fake-{}", recorded.sent.len()))
        })
    }

    fn download_media<'a>(&'a self, _media_id: &'a str) -> TransportFuture<'a, Vec<u8>> {
        Box::pin(async move {
            self.recorded()
                .media
                .clone()
                .ok_or_else(|| SendError::Fatal("Tidak ada berkas".to_owned()))
        })
    }
}
