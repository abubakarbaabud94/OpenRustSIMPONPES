//! The profile of the pondok: its name, address and logo, and the page "Data
//! pondok" that changes them. The setup wizard shares the rules.
//!
//! The logo has a fixed name in `uploads`, `logo.png` or `logo.jpg`, which the
//! backups rely on.

use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::path::Path;

use askama::Template;
use axum::Router;
use axum::extract::multipart::{Field, Multipart, MultipartError};
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::get;
use serde::Deserialize;
use serde_json::{Map, Value};
use sqlx::SqlitePool;
use tokio::sync::Mutex;

use crate::app::AppState;
use crate::audit;
use crate::auth::{self, CurrentUser, Role};
use crate::backup::archive;
use crate::config::DataDir;
use crate::error::AppError;

const PAGE: &str = "/pengaturan/pondok";
const SAVED: &str = "tersimpan";
const MAX_LOGO_BYTES: usize = 1024 * 1024;
/// Far larger than the logo limit. A form is read to its end before it is answered:
/// a browser that is still sending would show a broken connection, not a message.
/// A photo from a phone fits; what does not may break the connection.
pub const MAX_BODY_BYTES: usize = 50 * 1024 * 1024;
/// The name of a logo that is still being written. Backups leave it out, and the
/// next change of the logo removes it.
const UNFINISHED: &str = "logo.tmp";

const NAME_REQUIRED: &str = "Nama pondok wajib diisi";
const LOGO_TOO_BIG: &str = "Ukuran logo maksimal 1 MB";
const LOGO_WRONG_TYPE: &str = "Logo harus berupa gambar PNG atau JPG";

/// Held while the logo and the name of its file change, so that nobody removes
/// the one that another request has just stored.
static SAVING: Mutex<()> = Mutex::const_new(());

/// An uploaded logo.
pub struct Logo {
    filename: String,
    content: Vec<u8>,
}

impl Logo {
    /// Reads the file field of a form; `None` if no file was chosen. Of a file that
    /// is too large only the beginning is kept, enough to see that it is.
    pub async fn read(mut field: Field<'_>) -> Result<Option<Self>, MultipartError> {
        let filename = field.file_name().unwrap_or_default().to_owned();
        let mut content = Vec::new();
        while let Some(chunk) = field.chunk().await? {
            if content.len() <= MAX_LOGO_BYTES {
                content.extend_from_slice(&chunk);
            }
        }
        // Browsers send an empty, nameless part when no file is chosen.
        let chosen = !filename.is_empty() || !content.is_empty();
        Ok(chosen.then_some(Self { filename, content }))
    }

    /// The name to store the file with, chosen by its content.
    pub fn file_name(&self) -> Result<String, &'static str> {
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
        match content_type(&self.content) {
            Some("image/png") => Ok("logo.png".to_owned()),
            Some(_) => Ok("logo.jpg".to_owned()),
            None => Err(LOGO_WRONG_TYPE),
        }
    }

    /// Puts it in `uploads` as `name`, in the place of the one there. It gets its
    /// name only when it is complete.
    pub fn store(&self, uploads: &Path, name: &str) -> anyhow::Result<()> {
        let unfinished = uploads.join(UNFINISHED);
        let mut file = File::create(&unfinished)?;
        file.write_all(&self.content)?;
        file.sync_all()?;
        drop(file);
        archive::publish(&unfinished, &uploads.join(name), archive::sync_folder)
    }
}

fn content_type(content: &[u8]) -> Option<&'static str> {
    if content.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if content.starts_with(b"\xFF\xD8\xFF") {
        Some("image/jpeg")
    } else {
        None
    }
}

/// The message about a name that is not allowed, if any.
pub fn check_name(name: &str) -> Result<(), &'static str> {
    match name.is_empty() {
        true => Err(NAME_REQUIRED),
        false => Ok(()),
    }
}

/// What to say on the form about a part that could not be read. Only the logo,
/// the last field, can be large enough for the limit.
pub fn unread(error: &MultipartError) -> Result<&'static str, AppError> {
    match error.status() {
        StatusCode::PAYLOAD_TOO_LARGE => Ok(LOGO_TOO_BIG),
        _ => Err(AppError::BadRequest("Formulir tidak bisa dibaca.".into())),
    }
}

/// The profile as the pages show it.
#[derive(Default)]
pub struct Profile {
    pub name: String,
    pub address: Option<String>,
    /// Whether there is a logo that can be shown.
    pub has_logo: bool,
}

/// (name, address, logo_path) as stored; empty before the setup.
type Stored = (String, Option<String>, Option<String>);

const SELECT: &str = "SELECT name, address, logo_path FROM pondok_profile WHERE id = 1";

impl Profile {
    pub async fn read(pool: &SqlitePool, data_dir: &DataDir) -> anyhow::Result<Self> {
        let stored: Option<Stored> = sqlx::query_as(SELECT).fetch_optional(pool).await?;
        let (name, address, logo_path) = stored.unwrap_or_default();
        let has_logo = logo_path
            .as_deref()
            .and_then(archive::logo_name)
            .is_some_and(|name| is_image(&data_dir.uploads.join(name)));
        Ok(Self {
            name,
            address,
            has_logo,
        })
    }
}

/// Whether a file is there and begins as an image does.
fn is_image(path: &Path) -> bool {
    let mut start = Vec::new();
    let read = File::open(path).and_then(|file| file.take(8).read_to_end(&mut start));
    read.is_ok() && content_type(&start).is_some()
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/pengaturan", get(menu))
        .route(
            PAGE,
            get(page)
                .post(save)
                .layer(DefaultBodyLimit::max(MAX_BODY_BYTES)),
        )
        .route("/logo", get(logo))
}

/// The logo, also for those who are not logged in: the login page shows it.
async fn logo(State(state): State<AppState>) -> Result<Response, AppError> {
    let stored: Option<Stored> = sqlx::query_as(SELECT).fetch_optional(&state.pool).await?;
    let path = stored.and_then(|(_, _, path)| path).unwrap_or_default();
    let name = archive::logo_name(&path).ok_or(AppError::NotFound)?;
    let content = match tokio::fs::read(state.data_dir.uploads.join(name)).await {
        Ok(content) => content,
        Err(error) => {
            if error.kind() != ErrorKind::NotFound {
                say_error!("failed to read the logo: {error}");
            }
            return Err(AppError::NotFound);
        }
    };
    let kind = content_type(&content).ok_or(AppError::NotFound)?;
    let headers = [
        (header::CONTENT_TYPE, kind),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        // Another logo gets the same address.
        (header::CACHE_CONTROL, "no-cache"),
    ];
    Ok((headers, content).into_response())
}

#[derive(Default)]
struct Fields {
    name: String,
    address: String,
    remove_logo: bool,
    logo: Option<Logo>,
}

impl Fields {
    /// Filled field by field, so that it keeps what was read before an error.
    async fn read(&mut self, mut multipart: Multipart) -> Result<(), MultipartError> {
        while let Some(field) = multipart.next_field().await? {
            match field.name().unwrap_or_default() {
                "pondok_name" => self.name = field.text().await?.trim().to_owned(),
                "address" => self.address = field.text().await?.trim().to_owned(),
                "remove_logo" => self.remove_logo = true,
                "logo" => self.logo = Logo::read(field).await?,
                _ => {}
            }
        }
        Ok(())
    }

    /// The name of the file for the new logo, if there is one, or the message for
    /// the form.
    fn check(&self) -> Result<Option<String>, &'static str> {
        check_name(&self.name)?;
        self.logo.as_ref().map(Logo::file_name).transpose()
    }
}

#[derive(Template)]
#[template(path = "pondok.html")]
struct Page<'a> {
    user: Option<&'a CurrentUser>,
    fields: &'a Fields,
    has_logo: bool,
    notice: bool,
    error: Option<&'a str>,
}

async fn show(
    state: &AppState,
    user: &CurrentUser,
    fields: &Fields,
    notice: bool,
    error: Option<&str>,
) -> Result<Response, AppError> {
    let page = Page {
        user: Some(user),
        fields,
        has_logo: Profile::read(&state.pool, &state.data_dir).await?.has_logo,
        notice,
        error,
    };
    let html = page.render().map_err(anyhow::Error::from)?;
    Ok(Html(html).into_response())
}

#[derive(Template)]
#[template(path = "pengaturan.html")]
struct Menu<'a> {
    user: Option<&'a CurrentUser>,
}

/// The way to everything that is set up once and rarely touched again.
async fn menu(user: CurrentUser) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    let page = Menu { user: Some(&user) };
    let html = page.render().map_err(anyhow::Error::from)?;
    Ok(Html(html).into_response())
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Done {
    hasil: String,
}

async fn page(
    State(state): State<AppState>,
    user: CurrentUser,
    Query(query): Query<Done>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    let profile = Profile::read(&state.pool, &state.data_dir).await?;
    let fields = Fields {
        name: profile.name,
        address: profile.address.unwrap_or_default(),
        ..Fields::default()
    };
    show(&state, &user, &fields, query.hasil == SAVED, None).await
}

async fn save(
    State(state): State<AppState>,
    user: CurrentUser,
    multipart: Multipart,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    let mut fields = Fields::default();
    let checked = match fields.read(multipart).await {
        Ok(()) => fields.check(),
        Err(error) => Err(unread(&error)?),
    };
    match checked {
        Ok(logo_name) => {
            store(&state, user.id, &fields, logo_name).await?;
            Ok(Redirect::to(&format!("{PAGE}?hasil={SAVED}")).into_response())
        }
        Err(error) => show(&state, &user, &fields, false, Some(error)).await,
    }
}

/// Stores the profile. Whenever this is cut short, the profile names a file that
/// is there: the new one is stored before it is named, and the old one is removed
/// after that.
async fn store(
    state: &AppState,
    actor: i64,
    fields: &Fields,
    logo_name: Option<String>,
) -> anyhow::Result<()> {
    let uploads = &state.data_dir.uploads;
    let _saving = SAVING.lock().await;
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    let (old_name, old_address, old_logo): Stored =
        sqlx::query_as(SELECT).fetch_one(&mut *tx).await?;
    let address = (!fields.address.is_empty()).then(|| fields.address.clone());
    let mut changed = Map::new();
    if fields.name != old_name {
        changed.insert("name".to_owned(), fields.name.clone().into());
    }
    if address != old_address {
        changed.insert("address".to_owned(), address.clone().into());
    }
    // A new logo takes the place of the old one, so the tick asks nothing more.
    let logo_path = match &logo_name {
        Some(name) => {
            changed.insert("logo".to_owned(), "diganti".into());
            Some(format!("uploads/{name}"))
        }
        None if fields.remove_logo && old_logo.is_some() => {
            changed.insert("logo".to_owned(), "dihapus".into());
            None
        }
        None => old_logo.clone(),
    };
    if changed.is_empty() {
        return Ok(());
    }
    sqlx::query("UPDATE pondok_profile SET name = ?, address = ?, logo_path = ? WHERE id = 1")
        .bind(&fields.name)
        .bind(address)
        .bind(&logo_path)
        .execute(&mut *tx)
        .await?;
    let detail = Value::Object(changed);
    audit::log(
        &mut *tx,
        Some(actor),
        "update",
        "pondok_profile",
        None,
        detail,
    )
    .await?;
    // If the commit fails after this, a logo of the same type has changed although
    // an error is shown. The profile still names a file that is there.
    if let (Some(name), Some(logo)) = (&logo_name, &fields.logo) {
        logo.store(uploads, name)?;
    }
    tx.commit().await?;
    if logo_name.is_some() || logo_path != old_logo {
        archive::remove_other_logos(uploads, logo_name.as_deref());
    }
    Ok(())
}
