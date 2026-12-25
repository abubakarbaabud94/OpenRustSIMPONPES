//! The WhatsApp settings: how messages are sent, the API credentials, the
//! limit and the message texts. The token and the app secret are never written
//! to the activity log, to error messages or to debug output.

use std::fmt;

use serde::Deserialize;
use serde_json::{Map, Value};
use sqlx::{SqliteConnection, SqlitePool};

use super::outbox;
use super::template::{self, Kind};
use crate::audit;
use crate::finance::settings as app_settings;

const MODE_KEY: &str = "wa_mode";
pub(super) const TOKEN_KEY: &str = "wa_token";
pub(crate) const PHONE_KEY: &str = "wa_phone_number_id";
const WABA_KEY: &str = "wa_waba_id";
pub(super) const APP_SECRET_KEY: &str = "wa_app_secret";
pub(super) const VERIFY_KEY: &str = "wa_verify_token";
const VERSION_KEY: &str = "wa_graph_version";
const LANG_KEY: &str = "wa_template_lang";
const LIMIT_KEY: &str = "wa_daily_limit";
const REKAP_KEY: &str = "wa_rekap";
/// Why sending is paused, and until when; written by the worker.
const ACCOUNT_ERROR_KEY: &str = "wa_account_error";
const PAUSED_UNTIL_KEY: &str = "wa_paused_until";

const DEFAULT_VERSION: &str = "v26.0";
const DEFAULT_LANG: &str = "id";
const DEFAULT_LIMIT: u32 = 250;
const MAX_LIMIT: u32 = 100_000;
/// The longest message text, in characters.
const MAX_TEXT_CHARS: usize = 1000;
/// The longest template name or language, in characters.
const MAX_NAME_CHARS: usize = 100;

/// How outgoing messages are sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// By the admin, through `wa.me` links.
    Manual,
    /// By the app, through the WhatsApp Cloud API.
    Api,
}

impl Mode {
    pub const ALL: [Mode; 2] = [Mode::Manual, Mode::Api];

    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Manual => "manual",
            Mode::Api => "api",
        }
    }

    pub fn parse(text: &str) -> Option<Mode> {
        Self::ALL.into_iter().find(|mode| mode.as_str() == text)
    }
}

/// How often the hafalan recap is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RekapFrequency {
    Mati,
    Mingguan,
    Bulanan,
}

impl RekapFrequency {
    pub const ALL: [RekapFrequency; 3] = [
        RekapFrequency::Mati,
        RekapFrequency::Mingguan,
        RekapFrequency::Bulanan,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            RekapFrequency::Mati => "mati",
            RekapFrequency::Mingguan => "mingguan",
            RekapFrequency::Bulanan => "bulanan",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            RekapFrequency::Mati => "Mati",
            RekapFrequency::Mingguan => "Mingguan",
            RekapFrequency::Bulanan => "Bulanan",
        }
    }

    pub fn parse(text: &str) -> Option<RekapFrequency> {
        Self::ALL.into_iter().find(|item| item.as_str() == text)
    }
}

/// What the Cloud API needs.
#[derive(Clone)]
pub struct ApiConfig {
    pub token: String,
    pub phone_number_id: String,
    /// May be empty; sending does not need it.
    pub waba_id: String,
    pub app_secret: String,
    pub verify_token: String,
    pub graph_version: String,
    pub template_lang: String,
}

impl fmt::Debug for ApiConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApiConfig")
            .field("token", &template::mask(&self.token))
            .field("phone_number_id", &self.phone_number_id)
            .field("waba_id", &self.waba_id)
            .field("app_secret", &template::mask(&self.app_secret))
            .field("verify_token", &template::mask(&self.verify_token))
            .field("graph_version", &self.graph_version)
            .field("template_lang", &self.template_lang)
            .finish()
    }
}

/// The settings form as typed. An empty `token` or `app_secret` keeps the
/// stored one. No `Debug`: it holds the secrets.
#[derive(Clone, Default, Deserialize)]
#[serde(default)]
pub struct SettingsForm {
    pub mode: String,
    pub token: String,
    pub phone_number_id: String,
    pub waba_id: String,
    pub app_secret: String,
    pub verify_token: String,
    pub graph_version: String,
    pub template_lang: String,
    pub daily_limit: String,
    pub rekap: String,
    pub text_tagihan: String,
    pub text_konfirmasi: String,
    pub text_ditolak: String,
    pub text_hafalan: String,
    pub meta_tagihan: String,
    pub meta_konfirmasi: String,
    pub meta_ditolak: String,
    pub meta_hafalan: String,
    /// What to do with the waiting messages when the mode becomes API: `kirim`,
    /// `gagal`, or empty if that was not chosen.
    pub waiting: String,
    /// How many of them the page showed.
    pub waiting_count: String,
}

impl SettingsForm {
    /// The typed text and Meta template name of a message.
    pub fn message(&self, kind: Kind) -> (&str, &str) {
        match kind {
            Kind::Tagihan => (&self.text_tagihan, &self.meta_tagihan),
            Kind::Konfirmasi => (&self.text_konfirmasi, &self.meta_konfirmasi),
            Kind::Ditolak => (&self.text_ditolak, &self.meta_ditolak),
            Kind::Hafalan => (&self.text_hafalan, &self.meta_hafalan),
        }
    }

    /// Puts the built-in texts of the chosen mode in the place of those of the
    /// other one.
    pub fn follow_mode(&mut self) {
        let mode = Mode::parse(&self.mode).unwrap_or(Mode::Manual);
        for kind in Kind::ALL {
            let (text, meta) = self.message(kind);
            if kind.is_default_text(text.replace("\r\n", "\n").trim()) {
                let meta = meta.to_owned();
                self.set_message(kind, kind.default_text(mode).to_owned(), meta);
            }
        }
    }

    fn set_message(&mut self, kind: Kind, text: String, meta: String) {
        let (old_text, old_meta) = match kind {
            Kind::Tagihan => (&mut self.text_tagihan, &mut self.meta_tagihan),
            Kind::Konfirmasi => (&mut self.text_konfirmasi, &mut self.meta_konfirmasi),
            Kind::Ditolak => (&mut self.text_ditolak, &mut self.meta_ditolak),
            Kind::Hafalan => (&mut self.text_hafalan, &mut self.meta_hafalan),
        };
        *old_text = text;
        *old_meta = meta;
    }
}

/// Why the settings were not stored.
#[derive(Debug)]
pub enum SettingsError {
    BadMode,
    BadLimit,
    BadRekap,
    BadVersion,
    BadPhoneNumberId,
    BadWabaId,
    BadToken,
    BadAppSecret,
    TextTooLong,
    NameTooLong,
    LangTooLong,
    MissingCredentials,
    /// The API mode would send waiting messages, and nobody chose what
    /// to do with them.
    WaitingMessages,
    Internal(anyhow::Error),
}

impl SettingsError {
    /// The message for the form, if the form can fix it.
    pub fn message(&self) -> Option<&'static str> {
        match self {
            SettingsError::BadMode => Some("Pilih mode dari daftar"),
            SettingsError::BadLimit => Some("Batas harus 1 sampai 100.000"),
            SettingsError::BadRekap => Some("Pilih frekuensi rekap dari daftar"),
            SettingsError::BadVersion => Some("Versi Graph API ditulis seperti v26.0"),
            SettingsError::BadPhoneNumberId => Some("Phone Number ID hanya berisi angka"),
            SettingsError::BadWabaId => Some("WABA ID hanya berisi angka"),
            SettingsError::BadToken => {
                Some("Token akses berisi karakter yang tidak sah. Salin ulang dari Meta.")
            }
            SettingsError::BadAppSecret => {
                Some("App Secret berisi karakter yang tidak sah. Salin ulang dari Meta.")
            }
            SettingsError::TextTooLong => Some("Teks pesan maksimal 1.000 karakter"),
            SettingsError::NameTooLong => Some("Nama template maksimal 100 karakter"),
            SettingsError::LangTooLong => Some("Bahasa template maksimal 100 karakter"),
            SettingsError::MissingCredentials => {
                Some("Isi token, Phone Number ID, dan App Secret untuk mode API")
            }
            SettingsError::WaitingMessages => Some(
                "Belum disimpan: ada pesan yang menunggu dan akan langsung terkirim di mode API. \
                 Periksa daftarnya, lalu pilih mengirimnya atau tidak.",
            ),
            SettingsError::Internal(_) => None,
        }
    }
}

impl From<sqlx::Error> for SettingsError {
    fn from(error: sqlx::Error) -> Self {
        SettingsError::Internal(error.into())
    }
}

impl From<anyhow::Error> for SettingsError {
    fn from(error: anyhow::Error) -> Self {
        SettingsError::Internal(error)
    }
}

async fn value_in(conn: &mut SqliteConnection, key: &str) -> anyhow::Result<String> {
    Ok(app_settings::get_in(conn, key).await?.unwrap_or_default())
}

fn or_default(value: String, default: &str) -> String {
    if value.is_empty() {
        default.to_owned()
    } else {
        value
    }
}

fn parse_limit(text: &str) -> Option<u32> {
    text.trim()
        .parse()
        .ok()
        .filter(|limit| (1..=MAX_LIMIT).contains(limit))
}

/// Whether it is only digits; so is an empty text.
fn digits(text: &str) -> bool {
    text.bytes().all(|b| b.is_ascii_digit())
}

/// Whether it looks like `v26.0`.
fn graph_version(text: &str) -> bool {
    text.strip_prefix('v')
        .and_then(|number| number.split_once('.'))
        .is_some_and(|(major, minor)| {
            [major, minor]
                .iter()
                .all(|part| !part.is_empty() && digits(part))
        })
}

/// Whether it can go into an HTTP header as pasted: printable ASCII without
/// spaces.
fn header_safe(secret: &str) -> bool {
    secret.bytes().all(|b| b.is_ascii_graphic())
}

/// `Manual` when not set or invalid.
pub async fn mode(pool: &SqlitePool) -> anyhow::Result<Mode> {
    mode_in(&mut *pool.acquire().await?).await
}

pub async fn mode_in(conn: &mut SqliteConnection) -> anyhow::Result<Mode> {
    Ok(Mode::parse(&value_in(conn, MODE_KEY).await?).unwrap_or(Mode::Manual))
}

/// Puts sending in the hands of the admin.
pub(crate) async fn set_manual_in(conn: &mut SqliteConnection) -> anyhow::Result<()> {
    app_settings::set_in(conn, MODE_KEY, Mode::Manual.as_str()).await
}

/// How many messages would be sent if the mode became API; 0 if it is already.
pub async fn held_messages(pool: &SqlitePool) -> anyhow::Result<i64> {
    held_messages_in(&mut *pool.acquire().await?).await
}

async fn held_messages_in(conn: &mut SqliteConnection) -> anyhow::Result<i64> {
    match mode_in(conn).await? {
        Mode::Manual => outbox::waiting_in(conn).await,
        Mode::Api => Ok(0),
    }
}

/// The credentials, or `None` while the token, the Phone Number ID, the app
/// secret or the verify token is missing.
pub async fn api_config(pool: &SqlitePool) -> anyhow::Result<Option<ApiConfig>> {
    let conn = &mut *pool.acquire().await?;
    let config = ApiConfig {
        token: value_in(conn, TOKEN_KEY).await?,
        phone_number_id: value_in(conn, PHONE_KEY).await?,
        waba_id: value_in(conn, WABA_KEY).await?,
        app_secret: value_in(conn, APP_SECRET_KEY).await?,
        verify_token: value_in(conn, VERIFY_KEY).await?,
        graph_version: or_default(value_in(conn, VERSION_KEY).await?, DEFAULT_VERSION),
        template_lang: or_default(value_in(conn, LANG_KEY).await?, DEFAULT_LANG),
    };
    let complete = [
        &config.token,
        &config.phone_number_id,
        &config.app_secret,
        &config.verify_token,
    ]
    .iter()
    .all(|value| !value.is_empty());
    Ok(complete.then_some(config))
}

/// The language of the Meta templates.
pub async fn template_lang_in(conn: &mut SqliteConnection) -> anyhow::Result<String> {
    Ok(or_default(value_in(conn, LANG_KEY).await?, DEFAULT_LANG))
}

/// The account or token problem that stopped the sending, if it still stands,
/// without its full stop.
pub async fn account_error(pool: &SqlitePool) -> anyhow::Result<Option<String>> {
    let text = value_in(&mut *pool.acquire().await?, ACCOUNT_ERROR_KEY).await?;
    let text = text.trim_end_matches('.');
    Ok((!text.is_empty()).then(|| text.to_owned()))
}

/// Until when nothing is to be sent; empty when not paused.
pub(super) async fn paused_until_in(conn: &mut SqliteConnection) -> anyhow::Result<String> {
    value_in(conn, PAUSED_UNTIL_KEY).await
}

pub(super) async fn pause_in(
    conn: &mut SqliteConnection,
    error: &str,
    until: &str,
) -> anyhow::Result<()> {
    app_settings::set_in(conn, ACCOUNT_ERROR_KEY, error).await?;
    app_settings::set_in(conn, PAUSED_UNTIL_KEY, until).await
}

pub(super) async fn end_pause_in(conn: &mut SqliteConnection) -> anyhow::Result<()> {
    sqlx::query("DELETE FROM app_settings WHERE key IN (?, ?)")
        .bind(ACCOUNT_ERROR_KEY)
        .bind(PAUSED_UNTIL_KEY)
        .execute(conn)
        .await?;
    Ok(())
}

/// The most distinct numbers messaged in 24 hours; 250 when not set or invalid.
pub async fn daily_limit(pool: &SqlitePool) -> anyhow::Result<u32> {
    let value = value_in(&mut *pool.acquire().await?, LIMIT_KEY).await?;
    Ok(parse_limit(&value).unwrap_or(DEFAULT_LIMIT))
}

/// `Mati` when not set or invalid.
pub async fn rekap_frequency(pool: &SqlitePool) -> anyhow::Result<RekapFrequency> {
    rekap_frequency_in(&mut *pool.acquire().await?).await
}

pub async fn rekap_frequency_in(conn: &mut SqliteConnection) -> anyhow::Result<RekapFrequency> {
    let value = value_in(conn, REKAP_KEY).await?;
    Ok(RekapFrequency::parse(&value).unwrap_or(RekapFrequency::Mati))
}

/// The stored settings as the form shows them. The secrets are left empty;
/// see [`secret_masks`].
pub async fn current(pool: &SqlitePool) -> anyhow::Result<SettingsForm> {
    let mut form = SettingsForm {
        mode: mode(pool).await?.as_str().to_owned(),
        daily_limit: daily_limit(pool).await?.to_string(),
        rekap: rekap_frequency(pool).await?.as_str().to_owned(),
        ..SettingsForm::default()
    };
    let conn = &mut *pool.acquire().await?;
    form.phone_number_id = value_in(conn, PHONE_KEY).await?;
    form.waba_id = value_in(conn, WABA_KEY).await?;
    form.verify_token = value_in(conn, VERIFY_KEY).await?;
    form.graph_version = or_default(value_in(conn, VERSION_KEY).await?, DEFAULT_VERSION);
    form.template_lang = or_default(value_in(conn, LANG_KEY).await?, DEFAULT_LANG);
    for kind in Kind::ALL {
        let text = template::text_in(conn, kind).await?;
        let meta = template::meta_name_in(conn, kind).await?;
        form.set_message(kind, text, meta.unwrap_or_default());
    }
    Ok(form)
}

/// The stored token and app secret, masked; `None` for one that is not set.
pub async fn secret_masks(pool: &SqlitePool) -> anyhow::Result<(Option<String>, Option<String>)> {
    let conn = &mut *pool.acquire().await?;
    let token = value_in(conn, TOKEN_KEY).await?;
    let app_secret = value_in(conn, APP_SECRET_KEY).await?;
    let masked = |secret: String| (!secret.is_empty()).then(|| template::mask(&secret));
    Ok((masked(token), masked(app_secret)))
}

/// Stores the settings, with one log entry naming what changed. In API mode an
/// empty verify token is replaced by a generated one.
pub async fn save(pool: &SqlitePool, actor: i64, form: SettingsForm) -> Result<(), SettingsError> {
    let mode = Mode::parse(&form.mode).ok_or(SettingsError::BadMode)?;
    let limit = parse_limit(&form.daily_limit).ok_or(SettingsError::BadLimit)?;
    let rekap = RekapFrequency::parse(&form.rekap).ok_or(SettingsError::BadRekap)?;
    let token = form.token.trim();
    let app_secret = form.app_secret.trim();
    let phone_number_id = form.phone_number_id.trim();
    let mut verify_token = form.verify_token.trim().to_owned();
    let waba_id = form.waba_id.trim();
    let version = form.graph_version.trim();
    let lang = form.template_lang.trim();
    if !version.is_empty() && !graph_version(version) {
        return Err(SettingsError::BadVersion);
    }
    if !digits(phone_number_id) {
        return Err(SettingsError::BadPhoneNumberId);
    }
    if !digits(waba_id) {
        return Err(SettingsError::BadWabaId);
    }
    if !header_safe(token) {
        return Err(SettingsError::BadToken);
    }
    if !header_safe(app_secret) {
        return Err(SettingsError::BadAppSecret);
    }
    if lang.chars().count() > MAX_NAME_CHARS {
        return Err(SettingsError::LangTooLong);
    }

    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let mut given_up = 0;
    if mode == Mode::Api {
        let has_token = !token.is_empty() || !value_in(&mut tx, TOKEN_KEY).await?.is_empty();
        let has_secret =
            !app_secret.is_empty() || !value_in(&mut tx, APP_SECRET_KEY).await?.is_empty();
        if !has_token || !has_secret || phone_number_id.is_empty() {
            return Err(SettingsError::MissingCredentials);
        }
        if verify_token.is_empty() {
            verify_token = format!("{:032x}", rand::random::<u128>());
        }
        // After a restore they may have been sent before, so the admin chooses.
        // If there are more than the page showed, some came since.
        let held = held_messages_in(&mut tx).await?;
        if held > 0 {
            let seen = form.waiting_count.trim().parse().unwrap_or(0);
            match form.waiting.as_str() {
                _ if held > seen => return Err(SettingsError::WaitingMessages),
                "kirim" => {}
                "gagal" => {
                    outbox::fail_waiting_in(&mut tx, outbox::NOT_WANTED).await?;
                    given_up = held;
                }
                _ => return Err(SettingsError::WaitingMessages),
            }
        }
    }

    let mut values: Vec<(String, String)> = [
        (MODE_KEY, mode.as_str()),
        (PHONE_KEY, phone_number_id),
        (WABA_KEY, waba_id),
        (VERIFY_KEY, &verify_token),
        (VERSION_KEY, version),
        (LANG_KEY, lang),
        (LIMIT_KEY, &limit.to_string()),
        (REKAP_KEY, rekap.as_str()),
    ]
    .map(|(key, value)| (key.to_owned(), value.to_owned()))
    .into();
    for (key, secret) in [(TOKEN_KEY, token), (APP_SECRET_KEY, app_secret)] {
        if !secret.is_empty() {
            values.push((key.to_owned(), secret.to_owned()));
        }
    }
    for kind in Kind::ALL {
        let (text, meta) = form.message(kind);
        let text = text.replace("\r\n", "\n");
        // A built-in text is not copied, so that it stays the built-in one. After
        // a change of the mode the page still sends that of the other.
        let text = match text.trim() {
            text if kind.is_default_text(text) => "",
            text => text,
        };
        if text.chars().count() > MAX_TEXT_CHARS {
            return Err(SettingsError::TextTooLong);
        }
        let meta = meta.trim();
        if meta.chars().count() > MAX_NAME_CHARS {
            return Err(SettingsError::NameTooLong);
        }
        values.push((kind.text_key(), text.to_owned()));
        values.push((kind.meta_key(), meta.to_owned()));
    }

    let mut changed = Map::new();
    for (key, value) in values {
        if value_in(&mut tx, &key).await? == value {
            continue;
        }
        app_settings::set_in(&mut tx, &key, &value).await?;
        let secret = [TOKEN_KEY, APP_SECRET_KEY, VERIFY_KEY].contains(&key.as_str());
        let logged = if secret { "diubah".to_owned() } else { value };
        changed.insert(key, logged.into());
    }
    if given_up > 0 {
        changed.insert("pesan_tidak_dikirim".to_owned(), given_up.into());
    }
    // Whatever stopped the sending may have been put right.
    end_pause_in(&mut tx).await?;
    let detail = Value::Object(changed);
    audit::log(&mut *tx, Some(actor), "update", "setting", None, detail).await?;
    tx.commit().await?;
    Ok(())
}
