//! `nanocloud thumbnail-worker`: the process that makes thumbnails, started
//! by `nanocloud serve` (see [`crate::thumbs`]). It is not meant to be run
//! by hand, so the help does not list it.

use std::{io::IsTerminal, process::ExitCode, time::Duration};

use clap::Args;

use crate::thumbs;

#[derive(Debug, Args)]
pub struct ThumbnailWorkerArgs {
    /// CPU seconds one image may use.
    #[arg(long, default_value_t = thumbs::JOB_CPU_BUDGET.as_secs())]
    cpu_budget: u64,
}

pub fn run(args: &ThumbnailWorkerArgs) -> anyhow::Result<ExitCode> {
    let output = std::io::stdout();
    // The output is binary, and Windows treats a console's as text.
    if output.is_terminal() {
        eprintln!("thumbnail-worker is an internal command, started by `nanocloud serve`.");
        return Ok(ExitCode::from(2));
    }
    thumbs::worker::run(
        std::io::stdin().lock(),
        output.lock(),
        Duration::from_secs(args.cpu_budget),
    )?;
    Ok(ExitCode::SUCCESS)
}
