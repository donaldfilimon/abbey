//! Personal edition only: structured `shell.exec` with audit, teardown, and stop.
//!
//! Validation is argv-only ([`contract`]); execution goes through the process-group
//! supervisor ([`exec`]) after an append-only intent audit ([`audit`]). Emergency
//! stop cancels every in-flight exec ([`stop`]).
//!
//! This is **not** the unrestricted runtime: [`crate::edition::Edition::unrestricted_runtime_implemented`]
//! stays `false` until signed privileged helpers land (OB-10). `os_control`'s
//! allowlist and `--confirm` are untouched in both editions. Dispatch is refused
//! on MCP and network-worker surfaces — only owner-only local IPC may run a call.

mod audit;
mod contract;
mod exec;
mod stop;

pub use contract::{ShellExec, ShellRefusal, validate};
pub use exec::{
    DispatchSurface, ShellExecError, ShellExecResult, ShellOutcome, emergency_stop, execute,
    execute_validated,
};
