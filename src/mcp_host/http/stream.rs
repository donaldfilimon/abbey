//! Bounded, resumable Server-Sent Events buffer for one MCP HTTP session.
//!
//! ## What this is
//!
//! Streamable HTTP (`2025-06-18`) lets a client `GET` the MCP endpoint with
//! `Accept: text/event-stream` and resume with `Last-Event-ID`. This module is
//! the per-session ring of events that makes that resume possible without an
//! unbounded queue: past [`MAX_SSE_BUFFER_EVENTS`] every attached consumer is
//! marked disconnected rather than growing memory.
//!
//! ## What this is not
//!
//! It is not an authentication boundary, not a cross-session bus, and not a
//! substitute for `notifications/cancelled`. Event ids are opaque cursors
//! inside one session only.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::mcp_host::limits::{MAX_SSE_BUFFER_EVENTS, MAX_SSE_EVENT_BYTES};
#[cfg(test)]
use crate::mcp_host::limits::SSE_IDLE_TIMEOUT;

/// One buffered SSE event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub id: String,
    pub data: String,
}

/// Push outcome for the session stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushOutcome {
    /// Event retained.
    Ok,
    /// Payload exceeded [`MAX_SSE_EVENT_BYTES`].
    TooLarge,
    /// Buffer was at capacity; slow consumers were disconnected.
    SlowConsumerDisconnected,
}

/// Bounded SSE buffer shared by producers (POST) and one-or-more GET consumers.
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

    /// Append `data` as the next event. Disconnects slow consumers at capacity.
    pub fn push(&self, data: impl Into<String>) -> PushOutcome {
        let data = data.into();
        if data.len() > MAX_SSE_EVENT_BYTES {
            return PushOutcome::TooLarge;
        }
        let mut state = self.lock();
        if state.events.len() >= state.max_events {
            state.disconnect_generation = state.disconnect_generation.saturating_add(1);
            state.events.clear();
            self.inner.ready.notify_all();
            return PushOutcome::SlowConsumerDisconnected;
        }
        let id = state.next_id;
        state.next_id = state.next_id.saturating_add(1);
        state.events.push_back(SseEvent {
            id: id.to_string(),
            data,
        });
        self.inner.ready.notify_all();
        PushOutcome::Ok
    }

    /// Snapshot of the current disconnect generation for a new GET consumer.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.lock().disconnect_generation
    }

    /// Events strictly after `last_event_id` (None = from the oldest retained).
    #[must_use]
    pub fn replay_after(&self, last_event_id: Option<&str>) -> Vec<SseEvent> {
        let state = self.lock();
        let Some(last) = last_event_id else {
            return state.events.iter().cloned().collect();
        };
        state
            .events
            .iter()
            .skip_while(|event| event.id != last)
            .skip(1)
            .cloned()
            .collect()
    }

    /// Wait until a new event appears, the generation bumps, or `idle` elapses.
    pub fn wait_after(
        &self,
        last_event_id: Option<&str>,
        generation: u64,
        idle: Duration,
    ) -> WaitResult {
        let deadline = Instant::now() + idle;
        let mut state = self.lock();
        loop {
            if state.disconnect_generation != generation {
                return WaitResult::Disconnected;
            }
            if let Some(event) = next_after(&state.events, last_event_id) {
                return WaitResult::Event(event);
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

fn next_after(events: &VecDeque<SseEvent>, last_event_id: Option<&str>) -> Option<SseEvent> {
    match last_event_id {
        None => events.front().cloned(),
        Some(last) => events
            .iter()
            .skip_while(|event| event.id != last)
            .nth(1)
            .cloned(),
    }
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
        let replayed = stream.replay_after(Some("1"));
        assert_eq!(
            replayed
                .iter()
                .map(|event| event.data.as_str())
                .collect::<Vec<_>>(),
            ["two", "three"]
        );
    }

    #[test]
    fn pushing_past_capacity_disconnects_slow_consumers() {
        let stream = SessionStream::with_capacity(2);
        let generation = stream.generation();
        assert_eq!(stream.push("a"), PushOutcome::Ok);
        assert_eq!(stream.push("b"), PushOutcome::Ok);
        assert_eq!(stream.push("c"), PushOutcome::SlowConsumerDisconnected);
        assert_ne!(stream.generation(), generation);
        assert_eq!(stream.len(), 0);
    }
}
