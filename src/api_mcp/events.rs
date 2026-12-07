//! Bounded monotonic event ring buffer and async wakeup bus for MCP clients.

use std::collections::VecDeque;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::broadcast;

use super::config::normalize_thread_key;

const MAX_EVENT_RING: usize = 1000;

/// Real-time event emitted by `ctdozlite` for MCP polling, long-polling, and SSE/stdio notifications.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct McpEvent {
    pub cursor: u64,
    pub ts: i64,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_group: Option<bool>,
    pub data: Value,
}

struct EventBusState {
    latest_cursor: u64,
    ring: VecDeque<McpEvent>,
}

/// Thread-safe event bus combining a bounded replay ring with broadcast wakeups.
pub struct McpEventBus {
    state: Mutex<EventBusState>,
    tx: broadcast::Sender<McpEvent>,
}

impl Default for McpEventBus {
    fn default() -> Self {
        Self::new()
    }
}

impl McpEventBus {
    /// Create an empty event bus starting with latest committed cursor `0`.
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(256);
        Self {
            state: Mutex::new(EventBusState {
                latest_cursor: 0,
                ring: VecDeque::with_capacity(MAX_EVENT_RING),
            }),
            tx,
        }
    }

    /// Append a new event to the ring buffer and notify live subscribers in one serialized step.
    pub fn publish(&self, kind: &str, thread_id: Option<String>, data: Value) -> McpEvent {
        let is_group = data.get("is_group").and_then(Value::as_bool);
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.latest_cursor += 1;
        let ev = McpEvent {
            cursor: guard.latest_cursor,
            ts: crate::login::unix_now(),
            kind: kind.to_string(),
            thread_id,
            is_group,
            data,
        };
        if guard.ring.len() >= MAX_EVENT_RING {
            guard.ring.pop_front();
        }
        guard.ring.push_back(ev.clone());
        let _ = self.tx.send(ev.clone());
        ev
    }

    /// Clear buffered historical events while keeping `latest_cursor` monotonic.
    pub fn clear_buffer(&self) {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.ring.clear();
    }

    /// Return the cursor of the most recently committed event, or `0` if none yet.
    pub fn latest_cursor(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .latest_cursor
    }

    /// Subscribe to newly published events.
    pub fn subscribe(&self) -> broadcast::Receiver<McpEvent> {
        self.tx.subscribe()
    }

    /// Return the number of currently active event subscribers.
    pub fn subscriber_count(&self) -> usize {
        self.tx.receiver_count()
    }

    /// Query buffered events strictly newer than `since_cursor` that satisfy `allow_event`,
    /// applying scope filtering before pagination and returning `(events, latest_cursor)`.
    pub fn events_since_filtered<F>(
        &self,
        since_cursor: u64,
        kinds: Option<&[String]>,
        thread_id: Option<&str>,
        limit: usize,
        mut allow_event: F,
    ) -> (Vec<McpEvent>, u64)
    where
        F: FnMut(&McpEvent) -> bool,
    {
        let clamped_limit = limit.clamp(1, 200);
        let target_tid = thread_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(normalize_thread_key);
        let guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let events = guard
            .ring
            .iter()
            .filter(|ev| ev.cursor > since_cursor)
            .filter(|ev| event_matches(ev, kinds, target_tid.as_deref()))
            .filter(|ev| allow_event(ev))
            .take(clamped_limit)
            .cloned()
            .collect();
        (events, guard.latest_cursor)
    }

    /// Query buffered events strictly newer than `since_cursor` that satisfy `allow_thread`,
    /// applying scope filtering before pagination and returning `(events, latest_cursor)`.
    pub fn events_since_scoped<F>(
        &self,
        since_cursor: u64,
        kinds: Option<&[String]>,
        thread_id: Option<&str>,
        limit: usize,
        mut allow_thread: F,
    ) -> (Vec<McpEvent>, u64)
    where
        F: FnMut(&str) -> bool,
    {
        self.events_since_filtered(since_cursor, kinds, thread_id, limit, |ev| {
            ev.thread_id.as_deref().is_none_or(&mut allow_thread)
        })
    }

    /// Query buffered events strictly newer than `since_cursor`.
    pub fn events_since(
        &self,
        since_cursor: u64,
        kinds: Option<&[String]>,
        thread_id: Option<&str>,
        limit: usize,
    ) -> Vec<McpEvent> {
        self.events_since_scoped(since_cursor, kinds, thread_id, limit, |_| true)
            .0
    }

    /// Wait up to `timeout_ms` (clamped to 30 seconds) until at least one matching event newer
    /// than `since_cursor` and permitted by `allow_event` is available, returning `(events, latest_cursor)`.
    pub async fn wait_for_events_filtered<F>(
        &self,
        since_cursor: u64,
        kinds: Option<&[String]>,
        thread_id: Option<&str>,
        limit: usize,
        timeout_ms: u64,
        mut allow_event: F,
    ) -> (Vec<McpEvent>, u64)
    where
        F: FnMut(&McpEvent) -> bool,
    {
        let mut rx = self.tx.subscribe();
        let immediate =
            self.events_since_filtered(since_cursor, kinds, thread_id, limit, &mut allow_event);
        if !immediate.0.is_empty() || timeout_ms == 0 {
            return immediate;
        }

        let target_tid = thread_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(normalize_thread_key);
        let deadline =
            tokio::time::Instant::now() + std::time::Duration::from_millis(timeout_ms.min(30_000));

        loop {
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return self.events_since_filtered(
                    since_cursor,
                    kinds,
                    thread_id,
                    limit,
                    &mut allow_event,
                );
            }
            let remaining = deadline - now;
            match tokio::time::timeout(remaining, rx.recv()).await {
                Ok(Ok(ev)) => {
                    if ev.cursor > since_cursor
                        && event_matches(&ev, kinds, target_tid.as_deref())
                        && allow_event(&ev)
                    {
                        return self.events_since_filtered(
                            since_cursor,
                            kinds,
                            thread_id,
                            limit,
                            &mut allow_event,
                        );
                    }
                }
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => {
                    let hit = self.events_since_filtered(
                        since_cursor,
                        kinds,
                        thread_id,
                        limit,
                        &mut allow_event,
                    );
                    if !hit.0.is_empty() {
                        return hit;
                    }
                }
                Ok(Err(broadcast::error::RecvError::Closed)) | Err(_) => {
                    return self.events_since_filtered(
                        since_cursor,
                        kinds,
                        thread_id,
                        limit,
                        &mut allow_event,
                    );
                }
            }
        }
    }

    /// Wait up to `timeout_ms` (clamped to 30 seconds) until at least one matching event newer
    /// than `since_cursor` and permitted by `allow_thread` is available, returning `(events, latest_cursor)`.
    pub async fn wait_for_events_scoped<F>(
        &self,
        since_cursor: u64,
        kinds: Option<&[String]>,
        thread_id: Option<&str>,
        limit: usize,
        timeout_ms: u64,
        mut allow_thread: F,
    ) -> (Vec<McpEvent>, u64)
    where
        F: FnMut(&str) -> bool,
    {
        self.wait_for_events_filtered(since_cursor, kinds, thread_id, limit, timeout_ms, |ev| {
            ev.thread_id.as_deref().is_none_or(&mut allow_thread)
        })
        .await
    }

    /// Wait up to `timeout_ms` (clamped to 30 seconds) until at least one matching event newer
    /// than `since_cursor` is available.
    pub async fn wait_for_events(
        &self,
        since_cursor: u64,
        kinds: Option<&[String]>,
        thread_id: Option<&str>,
        limit: usize,
        timeout_ms: u64,
    ) -> Vec<McpEvent> {
        self.wait_for_events_scoped(since_cursor, kinds, thread_id, limit, timeout_ms, |_| true)
            .await
            .0
    }
}

fn event_matches(ev: &McpEvent, kinds: Option<&[String]>, target_tid_norm: Option<&str>) -> bool {
    if let Some(kind_list) = kinds {
        if !kind_list.is_empty()
            && !kind_list
                .iter()
                .any(|k| k.trim().eq_ignore_ascii_case(&ev.kind))
        {
            return false;
        }
    }
    if let Some(target_norm) = target_tid_norm {
        let Some(ref ev_tid) = ev.thread_id else {
            return false;
        };
        if normalize_thread_key(ev_tid) != target_norm && ev_tid.trim() != target_norm {
            return false;
        }
    }
    true
}
