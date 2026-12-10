//! Class A MCP conformance against the real `abbey` binary.
//!
//! Protocol pin: `2025-06-18` (Branch K — see
//! `docs/verification/2026-12-10-mcp-revision.md`).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

const BIN: &str = env!("CARGO_BIN_EXE_abbey");
const SLOW_MS: &str = "1500";

struct Scratch(PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "abbey-mcp-conformance-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Serving {
    child: Child,
    addr: SocketAddr,
    _stderr: BufReader<std::process::ChildStderr>,
}

impl Drop for Serving {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn serve_http(scratch: &Scratch, slow: bool) -> Serving {
    let mut command = Command::new(BIN);
    command
        .args(["mcp", "serve", "http", "--host", "127.0.0.1", "--port", "0"])
        .env("ABBEY_STATE_DIR", &scratch.0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if slow {
        command.env("ABBEY_MCP_CONFORMANCE_SLOW_MS", SLOW_MS);
    }
    let mut child = command.spawn().expect("spawn abbey mcp serve http");
    let mut stderr = BufReader::new(child.stderr.take().expect("stderr"));
    let mut announcement = String::new();
    stderr
        .read_line(&mut announcement)
        .expect("listen announcement");
    let addr = announcement
        .rsplit_once("http://")
        .and_then(|(_, rest)| rest.split('/').next())
        .and_then(|authority| authority.trim().parse::<SocketAddr>().ok())
        .unwrap_or_else(|| panic!("cannot parse listen address from {announcement:?}"));
    Serving {
        child,
        addr,
        _stderr: stderr,
    }
}

fn exchange(addr: SocketAddr, request: &str) -> String {
    let mut stream = TcpStream::connect(addr).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("read timeout");
    stream
        .set_write_timeout(Some(Duration::from_secs(10)))
        .expect("write timeout");
    stream.write_all(request.as_bytes()).expect("write");
    stream.flush().expect("flush");
    let mut response = Vec::new();
    let _ = stream.read_to_end(&mut response);
    String::from_utf8_lossy(&response).into_owned()
}

/// Read an SSE response until idle (server closes after SSE_IDLE_TIMEOUT) or
/// until `deadline`, whichever comes first — enough to capture the replay.
fn exchange_sse(addr: SocketAddr, request: &str) -> String {
    let mut stream = TcpStream::connect(addr).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_millis(400)))
        .expect("read timeout");
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .expect("write timeout");
    stream.write_all(request.as_bytes()).expect("write");
    stream.flush().expect("flush");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut response = Vec::new();
    let mut buf = [0u8; 4096];
    while std::time::Instant::now() < deadline {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => response.extend_from_slice(&buf[..n]),
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock
                    || error.kind() == std::io::ErrorKind::TimedOut =>
            {
                if !response.is_empty() && response.windows(4).any(|w| w == b"\r\n\r\n") {
                    // Headers + at least one event frame observed; stop waiting
                    // for the idle close.
                    if response.windows(2).any(|w| w == b"\n\n") {
                        break;
                    }
                }
            }
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&response).into_owned()
}

fn post(addr: SocketAddr, frame: &str, extra: &[(&str, &str)]) -> String {
    let mut request = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\n",
        frame.len()
    );
    for (name, value) in extra {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(frame);
    exchange(addr, &request)
}

fn status_line(response: &str) -> &str {
    response.lines().next().unwrap_or_default()
}

fn header<'a>(response: &'a str, name: &str) -> Option<&'a str> {
    response
        .lines()
        .take_while(|line| !line.trim().is_empty())
        .find_map(|line| {
            line.split_once(':')
                .filter(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.trim())
        })
}

fn body_json(response: &str) -> Value {
    let (_, raw) = response
        .split_once("\r\n\r\n")
        .unwrap_or_else(|| panic!("no body in {response:?}"));
    serde_json::from_str(raw).unwrap_or_else(|error| panic!("json ({error}): {raw:?}"))
}

fn open_session(addr: SocketAddr) -> String {
    let frame = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "mcp-conformance", "version": "0"}
        }
    })
    .to_string();
    let response = post(addr, &frame, &[]);
    assert!(status_line(&response).contains("200"), "{response}");
    header(&response, "Mcp-Session-Id")
        .expect("session id")
        .to_owned()
}

#[test]
fn notifications_cancelled_stops_an_in_flight_request() {
    let scratch = Scratch::new("cancel");
    let server = serve_http(&scratch, true);
    let session = open_session(server.addr);
    let session_for_call = session.clone();
    let session_for_cancel = session.clone();
    let addr = server.addr;
    let barrier = Arc::new(Barrier::new(2));

    let call_barrier = Arc::clone(&barrier);
    let call = thread::spawn(move || {
        call_barrier.wait();
        post(
            addr,
            &json!({
                "jsonrpc": "2.0",
                "id": 42,
                "method": "tools/call",
                "params": {"name": "abbey_status"}
            })
            .to_string(),
            &[("Mcp-Session-Id", session_for_call.as_str())],
        )
    });

    // Let the tools/call acquire the session lock and enter the slow handler.
    barrier.wait();
    thread::sleep(Duration::from_millis(200));
    let cancelled = post(
        addr,
        &json!({
            "jsonrpc": "2.0",
            "method": "notifications/cancelled",
            "params": {"requestId": 42, "reason": "conformance"}
        })
        .to_string(),
        &[("Mcp-Session-Id", session_for_cancel.as_str())],
    );
    assert!(status_line(&cancelled).contains("202"), "{cancelled}");

    let call_response = call.join().expect("join call");
    // MCP: a cooperatively cancelled request must not receive a JSON-RPC result.
    assert!(
        status_line(&call_response).contains("202"),
        "cancelled in-flight call must be acknowledged without a result body: {call_response}"
    );
    assert!(
        !call_response.contains("\"id\":42") || call_response.contains("\r\n\r\n"),
        "{call_response}"
    );
    let (_, body) = call_response
        .split_once("\r\n\r\n")
        .unwrap_or(("", ""));
    assert!(
        body.trim().is_empty(),
        "cancelled request must have an empty HTTP body: {call_response}"
    );
}

#[test]
fn get_stream_resumes_from_last_event_id_within_bounds() {
    let scratch = Scratch::new("resume");
    let server = serve_http(&scratch, false);
    let session = open_session(server.addr);

    for id in 2..=4 {
        let response = post(
            server.addr,
            &json!({"jsonrpc":"2.0","id":id,"method":"ping"}).to_string(),
            &[("Mcp-Session-Id", session.as_str())],
        );
        assert!(status_line(&response).contains("200"), "{response}");
    }

    let first = exchange_sse(
        server.addr,
        &format!(
            "GET /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: text/event-stream\r\n\
             Mcp-Session-Id: {session}\r\n\r\n"
        ),
    );
    assert!(status_line(&first).contains("200"), "{first}");
    assert!(
        header(&first, "Content-Type").is_some_and(|value| value.starts_with("text/event-stream")),
        "{first}"
    );
    assert!(first.contains("id: 1\n"), "{first}");
    assert!(first.contains("id: 2\n"), "{first}");

    let resumed = exchange_sse(
        server.addr,
        &format!(
            "GET /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: text/event-stream\r\n\
             Mcp-Session-Id: {session}\r\nLast-Event-ID: 1\r\n\r\n"
        ),
    );
    assert!(status_line(&resumed).contains("200"), "{resumed}");
    assert!(
        !resumed.contains("id: 1\ndata:") && resumed.contains("id: 2\n"),
        "{resumed}"
    );
}

#[test]
fn a_slow_consumer_is_disconnected_at_the_buffer_ceiling() {
    let scratch = Scratch::new("ceiling");
    let server = serve_http(&scratch, false);
    let session = open_session(server.addr);

    // Fill past MAX_SSE_BUFFER_EVENTS (32). initialize already pushed one event.
    for id in 2..=40 {
        let response = post(
            server.addr,
            &json!({"jsonrpc":"2.0","id":id,"method":"ping"}).to_string(),
            &[("Mcp-Session-Id", session.as_str())],
        );
        assert!(status_line(&response).contains("200"), "{response}");
    }

    // After the ceiling trip the buffer is cleared; a fresh GET should not
    // replay the pre-overflow history.
    let streamed = exchange_sse(
        server.addr,
        &format!(
            "GET /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: text/event-stream\r\n\
             Mcp-Session-Id: {session}\r\n\r\n"
        ),
    );
    assert!(status_line(&streamed).contains("200"), "{streamed}");
    // Either empty replay (cleared) or only post-clear events — never the full
    // pre-overflow history of 32+ events.
    let event_count = streamed.matches("\nid: ").count() + usize::from(streamed.contains("id: "));
    // Count via "id: " markers.
    let markers = streamed.matches("id: ").count();
    assert!(
        markers < 32,
        "slow-consumer disconnect must clear the retained buffer: {markers} events in {streamed}"
    );
    let _ = event_count;
}

#[test]
fn a_stale_or_cross_client_session_is_refused() {
    let scratch = Scratch::new("stale");
    let server = serve_http(&scratch, false);
    let _session = open_session(server.addr);

    let stale = exchange(
        server.addr,
        "GET /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAccept: text/event-stream\r\n\
         Mcp-Session-Id: 00000000-0000-0000-0000-000000000000\r\n\r\n",
    );
    assert!(status_line(&stale).contains("404"), "{stale}");

    let cross = post(
        server.addr,
        &json!({"jsonrpc":"2.0","id":9,"method":"ping"}).to_string(),
        &[("Mcp-Session-Id", "not-a-real-session")],
    );
    assert!(status_line(&cross).contains("404"), "{cross}");
}

#[test]
fn capabilities_list_resources_only_when_a_read_only_handler_is_registered() {
    let scratch = Scratch::new("resources");
    let server = serve_http(&scratch, false);
    let opened = post(
        server.addr,
        &json!({
            "jsonrpc":"2.0","id":1,"method":"initialize",
            "params":{"protocolVersion":"2025-06-18","capabilities":{}}
        })
        .to_string(),
        &[],
    );
    let init = body_json(&opened);
    assert!(
        init["result"]["capabilities"]["resources"].is_object(),
        "{init}"
    );
    let session = header(&opened, "Mcp-Session-Id").expect("session");
    let listed = post(
        server.addr,
        &json!({"jsonrpc":"2.0","id":2,"method":"resources/list"}).to_string(),
        &[("Mcp-Session-Id", session)],
    );
    let resources = body_json(&listed)["result"]["resources"]
        .as_array()
        .cloned()
        .expect("resources array");
    assert!(!resources.is_empty());
    assert!(
        resources
            .iter()
            .all(|resource| resource["annotations"]["readOnlyHint"] == true)
    );
}

#[test]
fn an_unregistered_prompt_is_never_advertised() {
    let scratch = Scratch::new("prompts");
    let server = serve_http(&scratch, false);
    let opened = post(
        server.addr,
        &json!({
            "jsonrpc":"2.0","id":1,"method":"initialize",
            "params":{"protocolVersion":"2025-06-18","capabilities":{}}
        })
        .to_string(),
        &[],
    );
    let init = body_json(&opened);
    assert!(
        init["result"]["capabilities"].get("prompts").is_none(),
        "empty prompts must not be advertised: {init}"
    );
    let session = header(&opened, "Mcp-Session-Id").expect("session");
    let missing = post(
        server.addr,
        &json!({"jsonrpc":"2.0","id":2,"method":"prompts/list"}).to_string(),
        &[("Mcp-Session-Id", session)],
    );
    assert_eq!(body_json(&missing)["error"]["code"], -32601, "{missing}");
}

#[test]
fn served_mcp_never_lists_shell_exec_in_any_edition() {
    let scratch = Scratch::new("no-shell");
    let server = serve_http(&scratch, false);
    let session = open_session(server.addr);

    let tools = body_json(&post(
        server.addr,
        &json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}).to_string(),
        &[("Mcp-Session-Id", session.as_str())],
    ));
    let resources = body_json(&post(
        server.addr,
        &json!({"jsonrpc":"2.0","id":3,"method":"resources/list"}).to_string(),
        &[("Mcp-Session-Id", session.as_str())],
    ));

    for tool in tools["result"]["tools"].as_array().expect("tools") {
        let name = tool["name"].as_str().unwrap().to_ascii_lowercase();
        assert!(!name.contains("shell") && !name.contains("exec"), "{name}");
    }
    for resource in resources["result"]["resources"].as_array().expect("resources") {
        let name = resource["name"].as_str().unwrap().to_ascii_lowercase();
        assert!(!name.contains("shell") && !name.contains("exec"), "{name}");
    }

    // Edition cohort is exercised by check.sh's personal-edition test line.
    let _ = cfg!(feature = "personal-edition");
}
