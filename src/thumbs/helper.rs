//! The server's handle on one helper process: start it, give it one image at
//! a time, stop it. The process itself is [`super::worker`].

use std::{
    ffi::OsString,
    io,
    path::Path,
    process::{ExitStatus, Stdio},
    time::Duration,
};

use tokio::{
    process::{Child, ChildStdin, ChildStdout, Command},
    time::timeout,
};

use super::{
    protocol::{self, PROTOCOL},
    render::{RenderError, Thumb},
};
use crate::version;

/// How long a helper may take to end after its input is closed.
const STOP_TIMEOUT: Duration = Duration::from_secs(2);

pub struct Helper {
    child: Child,
    input: ChildStdin,
    output: ChildStdout,
    last_job: u32,
}

pub enum StartError {
    /// The helper is another release than this server: the program file was
    /// replaced.
    Replaced,
    Failed(io::Error),
}

impl From<io::Error> for StartError {
    fn from(error: io::Error) -> Self {
        Self::Failed(error)
    }
}

impl Helper {
    /// Starts `program` and waits for its hello.
    pub async fn start(
        program: &Path,
        args: &[OsString],
        hello_timeout: Duration,
    ) -> Result<Self, StartError> {
        let mut command = Command::new(program);
        command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            // Its log lines join the server's.
            .stderr(Stdio::inherit())
            .kill_on_drop(true);
        // A process group of its own, so that Ctrl-C in a terminal reaches
        // only the server, which then stops the helper in order. It does not
        // outlive a server that dies: its input ends then.
        #[cfg(unix)]
        command.arg0("nanocloud").process_group(0);
        #[cfg(windows)]
        {
            use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, IDLE_PRIORITY_CLASS};
            command.creation_flags(CREATE_NO_WINDOW | IDLE_PRIORITY_CLASS);
        }

        let mut child = command.spawn()?;
        let (Some(input), Some(mut output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(io::Error::other("the helper has no pipes").into());
        };
        let hello = timeout(hello_timeout, protocol::read_hello(&mut output))
            .await
            .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
        if hello.version != version::VERSION {
            return Err(StartError::Replaced);
        }
        if hello.protocol != PROTOCOL {
            return Err(io::Error::other("the helper speaks another protocol").into());
        }
        Ok(Self {
            child,
            input,
            output,
            last_job: 0,
        })
    }

    /// Its process id.
    pub fn pid(&self) -> u32 {
        self.child.id().unwrap_or_default()
    }

    /// Whether it has ended by itself, or was killed from outside.
    pub fn has_exited(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None))
    }

    /// Makes a thumbnail of `image`. An error means the helper failed and
    /// cannot be used any more.
    pub async fn render(&mut self, image: &[u8]) -> io::Result<Result<Thumb, RenderError>> {
        self.last_job = self.last_job.wrapping_add(1);
        protocol::write_request(&mut self.input, self.last_job, image).await?;
        let response = protocol::read_response(&mut self.output).await?;
        if response.id != self.last_job {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "answer to another job",
            ));
        }
        Ok(response.result)
    }

    /// Closes its pipes, which ends it, and kills it if it does not end in
    /// time. Returns how it ended.
    pub async fn stop(self) -> Option<ExitStatus> {
        let Self {
            mut child,
            input,
            output,
            ..
        } = self;
        drop((input, output));
        match timeout(STOP_TIMEOUT, child.wait()).await {
            Ok(status) => status.ok(),
            Err(_) => {
                // Also waits for it, so no zombie is left.
                if let Err(error) = child.kill().await {
                    tracing::warn!(%error, "could not stop the thumbnail helper");
                }
                None
            }
        }
    }

    /// For a helper that no longer responds.
    pub async fn kill(mut self) {
        if let Err(error) = self.child.kill().await {
            tracing::warn!(%error, "could not stop the thumbnail helper");
        }
    }
}
