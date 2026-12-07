//! The janitor: periodic background housekeeping.
//!
//! One task wakes up every [`TICK`] and runs whichever jobs are due. Jobs are
//! short and independent; a failing job is logged and retried at its next
//! interval, it never stops the janitor.
//!
//! Later milestones add jobs here (expired sessions, stale uploads, login
//! throttle cleanup, audit log pruning).

use std::time::Duration;

use tokio::time::{Instant, MissedTickBehavior};
use tokio_util::sync::CancellationToken;

use crate::db::Db;

/// How often the janitor checks for due jobs.
const TICK: Duration = Duration::from_secs(60);

/// A housekeeping job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Job {
    /// Refresh SQLite's query-planner statistics.
    OptimizeDatabase,
}

impl Job {
    /// Every job, in the order they run when several are due.
    const ALL: &[Job] = &[Job::OptimizeDatabase];

    fn name(self) -> &'static str {
        match self {
            Job::OptimizeDatabase => "optimize database",
        }
    }

    /// How often the job runs.
    fn interval(self) -> Duration {
        match self {
            Job::OptimizeDatabase => Duration::from_secs(6 * 60 * 60),
        }
    }

    async fn run(self, db: &Db) -> anyhow::Result<()> {
        match self {
            Job::OptimizeDatabase => db.optimize().await?,
        }
        Ok(())
    }
}

/// Runs the janitor until `shutdown` is cancelled.
pub async fn run_janitor(db: Db, shutdown: CancellationToken) {
    // Each job first runs one full interval after startup: nothing is due
    // right after a (re)start.
    let started = Instant::now();
    let mut next_due: Vec<(Job, Instant)> = Job::ALL
        .iter()
        .map(|&job| (job, started + job.interval()))
        .collect();

    let mut ticker = tokio::time::interval(TICK);
    // After a long pause (e.g. a suspended laptop) run once, not in a burst.
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);

    loop {
        tokio::select! {
            () = shutdown.cancelled() => break,
            now = ticker.tick() => {
                for (job, due) in &mut next_due {
                    if now < *due {
                        continue;
                    }
                    tracing::debug!("janitor: running '{}'", job.name());
                    if let Err(err) = job.run(&db).await {
                        tracing::warn!("janitor: '{}' failed: {err:#}", job.name());
                    }
                    *due = now + job.interval();
                }
            }
        }
    }
    tracing::debug!("janitor stopped");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{OpenMode, open_writer};

    #[tokio::test]
    async fn janitor_stops_on_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        let db = Db::new(open_writer(&path, OpenMode::Create).unwrap(), &path);

        let shutdown = CancellationToken::new();
        let janitor = tokio::spawn(run_janitor(db, shutdown.clone()));
        shutdown.cancel();
        tokio::time::timeout(Duration::from_secs(5), janitor)
            .await
            .expect("janitor did not stop")
            .unwrap();
    }

    #[tokio::test]
    async fn every_job_runs_successfully() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        let db = Db::new(open_writer(&path, OpenMode::Create).unwrap(), &path);
        for job in Job::ALL {
            job.run(&db).await.unwrap();
        }
    }
}
