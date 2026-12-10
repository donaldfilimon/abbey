//! Ollama readiness probe: supervised on Unix, deadline-bounded portable capture off Unix.
//!
//! Split out of `backend.rs` so that file stays under the 800-line soft ceiling
//! while the portable probe (and its tests) compile on every host.

use super::bounded_capture::{CaptureLimits, CaptureOutcome, bounded_capture_with_deadline};
use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

/// True only when `ollama list` already contains `model`. Used to refuse
/// `ollama run`, which would otherwise pull a missing tag.
///
/// Retries once, but only when the probe failed to produce an answer at all.
/// Supervised spawns on self-hosted macOS CI can time out under parallel load
/// even when the binary is a local stub (see tip Gate flake on
/// `ollama_probe_checks_the_exact_requested_tag`). A clean `ollama list`
/// that simply does not name `model` is a real answer, so it is returned
/// immediately rather than paying a second spawn to re-derive it.
pub(crate) fn ollama_lists_model(path: &Path, model: &str) -> bool {
    if let Some(answer) = ollama_lists_model_once(path, model) {
        return answer;
    }
    std::thread::sleep(Duration::from_millis(50));
    ollama_lists_model_once(path, model).unwrap_or(false)
}

/// `Some(listed)` when `ollama list` ran to completion, `None` when the probe
/// was indeterminate (timed out, cancelled, overflowed a stream budget, or
/// failed to spawn) and is therefore worth retrying.
fn ollama_lists_model_once(path: &Path, model: &str) -> Option<bool> {
    #[cfg(unix)]
    {
        use crate::runtime::supervisor::{
            ProcessSpec, SupervisorLimits, SupervisorOutcome, run_with_checkpoint,
        };
        let spec = ProcessSpec::inherited(path.to_path_buf(), vec![OsString::from("list")]);
        let limits = SupervisorLimits {
            // 2s leaves headroom for a cold exec of the real `ollama` binary on a
            // busy self-hosted macOS runner; still short for interactive selection.
            // Note this bounds the child's own run, not teardown: `supervise` starts
            // the deadline after spawn returns and reaps under `terminate_grace`.
            timeout: Duration::from_millis(2_000),
            terminate_grace: Duration::from_millis(100),
            stdout_bytes: 64 * 1024,
            stderr_bytes: 4 * 1024,
            poll_interval: Duration::from_millis(10),
        };
        match run_with_checkpoint(&spec, &limits, || false) {
            Ok(SupervisorOutcome::Exited { status, stdout, .. }) => Some(listing_contains_model(
                status.success(),
                &stdout,
                model,
            )),
            // Truncation is deterministic for a given listing, so it is an answer,
            // not a transient miss: a retry would truncate identically.
            Ok(SupervisorOutcome::StdoutLimit | SupervisorOutcome::StderrLimit) => Some(false),
            Ok(SupervisorOutcome::TimedOut | SupervisorOutcome::Cancelled) | Err(_) => None,
        }
    }
    #[cfg(not(unix))]
    {
        ollama_lists_model_portable(path, model)
    }
}

/// Portable readiness probe used off Unix (and exercised on every host in tests).
///
/// Maps capture outcomes the same way the supervised branch maps supervisor
/// outcomes: a finished listing is parsed; a stream limit is a definitive
/// "not listed"; a timeout or spawn failure is indeterminate.
#[allow(dead_code)]
pub(crate) fn ollama_lists_model_portable(path: &Path, model: &str) -> Option<bool> {
    let limits = CaptureLimits {
        deadline: Duration::from_millis(2_000),
        stdout_bytes: 64 * 1024,
        stderr_bytes: 4 * 1024,
    };
    match bounded_capture_with_deadline(path, &[OsString::from("list")], limits) {
        Ok(CaptureOutcome::Exited { status, stdout }) => {
            Some(listing_contains_model(status.success(), &stdout, model))
        }
        Ok(CaptureOutcome::StdoutLimit | CaptureOutcome::StderrLimit) => Some(false),
        Ok(CaptureOutcome::TimedOut) | Err(_) => None,
    }
}

fn listing_contains_model(success: bool, stdout: &[u8], model: &str) -> bool {
    success
        && String::from_utf8_lossy(stdout)
            .lines()
            .skip(1)
            .any(|line| line.split_whitespace().next() == Some(model))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn ollama_probe_checks_the_exact_requested_tag() {
        use std::os::unix::fs::PermissionsExt as _;

        /// The probe's exact answer, retried while it stays indeterminate.
        ///
        /// `ollama_lists_model_once` separates "the tag is not listed" from
        /// "the probe could not complete inside its bounded window". The
        /// wrapper the backend uses collapses both into "not ready", so a
        /// loaded machine that pushes a trivial stub past that window would
        /// otherwise read as the wrong answer rather than as no answer.
        fn probe_answer(path: &std::path::Path, model: &str) -> bool {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            loop {
                match ollama_lists_model_once(path, model) {
                    Some(answer) => return answer,
                    None => {
                        assert!(
                            std::time::Instant::now() < deadline,
                            "the readiness probe stayed indeterminate"
                        );
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                }
            }
        }

        let path = std::env::temp_dir().join(format!(
            "abbey-ollama-probe-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        // `fs::write` truncates the existing inode in place, so the 0o700 set
        // after the first write carries over to the rewrite below.
        let write_stub = |body: &str| std::fs::write(&path, body).unwrap();
        let default_model = crate::models::OLLAMA_DEFAULT_MODEL;

        write_stub(&format!(
            "#!/bin/sh\nprintf 'NAME ID SIZE\\n{default_model} digest 1GB\\n'\n"
        ));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(
            probe_answer(&path, default_model),
            "stub listing {default_model} must count as ready"
        );
        write_stub("#!/bin/sh\nprintf 'NAME ID SIZE\\nother:latest digest 1GB\\n'\n");
        assert!(
            !probe_answer(&path, default_model),
            "stub listing other:latest must not count the default model as ready"
        );
        std::fs::remove_file(path).unwrap();
    }

}
