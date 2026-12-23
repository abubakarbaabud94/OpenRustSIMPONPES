//! WhatsApp messages to guardians: settings, message texts and the queue of
//! outgoing messages.

pub mod notify;
pub mod outbox;
pub mod routes;
pub mod settings;
pub mod template;

use crate::auth::{self, CurrentUser, Role};
use crate::error::AppError;

/// The WhatsApp settings and the whole queue are for admins only.
pub fn require_wa_admin(user: &CurrentUser) -> Result<(), AppError> {
    auth::require(user, &[Role::Admin])
}
