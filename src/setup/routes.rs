//! The setup wizard, open only until it has been completed once.

use std::net::SocketAddr;

use askama::Template;
use axum::Extension;
use axum::extract::multipart::{Multipart, MultipartError};
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use time::OffsetDateTime;

use crate::app::AppState;
use crate::auth::routes::start_session;
use crate::auth::{CurrentUser, Role, password, rate_limit};
use crate::db;
use crate::error::AppError;
use crate::finance::settings::{self, AccountInput};
use crate::setup;
use crate::setup::code::Verdict;
use crate::users;

const MIN_PASSWORD_CHARS: usize = 8;
const MAX_LOGO_BYTES: usize = 1024 * 1024;
/// Larger than the logo limit, so that a too large photo still gets a message
/// on the form instead of a dropped connection.
pub const MAX_BODY_BYTES: usize = 10 * 1024 * 1024;

const WRONG_CODE: &str = "Kode pengaturan awal salah";
const CODE_LOCKED: &str = "Terlalu banyak kode salah. Kode baru ditampilkan di PC server, \
                           coba lagi dalam 1 menit.";
const LOGO_TOO_BIG: &str = "Ukuran logo maksimal 1 MB";
const LOGO_WRONG_TYPE: &str = "Logo harus berupa gambar PNG atau JPG";

#[derive(Default)]
struct SetupForm {
    pondok_name: String,
    address: String,
    username: String,
    full_name: String,
    password: String,
    password_confirm: String,
    setup_code: String,
    bank_name: String,
    account_number: String,
    account_holder: String,
    logo: Option<Logo>,
}

struct Logo {
    filename: String,
    content: Vec<u8>,
}

impl Logo {
    /// The extension to save the file with, chosen by its content.
    fn extension(&self) -> Result<&'static str, &'static str> {
        if self.content.len() > MAX_LOGO_BYTES {
            return Err(LOGO_TOO_BIG);
        }
        let name = self.filename.to_ascii_lowercase();
        if ![".png", ".jpg", ".jpeg"]
            .iter()
            .any(|ext| name.ends_with(ext))
        {
            return Err(LOGO_WRONG_TYPE);
        }
        if self.content.starts_with(b"\x89PNG\r\n\x1a\n") {
            Ok("png")
        } else if self.content.starts_with(b"\xFF\xD8\xFF") {
            Ok("jpg")
        } else {
            Err(LOGO_WRONG_TYPE)
        }
    }
}

#[derive(Template)]
#[template(path = "setup.html")]
struct SetupPage<'a> {
    user: Option<&'a CurrentUser>,
    form: &'a SetupForm,
    needs_code: bool,
    error: Option<&'a str>,
}

fn show(form: &SetupForm, needs_code: bool, error: Option<&str>) -> Result<Response, AppError> {
    let page = SetupPage {
        user: None,
        form,
        needs_code,
        error,
    };
    let html = page.render().map_err(anyhow::Error::from)?;
    Ok(axum::response::Html(html).into_response())
}

/// Sends every page to the wizard while the setup is not done.
pub async fn require_setup(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Result<Response, AppError> {
    let path = request.uri().path();
    let open = path == "/setup" || path == "/health" || path.starts_with("/static/");
    if !open && !setup::is_done(&state.pool).await? {
        return Ok(Redirect::to("/setup").into_response());
    }
    Ok(next.run(request).await)
}

type Peer = Option<Extension<ConnectInfo<SocketAddr>>>;

/// Only the browser on the server PC may set up without the code. A tunnel also
/// connects from this machine, but names its visitor in `CF-Connecting-IP`; the
/// header can only make the check stricter.
fn needs_code(peer: Peer, headers: &HeaderMap) -> bool {
    let peer = peer.map(|Extension(ConnectInfo(addr))| addr);
    !rate_limit::is_loopback_peer(peer) || headers.contains_key("CF-Connecting-IP")
}

pub async fn setup_page(
    State(state): State<AppState>,
    peer: Peer,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    if setup::is_done(&state.pool).await? {
        return Ok(Redirect::to("/").into_response());
    }
    show(&SetupForm::default(), needs_code(peer, &headers), None)
}

pub async fn submit(
    State(state): State<AppState>,
    peer: Peer,
    headers: HeaderMap,
    multipart: Multipart,
) -> Result<Response, AppError> {
    if setup::is_done(&state.pool).await? {
        return Err(AppError::Forbidden);
    }
    let needs_code = needs_code(peer, &headers);
    let mut form = SetupForm::default();
    if let Err(error) = read_form(multipart, &mut form).await {
        // Only the logo, the last field, can be large enough for this.
        if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
            return show(&form, needs_code, Some(LOGO_TOO_BIG));
        }
        return Err(AppError::BadRequest("Formulir tidak bisa dibaca.".into()));
    }
    if needs_code {
        let refused = match state.setup_code.verify(&form.setup_code) {
            Verdict::Accepted => None,
            Verdict::Wrong => Some(WRONG_CODE),
            Verdict::Rotated(code) => {
                println!("Kode pengaturan awal baru: {code}");
                Some(CODE_LOCKED)
            }
            Verdict::Locked => Some(CODE_LOCKED),
        };
        if let Some(message) = refused {
            return show(&form, needs_code, Some(message));
        }
    }
    let (logo_extension, account) = match validate(&form) {
        Ok(checked) => checked,
        Err(message) => return show(&form, needs_code, Some(message)),
    };

    let password = form.password.clone();
    let hash = tokio::task::spawn_blocking(move || password::hash(&password))
        .await
        .map_err(anyhow::Error::from)??;
    let user_id = save(&state, &form, logo_extension, account.as_ref(), &hash).await?;
    let response = start_session(&state, user_id, &hash, "/mulai").await?;
    Ok(response.unwrap_or_else(|| Redirect::to("/login").into_response()))
}

/// Fills `form` field by field, so that it keeps what was read before an error.
async fn read_form(mut multipart: Multipart, form: &mut SetupForm) -> Result<(), MultipartError> {
    while let Some(field) = multipart.next_field().await? {
        let name = field.name().unwrap_or_default().to_owned();
        let target = match name.as_str() {
            "pondok_name" => &mut form.pondok_name,
            "address" => &mut form.address,
            "username" => &mut form.username,
            "full_name" => &mut form.full_name,
            "password" => &mut form.password,
            "password_confirm" => &mut form.password_confirm,
            "setup_code" => &mut form.setup_code,
            "bank_name" => &mut form.bank_name,
            "account_number" => &mut form.account_number,
            "account_holder" => &mut form.account_holder,
            "logo" => {
                let filename = field.file_name().unwrap_or_default().to_owned();
                let content = field.bytes().await?.to_vec();
                // Browsers send an empty, nameless part when no file is chosen.
                if !filename.is_empty() || !content.is_empty() {
                    form.logo = Some(Logo { filename, content });
                }
                continue;
            }
            _ => continue,
        };
        let value = field.text().await?;
        // Surrounding spaces are part of a password.
        *target = if name.starts_with("password") {
            value
        } else if name == "username" {
            // ASCII only, as for the users added later.
            value.trim().to_ascii_lowercase()
        } else {
            value.trim().to_owned()
        };
    }
    Ok(())
}

/// The extension of the logo and the bank account, each only if filled in.
type Checked = (Option<&'static str>, Option<AccountInput>);

fn validate(form: &SetupForm) -> Result<Checked, &'static str> {
    if form.pondok_name.is_empty() {
        return Err("Nama pondok wajib diisi");
    }
    if form.username.is_empty() {
        return Err("Username wajib diisi");
    }
    if !users::valid_username(&form.username) {
        return Err(users::BAD_USERNAME);
    }
    if form.full_name.is_empty() {
        return Err("Nama lengkap wajib diisi");
    }
    if form.password.chars().count() < MIN_PASSWORD_CHARS {
        return Err("Password minimal 8 karakter");
    }
    if form.password.len() > password::MAX_BYTES {
        return Err(password::TOO_LONG);
    }
    if form.password != form.password_confirm {
        return Err("Konfirmasi password tidak sama");
    }
    let account = bank_account(form)?;
    let logo_extension = form.logo.as_ref().map(Logo::extension).transpose()?;
    Ok((logo_extension, account))
}

/// The bank account is optional, but all three of its fields go together.
fn bank_account(form: &SetupForm) -> Result<Option<AccountInput>, &'static str> {
    let fields = [&form.bank_name, &form.account_number, &form.account_holder];
    if fields.iter().all(|field| field.is_empty()) {
        return Ok(None);
    }
    if fields.iter().any(|field| field.is_empty()) {
        return Err("Lengkapi nama bank, nomor rekening, dan atas nama, atau kosongkan ketiganya");
    }
    AccountInput::new(&form.bank_name, &form.account_number, &form.account_holder).map(Some)
}

/// Stores the profile, the logo, the admin and the bank account, returning the
/// admin's id. Fails with `Forbidden` if another request completed the setup first.
async fn save(
    state: &AppState,
    form: &SetupForm,
    logo_extension: Option<&str>,
    account: Option<&AccountInput>,
    password_hash: &str,
) -> Result<i64, AppError> {
    // Takes the write lock first, so that two setups cannot both pass the check.
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    if setup::is_done(&mut *tx).await? {
        return Err(AppError::Forbidden);
    }
    let now = db::timestamp(OffsetDateTime::now_utc())?;
    let logo_name = logo_extension.map(|extension| format!("logo.{extension}"));
    sqlx::query(
        "INSERT INTO pondok_profile(id, name, address, logo_path, created_at) \
         VALUES (1, ?, ?, ?, ?)",
    )
    .bind(&form.pondok_name)
    .bind((!form.address.is_empty()).then_some(&form.address))
    .bind(logo_name.as_ref().map(|name| format!("uploads/{name}")))
    .bind(&now)
    .execute(&mut *tx)
    .await?;
    let user_id = sqlx::query(
        "INSERT INTO users(username, full_name, password_hash, created_at) VALUES (?, ?, ?, ?)",
    )
    .bind(&form.username)
    .bind(&form.full_name)
    .bind(password_hash)
    .bind(&now)
    .execute(&mut *tx)
    .await?
    .last_insert_rowid();
    sqlx::query("INSERT INTO user_roles(user_id, role) VALUES (?, ?)")
        .bind(user_id)
        .bind(Role::Admin.as_str())
        .execute(&mut *tx)
        .await?;
    if let Some(account) = account {
        settings::add_account_in(&mut tx, user_id, account).await?;
    }
    // Written only by the request that won, before the profile becomes visible.
    if let (Some(name), Some(logo)) = (&logo_name, &form.logo) {
        let path = state.data_dir.uploads.join(name);
        std::fs::write(&path, &logo.content).map_err(anyhow::Error::from)?;
    }
    tx.commit().await?;
    Ok(user_id)
}
