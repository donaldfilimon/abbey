//! Execute a validated personal `shell.exec` through the process-group supervisor.
//!
//! Order is fixed: register emergency-stop token → audit intent → spawn →
//! outcome audit → unregister. Registration happens before the blocking intent
//! write so an intervening `emergency_stop` cannot miss an in-flight start; a
//! failed intent write unregisters and never reaches spawn.
//! Capture is bounded by the call's `capture_bytes` on both stdout and stderr.

use std::path::Path;
use std::process::ExitStatus;
use std::time::Duration;

use uuid::Uuid;

use super::audit::{self, AuditError};
use super::contract::{ShellExec, ShellRefusal, validate};
use super::stop;
use crate::runtime::supervisor::{
    ProcessEnvironment, ProcessSpec, SupervisorError, SupervisorLimits, SupervisorOutcome, run,
};
use crate::runtime::CancellationToken;

/// How a personal shell call finished.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellOutcome {
    Exited {
        status: ExitStatus,
        stdout: Vec<u8>,
        stderr: Vec<u8>,
    },
    Cancelled,
    TimedOut,
    CaptureLimited {
        stream: &'static str,
    },
}

/// Refusal or failure before/during execution.
#[derive(Debug)]
pub enum ShellExecError {
    Refusal(ShellRefusal),
    /// Intent/outcome audit could not be written (message is display-safe).
    Audit(String),
    /// Supervisor spawn/wait/teardown failed (message is display-safe).
    Supervisor(String),
    /// Duplicate exec id registration (should not happen with UUID ids).
    Registry,
    /// Dispatch surface is not owner-only local IPC.
    SurfaceDenied(&'static str),
}

impl std::fmt::Display for ShellExecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refusal(r) => write!(f, "personal shell refused: {r:?}"),
            Self::Audit(e) => write!(f, "{e}"),
            Self::Supervisor(e) => write!(f, "personal shell supervisor: {e}"),
            Self::Registry => write!(f, "personal shell exec id already registered"),
            Self::SurfaceDenied(surface) => {
                write!(f, "personal shell denied on surface {surface}")
            }
        }
    }
}

impl From<AuditError> for ShellExecError {
    fn from(error: AuditError) -> Self {
        Self::Audit(error.to_string())
    }
}

impl From<SupervisorError> for ShellExecError {
    fn from(error: SupervisorError) -> Self {
        Self::Supervisor(error.to_string())
    }
}

impl std::error::Error for ShellExecError {}

/// Surfaces that may attempt to dispatch personal shell. Only [`DispatchSurface::LocalIpc`]
/// is accepted — MCP and network workers are structurally refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchSurface {
    /// Owner-only local IPC (Unix daemon socket / local desktop bridge).
    LocalIpc,
    /// Abbey's own MCP server (stdio or loopback HTTP).
    Mcp,
    /// Network worker / remote control plane API.
    NetworkWorker,
}

impl DispatchSurface {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::LocalIpc => "local_ipc",
            Self::Mcp => "mcp",
            Self::NetworkWorker => "network_worker",
        }
    }

    #[must_use]
    pub const fn allows_shell_exec(self) -> bool {
        matches!(self, Self::LocalIpc)
    }
}

/// Result of one personal shell execution, including the intent audit line.
#[derive(Debug)]
pub struct ShellExecResult {
    pub exec_id: String,
    pub outcome: ShellOutcome,
}

/// Validate and execute one structured call on an allowed surface.
pub fn execute(
    surface: DispatchSurface,
    state_dir: &Path,
    call: &serde_json::Value,
) -> Result<ShellExecResult, ShellExecError> {
    if !surface.allows_shell_exec() {
        return Err(ShellExecError::SurfaceDenied(surface.name()));
    }
    let validated = validate(call).map_err(ShellExecError::Refusal)?;
    execute_validated(state_dir, &validated)
}

/// Execute an already-validated call. Still requires a successful intent audit.
pub fn execute_validated(
    state_dir: &Path,
    call: &ShellExec,
) -> Result<ShellExecResult, ShellExecError> {
    let exec_id = Uuid::new_v4().to_string();
    let token = CancellationToken::new();
    if !stop::register(exec_id.clone(), token.clone()) {
        return Err(ShellExecError::Registry);
    }

    let intent = match audit::write_intent(state_dir, &exec_id, call) {
        Ok(intent) => intent,
        Err(error) => {
            stop::unregister(&exec_id);
            return Err(error.into());
        }
    };

    // A stop that landed while intent was writing already cancelled `token`;
    // the supervisor observes that before spawn work proceeds.
    let result = run_supervised(call, &token);
    stop::unregister(&exec_id);

    match result {
        Ok(outcome) => {
            let (label, out_n, err_n) = outcome_label(&outcome);
            let _ = audit::write_outcome(state_dir, &intent, label, out_n, err_n);
            Ok(ShellExecResult { exec_id, outcome })
        }
        Err(error) => {
            let _ = audit::write_outcome(state_dir, &intent, "supervisor_error", 0, 0);
            Err(error.into())
        }
    }
}

/// Cancel every in-flight personal shell exec and record a stop marker.
pub fn emergency_stop(state_dir: &Path) -> usize {
    let n = stop::emergency_stop();
    let _ = audit::write_emergency_stop(state_dir, "broadcast");
    n
}

fn run_supervised(
    call: &ShellExec,
    token: &CancellationToken,
) -> Result<ShellOutcome, SupervisorError> {
    let env: Vec<_> = call.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    let spec = ProcessSpec {
        program: call.program.clone(),
        args: call.args.clone(),
        current_dir: Some(call.cwd.clone()),
        environment: ProcessEnvironment::ClearAndSet(env),
    };
    let capture = call.capture_bytes.max(1);
    let limits = SupervisorLimits {
        timeout: call.timeout,
        terminate_grace: Duration::from_secs(2),
        stdout_bytes: capture,
        stderr_bytes: capture,
        poll_interval: Duration::from_millis(20),
    };
    let outcome = run(&spec, &limits, token)?;
    Ok(match outcome {
        SupervisorOutcome::Exited {
            status,
            stdout,
            stderr,
        } => ShellOutcome::Exited {
            status,
            stdout,
            stderr,
        },
        SupervisorOutcome::Cancelled => ShellOutcome::Cancelled,
        SupervisorOutcome::TimedOut => ShellOutcome::TimedOut,
        SupervisorOutcome::StdoutLimit => ShellOutcome::CaptureLimited { stream: "stdout" },
        SupervisorOutcome::StderrLimit => ShellOutcome::CaptureLimited { stream: "stderr" },
    })
}

fn outcome_label(outcome: &ShellOutcome) -> (&'static str, usize, usize) {
    match outcome {
        ShellOutcome::Exited {
            stdout, stderr, ..
        } => ("exited", stdout.len(), stderr.len()),
        ShellOutcome::Cancelled => ("cancelled", 0, 0),
        ShellOutcome::TimedOut => ("timed_out", 0, 0),
        ShellOutcome::CaptureLimited { stream: "stdout" } => ("stdout_limit", 0, 0),
        ShellOutcome::CaptureLimited { stream: "stderr" } => ("stderr_limit", 0, 0),
        ShellOutcome::CaptureLimited { .. } => ("capture_limit", 0, 0),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::{Arc, Barrier};
    use std::thread;
    use std::time::Instant;

    use super::super::stop;

    fn scratch(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "abbey-shell-exec-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn abs_true() -> String {
        // Prefer /bin/true; fall back to /usr/bin/true.
        for candidate in ["/bin/true", "/usr/bin/true"] {
            if Path::new(candidate).is_file() {
                return candidate.to_string();
            }
        }
        panic!("no /bin/true on this host");
    }

    fn call(program: &str, args: &[&str], timeout_ms: u64, capture: u64) -> serde_json::Value {
        json!({
            "program": program,
            "args": args,
            "cwd": std::env::temp_dir().to_string_lossy(),
            "env": {"PATH": "/usr/bin:/bin", "HOME": "/tmp"},
            "timeout_ms": timeout_ms,
            "capture_bytes": capture,
        })
    }

    #[test]
    fn every_exec_writes_an_audit_record_before_spawn() {
        let _lock = stop::test_lock();
        stop::reset_for_tests();
        let dir = scratch("audit-before");
        let result = execute(
            DispatchSurface::LocalIpc,
            &dir,
            &call(&abs_true(), &[], 5_000, 4096),
        )
        .expect("true should run");
        let lines = audit::read_all(&dir).unwrap();
        assert!(
            lines.iter().any(|l| l["phase"] == "intent" && l["exec_id"] == result.exec_id),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|l| l["phase"] == "outcome" && l["exec_id"] == result.exec_id),
            "{lines:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_audit_write_refuses_execution() {
        let _lock = stop::test_lock();
        stop::reset_for_tests();
        // Point state_dir at a file so create_dir_all(audit/) fails.
        let dir = scratch("audit-fail");
        let blocker = dir.join("not-a-dir");
        std::fs::write(&blocker, b"x").unwrap();
        // Put a regular file where the audit directory must be created.
        let audit_parent = dir.join("audit");
        std::fs::write(&audit_parent, b"blocked").unwrap();
        let err = execute(
            DispatchSurface::LocalIpc,
            &dir,
            &call(&abs_true(), &[], 5_000, 4096),
        )
        .expect_err("audit open must refuse");
        assert!(matches!(err, ShellExecError::Audit(_)), "{err}");
        assert!(err.to_string().contains("audit"), "{err}");
        assert_eq!(
            stop::active_count(),
            0,
            "failed intent audit must unregister the emergency-stop token"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn timeout_tears_down_the_whole_process_group() {
        let _lock = stop::test_lock();
        stop::reset_for_tests();
        let dir = scratch("timeout");
        let script = dir.join("sleep.sh");
        std::fs::write(&script, "#!/bin/sh\nsleep 30\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let sh = if Path::new("/bin/sh").is_file() {
            "/bin/sh"
        } else {
            "/usr/bin/sh"
        };
        let started = Instant::now();
        let result = execute(
            DispatchSurface::LocalIpc,
            &dir,
            &call(sh, &[script.to_str().unwrap()], 200, 1024),
        )
        .expect("timeout is a successful supervised outcome");
        assert!(started.elapsed() < Duration::from_secs(5), "must not wait out sleep");
        assert!(
            matches!(
                result.outcome,
                ShellOutcome::TimedOut | ShellOutcome::Cancelled
            ),
            "timeout/cancel teardown expected, got {:?}",
            result.outcome
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_emergency_stop_kills_all_running_execs() {
        let _lock = stop::test_lock();
        stop::reset_for_tests();
        let dir = scratch("estop");
        let script = dir.join("sleep.sh");
        std::fs::write(&script, "#!/bin/sh\nsleep 30\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let sh = if Path::new("/bin/sh").is_file() {
            "/bin/sh"
        } else {
            "/usr/bin/sh"
        };
        let barrier = Arc::new(Barrier::new(2));
        let dir_thread = dir.clone();
        let script_path = script.to_string_lossy().into_owned();
        let sh_owned = sh.to_string();
        let barrier_thread = Arc::clone(&barrier);
        let handle = thread::spawn(move || {
            barrier_thread.wait();
            execute(
                DispatchSurface::LocalIpc,
                &dir_thread,
                &call(&sh_owned, &[&script_path], 30_000, 1024),
            )
        });
        barrier.wait();
        // Wait until the worker has registered (audit + spawn can take >150ms
        // under load); then cancel before the long sleep finishes.
        let deadline = Instant::now() + Duration::from_secs(5);
        while stop::active_count() == 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(
            stop::active_count() >= 1,
            "exec should be registered before emergency stop"
        );
        let n = emergency_stop(&dir);
        assert!(n >= 1, "at least one exec cancelled");
        let result = handle.join().expect("thread").expect("cancelled is ok");
        assert!(
            matches!(
                result.outcome,
                ShellOutcome::Cancelled | ShellOutcome::TimedOut
            ),
            "{:?}",
            result.outcome
        );
        let _ = std::fs::remove_dir_all(&dir);
        stop::reset_for_tests();
    }

    #[test]
    fn capture_is_bounded() {
        let _lock = stop::test_lock();
        stop::reset_for_tests();
        let dir = scratch("capture");
        let script = dir.join("spam.sh");
        std::fs::write(
            &script,
            "#!/bin/sh\n# emit more than the capture budget\ni=0\nwhile [ \"$i\" -lt 10000 ]; do\n  printf 'xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx'\n  i=$((i+1))\ndone\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let sh = if Path::new("/bin/sh").is_file() {
            "/bin/sh"
        } else {
            "/usr/bin/sh"
        };
        let result = execute(
            DispatchSurface::LocalIpc,
            &dir,
            &call(sh, &[script.to_str().unwrap()], 10_000, 64),
        )
        .expect("capture limit is supervised");
        assert!(
            matches!(result.outcome, ShellOutcome::CaptureLimited { .. }),
            "{:?}",
            result.outcome
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mcp_and_network_worker_surfaces_are_refused() {
        let _lock = stop::test_lock();
        stop::reset_for_tests();
        let dir = scratch("surface");
        for surface in [DispatchSurface::Mcp, DispatchSurface::NetworkWorker] {
            let err = execute(surface, &dir, &call(&abs_true(), &[], 1_000, 64))
                .expect_err("surface must refuse");
            assert!(
                matches!(err, ShellExecError::SurfaceDenied(_)),
                "{surface:?} → {err}"
            );
        }
        // Local IPC is the only accepted surface (execution may still fail on
        // missing binaries in odd environments; the surface check itself passed).
        assert!(DispatchSurface::LocalIpc.allows_shell_exec());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
