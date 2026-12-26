//! Finance: fees, bills, payments and reports.

mod bill_routes;
pub mod billing;
pub mod bills;
pub mod clock;
pub mod fees;
pub mod money;
mod payment_routes;
pub(crate) use payment_routes::date_label;
pub mod payments;
mod report_routes;
pub(crate) use report_routes::{download, text};
pub mod reports;
pub mod routes;
pub mod scheduler;
pub mod settings;
mod transfer_routes;
pub mod transfers;

pub(crate) use report_routes::{FinanceSection, santri_section};

use crate::auth::{self, CurrentUser, Role};
use crate::error::AppError;

/// Every finance page and figure is for admins and the treasurer only.
pub fn require_finance(user: &CurrentUser) -> Result<(), AppError> {
    auth::require(user, &[Role::Admin, Role::Bendahara])
}
