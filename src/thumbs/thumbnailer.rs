//! The server's side of thumbnails: takes requests, feeds the helper one
//! image at a time, and looks after the helper.
//!
//! Nothing runs until the first request. Then one task serves the queue: it
//! starts a helper when there is work, stops it after a quiet spell, and
//! starts another if one dies. A file that made the helper fail is remembered
//! and not tried again, and helpers that keep failing pause thumbnails for a
//! while, so a broken setup cannot turn into an endless row of new processes.
//!
//! A request that is given up before its turn (it waited too long, or its
//! client went away) costs nothing: the job is skipped.

use std::{
    collections::VecDeque,
    ffi::OsString,
    io::{self, Read},
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

use tokio::{
    sync::{Notify, oneshot},
    task::JoinHandle,
    time::{sleep, timeout},
};
use tokio_util::sync::CancellationToken;

use super::{
    MAX_SOURCE_BYTES, MAX_WAIT,
    helper::{Helper, StartError},
    queue::{Failed, Key, Outcome, Queue},
    worker,
};

/// Waiting jobs; beyond it the oldest is given up.
const QUEUE_LIMIT: usize = 64;

/// Files remembered as not worth trying again.
const FAILED_MEMORY: usize = 512;

/// A helper without work for this long is stopped, to free its memory.
const IDLE_EXIT: Duration = Duration::from_secs(5 * 60);

/// Time a new helper has to say hello.
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);

/// Longest one job may take, for a helper that stopped responding. Generous:
/// at the lowest priority on a busy machine a job can be slow. A decoder in a
/// loop is caught much sooner by the helper's own CPU budget.
const JOB_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// This many helper failures within [`FAILURE_WINDOW`] pause thumbnails for
/// [`FAILURE_PAUSE`].
const FAILURE_LIMIT: usize = 5;
const FAILURE_WINDOW: Duration = Duration::from_secs(10 * 60);
const FAILURE_PAUSE: Duration = Duration::from_secs(10 * 60);

/// How to run the helper. The default is what the server uses; tests choose
/// their own program and shorter times.
pub struct ThumbnailerConfig {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub idle_exit: Duration,
    pub hello_timeout: Duration,
    pub job_timeout: Duration,
    /// Longest a request waits for its thumbnail.
    pub max_wait: Duration,
}

impl Default for ThumbnailerConfig {
    fn default() -> Self {
        Self {
            program: own_program(),
            args: vec!["thumbnail-worker".into()],
            idle_exit: IDLE_EXIT,
            hello_timeout: HELLO_TIMEOUT,
            job_timeout: JOB_TIMEOUT,
            max_wait: MAX_WAIT,
        }
    }
}

/// The program this process runs.
fn own_program() -> PathBuf {
    // On Linux this link starts the running program even after an update has
    // put a new file in its place. Elsewhere the path may then hold the new
    // release, which the helper's hello reveals.
    #[cfg(target_os = "linux")]
    {
        let running = PathBuf::from("/proc/self/exe");
        if running.exists() {
            return running;
        }
    }
    std::env::current_exe().unwrap_or_else(|_| "nanocloud".into())
}

/// What the helper is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// No helper is running; one starts when there is work.
    Idle,
    Running {
        pid: u32,
    },
    /// It failed too often; nothing is made until then.
    Paused {
        until: Instant,
    },
    /// The program file was replaced; only a restart helps.
    RestartNeeded,
}

pub struct Thumbnailer {
    shared: Arc<Shared>,
}

struct Shared {
    config: ThumbnailerConfig,
    state: Mutex<State>,
}

struct State {
    queue: Queue,
    failed: Failed,
    /// The task serving the queue, while there is one.
    dispatcher: Option<(Arc<Run>, JoinHandle<()>)>,
    /// When the recent helper failures happened.
    failures: VecDeque<Instant>,
    paused_until: Option<Instant>,
    replaced: bool,
    /// The server is stopping.
    closed: bool,
}

/// One dispatcher task, from its start until it is told to stop.
#[derive(Default)]
struct Run {
    wake: Notify,
    stop: CancellationToken,
    /// Process id of its helper; 0 = none.
    helper: AtomicU32,
}

impl Thumbnailer {
    pub fn new(config: ThumbnailerConfig) -> Self {
        let state = State {
            queue: Queue::new(QUEUE_LIMIT),
            failed: Failed::new(FAILED_MEMORY),
            dispatcher: None,
            failures: VecDeque::new(),
            paused_until: None,
            replaced: false,
            closed: false,
        };
        Self {
            shared: Arc::new(Shared {
                config,
                state: Mutex::new(state),
            }),
        }
    }

    /// The thumbnail of one file, or why there is none. Waits for its turn.
    /// `name` is how log messages call the file.
    pub async fn thumbnail(&self, key: Key, name: String) -> Outcome {
        let answer = {
            let mut state = self.shared.state();
            if state.replaced {
                return Outcome::RestartNeeded;
            }
            if state.closed || state.paused().is_some() {
                return Outcome::Busy;
            }
            if state.failed.contains(&key) {
                return Outcome::NoThumbnail;
            }
            let (waiter, answer) = oneshot::channel();
            state.queue.push(key, name, waiter);
            let (run, _) = state.dispatcher.get_or_insert_with(|| {
                let run = Arc::new(Run::default());
                let task = tokio::spawn(Arc::clone(&self.shared).dispatch(Arc::clone(&run)));
                (run, task)
            });
            run.wake.notify_one();
            answer
        };
        match timeout(self.shared.config.max_wait, answer).await {
            Ok(Ok(outcome)) => outcome,
            // It waited too long, or the job was given up.
            _ => Outcome::Busy,
        }
    }

    pub fn status(&self) -> Status {
        let state = self.shared.state();
        if state.replaced {
            return Status::RestartNeeded;
        }
        if let Some(until) = state.paused() {
            return Status::Paused { until };
        }
        match &state.dispatcher {
            Some((run, _)) => match run.helper.load(Ordering::Relaxed) {
                0 => Status::Idle,
                pid => Status::Running { pid },
            },
            None => Status::Idle,
        }
    }

    /// Gives up all waiting requests and stops the helper, for when
    /// thumbnails are switched off. A later request starts over, also after a
    /// pause.
    pub async fn switch_off(&self) {
        let task = {
            let mut state = self.shared.state();
            state.failures.clear();
            state.paused_until = None;
            state.stop_dispatcher()
        };
        finished(task).await;
    }

    /// For the server's shutdown: like [`Self::switch_off`], and later
    /// requests are turned away.
    pub async fn shut_down(&self) {
        let task = {
            let mut state = self.shared.state();
            state.closed = true;
            state.stop_dispatcher()
        };
        finished(task).await;
    }
}

async fn finished(task: Option<JoinHandle<()>>) {
    if let Some(task) = task
        && let Err(error) = task.await
    {
        tracing::warn!(%error, "the thumbnail task ended abnormally");
    }
}

impl State {
    fn stop_dispatcher(&mut self) -> Option<JoinHandle<()>> {
        self.queue.clear(&Outcome::Busy);
        self.dispatcher.take().map(|(run, task)| {
            run.stop.cancel();
            task
        })
    }

    /// Until when thumbnails are paused.
    fn paused(&self) -> Option<Instant> {
        self.paused_until.filter(|&until| Instant::now() < until)
    }

    /// Notes a helper failure; too many in a short time pause thumbnails.
    fn count_failure(&mut self) {
        let now = Instant::now();
        self.failures.push_back(now);
        while self
            .failures
            .front()
            .is_some_and(|&at| now.duration_since(at) > FAILURE_WINDOW)
        {
            self.failures.pop_front();
        }
        if self.failures.len() >= FAILURE_LIMIT {
            self.failures.clear();
            self.paused_until = Some(now + FAILURE_PAUSE);
            tracing::error!(
                "thumbnails are paused for {} minutes: the helper failed {FAILURE_LIMIT} times; \
                 see the warnings above",
                FAILURE_PAUSE.as_secs() / 60
            );
        }
    }
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        // Every change leaves the state usable, so a panic elsewhere while it
        // was held does not matter.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Serves the queue until `run` is stopped. After that it must not touch
    /// the queue: another task may be serving it by then.
    async fn dispatch(self: Arc<Self>, run: Arc<Run>) {
        let mut helper = None;
        loop {
            let job = {
                let mut state = self.state();
                if run.stop.is_cancelled() {
                    break;
                }
                state.queue.start_next()
            };
            let Some((key, name)) = job else {
                tokio::select! {
                    () = run.stop.cancelled() => break,
                    () = run.wake.notified() => {}
                    () = sleep(self.config.idle_exit), if helper.is_some() => {
                        retire(&mut helper, &run).await;
                    }
                }
                continue;
            };
            let outcome = tokio::select! {
                biased;
                () = run.stop.cancelled() => break,
                outcome = self.make(&run, &mut helper, key, &name) => outcome,
            };
            let mut state = self.state();
            if run.stop.is_cancelled() {
                break;
            }
            state.queue.finish(&outcome);
        }
        retire(&mut helper, &run).await;
    }

    /// Makes one thumbnail, starting a helper if none is running.
    async fn make(&self, run: &Run, helper: &mut Option<Helper>, key: Key, name: &str) -> Outcome {
        {
            // This may have changed while the job waited.
            let state = self.state();
            if state.replaced {
                return Outcome::RestartNeeded;
            }
            if state.paused().is_some() {
                return Outcome::Busy;
            }
        }
        // Read now, not when it was asked for, so waiting jobs hold no bytes.
        let path = key.path;
        let (key, image) = match tokio::task::spawn_blocking(move || read_source(path)).await {
            Ok(Ok(Some(source))) => source,
            Ok(Ok(None)) => return Outcome::NoThumbnail,
            Ok(Err(error)) => {
                tracing::debug!(file = name, %error, "could not read an image");
                return Outcome::Busy;
            }
            Err(_) => return Outcome::Busy,
        };
        if self.state().failed.contains(&key) {
            return Outcome::NoThumbnail;
        }

        if helper.as_mut().is_some_and(Helper::has_exited) {
            retire(helper, run).await;
        }
        let running = match helper {
            Some(running) => running,
            None => {
                let config = &self.config;
                match Helper::start(&config.program, &config.args, config.hello_timeout).await {
                    Ok(started) => {
                        run.helper.store(started.pid(), Ordering::Relaxed);
                        helper.insert(started)
                    }
                    Err(StartError::Replaced) => {
                        let mut state = self.state();
                        if !state.replaced {
                            state.replaced = true;
                            tracing::warn!(
                                "the NanoCloud program was replaced (an update?); restart \
                                 NanoCloud to get thumbnails back"
                            );
                        }
                        return Outcome::RestartNeeded;
                    }
                    Err(StartError::Failed(error)) => {
                        tracing::warn!(%error, "could not start the thumbnail helper");
                        self.state().count_failure();
                        return Outcome::Busy;
                    }
                }
            }
        };

        match timeout(self.config.job_timeout, running.render(&image)).await {
            Ok(Ok(Ok(thumb))) => Outcome::Thumb {
                thumb: Arc::new(thumb),
                size: key.size,
                mtime: key.mtime,
            },
            Ok(Ok(Err(reason))) => {
                tracing::debug!(file = name, %reason, "no thumbnail");
                self.state().failed.insert(key);
                Outcome::NoThumbnail
            }
            Ok(Err(error)) => {
                let status = retire(helper, run).await;
                let mut state = self.state();
                state.failed.insert(key);
                if status.and_then(|status| status.code()) == Some(worker::EXIT_OVER_BUDGET) {
                    tracing::warn!(
                        file = name,
                        "an image took too much CPU time; it gets no thumbnail"
                    );
                } else {
                    let status = status.map(|status| status.to_string());
                    tracing::warn!(
                        file = name,
                        %error,
                        status,
                        "the thumbnail helper failed on a file"
                    );
                    state.count_failure();
                }
                Outcome::NoThumbnail
            }
            Err(_) => {
                if let Some(stuck) = helper.take() {
                    stuck.kill().await;
                }
                run.helper.store(0, Ordering::Relaxed);
                // Not remembered: on a starved machine it is not the file's
                // fault.
                tracing::warn!(file = name, "the thumbnail helper stopped responding");
                Outcome::Busy
            }
        }
    }
}

/// Stops the helper, if there is one, and returns how it ended.
async fn retire(helper: &mut Option<Helper>, run: &Run) -> Option<std::process::ExitStatus> {
    let status = helper.take()?.stop().await;
    run.helper.store(0, Ordering::Relaxed);
    status
}

/// The file's content and the version it belongs to, or `None` when it is too
/// large.
fn read_source(path: PathBuf) -> io::Result<Option<(Key, Vec<u8>)>> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    // A pipe put where the image was must not hang the queue.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NONBLOCK);
    let file = options.open(&path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    if metadata.len() > MAX_SOURCE_BYTES {
        return Ok(None);
    }
    let mut data = Vec::with_capacity(metadata.len() as usize);
    // It may be growing.
    file.take(MAX_SOURCE_BYTES + 1).read_to_end(&mut data)?;
    if data.len() as u64 > MAX_SOURCE_BYTES {
        return Ok(None);
    }
    Ok(Some((Key::of(path, &metadata), data)))
}
