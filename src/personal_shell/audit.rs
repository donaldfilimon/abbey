//! Append-only audit records for personal `shell.exec`.
//!
//! Every execution writes an intent record **before** spawn. A failed write
//! refuses the call; nothing is spawned without a durable intent line. Outcome
//! lines are best-effort after the supervisor returns — a missing outcome is
//! still recoverable from the intent plus process teardown evidence.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use sha2::{Digest, Sha256};

use super::contract::ShellExec;
use crate::edition::Edition;

/// Why an audit write refused the call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuditError {
    /// The edition audit directory or file could not be created/opened.
    Open(String),
    /// The record could not be serialized or flushed.
    Write(String),
}

impl std::fmt::Display for AuditError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Open(msg) => write!(f, "personal shell audit open failed: {msg}"),
            Self::Write(msg) => write!(f, "personal shell audit write failed: {msg}"),
        }
    }
}

impl std::error::Error for AuditError {}

/// One append-only audit line. Paths are digest-bound, never raw absolute
/// strings, so the log can be copied without leaking host layout.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub(crate) struct AuditRecord {
    pub(crate) schema: u32,
    pub(crate) exec_id: String,
    pub(crate) phase: AuditPhase,
    pub(crate) recorded_at_ms: u64,
    pub(crate) program_digest: String,
    pub(crate) args_count: usize,
    pub(crate) cwd_digest: String,
    pub(crate) timeout_ms: u64,
    pub(crate) capture_bytes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) outcome: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) stdout_bytes: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) stderr_bytes: Option<usize>,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AuditPhase {
    Intent,
    Outcome,
    EmergencyStop,
}

/// Resolve the edition-scoped audit log path under `state_dir`.
#[must_use]
pub(crate) fn audit_path(state_dir: &Path) -> PathBuf {
    Edition::Personal.audit_log_path(state_dir)
}

/// Append an intent record for `exec` under `state_dir`. Must succeed before
/// spawn; callers treat [`AuditError`] as a hard refusal.
pub(crate) fn write_intent(
    state_dir: &Path,
    exec_id: &str,
    call: &ShellExec,
) -> Result<AuditRecord, AuditError> {
    let record = AuditRecord {
        schema: 1,
        exec_id: exec_id.to_owned(),
        phase: AuditPhase::Intent,
        recorded_at_ms: now_ms(),
        program_digest: path_digest(&call.program),
        args_count: call.args.len(),
        cwd_digest: path_digest(&call.cwd),
        timeout_ms: u64::try_from(call.timeout.as_millis()).unwrap_or(u64::MAX),
        capture_bytes: call.capture_bytes,
        outcome: None,
        stdout_bytes: None,
        stderr_bytes: None,
    };
    append(state_dir, &record)?;
    Ok(record)
}

/// Append an outcome line after the supervisor returns.
pub(crate) fn write_outcome(
    state_dir: &Path,
    intent: &AuditRecord,
    outcome: &str,
    stdout_bytes: usize,
    stderr_bytes: usize,
) -> Result<AuditRecord, AuditError> {
    let record = AuditRecord {
        schema: 1,
        exec_id: intent.exec_id.clone(),
        phase: AuditPhase::Outcome,
        recorded_at_ms: now_ms(),
        program_digest: intent.program_digest.clone(),
        args_count: intent.args_count,
        cwd_digest: intent.cwd_digest.clone(),
        timeout_ms: intent.timeout_ms,
        capture_bytes: intent.capture_bytes,
        outcome: Some(outcome.to_owned()),
        stdout_bytes: Some(stdout_bytes),
        stderr_bytes: Some(stderr_bytes),
    };
    append(state_dir, &record)?;
    Ok(record)
}

/// Append an emergency-stop marker for one exec id (or a broadcast id).
pub(crate) fn write_emergency_stop(
    state_dir: &Path,
    exec_id: &str,
) -> Result<AuditRecord, AuditError> {
    let record = AuditRecord {
        schema: 1,
        exec_id: exec_id.to_owned(),
        phase: AuditPhase::EmergencyStop,
        recorded_at_ms: now_ms(),
        program_digest: String::new(),
        args_count: 0,
        cwd_digest: String::new(),
        timeout_ms: 0,
        capture_bytes: 0,
        outcome: Some("emergency_stop".into()),
        stdout_bytes: None,
        stderr_bytes: None,
    };
    append(state_dir, &record)?;
    Ok(record)
}

/// Read every audit line from the edition log (test helper).
#[cfg(test)]
pub(crate) fn read_all(state_dir: &Path) -> Result<Vec<serde_json::Value>, AuditError> {
    let path = audit_path(state_dir);
    if !path.exists() {
        return Ok(Vec::new());
    }
    let text = std::fs::read_to_string(&path).map_err(|e| AuditError::Open(e.to_string()))?;
    text.lines()
        .filter(|line| !line.is_empty())
        .map(|line| {
            serde_json::from_str(line).map_err(|e| AuditError::Write(format!("parse: {e}")))
        })
        .collect()
}

fn append(state_dir: &Path, record: &AuditRecord) -> Result<(), AuditError> {
    let path = audit_path(state_dir);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| AuditError::Open(e.to_string()))?;
    }
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| AuditError::Open(e.to_string()))?;
    let mut line = serde_json::to_vec(record).map_err(|e| AuditError::Write(e.to_string()))?;
    line.push(b'\n');
    file.write_all(&line)
        .and_then(|_| file.flush())
        .map_err(|e| AuditError::Write(e.to_string()))?;
    // fsync the file so a crash after "intent written" still has the record.
    file.sync_all()
        .map_err(|e| AuditError::Write(e.to_string()))?;
    let _ = File::open(path.parent().unwrap_or(Path::new("."))).and_then(|d| d.sync_all());
    Ok(())
}

fn path_digest(path: &Path) -> String {
    format!("sha256:{:x}", Sha256::digest(path.as_os_str().as_encoded_bytes()))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::time::Duration;

    fn scratch(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "abbey-shell-audit-{label}-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_exec() -> ShellExec {
        ShellExec {
            program: PathBuf::from("/bin/true"),
            args: vec![OsString::from("--help")],
            cwd: PathBuf::from("/tmp"),
            env: Default::default(),
            timeout: Duration::from_secs(5),
            capture_bytes: 4096,
        }
    }

    #[test]
    fn intent_lines_are_append_only_jsonl() {
        let dir = scratch("intent");
        let a = write_intent(&dir, "exec-1", &sample_exec()).unwrap();
        let b = write_intent(&dir, "exec-2", &sample_exec()).unwrap();
        assert_eq!(a.phase, AuditPhase::Intent);
        assert_eq!(b.exec_id, "exec-2");
        let lines = read_all(&dir).unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["exec_id"], "exec-1");
        assert_eq!(lines[1]["phase"], "intent");
        // Raw program path must not appear.
        let raw = std::fs::read_to_string(audit_path(&dir)).unwrap();
        assert!(!raw.contains("/bin/true"), "{raw}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
