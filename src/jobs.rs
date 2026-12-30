//! The janitor: periodic background housekeeping.
//!
//! One task wakes up every [`TICK`] and runs whichever jobs are due. Jobs are
//! short and independent; a failing job is logged and retried at its next
//! interval, it never stops the janitor.

use std::time::Duration;

use tokio::time::{Instant, MissedTickBehavior};
use tokio_util::sync::CancellationToken;

use crate::{
    auth::session,
    clock,
    db::{audit, sessions, settings},
    state::AppState,
    upload,
};

/// How often the janitor checks for due jobs.
const TICK: Duration = Duration::from_secs(60);

/// A housekeeping job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Job {
    /// Delete sessions past their idle or absolute expiry.
    PurgeSessions,
    /// Forget login-throttle counters that have fully recovered.
    ThrottleCleanup,
    /// Refresh SQLite's query-planner statistics.
    OptimizeDatabase,
    /// End abandoned upload sessions and remove orphaned temp files.
    ExpireUploads,
    /// Remove audit log entries older than the configured retention.
    PruneAuditLog,
}

impl Job {
    /// Every job, in the order they run when several are due.
    const ALL: &[Job] = &[
        Job::PurgeSessions,
        Job::ThrottleCleanup,
        Job::OptimizeDatabase,
        Job::ExpireUploads,
        Job::PruneAuditLog,
    ];

    fn name(self) -> &'static str {
        match self {
            Job::PurgeSessions => "purge expired sessions",
            Job::ThrottleCleanup => "login throttle cleanup",
            Job::OptimizeDatabase => "optimize database",
            Job::ExpireUploads => "expire stale uploads",
            Job::PruneAuditLog => "prune audit log",
        }
    }

    /// How often the job runs.
    fn interval(self) -> Duration {
        match self {
            Job::PurgeSessions => Duration::from_secs(60 * 60),
            Job::ThrottleCleanup => Duration::from_secs(10 * 60),
            Job::OptimizeDatabase => Duration::from_secs(6 * 60 * 60),
            Job::ExpireUploads => Duration::from_secs(15 * 60),
            Job::PruneAuditLog => Duration::from_secs(24 * 60 * 60),
        }
    }

    async fn run(self, state: &AppState) -> anyhow::Result<()> {
        match self {
            Job::PurgeSessions => {
                let now = clock::now_unix();
                let idle_cutoff = now - session::IDLE_TIMEOUT.as_secs() as i64;
                let purged = state
                    .db
                    .write(move |tx| sessions::purge_expired(tx, now, idle_cutoff))
                    .await?;
                if purged > 0 {
                    tracing::debug!("janitor: removed {purged} expired session(s)");
                }
            }
            Job::ThrottleCleanup => {
                state.throttle.collect_garbage();
            }
            Job::OptimizeDatabase => state.db.optimize().await?,
            Job::ExpireUploads => {
                let expired = upload::session::expire_stale(state).await?;
                let orphans = upload::session::remove_orphans(state).await?;
                if expired + orphans > 0 {
                    tracing::info!(
                        "janitor: removed {expired} stale upload(s) and {orphans} orphaned temp file(s)"
                    );
                }
            }
            Job::PruneAuditLog => {
                let pruned = state
                    .db
                    .write(|tx| -> rusqlite::Result<usize> {
                        // 0 days means "keep forever".
                        let days = settings::AUDIT_RETENTION_DAYS.get(tx)?;
                        if days == 0 {
                            return Ok(0);
                        }
                        let age = i64::try_from(days * 24 * 60 * 60).unwrap_or(i64::MAX);
                        audit::prune(tx, clock::now_unix().saturating_sub(age))
                    })
                    .await?;
                if pruned > 0 {
                    tracing::info!("janitor: removed {pruned} old audit log entries");
                }
            }
        }
        Ok(())
    }
}

/// Runs the janitor until `shutdown` is cancelled.
pub async fn run_janitor(state: AppState, shutdown: CancellationToken) {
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
                    if let Err(err) = job.run(&state).await {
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
    use crate::{bootstrap, config::Overrides};

    fn state() -> (tempfile::TempDir, AppState) {
        let dir = tempfile::tempdir().unwrap();
        let (state, _) = bootstrap::bootstrap(dir.path(), Overrides::default()).unwrap();
        (dir, state)
    }

    #[tokio::test]
    async fn background_jobs_stop_on_shutdown() {
        let (_dir, state) = state();
        let shutdown = CancellationToken::new();
        let janitor = tokio::spawn(run_janitor(state, shutdown.clone()));
        shutdown.cancel();
        tokio::time::timeout(Duration::from_secs(5), janitor)
            .await
            .expect("janitor did not stop")
            .unwrap();
    }

    #[tokio::test]
    async fn every_job_runs_successfully() {
        let (_dir, state) = state();
        for job in Job::ALL {
            job.run(&state).await.unwrap();
        }
    }

    #[tokio::test]
    async fn old_audit_entries_are_deleted() {
        let (_dir, state) = state();
        let now = clock::now_unix();
        let count = |state: &AppState| {
            let state = state.clone();
            async move {
                state
                    .db
                    .read(|conn| {
                        conn.query_row("SELECT count(*) FROM audit_log", [], |row| {
                            row.get::<_, i64>(0)
                        })
                    })
                    .await
                    .unwrap()
            }
        };
        state
            .db
            .write(move |tx| -> rusqlite::Result<()> {
                for ts in [now - 3 * 86_400, now - 60] {
                    tx.execute(
                        "INSERT INTO audit_log (ts, action) VALUES (?1, 'logout')",
                        [ts],
                    )?;
                }
                settings::AUDIT_RETENTION_DAYS.set(tx, &0)
            })
            .await
            .unwrap();

        // 0 keeps everything.
        Job::PruneAuditLog.run(&state).await.unwrap();
        assert_eq!(count(&state).await, 2);

        state
            .db
            .write(|tx| settings::AUDIT_RETENTION_DAYS.set(tx, &1))
            .await
            .unwrap();
        Job::PruneAuditLog.run(&state).await.unwrap();
        assert_eq!(count(&state).await, 1, "only the recent entry is left");
    }
}
