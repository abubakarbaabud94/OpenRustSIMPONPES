//! Hafalan (tahfidz): setoran and their settings.

pub mod rekap;
pub mod routes;
pub mod setoran;
pub mod settings;

use crate::auth::{self, CurrentUser, Role};
use crate::error::AppError;

/// Hafalan pages are for admins and ustadz only.
pub fn require_hafalan(user: &CurrentUser) -> Result<(), AppError> {
    auth::require(user, &[Role::Admin, Role::Ustadz])
}
