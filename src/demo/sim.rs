//! The stand-in for WhatsApp in the demo. It has no network client, so nothing
//! it is given can leave the program.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde_json::{Value, json};
use time::OffsetDateTime;

use crate::wa::transport::{Outgoing, SendError, Transport, TransportFuture};

/// How many photos are kept at most.
const MAX_PHOTOS: usize = 20;
const UNAVAILABLE: &str = "Tidak tersedia di mode demo";

#[derive(Default)]
pub struct SimTransport {
    /// The photos "sent" by guardians and not fetched yet, the oldest first.
    photos: Mutex<VecDeque<(String, Vec<u8>)>>,
}

impl SimTransport {
    fn photos(&self) -> MutexGuard<'_, VecDeque<(String, Vec<u8>)>> {
        self.photos.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps a photo until it is fetched, and returns its media id. The oldest
    /// one goes when there are too many.
    pub fn put_photo(&self, bytes: Vec<u8>) -> String {
        let id = format!("foto-demo-{:032x}", rand::random::<u128>());
        let mut photos = self.photos();
        if photos.len() >= MAX_PHOTOS {
            photos.pop_front();
        }
        photos.push_back((id.clone(), bytes));
        id
    }

    /// Drops all photos, when the messages they came with are gone.
    pub(super) fn forget_photos(&self) {
        self.photos().clear();
    }

    pub(super) fn take_photo(&self, id: &str) -> Option<Vec<u8>> {
        let mut photos = self.photos();
        let index = photos.iter().position(|(photo, _)| photo == id)?;
        photos.remove(index).map(|(_, bytes)| bytes)
    }
}

impl Transport for SimTransport {
    fn send<'a>(&'a self, _message: &'a Outgoing) -> TransportFuture<'a, String> {
        Box::pin(async { Ok(format!("wamid.demo-{:032x}", rand::random::<u128>())) })
    }

    fn download_media<'a>(&'a self, media_id: &'a str) -> TransportFuture<'a, Vec<u8>> {
        Box::pin(async move {
            self.take_photo(media_id)
                .ok_or_else(|| SendError::Fatal("Foto contoh sudah tidak ada".to_owned()))
        })
    }

    fn register<'a>(&'a self, _pin: &'a str) -> TransportFuture<'a, ()> {
        Box::pin(async { Err(SendError::Fatal(UNAVAILABLE.to_owned())) })
    }

    fn subscribe<'a>(&'a self) -> TransportFuture<'a, ()> {
        Box::pin(async { Err(SendError::Fatal(UNAVAILABLE.to_owned())) })
    }
}

/// A text of a guardian as Meta passes it on to the webhook.
pub fn text_payload(phone_number_id: &str, from: &str, body: &str, now: OffsetDateTime) -> Value {
    payload(phone_number_id, from, "text", json!({ "body": body }), now)
}

/// A photo of a guardian, kept by [`SimTransport::put_photo`], as Meta passes it
/// on.
pub fn image_payload(
    phone_number_id: &str,
    from: &str,
    media_id: &str,
    caption: &str,
    now: OffsetDateTime,
) -> Value {
    let image = json!({ "id": media_id, "caption": caption });
    payload(phone_number_id, from, "image", image, now)
}

fn payload(
    phone_number_id: &str,
    from: &str,
    kind: &str,
    content: Value,
    now: OffsetDateTime,
) -> Value {
    let message = json!({
        "id": format!("wamid.demo-masuk-{:032x}", rand::random::<u128>()),
        "from": from,
        "timestamp": now.unix_timestamp().to_string(),
        "type": kind,
        kind: content,
    });
    json!({
        "object": "whatsapp_business_account",
        "entry": [{ "changes": [{
            "field": "messages",
            "value": {
                "messaging_product": "whatsapp",
                "metadata": { "phone_number_id": phone_number_id },
                "messages": [message],
            },
        }] }],
    })
}

/// Gives the message the id of an earlier one, of which it is a repetition: the
/// webhook handles each id once.
pub(super) fn set_message_id(payload: &mut Value, id: String) {
    payload["entry"][0]["changes"][0]["value"]["messages"][0]["id"] = id.into();
}
