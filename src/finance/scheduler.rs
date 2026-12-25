//! The background task that makes the monthly bills, the recaps of hafalan and
//! the daily backup. Only the server starts it.

use std::sync::Arc;
use std::time::Duration;

use sqlx::SqlitePool;
use time::{Date, OffsetDateTime};
use tokio::task::{JoinError, JoinHandle, JoinSet};
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;

use super::{billing, clock, settings};
use crate::backup;
use crate::config::DataDir;
use crate::demo::limits;
use crate::wa::notify;

const EVERY: Duration = Duration::from_secs(60 * 60);

/// Does the due work now and every 60 minutes after, until `stop` is cancelled;
/// a run that has started is finished. Must be called within a tokio runtime.
pub fn spawn(
    pool: SqlitePool,
    data_dir: Arc<DataDir>,
    demo: bool,
    stop: CancellationToken,
) -> JoinHandle<()> {
    let of_backup = pool.clone();
    let work = move || {
        let pool = pool.clone();
        async move {
            // Read on every run, as the setting can be changed while the server
            // runs.
            match settings::zone(&pool).await {
                Ok(zone) => run_once(&pool, clock::local_today(zone)).await,
                Err(error) => say_error!("failed to read the time zone: {error:?}"),
            }
        }
    };
    let back_up = move || {
        let (pool, data_dir) = (of_backup.clone(), data_dir.clone());
        async move { back_up(&pool, &data_dir, demo).await }
    };
    tokio::spawn(run_every(EVERY, stop, work, back_up))
}

/// Makes the daily backup if it is due. A failure is logged and tried again at
/// the next run. The demo makes none while it is full.
pub async fn back_up(pool: &SqlitePool, data_dir: &DataDir, demo: bool) {
    if demo && limits::is_full(data_dir).await {
        say_error!("the demo is full, so today's backup is not made");
        return;
    }
    if let Err(error) = backup::run_daily(pool, data_dir, OffsetDateTime::now_utc()).await {
        say_error!("failed to back up: {error:?}");
    }
}

/// Runs `work` and then `back_up`, now and after each `every`. A backup can hang
/// on a drive that does not answer, so the work does not wait for it, and no
/// other one is begun until it ends. At a stop it is waited for; if this is
/// aborted, it is too.
async fn run_every<W, B>(
    every: Duration,
    stop: CancellationToken,
    work: impl Fn() -> W,
    back_up: impl Fn() -> B,
) where
    W: Future<Output = ()>,
    B: Future<Output = ()> + Send + 'static,
{
    // At most one; dropping this aborts it.
    let mut backups = JoinSet::new();
    let mut interval = tokio::time::interval(every);
    // After the PC slept, one run is enough.
    interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            biased;
            () = stop.cancelled() => break,
            // The first tick is immediate.
            _ = interval.tick() => {}
        }
        work().await;
        while let Some(ended) = backups.try_join_next() {
            log_failure(ended);
        }
        // After the bills, so that today's backup has them.
        if backups.is_empty() {
            backups.spawn(back_up());
        } else {
            say_error!("the backup before this one has not ended yet");
        }
    }
    while let Some(ended) = backups.join_next().await {
        log_failure(ended);
    }
}

fn log_failure(ended: Result<(), JoinError>) {
    if let Err(error) = ended {
        say_error!("the backup task failed: {error}");
    }
}

/// Makes what is due on `today`. A failure is logged, does not stop the other
/// work, and is tried again at the next run.
pub async fn run_once(pool: &SqlitePool, today: Date) {
    if let Err(error) = billing::generate_due(pool, today).await {
        say_error!("failed to create monthly bills: {error:?}");
    }
    if let Err(error) = notify::hafalan_due(pool, today).await {
        say_error!("failed to queue the hafalan recaps: {error:?}");
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::sync::Notify;
    use tokio::time::timeout;

    use super::*;

    const LIMIT: Duration = Duration::from_secs(10);

    #[tokio::test]
    async fn a_backup_that_hangs_does_not_stop_the_other_work() {
        let (works, backups) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let release = Arc::new(Notify::new());
        let stop = CancellationToken::new();
        let work = {
            let works = works.clone();
            move || {
                works.fetch_add(1, Ordering::SeqCst);
                std::future::ready(())
            }
        };
        let back_up = {
            let (backups, release) = (backups.clone(), release.clone());
            move || {
                backups.fetch_add(1, Ordering::SeqCst);
                let release = release.clone();
                async move { release.notified().await }
            }
        };
        let every = Duration::from_millis(10);
        let task = tokio::spawn(run_every(every, stop.clone(), work, back_up));
        let reach = async |count: &AtomicUsize, least| {
            let reached = async {
                while count.load(Ordering::SeqCst) < least {
                    tokio::time::sleep(every).await;
                }
            };
            timeout(LIMIT, reached).await.expect("goes on");
        };
        reach(&works, 5).await;
        assert_eq!(backups.load(Ordering::SeqCst), 1, "they do not pile up");

        // Once it ends there is a next one.
        release.notify_one();
        reach(&backups, 2).await;

        // A stop waits for the one that runs.
        stop.cancel();
        tokio::time::sleep(5 * every).await;
        assert!(!task.is_finished());
        release.notify_one();
        timeout(LIMIT, task).await.expect("ends").unwrap();
        assert_eq!(backups.load(Ordering::SeqCst), 2);
    }
}
