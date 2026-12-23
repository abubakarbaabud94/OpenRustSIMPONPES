//! The pages under `/keuangan`, for admins and the treasurer only.

use askama::Template;
use axum::extract::{Path, State};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use serde::Deserialize;

use super::clock::Zone;
use super::require_finance;
use super::settings::{self, AccountInput, BankAccount};
use crate::app::AppState;
use crate::auth::CurrentUser;
use crate::error::AppError;

const SETTINGS_PATH: &str = "/keuangan/pengaturan";
const BAD_DAY: &str = "Tanggal pembuatan tagihan harus 1 sampai 28";
const BAD_ZONE: &str = "Pilih zona waktu dari daftar";

const ZONES: [(Zone, &str); 3] = [
    (Zone::Wib, "WIB (UTC+7)"),
    (Zone::Wita, "WITA (UTC+8)"),
    (Zone::Wit, "WIT (UTC+9)"),
];

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/keuangan", get(menu))
        .route(SETTINGS_PATH, get(settings_page).post(save_settings))
        .route(
            "/keuangan/rekening/baru",
            get(new_account_page).post(create_account),
        )
        .route(
            "/keuangan/rekening/{id}",
            get(edit_account_page).post(update_account),
        )
        .route(
            "/keuangan/rekening/{id}/nonaktifkan",
            post(deactivate_account),
        )
        .route("/keuangan/rekening/{id}/aktifkan", post(activate_account))
}

#[derive(Template)]
#[template(path = "keuangan/menu.html")]
struct MenuPage<'a> {
    user: Option<&'a CurrentUser>,
}

#[derive(Template)]
#[template(path = "keuangan/pengaturan.html")]
struct SettingsPage<'a> {
    user: Option<&'a CurrentUser>,
    fields: &'a GeneralFields,
    zones: &'a [(Zone, &'a str)],
    active: &'a [BankAccount],
    inactive: &'a [BankAccount],
    error: Option<&'a str>,
}

#[derive(Template)]
#[template(path = "keuangan/rekening_form.html")]
struct AccountPage<'a> {
    user: Option<&'a CurrentUser>,
    /// The edited account; `None` when adding one.
    target: Option<&'a BankAccount>,
    fields: &'a AccountFields,
    error: Option<&'a str>,
}

/// Text, so that nonsense gets a message on the form.
#[derive(Default, Deserialize)]
pub struct GeneralFields {
    #[serde(default)]
    billing_day: String,
    #[serde(default)]
    zone: String,
}

impl GeneralFields {
    fn input(&self) -> Result<(u8, Zone), &'static str> {
        let day = self
            .billing_day
            .trim()
            .parse()
            .ok()
            .filter(|day| (1..=28).contains(day))
            .ok_or(BAD_DAY)?;
        let zone = self.zone.parse().map_err(|_| BAD_ZONE)?;
        Ok((day, zone))
    }
}

#[derive(Default, Deserialize)]
pub struct AccountFields {
    #[serde(default)]
    bank_name: String,
    #[serde(default)]
    account_number: String,
    #[serde(default)]
    account_holder: String,
}

impl AccountFields {
    fn of(account: &BankAccount) -> Self {
        Self {
            bank_name: account.bank_name.clone(),
            account_number: account.account_number.clone(),
            account_holder: account.account_holder.clone(),
        }
    }

    fn input(&self) -> Result<AccountInput, &'static str> {
        AccountInput::new(&self.bank_name, &self.account_number, &self.account_holder)
    }
}

fn render(page: impl Template) -> Result<Response, AppError> {
    let html = page.render().map_err(anyhow::Error::from)?;
    Ok(Html(html).into_response())
}

async fn find(state: &AppState, id: i64) -> Result<BankAccount, AppError> {
    settings::find_account(&state.pool, id)
        .await?
        .ok_or(AppError::NotFound)
}

async fn menu(user: CurrentUser) -> Result<Response, AppError> {
    require_finance(&user)?;
    render(MenuPage { user: Some(&user) })
}

/// The settings page with `fields` in the general form.
async fn show_settings(
    state: &AppState,
    user: &CurrentUser,
    fields: &GeneralFields,
    error: Option<&str>,
) -> Result<Response, AppError> {
    let (active, inactive): (Vec<_>, Vec<_>) = settings::list_accounts(&state.pool, false)
        .await?
        .into_iter()
        .partition(|account| account.active);
    render(SettingsPage {
        user: Some(user),
        fields,
        zones: &ZONES,
        active: &active,
        inactive: &inactive,
        error,
    })
}

async fn settings_page(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    let fields = GeneralFields {
        billing_day: settings::billing_day(&state.pool).await?.to_string(),
        zone: settings::zone(&state.pool).await?.as_str().to_owned(),
    };
    show_settings(&state, &user, &fields, None).await
}

async fn save_settings(
    State(state): State<AppState>,
    user: CurrentUser,
    Form(fields): Form<GeneralFields>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    match fields.input() {
        Ok((day, zone)) => {
            settings::save_general(&state.pool, user.id, day, zone).await?;
            Ok(Redirect::to(SETTINGS_PATH).into_response())
        }
        Err(error) => show_settings(&state, &user, &fields, Some(error)).await,
    }
}

async fn new_account_page(user: CurrentUser) -> Result<Response, AppError> {
    require_finance(&user)?;
    render(AccountPage {
        user: Some(&user),
        target: None,
        fields: &AccountFields::default(),
        error: None,
    })
}

/// Stores the form, or shows it again with a message.
async fn submit_account(
    state: &AppState,
    user: &CurrentUser,
    target: Option<&BankAccount>,
    fields: &AccountFields,
) -> Result<Response, AppError> {
    match fields.input() {
        Ok(input) => {
            let id = target.map(|account| account.id);
            settings::save_account(&state.pool, user.id, id, &input)
                .await?
                .ok_or(AppError::NotFound)?;
            Ok(Redirect::to(SETTINGS_PATH).into_response())
        }
        Err(error) => render(AccountPage {
            user: Some(user),
            target,
            fields,
            error: Some(error),
        }),
    }
}

async fn create_account(
    State(state): State<AppState>,
    user: CurrentUser,
    Form(fields): Form<AccountFields>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    submit_account(&state, &user, None, &fields).await
}

async fn edit_account_page(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    let target = find(&state, id).await?;
    render(AccountPage {
        user: Some(&user),
        target: Some(&target),
        fields: &AccountFields::of(&target),
        error: None,
    })
}

async fn update_account(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Form(fields): Form<AccountFields>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    let target = find(&state, id).await?;
    submit_account(&state, &user, Some(&target), &fields).await
}

async fn set_active(
    state: &AppState,
    user: &CurrentUser,
    id: i64,
    active: bool,
) -> Result<Response, AppError> {
    require_finance(user)?;
    if !settings::set_account_active(&state.pool, user.id, id, active).await? {
        return Err(AppError::NotFound);
    }
    Ok(Redirect::to(SETTINGS_PATH).into_response())
}

async fn deactivate_account(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    set_active(&state, &user, id, false).await
}

async fn activate_account(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    set_active(&state, &user, id, true).await
}
