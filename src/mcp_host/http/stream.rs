//! Bounded, resumable Server-Sent Events buffer for one MCP HTTP session.
//!
//! ## What this is
//!
//! Streamable HTTP (`2025-06-18`) lets a client `GET` the MCP endpoint with
//! `Accept: text/event-stream` and resume with `Last-Event-ID`. This module is
//! the per-session ring of **server-originated** SSE events that makes that
//! resume possible without an unbounded queue: past
//! [`MAX_SSE_BUFFER_EVENTS`] every attached consumer is marked disconnected
//! rather than growing memory.
//!
//! Ordinary POST JSON-RPC responses are **not** buffered here. Per the pinned
//! transport, GET listens for server messages / stream resume — it is not a
//! broadcast of every POST response. Resume cursors apply only to events that
//! were pushed onto this stream (originating SSE traffic), never to completed
//! JSON responses delivered once on POST.
//!
//! ## What this is not
//!
//! It is not an authentication boundary, not a cross-session bus, and not a
//! substitute for `notifications/cancelled`. Event ids are opaque cursors
//! inside one session only.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

#[cfg(test)]
use crate::mcp_host::limits::SSE_IDLE_TIMEOUT;
use crate::mcp_host::limits::{MAX_SSE_BUFFER_EVENTS, MAX_SSE_EVENT_BYTES};

/// One buffered SSE event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub id: String,
    pub data: String,
}

/// Push outcome for the session stream.
///
/// Retained for server-originated SSE producers (and unit-tested). Ordinary
/// POST JSON responses must not call [`SessionStream::push`].
#[allow(dead_code)] // producer API; no shipped server-push path yet
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushOutcome {
    /// Event retained.
    Ok,
    /// Payload exceeded [`MAX_SSE_EVENT_BYTES`].
    TooLarge,
    /// Buffer was at capacity; slow consumers were disconnected and the new
    /// event was retained as the sole post-clear entry.
    SlowConsumerDisconnected,
}

/// Result of replaying after a client `Last-Event-ID`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplayResult {
    /// Events strictly after the cursor (may be empty when caught up).
    Events(Vec<SseEvent>),
    /// The cursor was issued earlier but is no longer retained (overflow), or
    /// was never a valid id for this stream.
    Disconnected,
}

/// Where a GET listener should start reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListenCursor {
    /// Fresh GET without `Last-Event-ID`: deliver only events assigned at or
    /// after this id (the stream's `next_id` at attach time). Does not replay
    /// retained history.
    FromId(u64),
    /// Resume after this retained event id.
    AfterEvent(String),
}

/// Bounded SSE buffer for server-originated messages on one session.
///
/// Producers are explicit [`SessionStream::push`] calls (server messages), not
/// the ordinary POST JSON response path.
#[derive(Clone)]
pub struct SessionStream {
    inner: Arc<Inner>,
}

struct Inner {
    state: Mutex<State>,
    ready: Condvar,
}

struct State {
    events: VecDeque<SseEvent>,
    next_id: u64,
    /// Monotonic generation bumped whenever slow consumers must drop.
    disconnect_generation: u64,
    max_events: usize,
}

impl SessionStream {
    #[must_use]
    pub fn new() -> Self {
        Self::with_capacity(MAX_SSE_BUFFER_EVENTS)
    }

    #[must_use]
    pub fn with_capacity(max_events: usize) -> Self {
        Self {
            inner: Arc::new(Inner {
                state: Mutex::new(State {
                    events: VecDeque::new(),
                    next_id: 1,
                    disconnect_generation: 0,
                    max_events: max_events.max(1),
                }),
                ready: Condvar::new(),
            }),
        }
    }

    /// Id that will be assigned to the next successful [`Self::push`].
    #[must_use]
    pub fn next_event_id(&self) -> u64 {
        self.lock().next_id
    }

    /// Append `data` as the next event. Disconnects slow consumers at capacity,
    /// then retains the new event as the first post-clear entry.
    ///
    /// Not called from the POST JSON path — only for server-originated SSE.
    #[allow(dead_code)] // producer API; no shipped server-push path yet
    pub fn push(&self, data: impl Into<String>) -> PushOutcome {
        let data = data.into();
        if data.len() > MAX_SSE_EVENT_BYTES {
            return PushOutcome::TooLarge;
        }
        let mut state = self.lock();
        let mut outcome = PushOutcome::Ok;
        if state.events.len() >= state.max_events {
            state.disconnect_generation = state.disconnect_generation.saturating_add(1);
            state.events.clear();
            outcome = PushOutcome::SlowConsumerDisconnected;
        }
        let id = state.next_id;
        state.next_id = state.next_id.saturating_add(1);
        state.events.push_back(SseEvent {
            id: id.to_string(),
            data,
        });
        self.inner.ready.notify_all();
        outcome
    }

    /// Snapshot of the current disconnect generation for a new GET consumer.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.lock().disconnect_generation
    }

    /// Build the listen cursor for a GET. `None` starts at the live watermark
    /// (no history replay). `Some(id)` resumes after that id when retained.
    pub fn listen_cursor(&self, last_event_id: Option<&str>) -> Result<ListenCursor, ()> {
        match last_event_id {
            None => Ok(ListenCursor::FromId(self.next_event_id())),
            Some(id) => match self.replay_after(Some(id)) {
                ReplayResult::Disconnected => Err(()),
                ReplayResult::Events(_) => Ok(ListenCursor::AfterEvent(id.to_owned())),
            },
        }
    }

    /// Events strictly after `last_event_id`.
    ///
    /// - `None` → empty (fresh GET must not replay retained history).
    /// - `Some(id)` → events after `id`, or [`ReplayResult::Disconnected`] when
    ///   `id` is missing from the retained buffer (including after overflow).
    #[must_use]
    pub fn replay_after(&self, last_event_id: Option<&str>) -> ReplayResult {
        let state = self.lock();
        let Some(last) = last_event_id else {
            return ReplayResult::Events(Vec::new());
        };
        match cursor_position(&state.events, last, state.next_id) {
            CursorPosition::Retained { index } => ReplayResult::Events(
                state
                    .events
                    .iter()
                    .skip(index.saturating_add(1))
                    .cloned()
                    .collect(),
            ),
            CursorPosition::Missing | CursorPosition::Unknown => ReplayResult::Disconnected,
        }
    }

    /// Wait until a new event appears past `cursor`, the generation bumps, or
    /// `idle` elapses. A vanished resume cursor yields [`WaitResult::Disconnected`]
    /// instead of idling forever.
    pub fn wait_after(&self, cursor: &ListenCursor, generation: u64, idle: Duration) -> WaitResult {
        let deadline = Instant::now() + idle;
        let mut state = self.lock();
        loop {
            if state.disconnect_generation != generation {
                return WaitResult::Disconnected;
            }
            match next_after(&state.events, cursor, state.next_id) {
                NextAfter::Event(event) => return WaitResult::Event(event),
                NextAfter::CursorGone => return WaitResult::Disconnected,
                NextAfter::Waiting => {}
            }
            let now = Instant::now();
            if now >= deadline {
                return WaitResult::IdleTimeout;
            }
            let (guard, wait) = self
                .inner
                .ready
                .wait_timeout(state, deadline.saturating_duration_since(now))
                .unwrap_or_else(|error| error.into_inner());
            state = guard;
            if wait.timed_out() {
                return WaitResult::IdleTimeout;
            }
        }
    }

    #[cfg(test)]
    #[must_use]
    pub fn len(&self) -> usize {
        self.lock().events.len()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.inner
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

impl Default for SessionStream {
    fn default() -> Self {
        Self::new()
    }
}

/// Outcome of waiting on the session stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WaitResult {
    Event(SseEvent),
    Disconnected,
    IdleTimeout,
}

enum CursorPosition {
    Retained {
        index: usize,
    },
    /// Id was assigned earlier (`id < next_id`) but is no longer buffered.
    Missing,
    /// Id was never assigned on this stream.
    Unknown,
}

fn cursor_position(events: &VecDeque<SseEvent>, last: &str, next_id: u64) -> CursorPosition {
    if let Some(index) = events.iter().position(|event| event.id == last) {
        return CursorPosition::Retained { index };
    }
    match last.parse::<u64>() {
        Ok(id) if id > 0 && id < next_id => CursorPosition::Missing,
        _ => CursorPosition::Unknown,
    }
}

enum NextAfter {
    Event(SseEvent),
    Waiting,
    CursorGone,
}

fn next_after(events: &VecDeque<SseEvent>, cursor: &ListenCursor, next_id: u64) -> NextAfter {
    match cursor {
        ListenCursor::FromId(min_id) => {
            match events
                .iter()
                .find(|event| event.id.parse::<u64>().ok().is_some_and(|id| id >= *min_id))
                .cloned()
            {
                Some(event) => NextAfter::Event(event),
                None => NextAfter::Waiting,
            }
        }
        ListenCursor::AfterEvent(last) => match cursor_position(events, last, next_id) {
            CursorPosition::Retained { index } => match events.get(index.saturating_add(1)) {
                Some(event) => NextAfter::Event(event.clone()),
                None => NextAfter::Waiting,
            },
            CursorPosition::Missing | CursorPosition::Unknown => NextAfter::CursorGone,
        },
    }
}

/// Advance a listen cursor after successfully delivering `event`.
#[must_use]
pub fn advance_cursor(event: &SseEvent) -> ListenCursor {
    ListenCursor::AfterEvent(event.id.clone())
}

/// Render one SSE event block (including trailing blank line).
#[must_use]
pub fn format_sse_event(event: &SseEvent) -> Vec<u8> {
    let mut out = Vec::with_capacity(event.data.len() + event.id.len() + 16);
    out.extend_from_slice(b"id: ");
    out.extend_from_slice(event.id.as_bytes());
    out.extend_from_slice(b"\n");
    for line in event.data.split('\n') {
        out.extend_from_slice(b"data: ");
        out.extend_from_slice(line.as_bytes());
        out.extend_from_slice(b"\n");
    }
    out.extend_from_slice(b"\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp_host::limits::MAX_SSE_EVENT_BYTES;

    #[test]
    fn an_oversized_sse_payload_is_refused() {
        let stream = SessionStream::with_capacity(4);
        let huge = "x".repeat(MAX_SSE_EVENT_BYTES + 1);
        assert_eq!(stream.push(huge), PushOutcome::TooLarge);
        assert_eq!(stream.len(), 0);
    }

    #[test]
    fn sse_idle_timeout_is_the_documented_ceiling() {
        assert_eq!(SSE_IDLE_TIMEOUT, Duration::from_secs(3));
    }

    #[test]
    fn resume_replays_only_events_after_last_event_id() {
        let stream = SessionStream::with_capacity(8);
        assert_eq!(stream.push("one"), PushOutcome::Ok);
        assert_eq!(stream.push("two"), PushOutcome::Ok);
        assert_eq!(stream.push("three"), PushOutcome::Ok);
        let ReplayResult::Events(replayed) = stream.replay_after(Some("1")) else {
            panic!("retained cursor must replay");
        };
        assert_eq!(
            replayed
                .iter()
                .map(|event| event.data.as_str())
                .collect::<Vec<_>>(),
            ["two", "three"]
        );
    }

    #[test]
    fn fresh_get_does_not_replay_retained_history() {
        let stream = SessionStream::with_capacity(8);
        assert_eq!(stream.push("one"), PushOutcome::Ok);
        assert_eq!(stream.push("two"), PushOutcome::Ok);
        assert_eq!(stream.replay_after(None), ReplayResult::Events(Vec::new()));
        let ListenCursor::FromId(min_id) = stream.listen_cursor(None).expect("fresh") else {
            panic!("expected watermark cursor");
        };
        assert_eq!(min_id, 3);
    }

    #[test]
    fn expired_last_event_id_is_disconnected_not_silent() {
        let stream = SessionStream::with_capacity(2);
        assert_eq!(stream.push("a"), PushOutcome::Ok);
        assert_eq!(stream.push("b"), PushOutcome::Ok);
        assert_eq!(stream.push("c"), PushOutcome::SlowConsumerDisconnected);
        assert_eq!(stream.replay_after(Some("1")), ReplayResult::Disconnected);
        assert_eq!(stream.replay_after(Some("2")), ReplayResult::Disconnected);
        let generation = stream.generation();
        let cursor = ListenCursor::AfterEvent("1".into());
        assert_eq!(
            stream.wait_after(&cursor, generation, Duration::from_millis(20)),
            WaitResult::Disconnected
        );
        // Post-clear event "3" is retained and resumable from a live cursor.
        let ReplayResult::Events(replayed) = stream.replay_after(Some("3")) else {
            panic!("live post-clear id must resume");
        };
        assert!(replayed.is_empty());
    }

    #[test]
    fn pushing_past_capacity_disconnects_slow_consumers() {
        let stream = SessionStream::with_capacity(2);
        let generation = stream.generation();
        assert_eq!(stream.push("a"), PushOutcome::Ok);
        assert_eq!(stream.push("b"), PushOutcome::Ok);
        assert_eq!(stream.push("c"), PushOutcome::SlowConsumerDisconnected);
        assert_ne!(stream.generation(), generation);
        assert_eq!(stream.len(), 1);
        assert_eq!(stream.events_data(), ["c"]);
    }

    impl SessionStream {
        #[cfg(test)]
        fn events_data(&self) -> Vec<String> {
            self.lock()
                .events
                .iter()
                .map(|event| event.data.clone())
                .collect()
        }
    }
}
