//! The thumbnail helper: the process behind `nanocloud thumbnail-worker`,
//! which the server starts and talks to (see [`super::protocol`]).
//!
//! It turns one image after another into a thumbnail, at the lowest priority
//! the OS offers, and it cannot run away: if one image uses more than its CPU
//! budget, the process ends itself. It ends normally when the server closes
//! its input, which also happens when the server dies. It opens no files and
//! does no disk I/O.
//!
//! Its stdout is the channel to the server, so nothing else may be written
//! there; logs go to stderr.

use std::{
    io::{self, Read, Write},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::Duration,
};

use super::{protocol, render};

/// Exit code of a helper that stopped because one image used up its CPU
/// budget.
pub const EXIT_OVER_BUDGET: i32 = 3;

/// No job is running.
const IDLE: u64 = 0;

/// Serves requests until the input ends.
///
/// This lowers the priority of the whole process, so only the helper command
/// calls it.
pub fn run(input: impl Read, output: impl Write, cpu_budget: Duration) -> io::Result<()> {
    // First, while there is only one thread: on Linux the priority belongs
    // to a thread, and the threads it starts later inherit it.
    lower_priority();
    // Started through /proc/self/exe it would show as "exe" in `top`.
    #[cfg(target_os = "linux")]
    // SAFETY: the name is a NUL-terminated string; only this thread's name
    // changes.
    unsafe {
        libc::prctl(libc::PR_SET_NAME, c"nanocloud-thumb".as_ptr());
    }
    let job_started = Arc::new(AtomicU64::new(IDLE));
    watch(Arc::clone(&job_started), cpu_budget)?;
    serve(input, output, &job_started)
}

fn serve(mut input: impl Read, mut output: impl Write, job_started: &AtomicU64) -> io::Result<()> {
    protocol::write_hello(&mut output)?;
    output.flush()?;
    while let Some((id, data)) = protocol::read_request(&mut input)? {
        let started = cpu_time().as_nanos() as u64;
        job_started.store(started.max(IDLE + 1), Ordering::Relaxed);
        #[cfg(debug_assertions)]
        test_hooks(&data);
        let result = render::make(&data);
        job_started.store(IDLE, Ordering::Relaxed);
        protocol::write_response(&mut output, id, &result)?;
        output.flush()?;
    }
    Ok(())
}

/// Ends the process when one job has used more than `budget`: a decoder
/// caught in a loop. The budget is CPU time, not wall time, because at the
/// lowest priority a healthy job on a busy machine can take a long while.
fn watch(job_started: Arc<AtomicU64>, budget: Duration) -> io::Result<()> {
    thread::Builder::new()
        .name("watchdog".to_string())
        .spawn(move || {
            loop {
                thread::sleep(Duration::from_secs(1));
                let started = job_started.load(Ordering::Relaxed);
                if started != IDLE
                    && cpu_time().saturating_sub(Duration::from_nanos(started)) > budget
                {
                    std::process::exit(EXIT_OVER_BUDGET);
                }
            }
        })?;
    Ok(())
}

/// Lets tests make the helper fail the ways a decoder can. Not part of
/// release builds.
#[cfg(debug_assertions)]
fn test_hooks(data: &[u8]) {
    if data.starts_with(b"NC-TEST-ABORT") {
        std::process::abort();
    }
    if data.starts_with(b"NC-TEST-SPIN") {
        loop {
            std::hint::spin_loop();
        }
    }
}

#[cfg(unix)]
fn lower_priority() {
    // SAFETY: only changes the scheduling priority of this process.
    if unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, 19) } != 0 {
        tracing::debug!(error = %io::Error::last_os_error(), "could not lower the priority");
    }
}

#[cfg(windows)]
fn lower_priority() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, IDLE_PRIORITY_CLASS, SetPriorityClass,
    };
    // SAFETY: the current-process handle is always valid; only the
    // scheduling priority changes.
    if unsafe { SetPriorityClass(GetCurrentProcess(), IDLE_PRIORITY_CLASS) } == 0 {
        tracing::debug!(error = %io::Error::last_os_error(), "could not lower the priority");
    }
}

/// CPU time this process has used so far, in all its threads.
#[cfg(unix)]
fn cpu_time() -> Duration {
    // SAFETY: a zeroed timespec is valid, and the pointer is to one that
    // outlives the call.
    unsafe {
        let mut time: libc::timespec = std::mem::zeroed();
        if libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut time) != 0 {
            return Duration::ZERO;
        }
        Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
    }
}

/// CPU time this process has used so far, in all its threads.
#[cfg(windows)]
fn cpu_time() -> Duration {
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::Threading::{GetCurrentProcess, GetProcessTimes},
    };
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: the current-process handle is always valid, and the pointers
    // are to FILETIMEs that outlive the call.
    let done = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    };
    if done == 0 {
        return Duration::ZERO;
    }
    // FILETIME counts units of 100 ns.
    let units =
        |time: FILETIME| u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
    Duration::from_nanos((units(kernel) + units(user)) * 100)
}
