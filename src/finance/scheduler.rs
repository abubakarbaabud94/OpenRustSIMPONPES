//! The background task that makes the monthly bills. Only the server starts it.

use std::time::Duration;

use sqlx::SqlitePool;
use tokio::time::MissedTickBehavior;

use super::{billing, clock, settings};

const EVERY: Duration = Duration::from_secs(60 * 60);

/// Makes the due bills now and every 60 minutes after. A failed run is logged
/// and tried again at the next one. Must be called within a tokio runtime.
pub fn spawn(pool: SqlitePool) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(EVERY);
        // After the PC slept, one run is enough.
        interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            // The first tick is immediate.
            interval.tick().await;
            if let Err(error) = run(&pool).await {
                eprintln!("failed to create monthly bills: {error:?}");
            }
        }
    });
}

async fn run(pool: &SqlitePool) -> anyhow::Result<()> {
    // Read on every run, as the setting can be changed while the server runs.
    let zone = settings::zone(pool).await?;
    billing::generate_due(pool, clock::local_today(zone)).await?;
    Ok(())
}
