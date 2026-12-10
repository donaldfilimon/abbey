//! Personal-edition structured `shell.exec` locality and isolation.
//!
//! Contract validation lives in `src/personal_shell/contract.rs`. Execution,
//! audit, and emergency-stop coverage lives in `src/personal_shell/exec.rs`.
//! This integration file pins the Task 21 locality boundary: local IPC only,
//! never MCP or a network worker, and `os_control` unchanged.

#![cfg(feature = "personal-edition")]

use abbey::edition;
use abbey::personal_shell::{DispatchSurface, execute};
use serde_json::{Value, json};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

const BIN: &str = env!("CARGO_BIN_EXE_abbey");

fn scratch(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "abbey-personal-shell-it-{label}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn true_bin() -> String {
    for candidate in ["/bin/true", "/usr/bin/true"] {
        if std::path::Path::new(candidate).is_file() {
            return candidate.to_string();
        }
    }
    panic!("no true binary");
}

fn call() -> serde_json::Value {
    json!({
        "program": true_bin(),
        "args": [],
        "cwd": std::env::temp_dir().to_string_lossy(),
        "env": {"PATH": "/usr/bin:/bin"},
        "timeout_ms": 5_000,
        "capture_bytes": 1024,
    })
}

fn mcp_serve(state: &PathBuf, frames: &[&str]) -> (i32, String, String) {
    let mut child = Command::new(BIN)
        .args(["mcp", "serve"])
        .env(edition::ACTIVE.state_dir_env(), state)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn mcp serve");
    {
        let mut stdin = child.stdin.take().expect("stdin");
        for frame in frames {
            writeln!(stdin, "{frame}").unwrap();
        }
    }
    let output = child.wait_with_output().expect("wait mcp");
    (
        output.status.code().unwrap_or(1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn mcp_frames(stdout: &str) -> Vec<Value> {
    stdout
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).unwrap_or_else(|e| panic!("{e}: {line}")))
        .collect()
}

#[test]
fn personal_shell_is_reachable_only_over_local_ipc() {
    let dir = scratch("local-ipc");
    assert!(DispatchSurface::LocalIpc.allows_shell_exec());
    #[cfg(unix)]
    {
        let result = execute(DispatchSurface::LocalIpc, &dir, &call()).expect("local ipc");
        assert!(!result.exec_id.is_empty());
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn served_mcp_never_lists_shell_exec_in_any_edition() {
    let state = scratch("mcp-list");
    let init = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}"#;
    let list = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#;
    let (_, stdout, _) = mcp_serve(&state, &[init, list]);
    let responses = mcp_frames(&stdout);
    assert!(responses.len() >= 2, "{stdout}");
    let tools = responses[1]["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["abbey_status", "abbey_claims", "abbey_platform"]);
    for forbidden in [
        "shell.exec",
        "shell",
        "exec",
        "run_command",
        "bash",
        "os.execute",
    ] {
        assert!(
            !names.contains(&forbidden),
            "`{forbidden}` must stay out of served MCP"
        );
    }
    // Dispatch surface itself refuses MCP.
    let err = execute(DispatchSurface::Mcp, &state, &call()).expect_err("mcp denied");
    assert!(err.to_string().contains("mcp"), "{err}");
    let _ = std::fs::remove_dir_all(&state);
}

#[test]
fn network_worker_api_cannot_dispatch_shell_exec() {
    let dir = scratch("worker");
    let err = execute(DispatchSurface::NetworkWorker, &dir, &call()).expect_err("worker denied");
    assert!(
        err.to_string().contains("network_worker"),
        "expected network_worker denial, got {err}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn os_control_allowlist_and_confirm_are_unchanged_in_both_editions() {
    let state = scratch("os-policy");
    let output = Command::new(BIN)
        .args(["os", "allowlist"])
        .env(edition::ACTIVE.state_dir_env(), &state)
        .output()
        .expect("os allowlist");
    let out = String::from_utf8_lossy(&output.stdout);
    assert!(
        out.contains("execute always needs --confirm"),
        "{out}"
    );
    assert!(out.contains("not an unrestricted shell"), "{out}");
    // Portable + Unix allowlist names remain advertised.
    for expected in ["whoami", "hostname"] {
        assert!(out.contains(expected), "missing {expected} in {out}");
    }
    #[cfg(unix)]
    for expected in ["echo", "date", "uname", "pwd", "ls", "true", "false", "id", "uptime"]
    {
        assert!(out.contains(expected), "missing {expected} in {out}");
    }
    // OB-10 not started: unrestricted flag stays false.
    assert!(!edition::ACTIVE.unrestricted_runtime_implemented());
    let _ = std::fs::remove_dir_all(&state);
}
