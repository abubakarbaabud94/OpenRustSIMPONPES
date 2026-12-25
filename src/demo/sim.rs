//! The stand-in for WhatsApp in the demo. It has no network client, so nothing
//! it is given can leave the program.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};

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

    fn take_photo(&self, id: &str) -> Option<Vec<u8>> {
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
