//! The capability-scoped **safe** tool registry exposed over MCP.
//!
//! ## Admission rule
//!
//! A tool may live here only if answering it requires no process spawn, no
//! filesystem write, no network call, and no mutation of Abbey state. The type
//! system carries that rule: [`EffectClass`] has exactly one variant, so there
//! is no way to *describe* a mutating tool, let alone register one. Adding a
//! second variant is the reviewable event.
//!
//! ## Why `abbey_platform` omits accelerator detection
//!
//! [`crate::platform::detect_accelerators`] shells out to `nvidia-smi`,
//! `rocm-smi`, and friends. That is read-only in intent but it is still process
//! execution, and this registry's whole promise is that a remote peer cannot
//! cause Abbey to run a program. So the MCP tool exposes only the parts of
//! `platform` that are pure computation over constants and
//! `available_parallelism` — the accelerator inventory stays a local CLI
//! surface (`abbey platform compute`).
//!
//! ## Why the route audit is not an MCP tool
//!
//! `AppCommand::ReadRoutes` satisfies [`EffectClass::ReadOnly`] — it spawns
//! nothing, writes nothing, and mutates no state — so the admission rule above
//! would *let* it in. It is still not registered, for a reason the effect class
//! cannot express: **this registry is also served over an unauthenticated
//! loopback HTTP transport**, where `Mcp-Session-Id` is a routing key and not a
//! credential. Loopback bounds who can reach the server (no off-host caller),
//! not who may call it — any local process may, for as long as it runs.
//!
//! The two registered tools read a compiled-in table and pure host constants;
//! there is nothing about the *user* in either. The route audit reads that
//! user's activity from disk — which personas, roles, and models they route to,
//! in which (digested) workspaces, and when. Exposing that to any local process
//! is a privacy expansion, not a capability parity fix. The same read is
//! available over `abbeyd`'s owner-only, bearer-authenticated Unix socket and
//! in the desktop client, both of which authenticate the caller.
//!
//! Registering it later is the reviewable event, and it should wait for the
//! HTTP transport to gain authentication.

use serde_json::{Value, json};

use abi_agent_host::{ToolExecutionContext, ToolExecutionError, ToolExecutor, ToolOutput};
use abi_agent_runtime::{ToolCall, ToolEffect, ToolSpec};

use crate::app_core::{
    AppCommand, AppEvent, AppService, ClaimStatus, ClaimsQuery, V3ToolDescriptor, V3ToolEffect,
    ValidationError,
};

/// The only effect class this registry can express.
///
/// There is deliberately no `Mutating`, `Execute`, or `Network` variant. A
/// shell/exec tool is not "absent by configuration" here — it is unrepresentable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectClass {
    ReadOnly,
}

/// A failure inside a tool handler, reported as an MCP tool error result rather
/// than a JSON-RPC protocol error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolError(pub String);

impl ToolError {
    pub(super) fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

/// One registered read-only tool.
#[derive(Debug, Clone, Copy)]
pub struct SafeTool {
    pub name: &'static str,
    pub title: &'static str,
    pub description: &'static str,
    pub effect: EffectClass,
    /// JSON Schema 2020-12 document describing the accepted arguments.
    pub schema: fn() -> Value,
    pub handler: fn(&Value) -> Result<Value, ToolError>,
}

impl SafeTool {
    /// MCP `tools/list` descriptor.
    #[must_use]
    pub fn descriptor(&self) -> Value {
        json!({
            "name": self.name,
            "title": self.title,
            "description": self.description,
            "inputSchema": (self.schema)(),
            "annotations": {
                // Derived from the effect class rather than hardcoded, so the
                // hint can never drift from what the registry can express.
                "readOnlyHint": matches!(self.effect, EffectClass::ReadOnly),
                "destructiveHint": false,
                "idempotentHint": true,
                "openWorldHint": false
            }
        })
    }
}

/// The canonical safe registry advertised to MCP and projected into daemon v3.
pub const SAFE_TOOLS: &[SafeTool] = &[
    SafeTool {
        name: "abbey_status",
        title: "Abbey runtime status",
        description: "Read Abbey's versioned runtime status: protocol/schema versions, edition, \
                      build stamp, and the read-only capability set. Pure in-memory read.",
        effect: EffectClass::ReadOnly,
        schema: status_schema,
        handler: status_handler,
    },
    SafeTool {
        name: "abbey_claims",
        title: "Abbey capability claims",
        description: "Query Abbey's canonical honesty ledger (Current / Partial / Proposed / \
                      Blocked / Out of scope) by status and substring. Reads a compiled-in \
                      table; touches no files.",
        effect: EffectClass::ReadOnly,
        schema: claims_schema,
        handler: claims_handler,
    },
    SafeTool {
        name: "abbey_platform",
        title: "Abbey host surface matrix",
        description: "Report host OS/arch/family, thread budget, default subagent jobs, argv \
                      clamp, and which Abbey surfaces are portable to this host. Accelerator \
                      detection is deliberately excluded because it spawns vendor binaries.",
        effect: EffectClass::ReadOnly,
        schema: platform_schema,
        handler: platform_handler,
    },
];

/// Every tool name advertised by this server.
#[must_use]
pub fn tool_names() -> Vec<&'static str> {
    SAFE_TOOLS.iter().map(|tool| tool.name).collect()
}

/// Project the canonical safe registry into bounded protocol-v3 descriptors.
///
/// This carries description and input-schema identity from the same registry
/// served over MCP. It deliberately projects no handler or invocation
/// authority.
pub(crate) fn v3_descriptors() -> Result<Vec<V3ToolDescriptor>, ValidationError> {
    SAFE_TOOLS
        .iter()
        .map(|tool| {
            let descriptor = V3ToolDescriptor {
                tool_id: tool.name.to_owned(),
                description: tool.description.to_owned(),
                effect: V3ToolEffect::ReadOnly,
                input_schema: (tool.schema)(),
            };
            descriptor.validate()?;
            Ok(descriptor)
        })
        .collect()
}

/// Project the canonical safe registry into ABI's provider-neutral tool specs.
pub(crate) fn v3_specs() -> Result<Vec<ToolSpec>, serde_json::Error> {
    SAFE_TOOLS
        .iter()
        .map(|tool| {
            serde_json::to_string(&(tool.schema)()).map(|schema| {
                ToolSpec::new(tool.name)
                    .with_description(tool.description)
                    .with_input_schema(schema)
                    .with_effect(ToolEffect::ReadOnly)
            })
        })
        .collect()
}

/// Startup-owned executor for the canonical, structurally read-only registry.
pub(crate) struct V3SafeToolExecutor;

impl ToolExecutor for V3SafeToolExecutor {
    fn execute(
        &self,
        call: &ToolCall,
        spec: &ToolSpec,
        context: ToolExecutionContext<'_>,
    ) -> Result<ToolOutput, ToolExecutionError> {
        if context.should_stop() {
            return Err(ToolExecutionError::new("safe tool deadline expired"));
        }
        if spec.effect != ToolEffect::ReadOnly || spec.name != call.name {
            return Err(ToolExecutionError::new(
                "safe tool specification does not match the call",
            ));
        }
        let tool = SAFE_TOOLS
            .iter()
            .find(|tool| tool.name == call.name)
            .ok_or_else(|| ToolExecutionError::new("safe tool is not registered"))?;
        if !matches!(tool.effect, EffectClass::ReadOnly) {
            return Err(ToolExecutionError::new("safe tool effect is not read-only"));
        }
        let input = serde_json::from_str(&call.input)
            .map_err(|_| ToolExecutionError::new("validated safe tool input was malformed"))?;
        match (tool.handler)(&input) {
            Ok(output) => serde_json::to_string(&output)
                .map(ToolOutput::ok)
                .map_err(|_| ToolExecutionError::new("safe tool output could not be encoded")),
            Err(ToolError(message)) => serde_json::to_string(&json!({"message": message}))
                .map(ToolOutput::error)
                .map_err(|_| ToolExecutionError::new("safe tool error could not be encoded")),
        }
    }
}

/// The `tools/list` payload.
#[must_use]
pub fn list_payload(tools: &[SafeTool]) -> Value {
    json!({"tools": tools.iter().map(SafeTool::descriptor).collect::<Vec<_>>()})
}

/// Wrap a handler outcome in MCP's tool-result shape.
#[must_use]
pub fn call_result(outcome: Result<Value, ToolError>) -> Value {
    match outcome {
        Ok(structured) => {
            let rendered = serde_json::to_string_pretty(&structured)
                .unwrap_or_else(|_| structured.to_string());
            json!({
                "content": [{"type": "text", "text": rendered}],
                "structuredContent": structured,
                "isError": false
            })
        }
        Err(ToolError(message)) => json!({
            "content": [{"type": "text", "text": message}],
            "isError": true
        }),
    }
}

/// Shared JSON Schema 2020-12 preamble.
fn object_schema(properties: Value, required: Value) -> Value {
    json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false
    })
}

fn status_schema() -> Value {
    object_schema(json!({}), json!([]))
}

fn claims_schema() -> Value {
    // The advertised enum is the canonical claim vocabulary, read from the
    // registry's own status type. A status that exists but cannot be filtered
    // on would force a caller to request the whole ledger to find it, so the
    // schema has to carry every status — including the terminal lifecycle
    // ones — and it must not be a second, hand-maintained copy of the list.
    let statuses: Vec<&str> = crate::claims::Status::every()
        .map(|status| status.key())
        .collect();
    object_schema(
        json!({
            "status": {
                "type": "string",
                "description": "Restrict to one ledger status.",
                "enum": statuses
            },
            "contains": {
                "type": "string",
                "description": "Case-insensitive substring over claim name, note, and substitute.",
                "minLength": 1,
                "maxLength": 256
            }
        }),
        json!([]),
    )
}

fn platform_schema() -> Value {
    object_schema(json!({}), json!([]))
}

/// Reject any argument key the schema does not declare, so a client cannot
/// smuggle an unexpected field past validation.
fn reject_unknown_keys(arguments: &Value, allowed: &[&str]) -> Result<(), ToolError> {
    let Some(object) = arguments.as_object() else {
        return Err(ToolError::new("arguments must be a JSON object"));
    };
    for key in object.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(ToolError::new(format!("unknown argument `{key}`")));
        }
    }
    Ok(())
}

/// Run one read-only application command and unwrap its payload.
fn app_payload(command: AppCommand) -> Result<Value, ToolError> {
    let event = AppService::default()
        .handle(command)
        .map_err(|error| ToolError::new(error.to_string()))?;
    let payload = match event {
        AppEvent::Status(status) => serde_json::to_value(status),
        AppEvent::Claims(snapshot) => serde_json::to_value(snapshot),
        AppEvent::ApprovalRequested(request) => serde_json::to_value(request),
        // Deliberately unregistered — see the module header's "Why the route
        // audit is not an MCP tool".
        AppEvent::RouteAudit(_) => {
            return Err(ToolError::new(
                "the route audit is not exposed over MCP; use `abbey daemon routes`",
            ));
        }
        AppEvent::RunSubmitted(_)
        | AppEvent::RunStatus(_)
        | AppEvent::CancellationAcknowledged(_)
        | AppEvent::RunEvents(_) => {
            return Err(ToolError::new(
                "application service returned an execution event to a read-only MCP tool",
            ));
        }
    };
    payload.map_err(|error| ToolError::new(format!("cannot serialize application event: {error}")))
}

fn status_handler(arguments: &Value) -> Result<Value, ToolError> {
    reject_unknown_keys(arguments, &[])?;
    // Test-only seam for `tests/mcp_conformance.rs` cooperative-cancel coverage.
    // Unset in production; ignored when empty or unparseable.
    if let Ok(raw) = std::env::var("ABBEY_MCP_CONFORMANCE_SLOW_MS")
        && let Ok(ms) = raw.parse::<u64>()
        && ms > 0
    {
        std::thread::sleep(std::time::Duration::from_millis(ms.min(5_000)));
    }
    app_payload(AppCommand::Status)
}

fn claims_handler(arguments: &Value) -> Result<Value, ToolError> {
    reject_unknown_keys(arguments, &["status", "contains"])?;
    let status = match arguments.get("status") {
        None | Some(Value::Null) => None,
        Some(Value::String(raw)) => Some(parse_claim_status(raw)?),
        Some(_) => return Err(ToolError::new("`status` must be a string")),
    };
    let contains = match arguments.get("contains") {
        None | Some(Value::Null) => None,
        Some(Value::String(raw)) => Some(raw.clone()),
        Some(_) => return Err(ToolError::new("`contains` must be a string")),
    };
    app_payload(AppCommand::Claims(ClaimsQuery { status, contains }))
}

fn parse_claim_status(raw: &str) -> Result<ClaimStatus, ToolError> {
    // One table, owned by the claims registry: the same filter tokens the CLI
    // accepts, so a status that the schema advertises is always parseable.
    let token = raw.trim().to_ascii_lowercase();
    let status = crate::claims::Status::every()
        .find(|status| status.key() == token)
        .or_else(|| crate::claims::Status::from_filter(&token));
    match status {
        Some(status) => Ok(ClaimStatus::from(status)),
        None => {
            let expected = crate::claims::Status::every()
                .map(|status| status.key())
                .collect::<Vec<_>>()
                .join("|");
            Err(ToolError::new(format!(
                "unknown claim status `{token}` — expected {expected}"
            )))
        }
    }
}

fn platform_handler(arguments: &Value) -> Result<Value, ToolError> {
    reject_unknown_keys(arguments, &[])?;
    let surfaces = crate::platform::surface_matrix()
        .iter()
        .map(|surface| {
            json!({
                "name": surface.name,
                "linux": surface.linux,
                "macos": surface.macos,
                "windows": surface.windows,
                "supported_here": crate::platform::surface_on_this_host(surface),
                "note": surface.note
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "family": std::env::consts::FAMILY,
        "threads": crate::platform::thread_budget(),
        "default_subagent_jobs": crate::platform::default_subagent_jobs(),
        "argv_prompt_clamp_bytes": crate::host::max_prompt_argv_bytes(),
        "surfaces": surfaces,
        "accelerator_detection": "excluded from this tool: it spawns vendor binaries \
                                  (nvidia-smi/rocm-smi). Use the local CLI `abbey platform compute`."
    }))
}
