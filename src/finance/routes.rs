//! The pages under `/keuangan`, for admins and the treasurer only.

use askama::Template;
use axum::extract::{Path, State};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Form, Router};
use serde::Deserialize;

use super::clock::Zone;
use super::fees::{
    self, DiscountError, DiscountInput, FeeError, FeeInput, FeeType, Recurrence, StartQuestion,
};
use super::require_finance;
use super::settings::{self, AccountInput, BankAccount};
use super::{billing, clock, money};
use crate::app::AppState;
use crate::auth::CurrentUser;
use crate::error::AppError;
use crate::master;
use crate::santri::{self, Santri};

const SETTINGS_PATH: &str = "/keuangan/pengaturan";
const FEES_PATH: &str = "/keuangan/jenis";
const FEE_NAME_TAKEN: &str = "Jenis tagihan dengan nama ini sudah ada";
const UNKNOWN_CLASS: &str = "Kelas tidak ditemukan";
const CHOOSE_START: &str = "Pilih mulai menagih: bulan ini atau bulan depan";
const START_IS_SET: &str = "Mulai menagih sudah dipilih; jenis ini ikut jadwal yang sama. \
     Tekan Simpan lagi untuk menyimpannya.";
const BAD_DAY: &str = "Tanggal pembuatan tagihan harus 1 sampai 28";
const BAD_ZONE: &str = "Pilih zona waktu dari daftar";

const ZONES: [(Zone, &str); 3] = [
    (Zone::Wib, "WIB (UTC+7)"),
    (Zone::Wita, "WITA (UTC+8)"),
    (Zone::Wit, "WIT (UTC+9)"),
];

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/keuangan", get(super::report_routes::menu))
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
        .route(FEES_PATH, get(fee_list))
        .route("/keuangan/jenis/baru", get(new_fee_page).post(create_fee))
        .route("/keuangan/jenis/{id}", get(edit_fee_page).post(update_fee))
        .route(
            "/santri/{id}/potongan/baru",
            get(new_discount_page).post(create_discount),
        )
        .route("/santri/{id}/potongan/{did}/hapus", post(remove_discount))
        .merge(super::bill_routes::router())
        .merge(super::payment_routes::router())
        .merge(super::transfer_routes::router())
        .merge(super::report_routes::router())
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

pub(super) fn render(page: impl Template) -> Result<Response, AppError> {
    let html = page.render().map_err(anyhow::Error::from)?;
    Ok(Html(html).into_response())
}

async fn find(state: &AppState, id: i64) -> Result<BankAccount, AppError> {
    settings::find_account(&state.pool, id)
        .await?
        .ok_or(AppError::NotFound)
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

#[derive(Template)]
#[template(path = "keuangan/jenis_list.html")]
struct FeeListPage<'a> {
    user: Option<&'a CurrentUser>,
    fees: &'a [FeeRow],
}

struct FeeRow {
    id: i64,
    name: String,
    /// Amount, recurrence and scope.
    summary: String,
    active: bool,
}

#[derive(Template)]
#[template(path = "keuangan/jenis_form.html")]
struct FeePage<'a> {
    user: Option<&'a CurrentUser>,
    /// The edited fee type; `None` when adding one.
    id: Option<i64>,
    fields: &'a FeeFields,
    classes: &'a [ClassOption],
    /// Asked before the first monthly fee only.
    question: Option<StartQuestion>,
    error: Option<&'a str>,
}

struct ClassOption {
    id: i64,
    name: String,
    checked: bool,
}

/// The new and edit forms of a fee type.
#[derive(Default)]
pub struct FeeFields {
    name: String,
    default_amount: String,
    recurrence: String,
    gender: String,
    class_ids: Vec<String>,
    active: bool,
    /// The month to begin with, see [`StartQuestion`].
    start: String,
}

impl FeeFields {
    /// Read from name and value pairs, as `class_id` is sent once per ticked
    /// box. Unticked boxes are not sent.
    fn from_pairs(pairs: Vec<(String, String)>) -> Self {
        let mut fields = Self::default();
        for (name, value) in pairs {
            match name.as_str() {
                "name" => fields.name = value,
                "default_amount" => fields.default_amount = value,
                "recurrence" => fields.recurrence = value,
                "gender" => fields.gender = value,
                "class_id" => fields.class_ids.push(value),
                "active" => fields.active = true,
                "start" => fields.start = value,
                _ => {}
            }
        }
        fields
    }

    fn of(fee: &FeeType) -> Self {
        Self {
            name: fee.name.clone(),
            default_amount: money::format_number(fee.default_amount),
            recurrence: fee.recurrence.as_str().to_owned(),
            gender: fee.gender.clone().unwrap_or_default(),
            class_ids: fee.class_ids.iter().map(i64::to_string).collect(),
            active: fee.active,
            start: String::new(),
        }
    }

    fn input(&self) -> Result<FeeInput, &'static str> {
        let class_ids = self
            .class_ids
            .iter()
            .map(|id| id.parse())
            .collect::<Result<_, _>>()
            .map_err(|_| UNKNOWN_CLASS)?;
        FeeInput::new(
            &self.name,
            &self.default_amount,
            &self.recurrence,
            &self.gender,
            class_ids,
            self.active,
        )
    }
}

/// Who a fee is for, such as `Santri putri · Kelas 1A, 1B`.
fn scope_label(gender: Option<&str>, class_names: &[&str]) -> String {
    let gender = match gender {
        Some("L") => Some("Santri putra"),
        Some(_) => Some("Santri putri"),
        None => None,
    };
    let classes = (!class_names.is_empty()).then(|| format!("Kelas {}", class_names.join(", ")));
    match (gender, classes) {
        (None, None) => "Semua santri".to_owned(),
        (Some(gender), None) => gender.to_owned(),
        (None, Some(classes)) => classes,
        (Some(gender), Some(classes)) => format!("{gender} · {classes}"),
    }
}

async fn fee_list(State(state): State<AppState>, user: CurrentUser) -> Result<Response, AppError> {
    require_finance(&user)?;
    let classes = master::list_classes(&state.pool).await?;
    let rows: Vec<FeeRow> = fees::list(&state.pool)
        .await?
        .into_iter()
        .map(|fee| {
            // In the order of the class list, which is by name.
            let names: Vec<&str> = classes
                .iter()
                .filter(|(id, _)| fee.class_ids.contains(id))
                .map(|(_, name)| name.as_str())
                .collect();
            let summary = format!(
                "{} · {} · {}",
                money::format_rupiah(fee.default_amount),
                fee.recurrence.label(),
                scope_label(fee.gender.as_deref(), &names),
            );
            FeeRow {
                id: fee.id,
                name: fee.name,
                summary,
                active: fee.active,
            }
        })
        .collect();
    render(FeeListPage {
        user: Some(&user),
        fees: &rows,
    })
}

async fn show_fee_form(
    state: &AppState,
    user: &CurrentUser,
    id: Option<i64>,
    fields: &FeeFields,
    error: Option<&str>,
) -> Result<Response, AppError> {
    let classes: Vec<ClassOption> = master::list_classes(&state.pool)
        .await?
        .into_iter()
        .map(|(class, name)| ClassOption {
            id: class,
            name,
            checked: fields.class_ids.contains(&class.to_string()),
        })
        .collect();
    let question = match fields.recurrence.parse() {
        Ok(Recurrence::Sekali) => None,
        _ => fees::start_question(&state.pool).await?,
    };
    render(FeePage {
        user: Some(user),
        id,
        fields,
        classes: &classes,
        question,
        error,
    })
}

/// Stores the form, or shows it again with a message.
async fn submit_fee(
    state: &AppState,
    user: &CurrentUser,
    id: Option<i64>,
    fields: &FeeFields,
) -> Result<Response, AppError> {
    let error = match fields.input() {
        Ok(input) => match fees::save(&state.pool, user.id, id, input, Some(&fields.start)).await {
            Ok(_) => return Ok(Redirect::to(FEES_PATH).into_response()),
            Err(FeeError::NameTaken) => FEE_NAME_TAKEN,
            Err(FeeError::UnknownClass) => UNKNOWN_CLASS,
            Err(FeeError::ChooseStart) => CHOOSE_START,
            Err(FeeError::StartIsSet) => START_IS_SET,
            Err(FeeError::ClockWrong) => billing::CLOCK_WRONG,
            Err(FeeError::NotFound) => return Err(AppError::NotFound),
            Err(FeeError::Internal(error)) => return Err(error.into()),
        },
        Err(error) => error,
    };
    show_fee_form(state, user, id, fields, Some(error)).await
}

async fn new_fee_page(
    State(state): State<AppState>,
    user: CurrentUser,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    let fields = FeeFields {
        recurrence: Recurrence::Bulanan.as_str().to_owned(),
        active: true,
        ..FeeFields::default()
    };
    show_fee_form(&state, &user, None, &fields, None).await
}

async fn create_fee(
    State(state): State<AppState>,
    user: CurrentUser,
    Form(pairs): Form<Vec<(String, String)>>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    let mut fields = FeeFields::from_pairs(pairs);
    // A new fee type is always active; the form has no box for it.
    fields.active = true;
    submit_fee(&state, &user, None, &fields).await
}

async fn find_fee(state: &AppState, id: i64) -> Result<FeeType, AppError> {
    fees::find(&state.pool, id).await?.ok_or(AppError::NotFound)
}

async fn edit_fee_page(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    let fields = FeeFields::of(&find_fee(&state, id).await?);
    show_fee_form(&state, &user, Some(id), &fields, None).await
}

async fn update_fee(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Form(pairs): Form<Vec<(String, String)>>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    find_fee(&state, id).await?;
    submit_fee(&state, &user, Some(id), &FeeFields::from_pairs(pairs)).await
}

#[derive(Template)]
#[template(path = "keuangan/potongan_form.html")]
struct DiscountPage<'a> {
    user: Option<&'a CurrentUser>,
    santri: &'a Santri,
    /// The active fee types.
    fees: &'a [FeeType],
    fields: &'a DiscountFields,
    error: Option<&'a str>,
}

#[derive(Default, Deserialize)]
pub struct DiscountFields {
    #[serde(default)]
    fee_type_id: String,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    value: String,
    #[serde(default)]
    reason: String,
}

async fn find_santri(state: &AppState, id: i64) -> Result<Santri, AppError> {
    santri::find(&state.pool, id)
        .await?
        .ok_or(AppError::NotFound)
}

async fn show_discount_form(
    state: &AppState,
    user: &CurrentUser,
    santri: &Santri,
    fields: &DiscountFields,
    error: Option<&str>,
) -> Result<Response, AppError> {
    let mut active = fees::list(&state.pool).await?;
    active.retain(|fee| fee.active);
    render(DiscountPage {
        user: Some(user),
        santri,
        fees: &active,
        fields,
        error,
    })
}

async fn new_discount_page(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    let santri = find_santri(&state, id).await?;
    let fields = DiscountFields {
        kind: "nominal".to_owned(),
        ..DiscountFields::default()
    };
    show_discount_form(&state, &user, &santri, &fields, None).await
}

async fn create_discount(
    State(state): State<AppState>,
    user: CurrentUser,
    Path(id): Path<i64>,
    Form(fields): Form<DiscountFields>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    let santri = find_santri(&state, id).await?;
    let input = DiscountInput::new(
        &fields.fee_type_id,
        &fields.kind,
        &fields.value,
        &fields.reason,
    );
    let error = match input {
        Ok(input) => match fees::save_discount(&state.pool, user.id, id, input).await {
            Ok(_) => return Ok(Redirect::to(&format!("/santri/{id}")).into_response()),
            Err(DiscountError::SantriNotFound) => return Err(AppError::NotFound),
            Err(DiscountError::Internal(error)) => return Err(error.into()),
            Err(error) => error.message(),
        },
        Err(error) => Some(error),
    };
    show_discount_form(&state, &user, &santri, &fields, error).await
}

async fn remove_discount(
    State(state): State<AppState>,
    user: CurrentUser,
    Path((id, discount)): Path<(i64, i64)>,
) -> Result<Response, AppError> {
    require_finance(&user)?;
    // The discount has to be one of this santri's.
    let theirs = fees::discounts_for(&state.pool, id).await?;
    if !theirs.iter().any(|d| d.id == discount)
        || !fees::delete_discount(&state.pool, user.id, discount).await?
    {
        return Err(AppError::NotFound);
    }
    Ok(Redirect::to(&format!("/santri/{id}")).into_response())
}
