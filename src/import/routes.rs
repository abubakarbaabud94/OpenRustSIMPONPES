//! The import pages under `/impor`, for admins only: upload a file, choose the
//! columns, look at the preview and save.
//!
//! In between, the upload is kept as `uploads/import-{id}`, with its original
//! name and the chosen columns in `uploads/import-{id}.json`.

use std::collections::{BTreeMap, HashMap};
use std::io::ErrorKind;
use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use anyhow::Context;
use askama::Template;
use axum::extract::multipart::{Multipart, MultipartError};
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::SqliteConnection;
use tokio::fs::DirEntry;
use tokio::sync::Mutex;

use super::parse::{self, RawTable};
use super::validate::{self, RowResult, Values};
use super::{Field, ImportError, Mapping, guess};
use crate::app::AppState;
use crate::audit;
use crate::auth::{self, CurrentUser, Role};
use crate::error::AppError;
use crate::master::{self, MasterKind};
use crate::santri::{self, STATUSES};
use crate::{db, wali};

/// Above the limit of the parser, so that a too large file still gets a message.
const MAX_BODY_BYTES: usize = 6 * 1024 * 1024;
const MAX_NAME_CHARS: usize = 200;
const PREFIX: &str = "import-";
const KEEP_FOR: Duration = Duration::from_secs(24 * 60 * 60);
/// How many rows each list of the preview shows.
const SHOWN_ERRORS: usize = 200;
const SHOWN_READY: usize = 200;

const NO_FILE: &str = "Pilih file yang akan diimpor";
const UNREADABLE_FORM: &str = "Formulir tidak bisa dibaca.";
const GONE: &str = "File impor tidak ditemukan atau sudah kedaluwarsa. Unggah lagi.";
const ALREADY_SAVED: &str = "Impor sudah disimpan.";
const COLUMN_TWICE: &str = "Satu kolom hanya boleh dipilih sekali";

/// Held while saving, so that a form sent twice saves only once.
static SAVING: Mutex<()> = Mutex::const_new(());

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/impor",
            get(upload_page)
                .post(upload)
                .layer(DefaultBodyLimit::max(MAX_BODY_BYTES)),
        )
        .route("/impor/{id}/kolom", get(columns_page).post(choose_columns))
        .route("/impor/{id}/pratinjau", get(preview))
        .route("/impor/{id}/simpan", post(save))
}

#[derive(Template)]
#[template(path = "import/upload.html")]
struct UploadPage<'a> {
    user: Option<&'a CurrentUser>,
    error: Option<&'a str>,
}

/// The select of one field.
struct Choice {
    key: &'static str,
    label: &'static str,
    required: bool,
    column: Option<usize>,
}

#[derive(Template)]
#[template(path = "import/mapping.html")]
struct MappingPage<'a> {
    user: Option<&'a CurrentUser>,
    id: &'a str,
    filename: &'a str,
    rows: usize,
    /// Header and first value of every column.
    columns: &'a [String],
    choices: &'a [Choice],
    errors: &'a [String],
}

#[derive(Template)]
#[template(path = "import/preview.html")]
struct PreviewPage<'a> {
    user: Option<&'a CurrentUser>,
    id: &'a str,
    filename: &'a str,
    total: usize,
    ready: usize,
    failed: usize,
    errors: &'a [&'a RowResult],
    more_errors: usize,
    samples: &'a [&'a RowResult],
    more_samples: usize,
}

#[derive(Template)]
#[template(path = "import/done.html")]
struct DonePage<'a> {
    user: Option<&'a CurrentUser>,
    saved: &'a Saved,
}

/// What is known about an upload besides its content.
#[derive(Serialize, Deserialize)]
struct Sidecar {
    filename: String,
    /// Column by field key; `None` until chosen.
    mapping: Option<BTreeMap<String, usize>>,
}

struct Upload {
    sidecar: Sidecar,
    table: RawTable,
}

/// What saving did.
struct Saved {
    imported: usize,
    skipped: usize,
    /// Imported rows with a note about their guardian.
    noted: usize,
    classes: Vec<String>,
    rooms: Vec<String>,
    halaqahs: Vec<String>,
}

fn render(page: impl Template) -> Result<Response, AppError> {
    let html = page.render().map_err(anyhow::Error::from)?;
    Ok(Html(html).into_response())
}

fn upload_form(user: &CurrentUser, error: Option<&str>) -> Result<Response, AppError> {
    render(UploadPage {
        user: Some(user),
        error,
    })
}

/// The paths of an upload and its sidecar. `None` unless the id has the form
/// given out by [`new_id`], so that it cannot name any other file.
fn paths(state: &AppState, id: &str) -> Option<(PathBuf, PathBuf)> {
    let valid = id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    valid.then(|| {
        let uploads = &state.data_dir.uploads;
        (
            uploads.join(format!("{PREFIX}{id}")),
            uploads.join(format!("{PREFIX}{id}.json")),
        )
    })
}

fn new_id() -> String {
    format!("{:032x}", rand::random::<u128>())
}

/// Reads the file off the async threads, and gives the content back.
async fn parse_file(
    bytes: Vec<u8>,
    filename: String,
) -> Result<(Vec<u8>, Result<RawTable, ImportError>), AppError> {
    let parsed = tokio::task::spawn_blocking(move || {
        let table = parse::read(&bytes, &filename);
        (bytes, table)
    })
    .await
    .map_err(anyhow::Error::from)?;
    Ok(parsed)
}

async fn write_sidecar(path: &PathBuf, sidecar: &Sidecar) -> Result<(), AppError> {
    let text = serde_json::to_vec(sidecar).map_err(anyhow::Error::from)?;
    tokio::fs::write(path, text)
        .await
        .context("gagal menyimpan file impor")?;
    Ok(())
}

/// The content of a temporary file; `None` if it is gone.
async fn read_temp(path: &PathBuf) -> Result<Option<Vec<u8>>, AppError> {
    match tokio::fs::read(path).await {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(anyhow::Error::from(error)
            .context("gagal membaca file impor")
            .into()),
    }
}

/// The stored upload; `None` if there is none (any more).
async fn load(state: &AppState, id: &str) -> Result<Option<Upload>, AppError> {
    let Some((data, meta)) = paths(state, id) else {
        return Ok(None);
    };
    let (Some(bytes), Some(meta)) = (read_temp(&data).await?, read_temp(&meta).await?) else {
        return Ok(None);
    };
    let sidecar: Sidecar = serde_json::from_slice(&meta).map_err(anyhow::Error::from)?;
    let (_, table) = parse_file(bytes, sidecar.filename.clone()).await?;
    // It could be read when it was uploaded.
    let table = table.map_err(anyhow::Error::from)?;
    Ok(Some(Upload { sidecar, table }))
}

/// Deletes uploads that were never saved. Failures are only reported, as they
/// do not stop anyone from importing.
async fn delete_old_files(state: &AppState) {
    let result: std::io::Result<()> = async {
        let mut entries = tokio::fs::read_dir(&state.data_dir.uploads).await?;
        let now = SystemTime::now();
        while let Some(entry) = entries.next_entry().await? {
            if !entry.file_name().to_string_lossy().starts_with(PREFIX) {
                continue;
            }
            if let Err(error) = delete_if_old(&entry, now).await {
                say_error!("failed to delete {}: {error}", entry.path().display());
            }
        }
        Ok(())
    }
    .await;
    if let Err(error) = result {
        say_error!("failed to delete old import files: {error}");
    }
}

async fn delete_if_old(entry: &DirEntry, now: SystemTime) -> std::io::Result<()> {
    let modified = entry.metadata().await?.modified()?;
    if now.duration_since(modified).is_ok_and(|age| age > KEEP_FOR) {
        tokio::fs::remove_file(entry.path()).await?;
    }
    Ok(())
}

/// Where it is noted that an upload has been saved.
fn marker(data: &std::path::Path) -> PathBuf {
    data.with_extension("done")
}

/// The upload page, saying why the upload asked for is not there.
async fn gone(state: &AppState, user: &CurrentUser, id: &str) -> Result<Response, AppError> {
    let saved = match paths(state, id) {
        Some((data, _)) => tokio::fs::try_exists(marker(&data))
            .await
            .context("gagal membaca file impor")?,
        None => false,
    };
    upload_form(user, Some(if saved { ALREADY_SAVED } else { GONE }))
}

async fn upload_page(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    delete_old_files(&state).await;
    upload_form(&user, None)
}

/// The name and content of the `file` part, if one was chosen.
async fn read_upload(
    mut multipart: Multipart,
) -> Result<Option<(String, Vec<u8>)>, MultipartError> {
    while let Some(field) = multipart.next_field().await? {
        if field.name() != Some("file") {
            continue;
        }
        let filename = field.file_name().unwrap_or_default().to_owned();
        let content = field.bytes().await?.to_vec();
        // Browsers send an empty, nameless part when no file is chosen.
        return Ok((!filename.is_empty()).then_some((filename, content)));
    }
    Ok(None)
}

async fn upload(
    State(state): State<AppState>,
    user: CurrentUser,
    multipart: Multipart,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    let (filename, content) = match read_upload(multipart).await {
        Ok(Some(file)) => file,
        Ok(None) => return upload_form(&user, Some(NO_FILE)),
        Err(error) if error.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            return upload_form(&user, Some(&ImportError::TooLarge.to_string()));
        }
        Err(_) => return Err(AppError::BadRequest(UNREADABLE_FORM.into())),
    };
    // The end of a long name is kept, as it holds the extension.
    let skip = filename.chars().count().saturating_sub(MAX_NAME_CHARS);
    let filename: String = filename.chars().skip(skip).collect();
    let (content, table) = parse_file(content, filename.clone()).await?;
    if let Err(error) = table {
        return upload_form(&user, Some(&error.to_string()));
    }
    let id = new_id();
    let (data, meta) = paths(&state, &id).context("id impor tidak sah")?;
    tokio::fs::write(&data, content)
        .await
        .context("gagal menyimpan file impor")?;
    let sidecar = Sidecar {
        filename,
        mapping: None,
    };
    write_sidecar(&meta, &sidecar).await?;
    Ok(Redirect::to(&format!("/impor/{id}/kolom")).into_response())
}

/// A stored mapping, leaving out what does not fit the file.
fn from_keys(stored: &BTreeMap<String, usize>, columns: usize) -> Mapping {
    Field::ALL
        .into_iter()
        .filter_map(|field| {
            let column = *stored.get(field.key())?;
            (column < columns).then_some((field, column))
        })
        .collect()
}

fn to_keys(mapping: &Mapping) -> BTreeMap<String, usize> {
    mapping
        .iter()
        .map(|(field, &column)| (field.key().to_owned(), column))
        .collect()
}

/// What to fill the form with: the columns chosen for this upload, or else
/// those last saved for these headers, or else a guess.
async fn suggestion(state: &AppState, upload: &Upload) -> Result<Mapping, AppError> {
    let columns = upload.table.headers.len();
    if let Some(chosen) = &upload.sidecar.mapping {
        return Ok(from_keys(chosen, columns));
    }
    let stored: Option<String> =
        sqlx::query_scalar("SELECT mapping FROM import_mappings WHERE signature = ?")
            .bind(upload.table.signature())
            .fetch_optional(&state.pool)
            .await?;
    Ok(match stored {
        Some(stored) => {
            let stored = serde_json::from_str(&stored).map_err(anyhow::Error::from)?;
            from_keys(&stored, columns)
        }
        None => guess(&upload.table.headers),
    })
}

fn mapping_form(
    user: &CurrentUser,
    id: &str,
    upload: &Upload,
    mapping: &Mapping,
    errors: &[String],
) -> Result<Response, AppError> {
    let first = upload.table.rows.first();
    let columns: Vec<String> = upload
        .table
        .headers
        .iter()
        .enumerate()
        .map(|(index, header)| {
            let name = if header.is_empty() {
                format!("Kolom {}", index + 1)
            } else {
                header.clone()
            };
            match first.map(|row| row[index].as_str()) {
                Some(value) if !value.is_empty() => {
                    let value: String = value.chars().take(30).collect();
                    format!("{name} (contoh: {value})")
                }
                _ => name,
            }
        })
        .collect();
    let choices: Vec<Choice> = Field::ALL
        .into_iter()
        .map(|field| Choice {
            key: field.key(),
            label: field.label(),
            required: field.required(),
            column: mapping.get(&field).copied(),
        })
        .collect();
    render(MappingPage {
        user: Some(user),
        id,
        filename: &upload.sidecar.filename,
        rows: upload.table.rows.len(),
        columns: &columns,
        choices: &choices,
        errors,
    })
}

async fn columns_page(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    let Some(upload) = load(&state, &id).await? else {
        return gone(&state, &user, &id).await;
    };
    let mapping = suggestion(&state, &upload).await?;
    mapping_form(&user, &id, &upload, &mapping, &[])
}

async fn choose_columns(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<String>,
    Form(form): Form<HashMap<String, String>>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    let Some(mut upload) = load(&state, &id).await? else {
        return gone(&state, &user, &id).await;
    };
    let chosen: BTreeMap<String, usize> = form
        .into_iter()
        .filter_map(|(key, value)| Some((key, value.parse().ok()?)))
        .collect();
    let mapping = from_keys(&chosen, upload.table.headers.len());
    let mut errors: Vec<String> = Field::ALL
        .into_iter()
        .filter(|field| field.required() && !mapping.contains_key(field))
        .map(|field| format!("Kolom {} wajib dipilih", field.label()))
        .collect();
    let mut columns: Vec<usize> = mapping.values().copied().collect();
    columns.sort_unstable();
    columns.dedup();
    if columns.len() < mapping.len() {
        errors.push(COLUMN_TWICE.to_owned());
    }
    if !errors.is_empty() {
        return mapping_form(&user, &id, &upload, &mapping, &errors);
    }
    upload.sidecar.mapping = Some(to_keys(&mapping));
    let (_, meta) = paths(&state, &id).context("id impor tidak sah")?;
    write_sidecar(&meta, &upload.sidecar).await?;
    Ok(Redirect::to(&format!("/impor/{id}/pratinjau")).into_response())
}

/// The chosen columns of an upload, if they were chosen.
fn chosen_mapping(upload: &Upload) -> Option<Mapping> {
    let stored = upload.sidecar.mapping.as_ref()?;
    Some(from_keys(stored, upload.table.headers.len()))
}

fn columns_redirect(id: &str) -> Response {
    Redirect::to(&format!("/impor/{id}/kolom")).into_response()
}

async fn preview(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    let Some(upload) = load(&state, &id).await? else {
        return gone(&state, &user, &id).await;
    };
    let Some(mapping) = chosen_mapping(&upload) else {
        return Ok(columns_redirect(&id));
    };
    let results = validate::validate(&upload.table, &mapping, &state.pool).await?;
    let (mut ready, failed): (Vec<&RowResult>, Vec<&RowResult>) =
        results.iter().partition(|row| row.is_ready());
    // Rows with a note come first, so that the cap does not hide them.
    ready.sort_by_key(|row| row.note.is_none());
    render(PreviewPage {
        user: Some(&user),
        id: &id,
        filename: &upload.sidecar.filename,
        total: results.len(),
        ready: ready.len(),
        failed: failed.len(),
        errors: &failed[..failed.len().min(SHOWN_ERRORS)],
        more_errors: failed.len().saturating_sub(SHOWN_ERRORS),
        samples: &ready[..ready.len().min(SHOWN_READY)],
        more_samples: ready.len().saturating_sub(SHOWN_READY),
    })
}

/// The id of the class, room or halaqah, if the row names one. The names of
/// those added are collected.
async fn place(
    conn: &mut SqliteConnection,
    kind: MasterKind,
    name: Option<&str>,
    created: &mut Vec<String>,
) -> anyhow::Result<Option<i64>> {
    let Some(name) = name else {
        return Ok(None);
    };
    let (id, added) = master::find_or_create_in(conn, kind, name).await?;
    if added {
        created.push(name.to_owned());
    }
    Ok(Some(id))
}

/// Stores one checked row.
async fn save_row(
    conn: &mut SqliteConnection,
    values: &Values,
    saved: &mut Saved,
) -> anyhow::Result<()> {
    let class = values.class.as_deref();
    let room = values.room.as_deref();
    let halaqah = values.halaqah.as_deref();
    let input = santri::Input {
        nis: values.nis.clone(),
        full_name: values.full_name.clone(),
        gender: values.gender.clone(),
        birth_date: values.birth_date.clone(),
        address: values.address.clone(),
        class_id: place(conn, MasterKind::Class, class, &mut saved.classes).await?,
        room_id: place(conn, MasterKind::Room, room, &mut saved.rooms).await?,
        halaqah_id: place(conn, MasterKind::Halaqah, halaqah, &mut saved.halaqahs).await?,
        status: STATUSES[0].to_owned(),
        entry_date: values.entry_date.clone(),
    };
    let santri_id = santri::insert_in(conn, &input).await?;
    let Some(guardian) = &values.guardian else {
        return Ok(());
    };
    let wa_number = guardian.wa_number.as_deref();
    // Siblings, in this file or from before, share their guardian.
    let known = match wa_number {
        Some(wa) => wali::find_by_wa_in(conn, wa).await?,
        None => None,
    };
    let guardian_id = match known {
        Some(known) => known.id,
        None => wali::create_in(conn, &guardian.full_name, wa_number).await?,
    };
    wali::attach_in(conn, santri_id, guardian_id, guardian.relation, true).await?;
    Ok(())
}

/// Stores every row without errors, all or nothing. The rows are checked again
/// here, as the database may have changed since the preview.
async fn commit(
    state: &AppState,
    actor: i64,
    upload: &Upload,
    mapping: &Mapping,
) -> anyhow::Result<Saved> {
    let mut tx = state.pool.begin_with("BEGIN IMMEDIATE").await?;
    let existing = validate::existing(&mut tx).await?;
    let mut saved = Saved {
        imported: 0,
        skipped: 0,
        noted: 0,
        classes: Vec::new(),
        rooms: Vec::new(),
        halaqahs: Vec::new(),
    };
    for row in validate::check(&upload.table, mapping, &existing) {
        if !row.is_ready() {
            saved.skipped += 1;
            continue;
        }
        save_row(&mut tx, &row.values, &mut saved)
            .await
            .with_context(|| format!("gagal mengimpor baris {}", row.row_no))?;
        saved.imported += 1;
        saved.noted += usize::from(row.note.is_some());
    }
    sqlx::query(
        "INSERT INTO import_mappings(signature, mapping, updated_at) VALUES (?, ?, ?) \
         ON CONFLICT(signature) DO UPDATE SET mapping = excluded.mapping, \
         updated_at = excluded.updated_at",
    )
    .bind(upload.table.signature())
    .bind(serde_json::to_string(&to_keys(mapping))?)
    .bind(db::timestamp(time::OffsetDateTime::now_utc())?)
    .execute(&mut *tx)
    .await?;
    let detail = json!({
        "file": upload.sidecar.filename,
        "imported": saved.imported,
        "skipped": saved.skipped,
        "classes": saved.classes,
        "rooms": saved.rooms,
        "halaqahs": saved.halaqahs,
    });
    audit::log(&mut *tx, Some(actor), "import", "santri", None, detail).await?;
    tx.commit().await?;
    Ok(saved)
}

async fn save(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    let _saving = SAVING.lock().await;
    let Some(upload) = load(&state, &id).await? else {
        return gone(&state, &user, &id).await;
    };
    let Some(mapping) = chosen_mapping(&upload) else {
        return Ok(columns_redirect(&id));
    };
    let saved = commit(&state, user.id, &upload, &mapping).await?;
    let (data, meta) = paths(&state, &id).context("id impor tidak sah")?;
    // The import is stored, so a failure from here on is only reported.
    if let Err(error) = tokio::fs::write(marker(&data), b"").await {
        say_error!("failed to mark import {id} as saved: {error}");
    }
    for path in [data, meta] {
        // A file left behind is deleted after a day.
        if let Err(error) = tokio::fs::remove_file(&path).await {
            say_error!("failed to delete {}: {error}", path.display());
        }
    }
    render(DonePage {
        user: Some(&user),
        saved: &saved,
    })
}
