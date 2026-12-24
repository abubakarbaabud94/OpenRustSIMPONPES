//! The background task that makes the monthly bills, the recaps of hafalan and
//! the daily backup. Only the server starts it.

use std::sync::Arc;
use std::time::Duration;

use sqlx::SqlitePool;
use time::{Date, OffsetDateTime};
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;

use super::{billing, clock, settings};
use crate::backup;
use crate::config::DataDir;
use crate::wa::notify;

const EVERY: Duration = Duration::from_secs(60 * 60);

/// Does the due work now and every 60 minutes after, until `stop` is cancelled;
/// a run that has started is finished. Must be called within a tokio runtime.
pub fn spawn(pool: SqlitePool, data_dir: Arc<DataDir>, stop: CancellationToken) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(EVERY);
        // After the PC slept, one run is enough.
        interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                biased;
                () = stop.cancelled() => break,
                // The first tick is immediate.
                _ = interval.tick() => {}
            }
            // Read on every run, as the setting can be changed while the server
            // runs.
            match settings::zone(&pool).await {
                Ok(zone) => run_once(&pool, clock::local_today(zone)).await,
                Err(error) => eprintln!("failed to read the time zone: {error:?}"),
            }
            // After the bills, so that today's backup has them.
            if let Err(error) = backup::run_daily(&pool, &data_dir, OffsetDateTime::now_utc()).await
            {
                eprintln!("failed to back up: {error:?}");
            }
        }
    })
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
