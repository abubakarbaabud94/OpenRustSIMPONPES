//! Adding, editing and unlinking guardians, for admins only. The list itself is
//! part of the santri page.

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use serde::Deserialize;

use super::{ChangeError, Choice, Consent, Guardian, RELATIONS, phone, wa_status_label};
use crate::app::AppState;
use crate::auth::{self, CurrentUser, Role};
use crate::error::AppError;
use crate::santri::{self, Santri};
use crate::wali;

const NAME_REQUIRED: &str = "Nama wajib diisi";
const RELATION_REQUIRED: &str = "Hubungan wajib dipilih";
const BAD_WA: &str = "Nomor WA tidak valid";
const WA_TAKEN: &str = "Nomor WA sudah dipakai wali lain";
const UNKNOWN_GUARDIAN: &str = "Wali tidak ditemukan";
const NUMBER_NEEDED: &str = "Isi nomor WA dulu";
const METHOD_NEEDED: &str = "Tulis cara persetujuan";
const METHOD_TOO_LONG: &str = "Cara persetujuan paling banyak 100 karakter";
const NEW_METHOD_NEEDED: &str = "Tulis cara persetujuan yang baru: wali sudah berhenti";
const NUMBER_CHANGED: &str = "Nomor WA berubah. Tulis cara persetujuan untuk nomor baru.";
const STALE: &str = "Data wali sudah berubah. Periksa lagi sebelum menyimpan.";

/// Query values of the santri page that ask for a notice about a guardian.
const NOTICE_KNOWN_NUMBER: &str = "nomor-terdaftar";
const NOTICE_ALREADY_LINKED: &str = "sudah-terhubung";
const NOTICE_KNOWN_AND_LINKED: &str = "nomor-sudah-terhubung";

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/santri/{id}/wali/baru", get(new_page).post(create))
        .route("/santri/{id}/wali/{gid}/utama", post(set_primary))
        .route("/santri/{id}/wali/{gid}/lepas", post(detach))
        .route("/wali/{id}/ubah", get(edit_page).post(update))
}

/// The message asked for by the query of the santri page, about one of the
/// santri's guardians.
pub fn notice(kind: &str, name: &str) -> Option<String> {
    let known = format!("Nomor ini sudah terdaftar atas nama {name}");
    match kind {
        NOTICE_KNOWN_NUMBER => Some(format!("{known}, wali dihubungkan")),
        NOTICE_KNOWN_AND_LINKED => Some(format!("{known}, wali sudah terhubung dengan santri ini")),
        NOTICE_ALREADY_LINKED => Some(format!("Wali {name} sudah terhubung dengan santri ini")),
        _ => None,
    }
}

/// The add and edit forms.
#[derive(Default, Deserialize)]
pub struct Fields {
    /// Set when linking a guardian found by the search.
    #[serde(default)]
    guardian_id: String,
    #[serde(default)]
    full_name: String,
    #[serde(default)]
    wa_number: String,
    #[serde(default)]
    relation: String,
    /// The checkbox is only sent when ticked.
    #[serde(default)]
    is_primary: Option<String>,
    #[serde(default)]
    opt_in: Option<String>,
    #[serde(default)]
    opt_in_method: String,
    /// The edit form as it was opened: `1` or `0` for the box, then the method
    /// and number. Only a form that shows the box sends them.
    #[serde(default)]
    opt_in_shown: Option<String>,
    #[serde(default)]
    opt_in_method_shown: String,
    #[serde(default)]
    wa_number_shown: Option<String>,
}

impl Fields {
    /// The name and normalized number, or the message for the form.
    fn person(&self) -> Result<(String, Option<String>), &'static str> {
        let full_name = self.full_name.trim();
        if full_name.is_empty() {
            return Err(NAME_REQUIRED);
        }
        let wa_number = match self.wa_number.trim() {
            "" => None,
            typed => Some(phone::normalize(typed).map_err(|_| BAD_WA)?),
        };
        Ok((full_name.to_owned(), wa_number))
    }

    fn consent(&self) -> Consent<'_> {
        let Some(shown) = &self.opt_in_shown else {
            return Consent::Unchanged;
        };
        let ticked = self.opt_in.is_some();
        let same_method = self.opt_in_method.trim() == self.opt_in_method_shown.trim();
        if ticked == (shown == "1") && (!ticked || same_method) {
            Consent::Kept { ticked }
        } else if ticked {
            Consent::Given(&self.opt_in_method)
        } else {
            Consent::Withdrawn
        }
    }

    /// The edit form of a guardian as stored.
    fn of(guardian: Guardian) -> Fields {
        // A consent that has ended is not offered to be saved again.
        let registered = guardian.wa_status == "terdaftar";
        let number = guardian.wa_number.unwrap_or_default();
        let method = guardian
            .opt_in_method
            .filter(|_| registered)
            .unwrap_or_default();
        Fields {
            full_name: guardian.full_name,
            wa_number: number.clone(),
            opt_in: registered.then(|| "1".to_owned()),
            opt_in_method: method.clone(),
            opt_in_shown: Some(if registered { "1" } else { "0" }.to_owned()),
            opt_in_method_shown: method,
            wa_number_shown: Some(number),
            ..Fields::default()
        }
    }

    fn choice(&self) -> Result<Choice, &'static str> {
        if !self.guardian_id.is_empty() {
            let id = self.guardian_id.parse().map_err(|_| UNKNOWN_GUARDIAN)?;
            return Ok(Choice::Existing(id));
        }
        let (full_name, wa_number) = self.person()?;
        Ok(Choice::New {
            full_name,
            wa_number,
        })
    }
}

#[derive(Template)]
#[template(path = "wali/form.html")]
struct FormPage<'a> {
    user: Option<&'a CurrentUser>,
    /// The santri the guardian is added to; `None` when editing.
    santri: Option<&'a Santri>,
    /// The id of the edited guardian.
    id: Option<i64>,
    /// The WhatsApp status of the edited guardian, in words.
    status: Option<&'a str>,
    /// The santri to go back to after editing.
    back: Option<i64>,
    fields: &'a Fields,
    relations: &'a [&'a str],
    /// The search for an existing guardian and what it found.
    q: &'a str,
    found: &'a [Guardian],
    error: Option<&'a str>,
}

impl FormPage<'_> {
    fn response(&self) -> Result<Response, AppError> {
        let html = self.render().map_err(anyhow::Error::from)?;
        Ok(Html(html).into_response())
    }
}

#[derive(Default, Deserialize)]
struct NewQuery {
    #[serde(default)]
    cari: String,
}

#[derive(Default, Deserialize)]
struct EditQuery {
    #[serde(default)]
    santri: String,
}

/// The message for the form, or the error page.
fn message(error: ChangeError) -> Result<&'static str, AppError> {
    match error {
        ChangeError::WaTaken => Ok(WA_TAKEN),
        ChangeError::NumberNeeded => Ok(NUMBER_NEEDED),
        ChangeError::MethodNeeded => Ok(METHOD_NEEDED),
        ChangeError::MethodTooLong => Ok(METHOD_TOO_LONG),
        ChangeError::NewMethodNeeded => Ok(NEW_METHOD_NEEDED),
        ChangeError::NumberChanged => Ok(NUMBER_CHANGED),
        ChangeError::Stale => Ok(STALE),
        ChangeError::UnknownGuardian => Ok(UNKNOWN_GUARDIAN),
        ChangeError::NotFound => Err(AppError::NotFound),
        ChangeError::Internal(error) => Err(error.into()),
    }
}

/// For the changes made with a single button.
fn refused(error: ChangeError) -> AppError {
    message(error).map_or_else(|error| error, |text| AppError::BadRequest(text.to_owned()))
}

fn santri_page(santri_id: i64) -> Response {
    Redirect::to(&format!("/santri/{santri_id}")).into_response()
}

async fn find_santri(state: &AppState, id: i64) -> Result<Santri, AppError> {
    santri::find(&state.pool, id)
        .await?
        .ok_or(AppError::NotFound)
}

async fn add_form(
    state: &AppState,
    user: &CurrentUser,
    santri: &Santri,
    q: &str,
    fields: &Fields,
    error: Option<&str>,
) -> Result<Response, AppError> {
    let found = wali::search(&state.pool, q).await?;
    FormPage {
        user: Some(user),
        santri: Some(santri),
        id: None,
        status: None,
        back: None,
        fields,
        relations: &RELATIONS,
        q: q.trim(),
        found: &found,
        error,
    }
    .response()
}

async fn new_page(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Query(query): Query<NewQuery>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    let santri = find_santri(&state, id).await?;
    add_form(
        &state,
        &user,
        &santri,
        &query.cari,
        &Fields::default(),
        None,
    )
    .await
}

async fn create(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Form(fields): Form<Fields>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    let santri = find_santri(&state, id).await?;
    let relation = fields.relation.as_str();
    let choice = if RELATIONS.contains(&relation) {
        fields.choice()
    } else {
        Err(RELATION_REQUIRED)
    };
    let error = match choice {
        Ok(choice) => {
            let is_primary = fields.is_primary.is_some();
            match wali::add(&state.pool, user.id, id, &choice, relation, is_primary).await {
                Ok(added) => {
                    let kind = match (added.known_number, added.linked) {
                        (true, true) => NOTICE_KNOWN_NUMBER,
                        (true, false) => NOTICE_KNOWN_AND_LINKED,
                        (false, false) => NOTICE_ALREADY_LINKED,
                        (false, true) => return Ok(santri_page(id)),
                    };
                    let url = format!(
                        "/santri/{id}?pemberitahuan={kind}&wali={}",
                        added.guardian_id
                    );
                    return Ok(Redirect::to(&url).into_response());
                }
                Err(error) => message(error)?,
            }
        }
        Err(error) => error,
    };
    add_form(&state, &user, &santri, "", &fields, Some(error)).await
}

fn edit_form(
    user: &CurrentUser,
    id: i64,
    status: &str,
    back: Option<i64>,
    fields: &Fields,
    error: Option<&str>,
) -> Result<Response, AppError> {
    FormPage {
        user: Some(user),
        santri: None,
        id: Some(id),
        status: Some(wa_status_label(status)),
        back,
        fields,
        relations: &RELATIONS,
        q: "",
        found: &[],
        error,
    }
    .response()
}

async fn edit_page(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Query(query): Query<EditQuery>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    let guardian = wali::find(&state.pool, id)
        .await?
        .ok_or(AppError::NotFound)?;
    let status = guardian.wa_status.clone();
    let fields = Fields::of(guardian);
    let back = query.santri.parse().ok();
    edit_form(&user, id, &status, back, &fields, None)
}

async fn update(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Query(query): Query<EditQuery>,
    Form(fields): Form<Fields>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    let guardian = wali::find(&state.pool, id)
        .await?
        .ok_or(AppError::NotFound)?;
    let back = query.santri.parse().ok();
    let error = match fields.person() {
        Ok((full_name, wa_number)) => {
            let saved = wali::update_with_consent(
                &state.pool,
                user.id,
                id,
                &full_name,
                wa_number.as_deref(),
                fields.wa_number_shown.as_deref(),
                fields.consent(),
            );
            match saved.await {
                Ok(()) => {
                    return Ok(match back {
                        Some(santri) => santri_page(santri),
                        None => Redirect::to("/santri").into_response(),
                    });
                }
                // What was typed is about data that is gone.
                Err(ChangeError::Stale) => {
                    let guardian = wali::find(&state.pool, id)
                        .await?
                        .ok_or(AppError::NotFound)?;
                    let status = guardian.wa_status.clone();
                    let fields = Fields::of(guardian);
                    return edit_form(&user, id, &status, back, &fields, Some(STALE));
                }
                Err(error) => message(error)?,
            }
        }
        Err(error) => error,
    };
    edit_form(&user, id, &guardian.wa_status, back, &fields, Some(error))
}

async fn set_primary(
    State(state): State<AppState>,
    user: CurrentUser,
    Path((id, gid)): Path<(i64, i64)>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    wali::set_primary(&state.pool, user.id, id, gid)
        .await
        .map_err(refused)?;
    Ok(santri_page(id))
}

async fn detach(
    State(state): State<AppState>,
    user: CurrentUser,
    Path((id, gid)): Path<(i64, i64)>,
) -> Result<Response, AppError> {
    auth::require(&user, &[Role::Admin])?;
    wali::detach(&state.pool, user.id, id, gid)
        .await
        .map_err(refused)?;
    Ok(santri_page(id))
}
