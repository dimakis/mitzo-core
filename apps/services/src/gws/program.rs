//! Running the `gws` program.

use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process_group};
use tokio::io::AsyncReadExt;
use tokio::process::{ChildStdout, Command};

/// The most of its output that is kept, in bytes.
pub(crate) const OUTPUT_MAX: usize = 2 << 20;

/// What it is given of this process's environment, which has no credential
/// ([`crate::boundary`]). It is what today's app gives it.
const ENVIRONMENT: &[&str] = &["HOME", "PATH", "TMPDIR"];

/// How it ended.
pub(super) struct Ran {
    /// Its exit code, unless a signal ended it.
    pub(super) code: Option<i32>,
    /// What it wrote to its standard output, up to [`OUTPUT_MAX`]. Its errors
    /// are there too, as JSON.
    pub(super) output: Vec<u8>,
    /// Whether there was more.
    pub(super) more: bool,
}

/// The codes with which a shell or `env` says that there is no such program, or
/// that it cannot be run. `gws` has neither.
const NO_PROGRAM: &[i32] = &[126, 127];

/// Why there is no such end.
pub(super) enum NotRun {
    /// It could not be started.
    Missing(String),
    /// It was started, and nobody can say how far it got.
    Unfinished(String),
}

/// The process group of a program that was started, which has what it started
/// too: the npm package of `gws` is a script that runs the real one. Dropped
/// before the end, all of it is killed.
struct Group(Option<Pid>);

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            // It fails only if nothing of the group is left.
            let _ = kill_process_group(pid, Signal::KILL);
        }
    }
}

/// Runs `program` in the directory `dir`, with no input. After `within` it is
/// killed, and also if this future is dropped. Its standard error is not read:
/// it can name what the command is about.
pub(super) async fn run<A: AsRef<OsStr>>(
    program: &Path,
    args: &[A],
    environment: &[(&str, &OsStr)],
    dir: &Path,
    within: Duration,
) -> Result<Ran, NotRun> {
    let inherited = ENVIRONMENT
        .iter()
        .filter_map(|name| std::env::var_os(name).map(|value| (*name, value)));
    let mut child = Command::new(program)
        .args(args)
        .env_clear()
        .envs(inherited)
        .envs(environment.iter().copied())
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| NotRun::Missing(format!("start {}: {e}", program.display())))?;
    let pid = child.id().and_then(|id| i32::try_from(id).ok());
    let mut group = Group(pid.and_then(Pid::from_raw));
    let Some(output) = child.stdout.take() else {
        unreachable!("its output is a pipe");
    };
    let ended = async {
        let ((output, more), status) = tokio::try_join!(kept(output), child.wait())?;
        Ok::<_, io::Error>(Ran {
            code: status.code(),
            output,
            more,
        })
    };
    match tokio::time::timeout(within, ended).await {
        Ok(Ok(ran)) => {
            group.0 = None;
            match ran.code.filter(|code| NO_PROGRAM.contains(code)) {
                Some(code) => Err(NotRun::Missing(format!(
                    "{} ended with {code}: something it needs, such as node, is not on PATH",
                    program.display()
                ))),
                None => Ok(ran),
            }
        }
        Ok(Err(e)) => Err(NotRun::Unfinished(format!("read its output: {e}"))),
        Err(_) => Err(NotRun::Unfinished("it took too long".into())),
    }
}

/// The start of what comes, and whether there was more. All of it is read, so
/// that the program is never held up.
async fn kept(mut output: ChildStdout) -> io::Result<(Vec<u8>, bool)> {
    let mut start = Vec::new();
    (&mut output)
        .take(OUTPUT_MAX as u64)
        .read_to_end(&mut start)
        .await?;
    let rest = tokio::io::copy(&mut output, &mut tokio::io::sink()).await?;
    Ok((start, rest > 0))
}
