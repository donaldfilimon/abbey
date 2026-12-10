//! Bounded capture of a child process, with a hard stop when it overflows.
//!
//! The Unix execution path uses the supervisor instead, which owns process
//! groups, deadlines, and cooperative cancellation. This is the portable
//! path, and it is compiled — and tested — on every host, so the bound is
//! exercised wherever the gate runs rather than only on the one platform
//! that needs it.
//!
//! The overflow rule: a stream that crosses the limit is a failure, and a
//! failure must *stop* the child. A child that keeps writing after its limit
//! is exceeded would otherwise be waited on forever, so the run would hang
//! instead of returning the limit error.
//!
//! The deadline rule: a child that outlives its budget is killed and reported
//! as timed out, so a portable probe never waits forever on a stuck binary.

use super::MAX_CAPTURE_BYTES;
use anyhow::{Context, Result, bail};
use std::ffi::OsString;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

/// How often the parent checks whether the child exited or a stream overflowed.
const POLL_INTERVAL: Duration = Duration::from_millis(10);

/// Byte and wall-clock budgets for [`bounded_capture_with_deadline`].
#[allow(dead_code)]
pub(crate) struct CaptureLimits {
    pub deadline: Duration,
    pub stdout_bytes: usize,
    pub stderr_bytes: usize,
}

/// How a deadline-bounded capture finished.
#[allow(dead_code)]
pub(crate) enum CaptureOutcome {
    Exited { status: ExitStatus, stdout: Vec<u8> },
    TimedOut,
    StdoutLimit,
    StderrLimit,
}

/// Which stream crossed its byte budget.
#[derive(Clone, Copy)]
enum OverflowStream {
    Stdout,
    Stderr,
}

/// Run `agent` with `args`, capture both streams under the capture limit.
///
/// `#[allow(dead_code)]`: the Unix execution path uses the supervisor, so
/// outside a test this is reached only on the platforms that need the
/// portable path.
#[allow(dead_code)]
pub(super) fn bounded_capture_output(
    agent: &Path,
    args: &[String],
) -> Result<(ExitStatus, String, String)> {
    let mut child = Command::new(agent)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| super::argv::map_exec_err(e, agent))?;
    let mut stdout_pipe = child.stdout.take().context("agent stdout")?;
    let mut stderr_pipe = child.stderr.take().context("agent stderr")?;
    // The readers report an overflow to the parent, which then stops the
    // child instead of waiting for a process that will not stop writing.
    let (overflow_tx, overflow_rx) = channel::<()>();
    let stdout_thread = std::thread::spawn({
        let overflow = overflow_tx.clone();
        move || read_limited(&mut stdout_pipe, MAX_CAPTURE_BYTES, &overflow)
    });
    let stderr_thread = std::thread::spawn({
        let overflow = overflow_tx;
        move || read_limited(&mut stderr_pipe, MAX_CAPTURE_BYTES, &overflow)
    });
    let (status, killed_for_overflow) = wait_for_exit_or_overflow(&mut child, &overflow_rx);
    if killed_for_overflow {
        // The child was stopped mid-write, which is the failure this bound
        // exists to report. Its readers are not waited for: a pipe that a
        // surviving grandchild still holds open would keep them blocked, and
        // the run must report the limit rather than wait for a process tree
        // this path cannot stop (the Unix path stops the whole group; the
        // portable path has no equivalent).
        bail!("agent output exceeded the {MAX_CAPTURE_BYTES}-byte limit");
    }
    let (stdout, stdout_exceeded) = stdout_thread
        .join()
        .unwrap_or_else(|_| Err(std::io::Error::other("stdout reader")))?;
    let (stderr, stderr_exceeded) = stderr_thread
        .join()
        .unwrap_or_else(|_| Err(std::io::Error::other("stderr reader")))?;
    if stdout_exceeded || stderr_exceeded || killed_for_overflow {
        bail!("agent output exceeded the {MAX_CAPTURE_BYTES}-byte limit");
    }
    let status = status.context("agent exit status")?;
    Ok((
        status,
        String::from_utf8_lossy(&stdout).into_owned(),
        String::from_utf8_lossy(&stderr).into_owned(),
    ))
}

/// Run `program` with `args`, stopping on byte overflow or wall-clock deadline.
///
/// Compiled on every host so the portable Ollama probe (and its tests) share
/// one bound with the platforms that cannot use the Unix supervisor.
#[allow(dead_code)]
pub(crate) fn bounded_capture_with_deadline(
    program: &Path,
    args: &[OsString],
    limits: CaptureLimits,
) -> std::io::Result<CaptureOutcome> {
    let mut child = Command::new(program)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("child stdout"))?;
    let mut stderr_pipe = child
        .stderr
        .take()
        .ok_or_else(|| std::io::Error::other("child stderr"))?;
    let (overflow_tx, overflow_rx) = channel::<OverflowStream>();
    let stdout_limit = limits.stdout_bytes;
    let stderr_limit = limits.stderr_bytes;
    let stdout_thread = std::thread::spawn({
        let overflow = overflow_tx.clone();
        move || {
            let (buf, exceeded) = read_limited_named(
                &mut stdout_pipe,
                stdout_limit,
                &overflow,
                OverflowStream::Stdout,
            )?;
            Ok::<_, std::io::Error>((buf, exceeded))
        }
    });
    let stderr_thread = std::thread::spawn({
        let overflow = overflow_tx;
        move || {
            let (buf, exceeded) = read_limited_named(
                &mut stderr_pipe,
                stderr_limit,
                &overflow,
                OverflowStream::Stderr,
            )?;
            Ok::<_, std::io::Error>((buf, exceeded))
        }
    });
    let deadline = Instant::now() + limits.deadline;
    match wait_for_exit_overflow_or_deadline(&mut child, &overflow_rx, deadline) {
        DeadlineWait::TimedOut => Ok(CaptureOutcome::TimedOut),
        DeadlineWait::Overflow(OverflowStream::Stdout) => Ok(CaptureOutcome::StdoutLimit),
        DeadlineWait::Overflow(OverflowStream::Stderr) => Ok(CaptureOutcome::StderrLimit),
        DeadlineWait::WaitError => Err(std::io::Error::other("child wait")),
        DeadlineWait::Exited(status) => {
            // Descendants may still hold inherited pipes after the direct child
            // exits; keep reader joins under the same wall-clock deadline.
            if !wait_readers_until_deadline(&stdout_thread, &stderr_thread, deadline) {
                return Ok(CaptureOutcome::TimedOut);
            }
            let (stdout, stdout_exceeded) = stdout_thread
                .join()
                .unwrap_or_else(|_| Err(std::io::Error::other("stdout reader")))?;
            let (_stderr, stderr_exceeded) = stderr_thread
                .join()
                .unwrap_or_else(|_| Err(std::io::Error::other("stderr reader")))?;
            if stdout_exceeded {
                return Ok(CaptureOutcome::StdoutLimit);
            }
            if stderr_exceeded {
                return Ok(CaptureOutcome::StderrLimit);
            }
            Ok(CaptureOutcome::Exited { status, stdout })
        }
    }
}

/// Poll reader threads until both finish or `deadline` elapses.
///
/// Returns `false` when the deadline wins so the caller can report
/// [`CaptureOutcome::TimedOut`] without hanging on inherited pipes.
fn wait_readers_until_deadline(
    stdout: &std::thread::JoinHandle<std::io::Result<(Vec<u8>, bool)>>,
    stderr: &std::thread::JoinHandle<std::io::Result<(Vec<u8>, bool)>>,
    deadline: Instant,
) -> bool {
    loop {
        if stdout.is_finished() && stderr.is_finished() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// Wait for the child to exit, or stop it as soon as a stream overflows.
///
/// Returns the exit status when the child finished on its own, and `None`
/// when the child was killed because a stream crossed the limit.
fn wait_for_exit_or_overflow(
    child: &mut Child,
    overflow: &Receiver<()>,
) -> (Option<ExitStatus>, bool) {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return (Some(status), false),
            Ok(None) => {}
            Err(_) => return (None, false),
        }
        if overflow.try_recv().is_ok() {
            // The child is still writing past the bound: stop it, then let
            // the caller report the limit.
            let _ = child.kill();
            let _ = child.wait();
            return (None, true);
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

enum DeadlineWait {
    Exited(ExitStatus),
    Overflow(OverflowStream),
    TimedOut,
    WaitError,
}

/// Wait for exit, stream overflow, or the wall-clock deadline — kill and reap
/// on overflow or timeout so a stuck child cannot hang the caller.
fn wait_for_exit_overflow_or_deadline(
    child: &mut Child,
    overflow: &Receiver<OverflowStream>,
    deadline: Instant,
) -> DeadlineWait {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return DeadlineWait::Exited(status),
            Ok(None) => {}
            Err(_) => return DeadlineWait::WaitError,
        }
        if let Ok(stream) = overflow.try_recv() {
            let _ = child.kill();
            let _ = child.wait();
            return DeadlineWait::Overflow(stream);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return DeadlineWait::TimedOut;
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// Read up to `limit` bytes, then report an overflow to the parent.
///
/// The reader keeps draining after the limit so the child never blocks on a
/// full pipe, but it stops growing the buffer: the bytes past the limit are
/// dropped, not kept.
fn read_limited<R: std::io::Read>(
    reader: &mut R,
    limit: usize,
    overflow: &Sender<()>,
) -> std::io::Result<(Vec<u8>, bool)> {
    let mut buf = Vec::new();
    let mut tmp = [0_u8; 8192];
    let mut exceeded = false;
    loop {
        let n = reader.read(&mut tmp)?;
        if n == 0 {
            return Ok((buf, exceeded));
        }
        if exceeded {
            continue;
        }
        if buf.len().saturating_add(n) > limit {
            buf.extend_from_slice(&tmp[..limit.saturating_sub(buf.len())]);
            exceeded = true;
            // Tell the parent: the child has to be stopped, not waited on.
            let _ = overflow.send(());
            continue;
        }
        buf.extend_from_slice(&tmp[..n]);
    }
}

fn read_limited_named<R: std::io::Read>(
    reader: &mut R,
    limit: usize,
    overflow: &Sender<OverflowStream>,
    which: OverflowStream,
) -> std::io::Result<(Vec<u8>, bool)> {
    let mut buf = Vec::new();
    let mut tmp = [0_u8; 8192];
    let mut exceeded = false;
    loop {
        let n = reader.read(&mut tmp)?;
        if n == 0 {
            return Ok((buf, exceeded));
        }
        if exceeded {
            continue;
        }
        if buf.len().saturating_add(n) > limit {
            buf.extend_from_slice(&tmp[..limit.saturating_sub(buf.len())]);
            exceeded = true;
            // Tell the parent: the child has to be stopped, not waited on.
            let _ = overflow.send(which);
            continue;
        }
        buf.extend_from_slice(&tmp[..n]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    /// A child that writes without end: without a hard stop the capture
    /// waits for it forever.
    fn runaway() -> (String, Vec<String>) {
        (
            "/bin/sh".to_string(),
            vec![
                "-c".to_string(),
                "while :; do cat /dev/zero; done".to_string(),
            ],
        )
    }

    #[test]
    fn an_overflowing_child_is_stopped_instead_of_waited_on() {
        let (program, args) = runaway();
        let (sender, receiver) = channel::<Result<(ExitStatus, String, String)>>();
        let started = Instant::now();
        std::thread::spawn(move || {
            let _ = sender.send(bounded_capture_output(Path::new(&program), &args));
        });
        let outcome = receiver.recv_timeout(Duration::from_secs(20));
        assert!(
            outcome.is_ok(),
            "the capture never returned: an overflowing child was waited on"
        );
        let error = outcome.expect("result").expect_err("must fail");
        assert!(
            error.to_string().contains("exceeded"),
            "unexpected error: {error}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the capture took too long to stop the child"
        );
    }

    #[test]
    fn a_quiet_child_reports_its_output_and_status() {
        let program = "/bin/sh".to_string();
        let args = vec![
            "-c".to_string(),
            "printf 'out'; printf 'err' 1>&2; exit 3".to_string(),
        ];
        let (status, stdout, stderr) =
            bounded_capture_output(Path::new(&program), &args).expect("capture");
        assert_eq!(stdout, "out");
        assert_eq!(stderr, "err");
        assert_eq!(status.code(), Some(3));
    }

    #[cfg(unix)]
    #[test]
    fn a_child_that_outlives_its_deadline_is_stopped_and_reported_timed_out() {
        let started = Instant::now();
        let outcome = bounded_capture_with_deadline(
            Path::new("/bin/sleep"),
            &[OsString::from("30")],
            CaptureLimits {
                deadline: Duration::from_millis(200),
                stdout_bytes: 64 * 1024,
                stderr_bytes: 4 * 1024,
            },
        )
        .expect("spawn sleep");
        assert!(
            matches!(outcome, CaptureOutcome::TimedOut),
            "a child past its deadline must be TimedOut"
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "deadline stop took too long: {:?}",
            started.elapsed()
        );
    }

    #[cfg(unix)]
    #[test]
    fn inherited_pipes_after_direct_child_exit_still_respect_the_deadline() {
        // Wrapper exits immediately while a descendant keeps stdout open.
        let started = Instant::now();
        let outcome = bounded_capture_with_deadline(
            Path::new("/bin/sh"),
            &[
                OsString::from("-c"),
                OsString::from("(exec sleep 30) & exit 0"),
            ],
            CaptureLimits {
                deadline: Duration::from_millis(300),
                stdout_bytes: 64 * 1024,
                stderr_bytes: 4 * 1024,
            },
        )
        .expect("spawn wrapper");
        assert!(
            matches!(outcome, CaptureOutcome::TimedOut),
            "descendant-held pipes must not hang past the deadline"
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "inherited-pipe hang took too long: {:?}",
            started.elapsed()
        );
    }
}
