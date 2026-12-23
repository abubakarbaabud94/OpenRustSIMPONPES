//! WhatsApp messages to guardians: settings and message texts.

pub mod routes;
pub mod settings;
pub mod template;

use crate::auth::{self, CurrentUser, Role};
use crate::error::AppError;

/// WhatsApp pages are for admins only.
pub fn require_wa_admin(user: &CurrentUser) -> Result<(), AppError> {
    auth::require(user, &[Role::Admin])
}
