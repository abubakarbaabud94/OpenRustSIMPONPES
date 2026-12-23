//! WhatsApp messages to guardians: settings, message texts, the queue of
//! outgoing messages and sending it, and receiving what guardians write.

pub mod inbox;
pub mod notify;
pub mod outbox;
pub mod registration;
pub mod routes;
pub mod settings;
pub mod template;
pub mod transport;
pub mod webhook;
pub mod worker;

use crate::auth::{self, CurrentUser, Role};
use crate::error::AppError;

/// The WhatsApp settings and the whole queue are for admins only.
pub fn require_wa_admin(user: &CurrentUser) -> Result<(), AppError> {
    auth::require(user, &[Role::Admin])
}
