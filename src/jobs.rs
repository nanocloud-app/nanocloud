//! The janitor: periodic background housekeeping.
//!
//! One task sleeps between *passes*, and each pass runs every [`Job`] once.
//! The first pass comes shortly after startup, so a machine that is often
//! restarted is still cleaned. After that, passes are as far apart as the
//! `upload_stale_hours` setting, at most a day: it is the only setting that
//! can ask for more than daily, and waking up costs more than the jobs do.
//!
//! Nothing here is urgent. A pass reclaims space; an expired session, say,
//! is refused whether or not it has been purged yet.

use std::time::Duration;

use tokio::{sync::Notify, time::Instant};
use tokio_util::sync::CancellationToken;

use crate::{
    auth::session,
    clock,
    db::{audit, sessions, settings},
    state::AppState,
    upload,
};

/// The first pass waits for startup to settle.
const FIRST_PASS_DELAY: Duration = Duration::from_secs(60);
/// The longest time between two passes, in hours.
const MAX_HOURS_BETWEEN_PASSES: u64 = 24;

/// Tells the janitor that the setting behind its schedule has changed.
#[derive(Debug, Default)]
pub struct JanitorSignal(Notify);

impl JanitorSignal {
    /// Makes the janitor plan its next pass again. Never blocks; a signal
    /// sent while a pass runs is handled after it.
    pub fn reschedule(&self) {
        self.0.notify_one();
    }

    /// Waits for [`Self::reschedule`].
    pub async fn rescheduled(&self) {
        self.0.notified().await;
    }
}

/// A housekeeping job. Jobs are independent and know nothing about timing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Job {
    /// Delete sessions past their idle or absolute expiry.
    PurgeSessions,
    /// End abandoned upload sessions and remove orphaned temp files.
    ExpireUploads,
    /// Remove audit log entries older than the configured retention.
    PruneAuditLog,
    /// Refresh SQLite's query-planner statistics.
    OptimizeDatabase,
}

impl Job {
    /// Every job, in the order a pass runs them: the query statistics are
    /// refreshed last, after the deletions.
    const ALL: &[Job] = &[
        Job::PurgeSessions,
        Job::ExpireUploads,
        Job::PruneAuditLog,
        Job::OptimizeDatabase,
    ];

    fn name(self) -> &'static str {
        match self {
            Job::PurgeSessions => "purge expired sessions",
            Job::ExpireUploads => "expire stale uploads",
            Job::PruneAuditLog => "prune audit log",
            Job::OptimizeDatabase => "optimize database",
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
            Job::OptimizeDatabase => state.db.optimize().await?,
        }
        Ok(())
    }
}

/// Runs every job once. A failing job is logged and tried again at the next
/// pass; it does not stop the others.
async fn run_pass(state: &AppState) {
    let started = Instant::now();
    for &job in Job::ALL {
        tracing::debug!("janitor: running '{}'", job.name());
        if let Err(err) = job.run(state).await {
            tracing::warn!("janitor: '{}' failed: {err:#}", job.name());
        }
    }
    tracing::debug!("janitor: pass finished in {:?}", started.elapsed());
}

/// The time between passes: as long as an unfinished upload is kept, so that
/// one is removed within twice that time, but at most a day.
fn pass_interval(upload_stale_hours: u64) -> Duration {
    // At least an hour: a hand-edited 0 must not make the janitor spin.
    let hours = upload_stale_hours.clamp(1, MAX_HOURS_BETWEEN_PASSES);
    Duration::from_secs(hours * 60 * 60)
}

/// [`pass_interval`] for the setting as it is now.
async fn current_interval(state: &AppState) -> Duration {
    let hours = state
        .db
        .read(|conn| settings::UPLOAD_STALE_HOURS.get(conn))
        .await
        .unwrap_or_else(|err: rusqlite::Error| {
            tracing::warn!("janitor: cannot read the upload expiry: {err}");
            // Unknown, so come back soon.
            0
        });
    pass_interval(hours)
}

/// Runs the janitor until `shutdown` is cancelled.
pub async fn run_janitor(state: AppState, shutdown: CancellationToken) {
    let mut next_pass = Instant::now() + FIRST_PASS_DELAY;
    tracing::debug!("janitor: first pass in {}s", FIRST_PASS_DELAY.as_secs());

    loop {
        tokio::select! {
            () = shutdown.cancelled() => break,
            () = tokio::time::sleep_until(next_pass) => {
                run_pass(&state).await;
                let interval = current_interval(&state).await;
                next_pass = Instant::now() + interval;
                tracing::debug!("janitor: next pass in {}h", interval.as_secs() / 3600);
            }
            () = state.janitor.rescheduled() => {
                // Only ever sooner, so that saving the settings again and
                // again cannot put a pass off.
                let interval = current_interval(&state).await;
                let sooner = Instant::now() + interval;
                if sooner < next_pass {
                    next_pass = sooner;
                    tracing::debug!(
                        "janitor: rescheduled, next pass in {}h",
                        interval.as_secs() / 3600
                    );
                } else {
                    tracing::debug!("janitor: schedule unchanged");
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

    async fn add_audit_entry(state: &AppState, age: Duration) {
        let ts = clock::now_unix() - age.as_secs() as i64;
        state
            .db
            .write(move |tx| {
                tx.execute(
                    "INSERT INTO audit_log (ts, action) VALUES (?1, 'logout')",
                    [ts],
                )
            })
            .await
            .unwrap();
    }

    async fn audit_entries(state: &AppState) -> i64 {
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

    /// Older than the default retention: the next pass deletes it.
    const EXPIRED: Duration = Duration::from_secs(200 * 24 * 60 * 60);
    const SECOND: Duration = Duration::from_secs(1);
    const HOUR: Duration = Duration::from_secs(60 * 60);

    #[test]
    fn passes_follow_the_upload_expiry_but_are_at_most_a_day_apart() {
        assert_eq!(pass_interval(1), HOUR);
        assert_eq!(pass_interval(6), 6 * HOUR);
        assert_eq!(pass_interval(720), 24 * HOUR);
        // A hand-edited 0 does not make the janitor spin.
        assert_eq!(pass_interval(0), HOUR);
    }

    // The schedule tests run on tokio's paused clock, which skips ahead only
    // while nothing, database work included, is running.

    #[tokio::test(start_paused = true)]
    async fn the_first_pass_runs_shortly_after_startup() {
        let (_dir, state) = state();
        add_audit_entry(&state, EXPIRED).await;
        tokio::spawn(run_janitor(state.clone(), CancellationToken::new()));

        tokio::time::sleep(FIRST_PASS_DELAY - SECOND).await;
        assert_eq!(audit_entries(&state).await, 1);
        tokio::time::sleep(2 * SECOND).await;
        assert_eq!(audit_entries(&state).await, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn a_shorter_upload_expiry_brings_the_next_pass_closer() {
        let (_dir, state) = state();
        tokio::spawn(run_janitor(state.clone(), CancellationToken::new()));
        tokio::time::sleep(FIRST_PASS_DELAY + SECOND).await;

        add_audit_entry(&state, EXPIRED).await;
        state
            .db
            .write(|tx| settings::UPLOAD_STALE_HOURS.set(tx, &1))
            .await
            .unwrap();
        state.janitor.reschedule();

        // Not at once, but an hour from now instead of a day.
        tokio::time::sleep(HOUR - SECOND).await;
        assert_eq!(audit_entries(&state).await, 1);
        tokio::time::sleep(2 * SECOND).await;
        assert_eq!(audit_entries(&state).await, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn rescheduling_never_puts_a_pass_off() {
        let (_dir, state) = state();
        tokio::spawn(run_janitor(state.clone(), CancellationToken::new()));
        tokio::time::sleep(FIRST_PASS_DELAY + SECOND).await;
        add_audit_entry(&state, EXPIRED).await;

        tokio::time::sleep(23 * HOUR).await;
        assert_eq!(audit_entries(&state).await, 1);
        state.janitor.reschedule();
        tokio::time::sleep(HOUR).await;
        assert_eq!(audit_entries(&state).await, 0);
    }

    #[tokio::test]
    async fn old_audit_entries_are_deleted() {
        let (_dir, state) = state();
        add_audit_entry(&state, 3 * 24 * HOUR).await;
        add_audit_entry(&state, 60 * SECOND).await;
        state
            .db
            .write(|tx| settings::AUDIT_RETENTION_DAYS.set(tx, &0))
            .await
            .unwrap();

        // 0 keeps everything.
        Job::PruneAuditLog.run(&state).await.unwrap();
        assert_eq!(audit_entries(&state).await, 2);

        state
            .db
            .write(|tx| settings::AUDIT_RETENTION_DAYS.set(tx, &1))
            .await
            .unwrap();
        Job::PruneAuditLog.run(&state).await.unwrap();
        assert_eq!(
            audit_entries(&state).await,
            1,
            "only the recent entry is left"
        );
    }
}
