//! The background task that makes the monthly bills and the recaps of hafalan.
//! Only the server starts it.

use std::time::Duration;

use sqlx::SqlitePool;
use time::Date;
use tokio::time::MissedTickBehavior;

use super::{billing, clock, settings};
use crate::wa::notify;

const EVERY: Duration = Duration::from_secs(60 * 60);

/// Does the due work now and every 60 minutes after. Must be called within a
/// tokio runtime.
pub fn spawn(pool: SqlitePool) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(EVERY);
        // After the PC slept, one run is enough.
        interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            // The first tick is immediate.
            interval.tick().await;
            // Read on every run, as the setting can be changed while the server
            // runs.
            match settings::zone(&pool).await {
                Ok(zone) => run_once(&pool, clock::local_today(zone)).await,
                Err(error) => eprintln!("failed to read the time zone: {error:?}"),
            }
        }
    });
}

/// Makes what is due on `today`. A failure is logged, does not stop the other
/// work, and is tried again at the next run.
pub async fn run_once(pool: &SqlitePool, today: Date) {
    if let Err(error) = billing::generate_due(pool, today).await {
        eprintln!("failed to create monthly bills: {error:?}");
    }
    if let Err(error) = notify::hafalan_due(pool, today).await {
        eprintln!("failed to queue the hafalan recaps: {error:?}");
    }
}
