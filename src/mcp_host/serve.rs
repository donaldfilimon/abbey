//! Newline-delimited JSON-RPC transport over stdio.
//!
//! ## stdout is a protocol channel
//!
//! Once `abbey mcp serve` starts, **stdout carries JSON-RPC frames and nothing
//! else**. Every diagnostic goes to stderr. This module therefore shares no code
//! with the printing surfaces in `crate::protocols`, and EOF on stdin ends the
//! session with a clean exit rather than a hang.
//!
//! ## Bounded reads
//!
//! Frames are read through `Read::take(MAX_REQUEST_BYTES + 1)`, so a peer that
//! never sends a newline cannot drive an unbounded allocation. An oversized
//! frame is answered with an error *and* drained to the next newline, so the
//! tail of a giant line is never mistaken for the next request.

use std::io::{BufRead, Read, Write};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::cancel::CancelBoard;
use super::catalog::{
    self, SAFE_PROMPTS, SAFE_RESOURCES, SAFE_TASKS, SafePrompt, SafeResource, SafeTask,
};
use super::jsonrpc::{
    self, INTERNAL_ERROR, INVALID_PARAMS, INVALID_REQUEST, METHOD_NOT_FOUND, Message, PARSE_ERROR,
    REQUEST_TIMEOUT, REQUEST_TOO_LARGE,
};
use super::limits::{
    CANCEL_POLL_INTERVAL, MAX_JSON_DEPTH, MAX_PROTOCOL_VERSION_BYTES, MAX_REQUEST_BYTES,
    MAX_REQUEST_TIMEOUT, MAX_RESPONSE_BYTES, MAX_TOOL_NAME_BYTES,
};
use super::redact;
use super::tools::{self, SAFE_TOOLS, SafeTool};

/// MCP revision this server prefers when the client asks for something it does
/// not implement.
pub const LATEST_PROTOCOL_VERSION: &str = "2025-06-18";

/// Revisions this server will negotiate, newest first.
///
/// The lifecycle implemented here is the classic `initialize` handshake. The
/// later stateless-lifecycle revision is **not** claimed.
pub const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

/// One stdio MCP session.
pub struct Server {
    tools: &'static [SafeTool],
    resources: &'static [SafeResource],
    prompts: &'static [SafePrompt],
    tasks: &'static [SafeTask],
    call_timeout: Duration,
    initialized: bool,
    secrets: Vec<String>,
    cancel: CancelBoard,
}

impl Default for Server {
    fn default() -> Self {
        Self::new()
    }
}

impl Server {
    #[must_use]
    pub fn new() -> Self {
        Self {
            tools: SAFE_TOOLS,
            resources: SAFE_RESOURCES,
            prompts: SAFE_PROMPTS,
            tasks: SAFE_TASKS,
            call_timeout: MAX_REQUEST_TIMEOUT,
            initialized: false,
            // Snapshot once: the environment cannot change mid-session, and a
            // per-response scan of `environ` would be wasted work.
            secrets: redact::sensitive_env_values(),
            cancel: CancelBoard::new(),
        }
    }

    /// Construct a server that shares an existing cancel board (HTTP sessions).
    #[must_use]
    pub(crate) fn with_cancel_board(cancel: CancelBoard) -> Self {
        let mut server = Self::new();
        server.cancel = cancel;
        server
    }

    /// Test-only constructor used to exercise the timeout machinery with a
    /// deliberately slow handler. The shipped registry is always [`SAFE_TOOLS`].
    #[cfg(test)]
    pub(super) fn with_tools(tools: &'static [SafeTool], call_timeout: Duration) -> Self {
        Self {
            tools,
            resources: &[],
            prompts: &[],
            tasks: &[],
            call_timeout,
            initialized: false,
            secrets: Vec::new(),
            cancel: CancelBoard::new(),
        }
    }

    #[cfg(test)]
    pub(super) fn set_secrets(&mut self, secrets: Vec<String>) {
        self.secrets = secrets;
    }

    /// Read frames until EOF, writing one response line per request.
    ///
    /// Stdin is read on a concurrent thread so `notifications/cancelled` can
    /// trip the cancel board while `run_with_timeout` is blocked inside a tool
    /// call. Cancel notifications are applied on the reader path and never
    /// wait behind an in-flight request.
    pub fn serve(
        &mut self,
        reader: impl BufRead + Send,
        mut writer: impl Write,
    ) -> std::io::Result<()> {
        std::thread::scope(|scope| {
            let (tx, rx) = mpsc::sync_channel::<StdioFrame>(1);
            let cancel = self.cancel.clone();
            scope.spawn(move || {
                let mut reader = reader;
                loop {
                    match read_stdio_frame(&mut reader) {
                        Ok(None) => {
                            let _ = tx.send(StdioFrame::Eof);
                            break;
                        }
                        Ok(Some(RawFrame::Oversized)) => {
                            if tx.send(StdioFrame::Oversized).is_err() {
                                break;
                            }
                        }
                        Ok(Some(RawFrame::Empty)) => continue,
                        Ok(Some(RawFrame::Bytes(frame))) => {
                            if let Some(request_id) = peek_cancel_request_id(&frame) {
                                let _ = cancel.cancel(&request_id);
                                continue;
                            }
                            // Only tools/call registers on the cancel board; mark
                            // those ids expected so a cancel can win the race
                            // before `begin`.
                            if let Some(request_id) = peek_tools_call_id(&frame) {
                                cancel.expect(&request_id);
                            }
                            if tx.send(StdioFrame::Bytes(frame)).is_err() {
                                break;
                            }
                        }
                        Err(error) => {
                            let _ = tx.send(StdioFrame::Io(error));
                            break;
                        }
                    }
                }
            });

            loop {
                match rx.recv() {
                    Ok(StdioFrame::Bytes(frame)) => {
                        if let Some(response) = self.handle_frame(&frame) {
                            self.write_frame(&mut writer, &response)?;
                        }
                    }
                    Ok(StdioFrame::Oversized) => {
                        self.write_frame(
                            &mut writer,
                            &jsonrpc::error(
                                None,
                                REQUEST_TOO_LARGE,
                                format!("request frame exceeds {MAX_REQUEST_BYTES} bytes"),
                            ),
                        )?;
                    }
                    Ok(StdioFrame::Eof) | Err(_) => return Ok(()),
                    Ok(StdioFrame::Io(error)) => return Err(error),
                }
            }
        })
    }

    /// Handle one raw frame. `None` means "notification — say nothing".
    pub fn handle_frame(&mut self, frame: &[u8]) -> Option<Value> {
        let document: Value = match serde_json::from_slice(frame) {
            Ok(document) => document,
            Err(error) => {
                return Some(jsonrpc::error(
                    None,
                    PARSE_ERROR,
                    format!("frame is not valid JSON: {error}"),
                ));
            }
        };
        // A frame with a method but no id is a notification, and a notification
        // never receives a response — not even when it is malformed.
        let is_notification = document.as_object().is_some_and(|object| {
            !object.contains_key("id") && object.get("method").is_some_and(Value::is_string)
        });
        if jsonrpc::json_depth(&document) > MAX_JSON_DEPTH {
            if is_notification {
                return None;
            }
            return Some(jsonrpc::error(
                None,
                INVALID_REQUEST,
                format!("request nesting exceeds the maximum depth of {MAX_JSON_DEPTH}"),
            ));
        }
        let message = match jsonrpc::parse_message(&document) {
            Ok(message) => message,
            Err(failure) => {
                if is_notification {
                    return None;
                }
                return Some(jsonrpc::error(failure.id, failure.code, failure.message));
            }
        };
        self.handle_message(message)
    }

    /// Route one parsed message. `None` means the message was a notification
    /// or a request that was cooperatively cancelled.
    pub fn handle_message(&mut self, message: Message) -> Option<Value> {
        let Some(id) = message.id.clone() else {
            self.handle_notification(&message);
            return None;
        };
        let outcome = match message.method.as_str() {
            "initialize" => self.initialize(&message.params).map(Some),
            "ping" => Ok(Some(json!({}))),
            "tools/list" => self
                .require_initialized()
                .map(|()| Some(tools::list_payload(self.tools))),
            "tools/call" => self
                .require_initialized()
                .and_then(|()| self.call_tool(&id, &message.params)),
            "resources/list" => self.require_initialized().and_then(|()| {
                if self.resources.is_empty() {
                    Err(Failure::new(
                        METHOD_NOT_FOUND,
                        "unknown method `resources/list`",
                    ))
                } else {
                    Ok(Some(catalog::resources_payload(self.resources)))
                }
            }),
            "resources/read" => self
                .require_initialized()
                .and_then(|()| self.read_resource(&message.params)),
            "prompts/list" => self.require_initialized().and_then(|()| {
                if self.prompts.is_empty() {
                    Err(Failure::new(
                        METHOD_NOT_FOUND,
                        "unknown method `prompts/list`",
                    ))
                } else {
                    Ok(Some(catalog::prompts_payload(self.prompts)))
                }
            }),
            "prompts/get" => self
                .require_initialized()
                .and_then(|()| self.get_prompt(&message.params)),
            "tasks/list" => self.require_initialized().and_then(|()| {
                if self.tasks.is_empty() {
                    Err(Failure::new(
                        METHOD_NOT_FOUND,
                        "unknown method `tasks/list`",
                    ))
                } else {
                    Ok(Some(catalog::tasks_payload(self.tasks)))
                }
            }),
            other => Err(Failure::new(
                METHOD_NOT_FOUND,
                format!("unknown method `{other}`"),
            )),
        };
        match outcome {
            Ok(Some(result)) => Some(jsonrpc::success(id, result)),
            Ok(None) => None,
            Err(failure) => Some(jsonrpc::error(Some(id), failure.code, failure.message)),
        }
    }

    fn handle_notification(&self, message: &Message) {
        if message.method == "notifications/cancelled"
            && let Some(request_id) = message.params.get("requestId")
        {
            let _ = self.cancel.cancel(request_id);
        }
    }

    fn require_initialized(&self) -> Result<(), Failure> {
        if self.initialized {
            Ok(())
        } else {
            Err(Failure::new(
                INVALID_REQUEST,
                "server is not initialized — send `initialize` first",
            ))
        }
    }

    fn initialize(&mut self, params: &Value) -> Result<Value, Failure> {
        let requested = match params.get("protocolVersion") {
            None | Some(Value::Null) => None,
            Some(Value::String(version)) if version.len() <= MAX_PROTOCOL_VERSION_BYTES => {
                Some(version.clone())
            }
            Some(Value::String(_)) => {
                return Err(Failure::new(
                    INVALID_PARAMS,
                    format!("`protocolVersion` exceeds {MAX_PROTOCOL_VERSION_BYTES} bytes"),
                ));
            }
            Some(_) => {
                return Err(Failure::new(
                    INVALID_PARAMS,
                    "`protocolVersion` must be a string",
                ));
            }
        };
        let negotiated = requested
            .filter(|version| SUPPORTED_PROTOCOL_VERSIONS.contains(&version.as_str()))
            .unwrap_or_else(|| LATEST_PROTOCOL_VERSION.to_owned());
        self.initialized = true;
        Ok(json!({
            "protocolVersion": negotiated,
            "capabilities": self.capabilities_object(),
            "serverInfo": {
                "name": "abbey",
                "title": "Abbey read-only tools",
                "version": crate::build_info::VERSION
            },
            // Transport-neutral on purpose: this same handshake is served over
            // stdio and over the loopback HTTP transport, and naming one of them
            // here made the HTTP response say "over stdio".
            "instructions": "Read-only Abbey introspection. Every tool is \
                             non-mutating: there is no shell, filesystem, or command-execution \
                             tool in this registry, and none can be added without changing the \
                             registry's effect type."
        }))
    }

    fn capabilities_object(&self) -> Value {
        let mut capabilities = json!({
            "tools": {"listChanged": false}
        });
        if !self.resources.is_empty() {
            capabilities["resources"] = json!({"listChanged": false, "subscribe": false});
        }
        if !self.prompts.is_empty() {
            capabilities["prompts"] = json!({"listChanged": false});
        }
        if !self.tasks.is_empty() {
            capabilities["tasks"] = json!({"listChanged": false});
        }
        capabilities
    }

    fn call_tool(&self, id: &Value, params: &Value) -> Result<Option<Value>, Failure> {
        let Some(Value::String(name)) = params.get("name") else {
            return Err(Failure::new(
                INVALID_PARAMS,
                "`name` is required and must be a string",
            ));
        };
        if name.len() > MAX_TOOL_NAME_BYTES {
            return Err(Failure::new(
                INVALID_PARAMS,
                format!("tool name exceeds {MAX_TOOL_NAME_BYTES} bytes"),
            ));
        }
        let Some(tool) = self.tools.iter().find(|tool| tool.name == name) else {
            return Err(Failure::new(
                INVALID_PARAMS,
                format!("unknown tool `{name}`"),
            ));
        };
        let arguments = match params.get("arguments") {
            None | Some(Value::Null) => Value::Object(serde_json::Map::new()),
            Some(value @ Value::Object(_)) => value.clone(),
            Some(_) => {
                return Err(Failure::new(
                    INVALID_PARAMS,
                    "`arguments` must be an object when present",
                ));
            }
        };
        match self.run_with_timeout(id, tool, arguments)? {
            Some(outcome) => Ok(Some(tools::call_result(outcome))),
            None => Ok(None),
        }
    }

    fn read_resource(&self, params: &Value) -> Result<Option<Value>, Failure> {
        if self.resources.is_empty() {
            return Err(Failure::new(
                METHOD_NOT_FOUND,
                "unknown method `resources/read`",
            ));
        }
        let Some(Value::String(uri)) = params.get("uri") else {
            return Err(Failure::new(
                INVALID_PARAMS,
                "`uri` is required and must be a string",
            ));
        };
        catalog::read_resource(self.resources, uri)
            .map(Some)
            .map_err(|error| Failure::new(INVALID_PARAMS, error.0))
    }

    fn get_prompt(&self, params: &Value) -> Result<Option<Value>, Failure> {
        if self.prompts.is_empty() {
            return Err(Failure::new(
                METHOD_NOT_FOUND,
                "unknown method `prompts/get`",
            ));
        }
        let Some(Value::String(name)) = params.get("name") else {
            return Err(Failure::new(
                INVALID_PARAMS,
                "`name` is required and must be a string",
            ));
        };
        let arguments = match params.get("arguments") {
            None | Some(Value::Null) => Value::Object(serde_json::Map::new()),
            Some(value @ Value::Object(_)) => value.clone(),
            Some(_) => {
                return Err(Failure::new(
                    INVALID_PARAMS,
                    "`arguments` must be an object when present",
                ));
            }
        };
        catalog::get_prompt(self.prompts, name, &arguments)
            .map(Some)
            .map_err(|error| Failure::new(INVALID_PARAMS, error.0))
    }

    /// Run a handler on a worker thread so a slow tool cannot wedge the reader.
    ///
    /// Returns `Ok(None)` when `notifications/cancelled` cooperatively stopped
    /// the request — MCP says the server must not send a response in that case.
    /// A handler that outlives its deadline without being cancelled is abandoned
    /// (the send on the dropped channel simply fails) and reported as a timeout.
    fn run_with_timeout(
        &self,
        id: &Value,
        tool: &'static SafeTool,
        arguments: Value,
    ) -> Result<Option<Result<Value, tools::ToolError>>, Failure> {
        let token = self.cancel.begin(id);
        let (sender, receiver) = mpsc::sync_channel(1);
        let handler = tool.handler;
        std::thread::Builder::new()
            .name("abbey-mcp-tool".into())
            .spawn(move || {
                let _ = sender.send(handler(&arguments));
            })
            .map_err(|error| {
                self.cancel.finish(id);
                Failure::new(INTERNAL_ERROR, format!("cannot start tool worker: {error}"))
            })?;

        let deadline = Instant::now() + self.call_timeout;
        loop {
            if token.is_cancelled() {
                self.cancel.finish(id);
                return Ok(None);
            }
            let now = Instant::now();
            if now >= deadline {
                self.cancel.finish(id);
                return Err(Failure::new(
                    REQUEST_TIMEOUT,
                    format!(
                        "tool `{}` exceeded the {} ms request deadline",
                        tool.name,
                        self.call_timeout.as_millis()
                    ),
                ));
            }
            let wait = CANCEL_POLL_INTERVAL.min(deadline.saturating_duration_since(now));
            match receiver.recv_timeout(wait) {
                Ok(result) => {
                    if token.is_cancelled() {
                        self.cancel.finish(id);
                        return Ok(None);
                    }
                    self.cancel.finish(id);
                    return Ok(Some(result));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    self.cancel.finish(id);
                    return Err(Failure::new(
                        INTERNAL_ERROR,
                        format!("tool `{}` worker ended without a result", tool.name),
                    ));
                }
            }
        }
    }

    /// Serialize, redact, and size-check exactly one response body.
    ///
    /// This is the **only** place a response becomes bytes. Both transports go
    /// through it, so the outbound secret pass and [`MAX_RESPONSE_BYTES`] cannot
    /// be lost by a transport that serializes on its own — a real hazard, since
    /// the HTTP transport builds its body here rather than writing a line.
    pub(super) fn encode_frame(&self, response: &Value) -> String {
        let mut line = serde_json::to_string(response)
            .unwrap_or_else(|_| r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32603,"message":"response is not serializable"}}"#.to_owned());
        line = redact::redact_with(&line, &self.secrets);
        if line.len() > MAX_RESPONSE_BYTES {
            let id = response.get("id").cloned().unwrap_or(Value::Null);
            line = serde_json::to_string(&jsonrpc::error(
                Some(id),
                INTERNAL_ERROR,
                format!("response exceeds {MAX_RESPONSE_BYTES} bytes"),
            ))
            .expect("static error envelope serializes");
        }
        line
    }

    /// Write exactly one newline-delimited frame (stdio transport).
    fn write_frame(&self, writer: &mut impl Write, response: &Value) -> std::io::Result<()> {
        writer.write_all(self.encode_frame(response).as_bytes())?;
        writer.write_all(b"\n")?;
        writer.flush()
    }
}

/// A JSON-RPC-level failure produced while routing a request.
struct Failure {
    code: i64,
    message: String,
}

impl Failure {
    fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// Discard bytes up to and including the next newline.
fn drain_line(reader: &mut impl BufRead) -> std::io::Result<()> {
    let mut discard = Vec::new();
    loop {
        discard.clear();
        let read = (&mut *reader)
            .take(MAX_REQUEST_BYTES as u64)
            .read_until(b'\n', &mut discard)?;
        if read == 0 || discard.last() == Some(&b'\n') {
            return Ok(());
        }
    }
}

/// One unit handed from the stdio reader thread to the dispatcher.
enum StdioFrame {
    Bytes(Vec<u8>),
    Oversized,
    Eof,
    Io(std::io::Error),
}

enum RawFrame {
    Bytes(Vec<u8>),
    Oversized,
    Empty,
}

/// Read one newline-delimited frame, enforcing [`MAX_REQUEST_BYTES`].
///
/// `Ok(None)` is clean EOF.
fn read_stdio_frame(reader: &mut impl BufRead) -> std::io::Result<Option<RawFrame>> {
    let mut frame = Vec::new();
    let read = (&mut *reader)
        .take((MAX_REQUEST_BYTES + 1) as u64)
        .read_until(b'\n', &mut frame)?;
    if read == 0 {
        return Ok(None);
    }
    if frame.len() > MAX_REQUEST_BYTES {
        // Drain only when the bounded read stopped mid-line. A frame of
        // exactly `MAX_REQUEST_BYTES + 1` bytes can already include its
        // terminating newline, and draining then would swallow the next
        // request.
        if frame.last() != Some(&b'\n') {
            drain_line(reader)?;
        }
        return Ok(Some(RawFrame::Oversized));
    }
    while frame
        .last()
        .is_some_and(|byte| *byte == b'\n' || *byte == b'\r')
    {
        frame.pop();
    }
    if frame.is_empty() {
        return Ok(Some(RawFrame::Empty));
    }
    Ok(Some(RawFrame::Bytes(frame)))
}

#[derive(serde::Deserialize)]
struct RequestIdPeek {
    #[serde(default)]
    id: Option<Value>,
    #[serde(default)]
    method: Option<String>,
}

#[derive(serde::Deserialize)]
struct CancelPeek {
    #[serde(default)]
    method: Option<String>,
    #[serde(default)]
    params: Option<CancelParams>,
}

#[derive(serde::Deserialize)]
struct CancelParams {
    #[serde(rename = "requestId", default)]
    request_id: Option<Value>,
}

fn peek_tools_call_id(frame: &[u8]) -> Option<Value> {
    let peek = serde_json::from_slice::<RequestIdPeek>(frame).ok()?;
    if peek.method.as_deref() != Some("tools/call") {
        return None;
    }
    peek.id
}

fn peek_cancel_request_id(frame: &[u8]) -> Option<Value> {
    let peek = serde_json::from_slice::<CancelPeek>(frame).ok()?;
    if peek.method.as_deref() != Some("notifications/cancelled") {
        return None;
    }
    peek.params.and_then(|params| params.request_id)
}
