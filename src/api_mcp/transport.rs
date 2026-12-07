//! Non-blocking stdio JSON-RPC 2.0, local HTTP REST, Streamable HTTP (`/mcp`), and SSE transports.

use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use serde_json::{json, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpListener;

use crate::scheduler;
use crate::store::ThreadKeyResolution;

use super::config::{constant_time_eq, is_group_thread_alias, normalize_thread_key, McpConfig};
use super::events::McpEvent;
use super::protocol::handle_mcp_message;
use super::runtime::{
    is_profile_access_denied_err, load_account_threads_for_export_on_store,
    load_autoreply_rules_strict_from, replace_autoreply_rules_at, validate_autoreply_rule,
    AutoReplyRule, HistoryAccess, McpRuntime, PROFILE_ACCESS_ERROR, PROFILE_ACCESS_RPC_CODE,
};
use super::tools;

const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;
const HTTP_READ_TIMEOUT: Duration = Duration::from_secs(30);

fn log_level_rank(level: &str) -> u8 {
    match level.to_ascii_lowercase().as_str() {
        "debug" => 0,
        "info" => 1,
        "notice" => 2,
        "warning" => 3,
        "error" => 4,
        "critical" => 5,
        "alert" => 6,
        "emergency" => 7,
        _ => 1,
    }
}

fn event_log_level(kind: &str) -> &'static str {
    match kind {
        "session_expired" => "warning",
        "status" => "notice",
        _ => "info",
    }
}

fn subscribed_uris_for_event(runtime: &McpRuntime, ev: &McpEvent) -> Vec<String> {
    let Ok(subs) = runtime.subscriptions.lock() else {
        return Vec::new();
    };
    if subs.is_empty() {
        return Vec::new();
    }

    let mut matched = Vec::new();
    if subs.contains("zalo://inbox/events") {
        matched.push("zalo://inbox/events".to_string());
    }
    if matches!(ev.kind.as_str(), "status" | "session_expired") && subs.contains("zalo://status") {
        matched.push("zalo://status".to_string());
    }
    if matches!(
        ev.kind.as_str(),
        "message" | "message_received" | "message_sent" | "file_done" | "messages_synced"
    ) && subs.contains("zalo://threads")
    {
        matched.push("zalo://threads".to_string());
    }
    if ev.kind == "scheduled_updated" && subs.contains("zalo://scheduled") {
        matched.push("zalo://scheduled".to_string());
    }
    if ev.kind == "autoreply_updated"
        && runtime.config.bound_thread.is_none()
        && subs.contains("zalo://autoreply")
    {
        matched.push("zalo://autoreply".to_string());
    }
    if let Some(ref tid) = ev.thread_id {
        let tid_norm = normalize_thread_key(tid);
        for uri in subs.iter() {
            if let Some(rest) = uri.strip_prefix("zalo://threads/") {
                let (target_base, query_opt) = match rest.split_once('?') {
                    Some((b, q)) => (b, Some(q)),
                    None => (rest, None),
                };
                if let Some(sub_tid) = target_base
                    .strip_suffix("/messages")
                    .or_else(|| target_base.strip_suffix("/attachments"))
                {
                    if sub_tid == tid || normalize_thread_key(sub_tid) == tid_norm {
                        let sub_explicit_group = query_opt.and_then(|q| {
                            q.split('&')
                                .filter_map(|p| p.split_once('='))
                                .find(|(k, _)| *k == "is_group")
                                .and_then(|(_, v)| parse_opt_bool(v))
                        });
                        let sub_is_group = if is_group_thread_alias(sub_tid) {
                            Some(true)
                        } else {
                            sub_explicit_group
                        };
                        let type_matches = match (sub_is_group, ev.is_group) {
                            (Some(sg), Some(eg)) => sg == eg,
                            (Some(true), None) => is_group_thread_alias(tid),
                            _ => true,
                        };
                        if type_matches {
                            matched.push(uri.clone());
                        }
                    }
                }
            }
        }
    }
    matched
}

fn jsonrpc_contains_tool_call(raw: &Value) -> bool {
    match raw {
        Value::Object(_) => raw.get("method").and_then(Value::as_str) == Some("tools/call"),
        Value::Array(items) => items
            .iter()
            .any(|item| item.get("method").and_then(Value::as_str) == Some("tools/call")),
        _ => false,
    }
}

struct BatchMemberState {
    id: Option<Value>,
    is_invalid_element: bool,
    mutating: bool,
    started: bool,
    completed: Option<Option<Value>>,
}

struct PendingStdioTask {
    is_batch: bool,
    members: Arc<std::sync::Mutex<Vec<BatchMemberState>>>,
    handle: tokio::task::JoinHandle<()>,
}

pub fn request_is_mutating(item: &Value) -> bool {
    let Some(method) = item.get("method").and_then(Value::as_str) else {
        return false;
    };
    if method != "tools/call" {
        return false;
    }
    let params = item.get("params");
    let tool_name = params
        .and_then(|p| p.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let args = params.and_then(|p| p.get("arguments"));
    let action = args
        .and_then(|a| a.get("action"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match tool_name {
        "zalo_status"
        | "zalo_validate_session"
        | "zalo_list_threads"
        | "zalo_list_friends"
        | "zalo_list_groups"
        | "zalo_get_group_info"
        | "zalo_find_user_by_phone"
        | "zalo_get_user_status"
        | "zalo_get_events"
        | "zalo_wait_for_events"
        | "zalo_search_stickers"
        | "zalo_list_attachments"
        | "zalo_search_messages"
        | "zalo_call_status"
        | "zalo_call_list_devices" => false,
        "zalo_get_messages" => args
            .and_then(|a| a.get("sync_remote"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        "zalo_call_capture_frame" => args
            .and_then(|a| a.get("save_to_disk"))
            .and_then(Value::as_bool)
            .unwrap_or(false),
        "zalo_call_record_audio" => !matches!(action, None | Some("status")),
        "zalo_accounts" | "zalo_configure_autoreply" => !matches!(action, None | Some("list")),
        "zalo_manage_scheduled" => !matches!(action, Some("list")),
        "zalo_privacy" => !matches!(action, None | Some("status")),
        _ => true,
    }
}

fn non_notification_id(item: &Value) -> Option<Value> {
    let id = item.get("id")?;
    let is_notif = id.is_null()
        && item
            .get("method")
            .and_then(Value::as_str)
            .is_some_and(|m| m.starts_with("notifications/"));
    if is_notif {
        None
    } else {
        Some(id.clone())
    }
}

fn deadline_member_response(member: &BatchMemberState) -> Option<Value> {
    if let Some(ref finished) = member.completed {
        return finished.clone();
    }
    if member.is_invalid_element {
        return Some(json!({
            "jsonrpc": "2.0",
            "id": Value::Null,
            "error": {
                "code": -32600,
                "message": "Invalid Request: batch element must be a JSON object",
            }
        }));
    }
    let id = member.id.clone()?;
    let message = if member.started && member.mutating {
        "Request outcome unknown: stdin closed before mutating tool execution completed"
    } else {
        "Request cancelled: stdin closed before tool execution completed"
    };
    Some(json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": -32000,
            "message": message,
        }
    }))
}

/// Drive the MCP JSON-RPC 2.0 event/request loop over injected line channels.
///
/// Exposed for integration testing of EOF drain timeouts, task abortion, and single-handoff
/// batch response accounting without mutating process-wide stdin/stdout handles.
///
/// # Errors
/// Returns an error only on fatal internal failures.
pub async fn run_mcp_stdio_with_channels(
    runtime: Arc<McpRuntime>,
    mut in_rx: tokio::sync::mpsc::Receiver<String>,
    out_tx: std::sync::mpsc::Sender<String>,
    drain_timeout: Duration,
) -> Result<()> {
    let (done_tx, mut done_rx) = tokio::sync::mpsc::channel::<(u64, Option<String>)>(128);
    let mut ev_rx = runtime.events.subscribe();
    let mut pending_tasks: HashMap<u64, PendingStdioTask> = HashMap::new();
    let mut next_task_id: u64 = 1;
    let mut stdin_open = true;

    while stdin_open {
        tokio::select! {
            maybe_line = in_rx.recv(), if stdin_open => {
                match maybe_line {
                    Some(line) => {
                        match serde_json::from_str::<Value>(&line) {
                            Ok(raw) => {
                                if jsonrpc_contains_tool_call(&raw) {
                                    let task_id = next_task_id;
                                    next_task_id = next_task_id.wrapping_add(1);
                                    let rt_clone = Arc::clone(&runtime);
                                    let dtx = done_tx.clone();
                                    match raw {
                                        Value::Array(items) => {
                                            let initial: Vec<BatchMemberState> = items
                                                .iter()
                                                .map(|item| BatchMemberState {
                                                    id: non_notification_id(item),
                                                    is_invalid_element: !item.is_object(),
                                                    mutating: request_is_mutating(item),
                                                    started: false,
                                                    completed: None,
                                                })
                                                .collect();
                                            let members =
                                                Arc::new(std::sync::Mutex::new(initial));
                                            let members_ref = Arc::clone(&members);
                                            let handle = tokio::spawn(async move {
                                                let mut responses = Vec::new();
                                                for (idx, item) in items.iter().enumerate() {
                                                    if let Ok(mut guard) = members_ref.lock() {
                                                        if let Some(m) = guard.get_mut(idx) {
                                                            m.started = true;
                                                        }
                                                    }
                                                    let resp_opt = if !item.is_object() {
                                                        Some(json!({
                                                            "jsonrpc": "2.0",
                                                            "id": Value::Null,
                                                            "error": {
                                                                "code": -32600,
                                                                "message": "Invalid Request: batch element must be a JSON object",
                                                            }
                                                        }))
                                                    } else {
                                                        handle_mcp_message(&rt_clone, item).await
                                                    };
                                                    if let Ok(mut guard) = members_ref.lock() {
                                                        if let Some(m) = guard.get_mut(idx) {
                                                            m.completed = Some(resp_opt.clone());
                                                        }
                                                    }
                                                    if let Some(r) = resp_opt {
                                                        responses.push(r);
                                                    }
                                                }
                                                let payload = if responses.is_empty() {
                                                    None
                                                } else {
                                                    serde_json::to_string(&Value::Array(responses))
                                                        .ok()
                                                };
                                                let _ = dtx.send((task_id, payload)).await;
                                            });
                                            pending_tasks.insert(
                                                task_id,
                                                PendingStdioTask {
                                                    is_batch: true,
                                                    members,
                                                    handle,
                                                },
                                            );
                                        }
                                        single => {
                                            let initial = vec![BatchMemberState {
                                                id: non_notification_id(&single),
                                                is_invalid_element: false,
                                                mutating: request_is_mutating(&single),
                                                started: false,
                                                completed: None,
                                            }];
                                            let members =
                                                Arc::new(std::sync::Mutex::new(initial));
                                            let members_ref = Arc::clone(&members);
                                            let handle = tokio::spawn(async move {
                                                if let Ok(mut guard) = members_ref.lock() {
                                                    if let Some(m) = guard.get_mut(0) {
                                                        m.started = true;
                                                    }
                                                }
                                                let resp_opt =
                                                    handle_mcp_message(&rt_clone, &single).await;
                                                if let Ok(mut guard) = members_ref.lock() {
                                                    if let Some(m) = guard.get_mut(0) {
                                                        m.completed = Some(resp_opt.clone());
                                                    }
                                                }
                                                let payload = resp_opt.and_then(|resp| {
                                                    serde_json::to_string(&resp).ok()
                                                });
                                                let _ = dtx.send((task_id, payload)).await;
                                            });
                                            pending_tasks.insert(
                                                task_id,
                                                PendingStdioTask {
                                                    is_batch: false,
                                                    members,
                                                    handle,
                                                },
                                            );
                                        }
                                    }
                                } else if let Some(resp) = handle_mcp_message(&runtime, &raw).await {
                                    if let Ok(text) = serde_json::to_string(&resp) {
                                        let _ = out_tx.send(text);
                                    }
                                }
                            }
                            Err(e) => {
                                let err_resp = json!({
                                    "jsonrpc": "2.0",
                                    "id": Value::Null,
                                    "error": {
                                        "code": -32700,
                                        "message": format!("Parse error: {e}"),
                                    }
                                });
                                if let Ok(text) = serde_json::to_string(&err_resp) {
                                    let _ = out_tx.send(text);
                                }
                            }
                        }
                    }
                    None => {
                        stdin_open = false;
                    }
                }
            }
            Some((task_id, maybe_payload)) = done_rx.recv() => {
                pending_tasks.remove(&task_id);
                if let Some(text) = maybe_payload {
                    let _ = out_tx.send(text);
                }
            }
            ev_res = ev_rx.recv() => {
                if let Ok(ev) = ev_res {
                    if runtime.is_app_locked() {
                        continue;
                    }
                    let bound_hint = if runtime.config.bound_thread.is_some() {
                        match runtime.resolve_bound_thread_is_group().await {
                            Ok(h) => h,
                            Err(_) => continue,
                        }
                    } else {
                        None
                    };
                    if !runtime.is_event_permitted(&ev, bound_hint) {
                        continue;
                    }
                    for uri in subscribed_uris_for_event(&runtime, &ev) {
                        let notif = json!({
                            "jsonrpc": "2.0",
                            "method": "notifications/resources/updated",
                            "params": { "uri": uri },
                        });
                        if let Ok(text) = serde_json::to_string(&notif) {
                            let _ = out_tx.send(text);
                        }
                    }
                    let ev_level = event_log_level(&ev.kind);
                    let min_level = runtime
                        .log_level
                        .lock()
                        .map(|l| l.clone())
                        .unwrap_or_else(|_| "info".into());
                    if log_level_rank(ev_level) >= log_level_rank(&min_level) && ev.kind != "status" {
                        let notif = json!({
                            "jsonrpc": "2.0",
                            "method": "notifications/message",
                            "params": {
                                "level": ev_level,
                                "logger": "ctdozlite",
                                "data": ev,
                            }
                        });
                        if let Ok(text) = serde_json::to_string(&notif) {
                            let _ = out_tx.send(text);
                        }
                    }
                }
            }
        }
    }

    let deadline = tokio::time::Instant::now() + drain_timeout;
    loop {
        while let Ok((task_id, maybe_payload)) = done_rx.try_recv() {
            pending_tasks.remove(&task_id);
            if let Some(text) = maybe_payload {
                let _ = out_tx.send(text);
            }
        }
        if pending_tasks.is_empty() {
            break;
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            let mut timed_out = Vec::with_capacity(pending_tasks.len());
            let mut aborted_handles = Vec::with_capacity(pending_tasks.len());
            for (task_id, task) in pending_tasks.drain() {
                task.handle.abort();
                aborted_handles.push(task.handle);
                timed_out.push((task_id, task.is_batch, task.members));
            }
            let _ = tokio::time::timeout(
                Duration::from_millis(250),
                futures_util::future::join_all(aborted_handles),
            )
            .await;
            let mut finished_ids = std::collections::HashSet::new();
            while let Ok((task_id, maybe_payload)) = done_rx.try_recv() {
                finished_ids.insert(task_id);
                if let Some(text) = maybe_payload {
                    let _ = out_tx.send(text);
                }
            }
            for (task_id, is_batch, members_arc) in timed_out {
                if finished_ids.contains(&task_id) {
                    continue;
                }
                if let Ok(members) = members_arc.lock() {
                    if is_batch {
                        let batch_resps: Vec<Value> = members
                            .iter()
                            .filter_map(deadline_member_response)
                            .collect();
                        if !batch_resps.is_empty() {
                            if let Ok(text) = serde_json::to_string(&Value::Array(batch_resps)) {
                                let _ = out_tx.send(text);
                            }
                        }
                    } else if let Some(resp) = members.first().and_then(deadline_member_response) {
                        if let Ok(text) = serde_json::to_string(&resp) {
                            let _ = out_tx.send(text);
                        }
                    }
                }
            }
            break;
        }
        let step = (deadline - now).min(Duration::from_millis(50));
        if let Ok(Some((task_id, maybe_payload))) = tokio::time::timeout(step, done_rx.recv()).await
        {
            pending_tasks.remove(&task_id);
            if let Some(text) = maybe_payload {
                let _ = out_tx.send(text);
            }
        }
    }

    Ok(())
}

/// Run the MCP server over `stdin`/`stdout` (newline-delimited JSON-RPC 2.0) using dedicated OS
/// reader and writer threads so neither async workers nor event notifications ever block.
///
/// # Errors
/// Returns an error only on fatal internal channel/task failures.
pub async fn run_mcp_stdio_server_with_runtime(runtime: Arc<McpRuntime>) -> Result<()> {
    let (in_tx, in_rx) = tokio::sync::mpsc::channel::<String>(128);
    let (out_tx, out_rx) = std::sync::mpsc::channel::<String>();

    std::thread::Builder::new()
        .name("mcp-stdin-reader".into())
        .spawn(move || {
            let stdin = std::io::stdin();
            let mut lock = stdin.lock();
            let mut line = String::new();
            loop {
                line.clear();
                match lock.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        if in_tx.blocking_send(trimmed.to_string()).is_err() {
                            break;
                        }
                    }
                }
            }
        })?;

    let writer_handle = std::thread::Builder::new()
        .name("mcp-stdout-writer".into())
        .spawn(move || {
            let stdout = std::io::stdout();
            let mut lock = stdout.lock();
            while let Ok(payload) = out_rx.recv() {
                if lock.write_all(payload.as_bytes()).is_err()
                    || lock.write_all(b"\n").is_err()
                    || lock.flush().is_err()
                {
                    break;
                }
            }
        })?;

    let res = run_mcp_stdio_with_channels(
        Arc::clone(&runtime),
        in_rx,
        out_tx.clone(),
        Duration::from_secs(35),
    )
    .await;

    runtime.shutdown();
    drop(out_tx);
    let _ = writer_handle.join();
    res
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let h1 = (bytes[i + 1] as char).to_digit(16);
                let h2 = (bytes[i + 2] as char).to_digit(16);
                if let (Some(a), Some(b)) = (h1, h2) {
                    out.push(((a << 4) | b) as u8);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_query_params(query: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (percent_decode(k), percent_decode(v)),
            None => (percent_decode(pair), String::new()),
        };
        if !k.is_empty() {
            map.insert(k, v);
        }
    }
    map
}

fn parse_opt_bool(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn map_tool_error_status(err: &Value) -> u16 {
    let msg = err.get("error").and_then(Value::as_str).unwrap_or_default();
    if msg.contains("app_locked:") {
        423
    } else if msg.contains("--mcp-read-only")
        || msg.contains("--mcp-allow-threads")
        || msg.contains("--mcp-upload-dir")
        || msg.contains("wrong_thread:")
    {
        403
    } else {
        400
    }
}

fn tool_result_to_http(res: tools::ToolResult) -> (u16, Value) {
    if res.is_error {
        let code = res
            .http_status_override
            .unwrap_or_else(|| map_tool_error_status(&res.json_payload));
        (code, res.json_payload)
    } else {
        (200, res.json_payload)
    }
}

fn mcp_response_is_profile_denied(resp: &Value) -> bool {
    resp.get("error")
        .and_then(|e| e.get("code"))
        .and_then(Value::as_i64)
        == Some(PROFILE_ACCESS_RPC_CODE)
}

fn normalize_send_body(mut v: Value) -> Value {
    if let Some(obj) = v.as_object_mut() {
        if !obj.contains_key("to_id") {
            if let Some(tid) = obj.get("thread_id").cloned() {
                obj.insert("to_id".into(), tid);
            }
        }
        if !obj.contains_key("when") {
            if let Some(deliver_at) = obj.get("deliver_at").and_then(Value::as_i64) {
                obj.insert("when".into(), json!(deliver_at.to_string()));
            }
        }
    }
    v
}

/// Handle a REST API or Streamable HTTP JSON-RPC request against [`McpRuntime`].
pub async fn handle_rest_request_with_runtime(
    runtime: &Arc<McpRuntime>,
    method: &str,
    path_and_query: &str,
    body: &str,
) -> (u16, Value) {
    Box::pin(handle_rest_request_inner(
        runtime,
        method,
        path_and_query,
        body,
    ))
    .await
}

async fn handle_rest_request_inner(
    runtime: &Arc<McpRuntime>,
    method: &str,
    path_and_query: &str,
    body: &str,
) -> (u16, Value) {
    let method_up = method.trim().to_ascii_uppercase();
    let (path_raw, query_raw) = match path_and_query.split_once('?') {
        Some((p, q)) => (p, q),
        None => (path_and_query, ""),
    };
    let path = path_raw.trim_end_matches('/');
    let path = if path.is_empty() { "/" } else { path };
    let query = parse_query_params(query_raw);

    if method_up == "POST" && matches!(path, "/mcp" | "/api/v1/mcp") {
        let parsed: Value = match serde_json::from_str(body) {
            Ok(v) => v,
            Err(e) => {
                return (
                    400,
                    json!({
                        "jsonrpc": "2.0",
                        "id": Value::Null,
                        "error": { "code": -32700, "message": format!("Parse error: {e}") }
                    }),
                );
            }
        };
        return match Box::pin(handle_mcp_message(runtime, &parsed)).await {
            Some(resp) if mcp_response_is_profile_denied(&resp) => (403, resp),
            Some(resp) => (200, resp),
            None => (202, json!({ "ok": true, "accepted": true })),
        };
    }

    if let Err(e) = runtime.check_app_unlocked() {
        return (423, json!({ "error": e }));
    }

    match (method_up.as_str(), path) {
        ("GET", "/api/v1/status") | ("GET", "/api/v1/health") | ("GET", "/health") => {
            tool_result_to_http(tools::execute_tool(runtime, "zalo_status", &json!({})).await)
        }
        ("GET", "/api/v1/threads") => {
            let mut args = json!({
                "limit": query.get("limit").and_then(|s| s.parse::<u64>().ok()).unwrap_or(100),
            });
            if let Some(kind) = query.get("type").or_else(|| query.get("kind")) {
                args["kind"] = json!(kind);
            }
            if let Some(q) = query
                .get("name_query")
                .or_else(|| query.get("query"))
                .or_else(|| query.get("q"))
            {
                args["name_query"] = json!(q);
            }
            if let Some(offset) = query.get("offset").and_then(|s| s.parse::<u64>().ok()) {
                args["offset"] = json!(offset);
            }
            if let Some(refresh) = query.get("refresh").and_then(|s| parse_opt_bool(s)) {
                args["refresh"] = json!(refresh);
            }
            tool_result_to_http(tools::execute_tool(runtime, "zalo_list_threads", &args).await)
        }
        ("GET", p) if p.starts_with("/api/v1/threads/") && p.ends_with("/messages") => {
            let inner = p
                .trim_start_matches("/api/v1/threads/")
                .trim_end_matches("/messages")
                .trim_matches('/');
            let thread_id = percent_decode(inner);
            if thread_id.is_empty() || thread_id.contains('/') {
                return (400, json!({ "error": "thread_id không hợp lệ" }));
            }
            let mut args = json!({
                "thread_id": thread_id,
                "limit": query.get("limit").and_then(|s| s.parse::<u64>().ok()).unwrap_or(100),
            });
            if let Some(b) = query.get("before_ts").and_then(|s| s.parse::<i64>().ok()) {
                args["before_ts"] = json!(b);
            }
            if let Some(a) = query.get("after_ts").and_then(|s| s.parse::<i64>().ok()) {
                args["after_ts"] = json!(a);
            }
            if let Some(sr) = query.get("sync_remote").and_then(|s| parse_opt_bool(s)) {
                args["sync_remote"] = json!(sr);
            }
            if let Some(ig) = query.get("is_group").and_then(|s| parse_opt_bool(s)) {
                args["is_group"] = json!(ig);
            }
            tool_result_to_http(tools::execute_tool(runtime, "zalo_get_messages", &args).await)
        }
        ("GET", "/api/v1/search") => {
            let mut args = json!({});
            if let Some(q) = query.get("q").or_else(|| query.get("query")) {
                args["query"] = json!(q);
            }
            if let Some(tid) = query.get("thread_id") {
                args["thread_id"] = json!(tid);
            }
            if let Some(sender) = query.get("sender") {
                args["sender"] = json!(sender);
            }
            if let Some(mt) = query.get("msg_type") {
                args["msg_type"] = json!(mt);
            }
            if let Some(out) = query.get("is_outgoing").and_then(|s| parse_opt_bool(s)) {
                args["is_outgoing"] = json!(out);
            }
            if let Some(ft) = query.get("from_ts").and_then(|s| s.parse::<i64>().ok()) {
                args["from_ts"] = json!(ft);
            }
            if let Some(tt) = query.get("to_ts").and_then(|s| s.parse::<i64>().ok()) {
                args["to_ts"] = json!(tt);
            }
            if let Some(di) = query
                .get("diacritic_insensitive")
                .and_then(|s| parse_opt_bool(s))
            {
                args["diacritic_insensitive"] = json!(di);
            }
            if let Some(cb) = query
                .get("context_before")
                .and_then(|s| s.parse::<u64>().ok())
            {
                args["context_before"] = json!(cb);
            }
            if let Some(ca) = query
                .get("context_after")
                .and_then(|s| s.parse::<u64>().ok())
            {
                args["context_after"] = json!(ca);
            }
            if let Some(limit) = query.get("limit").and_then(|s| s.parse::<u64>().ok()) {
                args["limit"] = json!(limit);
            }
            if let Some(offset) = query.get("offset").and_then(|s| s.parse::<u64>().ok()) {
                args["offset"] = json!(offset);
            }
            tool_result_to_http(tools::execute_tool(runtime, "zalo_search_messages", &args).await)
        }
        ("POST", "/api/v1/messages/send") | ("POST", "/api/v1/send") => {
            let Ok(v) = serde_json::from_str::<Value>(body) else {
                return (400, json!({ "error": "JSON body không hợp lệ" }));
            };
            let args = normalize_send_body(v);
            tool_result_to_http(tools::execute_tool(runtime, "zalo_send_message", &args).await)
        }
        ("POST", "/api/v1/messages/schedule") | ("POST", "/api/v1/schedule") => {
            let Ok(v) = serde_json::from_str::<Value>(body) else {
                return (400, json!({ "error": "JSON body không hợp lệ" }));
            };
            let args = normalize_send_body(v);
            tool_result_to_http(tools::execute_tool(runtime, "zalo_schedule_message", &args).await)
        }
        ("GET", "/api/v1/scheduled") => {
            let mut args = json!({ "action": "list" });
            if let Some(tid) = query.get("thread_id") {
                args["thread_id"] = json!(tid);
            }
            if let Some(raw_ig) = query.get("is_group") {
                let Some(ig) = parse_opt_bool(raw_ig) else {
                    return (
                        400,
                        json!({ "error": "Tham số is_group phải là boolean (true/false)" }),
                    );
                };
                args["is_group"] = json!(ig);
            }
            tool_result_to_http(tools::execute_tool(runtime, "zalo_manage_scheduled", &args).await)
        }
        ("DELETE", p) if p.starts_with("/api/v1/scheduled/") => {
            let raw_id = p.trim_start_matches("/api/v1/scheduled/");
            let Ok(id) = raw_id.parse::<i64>() else {
                return (400, json!({ "error": "ID lịch hẹn không hợp lệ" }));
            };
            tool_result_to_http(
                tools::execute_tool(
                    runtime,
                    "zalo_manage_scheduled",
                    &json!({ "action": "cancel", "id": id }),
                )
                .await,
            )
        }
        ("GET", "/api/v1/autoreply") => tool_result_to_http(
            tools::execute_tool(
                runtime,
                "zalo_configure_autoreply",
                &json!({ "action": "list" }),
            )
            .await,
        ),
        ("POST", "/api/v1/autoreply") => {
            if runtime.config.bound_thread.is_some() {
                return (
                    403,
                    json!({ "error": "wrong_thread: autoreply is global-only (run unbound --mcp)" }),
                );
            }
            let Ok(parsed) = serde_json::from_str::<Value>(body) else {
                return (400, json!({ "error": "JSON body không hợp lệ" }));
            };
            let rules_array = if parsed.is_array() {
                Some(parsed.clone())
            } else {
                parsed.get("rules").filter(|v| v.is_array()).cloned()
            };
            if let Some(arr_val) = rules_array {
                if let Err(e) = runtime.config.check_write_allowed("autoreply:replace") {
                    return (403, json!({ "error": e }));
                }
                let Ok(rules) = serde_json::from_value::<Vec<AutoReplyRule>>(arr_val) else {
                    return (
                        400,
                        json!({ "error": "Danh sách AutoReplyRule không hợp lệ" }),
                    );
                };
                let mut seen_ids = std::collections::HashSet::with_capacity(rules.len());
                for rule in &rules {
                    if rule.id.trim().is_empty() || rule.id != rule.id.trim() {
                        return (
                            400,
                            json!({ "error": "AutoReplyRule thiếu id hợp lệ (không được chứa khoảng trắng ở đầu/cuối)" }),
                        );
                    }
                    if !seen_ids.insert(rule.id.clone()) {
                        return (
                            400,
                            json!({ "error": format!("Trùng ID AutoReplyRule: '{}'", rule.id) }),
                        );
                    }
                    if let Err(e) = validate_autoreply_rule(rule) {
                        return (400, json!({ "error": e }));
                    }
                }
                let ctx = runtime.snapshot_session_context().await;
                let rules_path = runtime.config.autoreply_rules_file_path_for_uin(&ctx.uin);
                let res = tokio::task::spawn_blocking(move || -> Result<Vec<AutoReplyRule>> {
                    replace_autoreply_rules_at(&rules_path, &rules)?;
                    Ok(rules)
                })
                .await;
                match res {
                    Ok(Ok(rules)) => {
                        runtime.events.publish(
                            "autoreply_updated",
                            None,
                            json!({ "action": "replace", "count": rules.len() }),
                        );
                        (200, json!({ "ok": true, "rules": rules }))
                    }
                    Ok(Err(e)) => (500, json!({ "error": e.to_string() })),
                    Err(e) => (500, json!({ "error": format!("Lỗi lưu quy tắc: {e}") })),
                }
            } else {
                let mut args = parsed;
                if let Some(obj) = args.as_object_mut() {
                    if !obj.contains_key("action") {
                        obj.insert("action".into(), json!("add"));
                    }
                }
                tool_result_to_http(
                    tools::execute_tool(runtime, "zalo_configure_autoreply", &args).await,
                )
            }
        }
        ("DELETE", "/api/v1/autoreply") => tool_result_to_http(
            tools::execute_tool(
                runtime,
                "zalo_configure_autoreply",
                &json!({ "action": "clear" }),
            )
            .await,
        ),
        ("DELETE", p) if p.starts_with("/api/v1/autoreply/") => {
            let raw_id = percent_decode(p.trim_start_matches("/api/v1/autoreply/"));
            tool_result_to_http(
                tools::execute_tool(
                    runtime,
                    "zalo_configure_autoreply",
                    &json!({ "action": "remove", "id": raw_id }),
                )
                .await,
            )
        }
        ("GET", "/api/v1/export") | ("POST", "/api/v1/export") => {
            let body_json: Value = if body.trim().is_empty() {
                json!({})
            } else {
                match serde_json::from_str::<Value>(body) {
                    Ok(v) if v.is_object() => v,
                    Ok(_) => {
                        return (
                            400,
                            json!({ "error": "Body /api/v1/export phải là JSON object" }),
                        );
                    }
                    Err(e) => {
                        return (
                            400,
                            json!({ "error": format!("JSON body /api/v1/export không hợp lệ: {e}") }),
                        );
                    }
                }
            };
            let thread_id: Option<String> = if let Some(q_tid) = query.get("thread_id") {
                let trimmed = q_tid.trim();
                if trimmed.is_empty() {
                    return (
                        400,
                        json!({ "error": "Tham số thread_id không được để trống" }),
                    );
                }
                Some(trimmed.to_string())
            } else if let Some(v) = body_json.get("thread_id") {
                match v {
                    Value::Null => None,
                    Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
                    _ => {
                        return (
                            400,
                            json!({ "error": "Tham số thread_id phải là chuỗi không rỗng" }),
                        );
                    }
                }
            } else {
                None
            };
            let thread_id = thread_id.unwrap_or_default();
            if thread_id.trim().is_empty() {
                let ctx = runtime.snapshot_session_context().await;
                let bound_hint = if runtime.config.bound_thread.is_some() {
                    match runtime.resolve_bound_thread_is_group_for_ctx(&ctx).await {
                        Ok(hint) => hint,
                        Err(e) => return (403, json!({ "error": e })),
                    }
                } else {
                    None
                };
                let uin_for_rules = ctx.uin.clone();
                let use_disk_cache = runtime.config.use_disk_thread_cache;
                let cfg_allow = Arc::clone(&runtime.config);
                let res = runtime
                    .with_history_for_ctx(&ctx, HistoryAccess::ReadMessages, move |store, uin| {
                        let mut threads = load_account_threads_for_export_on_store(
                            uin,
                            store,
                            50,
                            use_disk_cache,
                        );
                        threads.retain(|t| {
                            cfg_allow.is_thread_allowed_typed(&t.id, t.is_group, bound_hint)
                        });
                        threads.sort_by(|a, b| {
                            let a_ts = a
                                .messages
                                .iter()
                                .map(|m| crate::clock::normalize_ts_ms(m.ts))
                                .max()
                                .unwrap_or(0)
                                .max(crate::clock::normalize_ts_ms(
                                    a.presentation.last_message_ts,
                                ));
                            let b_ts = b
                                .messages
                                .iter()
                                .map(|m| crate::clock::normalize_ts_ms(m.ts))
                                .max()
                                .unwrap_or(0)
                                .max(crate::clock::normalize_ts_ms(
                                    b.presentation.last_message_ts,
                                ));
                            b_ts.cmp(&a_ts).then_with(|| a.id.cmp(&b.id))
                        });
                        threads.truncate(50);
                        for t in &mut threads {
                            t.messages
                                .sort_by_key(|m| crate::clock::normalize_ts_ms(m.ts));
                            if t.messages.len() > 50 {
                                let drop_n = t.messages.len() - 50;
                                t.messages.drain(..drop_n);
                            }
                        }
                        let mut sched = scheduler::list_pending_scheduled_on(&store.conn, None)
                            .unwrap_or_default();
                        sched.retain(|s| {
                            cfg_allow.is_thread_allowed_typed(&s.thread_id, s.is_group, bound_hint)
                        });
                        Ok((threads, sched))
                    })
                    .await;
                let (threads, scheduled) = match res {
                    Ok(Some(v)) => v,
                    Ok(None) => (Vec::new(), Vec::new()),
                    Err(e) if is_profile_access_denied_err(&e) => {
                        return (403, json!({ "error": PROFILE_ACCESS_ERROR }));
                    }
                    Err(_) => (Vec::new(), Vec::new()),
                };
                let rules = if runtime.config.bound_thread.is_none() {
                    let rules_path = runtime
                        .config
                        .autoreply_rules_file_path_for_uin(&uin_for_rules);
                    tokio::task::spawn_blocking(move || {
                        load_autoreply_rules_strict_from(&rules_path).unwrap_or_default()
                    })
                    .await
                    .unwrap_or_default()
                } else {
                    Vec::new()
                };
                return (
                    200,
                    json!({
                        "exported_at": crate::login::unix_now(),
                        "threads": threads,
                        "scheduled_messages": scheduled,
                        "autoreply_rules": rules,
                    }),
                );
            }
            if let Err(e) = runtime.config.check_thread_allowed(&thread_id) {
                return (403, json!({ "error": e }));
            }
            let explicit_is_group: Option<bool> =
                match query.get("is_group").map(|s| s.trim().to_ascii_lowercase()) {
                    Some(ref s) if matches!(s.as_str(), "true" | "1") => Some(true),
                    Some(ref s) if matches!(s.as_str(), "false" | "0") => Some(false),
                    Some(_) => {
                        return (
                            400,
                            json!({ "error": "Tham số is_group phải là boolean (true/false)" }),
                        );
                    }
                    None => body_json.get("is_group").and_then(Value::as_bool),
                };
            let ctx = runtime.snapshot_session_context().await;
            let bound_hint = if runtime.config.bound_thread.is_some() {
                let hint = match runtime.resolve_bound_thread_is_group_for_ctx(&ctx).await {
                    Ok(h) => h,
                    Err(e) => return (403, json!({ "error": e })),
                };
                let effective_is_group = explicit_is_group.unwrap_or_else(|| {
                    if is_group_thread_alias(&thread_id) {
                        true
                    } else {
                        hint.unwrap_or(false)
                    }
                });
                if let Err(e) = runtime.config.check_thread_bound_typed_with_hint(
                    "export",
                    Some(&thread_id),
                    effective_is_group,
                    hint,
                ) {
                    return (403, json!({ "error": e }));
                }
                Some(effective_is_group)
            } else {
                explicit_is_group
            };
            let format = query
                .get("format")
                .cloned()
                .or_else(|| {
                    body_json
                        .get("format")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .unwrap_or_else(|| "json".into())
                .to_ascii_lowercase();
            let limit = query
                .get("limit")
                .and_then(|s| s.parse::<usize>().ok())
                .or_else(|| {
                    body_json
                        .get("limit")
                        .and_then(Value::as_u64)
                        .map(|n| n as usize)
                })
                .unwrap_or(500)
                .clamp(1, 5000);
            let tid = thread_id.clone();
            let msgs = match runtime
                .with_history_for_ctx(&ctx, HistoryAccess::ReadMessages, move |st, _| {
                    if let Some(exp_group) = bound_hint {
                        match st.resolve_thread_id_typed(&tid, Some(exp_group))? {
                            ThreadKeyResolution::Matched(lookup_tid) => {
                                st.messages_for_export(&lookup_tid, limit)
                            }
                            ThreadKeyResolution::TypeMismatch { .. }
                            | ThreadKeyResolution::NotFound => Ok(Vec::new()),
                        }
                    } else {
                        st.messages_for_export(&tid, limit)
                    }
                })
                .await
            {
                Ok(Some(v)) => v,
                Ok(None) => Vec::new(),
                Err(e) if is_profile_access_denied_err(&e) => {
                    return (403, json!({ "error": PROFILE_ACCESS_ERROR }));
                }
                Err(e) => return (500, json!({ "error": e.to_string() })),
            };
            match format.as_str() {
                "md" | "markdown" | "txt" | "text" => {
                    let mut out = format!("# Lịch sử hội thoại {thread_id}\n\n");
                    for m in &msgs {
                        let who = if m.is_outgoing {
                            "Tôi"
                        } else if !m.sender_name.is_empty() {
                            &m.sender_name
                        } else {
                            &m.sender_id
                        };
                        out.push_str(&format!("- [{}] **{}**: {}\n", m.ts, who, m.text));
                    }
                    (
                        200,
                        json!({
                            "ok": true,
                            "thread_id": thread_id,
                            "format": format,
                            "count": msgs.len(),
                            "content": out,
                        }),
                    )
                }
                _ => (
                    200,
                    json!({
                        "ok": true,
                        "thread_id": thread_id,
                        "format": "json",
                        "count": msgs.len(),
                        "messages": msgs,
                    }),
                ),
            }
        }
        ("POST", "/api/v1/files/send") => {
            let Ok(v) = serde_json::from_str::<Value>(body) else {
                return (400, json!({ "error": "JSON body không hợp lệ" }));
            };
            let args = normalize_send_body(v);
            tool_result_to_http(tools::execute_tool(runtime, "zalo_send_file", &args).await)
        }
        ("GET", "/api/v1/attachments") => {
            let mut args = json!({});
            if let Some(tid) = query.get("thread_id") {
                args["thread_id"] = json!(tid);
            }
            if let Some(raw_ig) = query.get("is_group") {
                let Some(ig) = parse_opt_bool(raw_ig) else {
                    return (
                        400,
                        json!({ "error": "Tham số is_group phải là boolean (true/false)" }),
                    );
                };
                args["is_group"] = json!(ig);
            }
            if let Some(kind) = query.get("kind") {
                args["kind"] = json!(kind);
            }
            if let Some(limit) = query.get("limit").and_then(|s| s.parse::<u64>().ok()) {
                args["limit"] = json!(limit);
            }
            if let Some(offset) = query.get("offset").and_then(|s| s.parse::<u64>().ok()) {
                args["offset"] = json!(offset);
            }
            tool_result_to_http(tools::execute_tool(runtime, "zalo_list_attachments", &args).await)
        }
        ("POST", "/api/v1/files/download") => {
            let Ok(args) = serde_json::from_str::<Value>(body) else {
                return (400, json!({ "error": "JSON body không hợp lệ" }));
            };
            tool_result_to_http(tools::execute_tool(runtime, "zalo_download_file", &args).await)
        }
        ("GET", "/api/v1/events") => {
            let mut args = json!({});
            if let Some(cur) = query
                .get("since_cursor")
                .and_then(|s| s.parse::<u64>().ok())
            {
                args["since_cursor"] = json!(cur);
            }
            if let Some(tid) = query.get("thread_id") {
                args["thread_id"] = json!(tid);
            }
            if let Some(limit) = query.get("limit").and_then(|s| s.parse::<u64>().ok()) {
                args["limit"] = json!(limit);
            }
            if let Some(kinds_csv) = query.get("kinds") {
                let arr: Vec<String> = kinds_csv
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
                args["kinds"] = json!(arr);
            }
            let timeout_ms = query
                .get("timeout_ms")
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            if timeout_ms > 0 {
                args["timeout_ms"] = json!(timeout_ms);
                tool_result_to_http(
                    tools::execute_tool(runtime, "zalo_wait_for_events", &args).await,
                )
            } else {
                tool_result_to_http(tools::execute_tool(runtime, "zalo_get_events", &args).await)
            }
        }
        ("GET", "/api/v1/calls/status") => {
            tool_result_to_http(tools::execute_tool(runtime, "zalo_call_status", &json!({})).await)
        }
        ("POST", "/api/v1/calls/start") => {
            let Ok(args) = serde_json::from_str::<Value>(body) else {
                return (400, json!({ "error": "JSON body không hợp lệ" }));
            };
            tool_result_to_http(tools::execute_tool(runtime, "zalo_call_start", &args).await)
        }
        ("POST", "/api/v1/calls/answer") => {
            let Ok(args) = serde_json::from_str::<Value>(body) else {
                return (400, json!({ "error": "JSON body không hợp lệ" }));
            };
            tool_result_to_http(tools::execute_tool(runtime, "zalo_call_answer", &args).await)
        }
        ("POST", "/api/v1/calls/end") => {
            tool_result_to_http(tools::execute_tool(runtime, "zalo_call_end", &json!({})).await)
        }
        _ => (
            404,
            json!({
                "error": format!("Không tìm thấy endpoint: {method_up} {path}"),
            }),
        ),
    }
}

struct ParsedHttpRequest {
    method: String,
    target: String,
    headers: HashMap<String, String>,
    body: String,
}

enum HttpReadError {
    Closed,
    Status(u16, String),
}

fn is_http_tchar(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'!' | b'#'
                | b'$'
                | b'%'
                | b'&'
                | b'\''
                | b'*'
                | b'+'
                | b'-'
                | b'.'
                | b'^'
                | b'_'
                | b'`'
                | b'|'
                | b'~'
        )
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

async fn read_http_request<S: AsyncRead + Unpin>(
    stream: &mut S,
) -> std::result::Result<ParsedHttpRequest, HttpReadError> {
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];

    let header_end = loop {
        if let Some(pos) = find_header_end(&buf) {
            break pos;
        }
        if buf.len() >= MAX_HEADER_BYTES {
            return Err(HttpReadError::Status(
                431,
                "Header HTTP vượt quá giới hạn 64 KiB".into(),
            ));
        }
        let n = match tokio::time::timeout(HTTP_READ_TIMEOUT, stream.read(&mut tmp)).await {
            Ok(Ok(n)) => n,
            Ok(Err(_)) | Err(_) => {
                if buf.is_empty() {
                    return Err(HttpReadError::Closed);
                }
                return Err(HttpReadError::Status(
                    408,
                    "Hết thời gian đọc HTTP request".into(),
                ));
            }
        };
        if n == 0 {
            if buf.is_empty() {
                return Err(HttpReadError::Closed);
            }
            return Err(HttpReadError::Status(
                400,
                "HTTP request bị ngắt giữa chừng".into(),
            ));
        }
        buf.extend_from_slice(&tmp[..n]);
    };

    if header_end > MAX_HEADER_BYTES {
        return Err(HttpReadError::Status(
            431,
            "Header HTTP vượt quá giới hạn 64 KiB".into(),
        ));
    }

    let head_str = std::str::from_utf8(&buf[..header_end])
        .map_err(|_| HttpReadError::Status(400, "Header HTTP không phải UTF-8 hợp lệ".into()))?;
    let mut lines = head_str.split("\r\n");
    let request_line = lines
        .next()
        .ok_or_else(|| HttpReadError::Status(400, "Thiếu HTTP request line".into()))?;
    if request_line.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(HttpReadError::Status(
            400,
            "HTTP request line chứa ký tự điều khiển không hợp lệ".into(),
        ));
    }
    let mut parts = request_line.split(' ');
    let method = parts
        .next()
        .filter(|m| !m.is_empty() && m.bytes().all(is_http_tchar))
        .ok_or_else(|| HttpReadError::Status(400, "HTTP method không hợp lệ".into()))?
        .to_string();
    let target = parts
        .next()
        .filter(|t| t.starts_with('/') && !t.bytes().any(|b| b <= 0x20 || b == 0x7f))
        .ok_or_else(|| HttpReadError::Status(400, "HTTP request target không hợp lệ".into()))?
        .to_string();
    let version = parts
        .next()
        .filter(|v| matches!(*v, "HTTP/1.1" | "HTTP/1.0"))
        .ok_or_else(|| HttpReadError::Status(400, "Phiên bản HTTP không hợp lệ".into()))?;
    let _ = version;
    if parts.next().is_some() {
        return Err(HttpReadError::Status(
            400,
            "HTTP request line chứa quá nhiều thành phần".into(),
        ));
    }

    let mut headers = HashMap::new();
    for line in lines {
        if line.is_empty() {
            return Err(HttpReadError::Status(
                400,
                "Header HTTP chứa dòng trống không hợp lệ".into(),
            ));
        }
        if line.bytes().any(|b| (b < 0x20 && b != b'\t') || b == 0x7f) {
            return Err(HttpReadError::Status(
                400,
                "Header HTTP chứa ký tự điều khiển/CR/LF không hợp lệ".into(),
            ));
        }
        let Some((k, v)) = line.split_once(':') else {
            return Err(HttpReadError::Status(
                400,
                "Header HTTP thiếu dấu ':'".into(),
            ));
        };
        if k.is_empty() || !k.bytes().all(is_http_tchar) {
            return Err(HttpReadError::Status(
                400,
                "Tên header HTTP không hợp lệ".into(),
            ));
        }
        let key_low = k.to_ascii_lowercase();
        if key_low == "transfer-encoding" {
            return Err(HttpReadError::Status(
                501,
                "Không hỗ trợ Transfer-Encoding".into(),
            ));
        }
        if matches!(
            key_low.as_str(),
            "content-length" | "host" | "authorization" | "origin" | "mcp-session-id"
        ) && headers.contains_key(&key_low)
        {
            return Err(HttpReadError::Status(
                400,
                format!("Header nhạy cảm bị lặp: {key_low}"),
            ));
        }
        let val = v.trim_matches(|c| c == ' ' || c == '\t').to_string();
        headers.insert(key_low, val);
    }

    let content_length = if let Some(cl_raw) = headers.get("content-length") {
        if cl_raw.is_empty() || !cl_raw.bytes().all(|b| b.is_ascii_digit()) {
            return Err(HttpReadError::Status(
                400,
                "Content-Length không hợp lệ".into(),
            ));
        }
        let len = cl_raw
            .parse::<usize>()
            .map_err(|_| HttpReadError::Status(400, "Content-Length không hợp lệ".into()))?;
        if len > MAX_BODY_BYTES {
            return Err(HttpReadError::Status(
                413,
                format!("Nội dung vượt quá giới hạn {MAX_BODY_BYTES} byte"),
            ));
        }
        len
    } else {
        0
    };

    let body_start = header_end + 4;
    let total_needed = body_start + content_length;
    while buf.len() < total_needed {
        let remaining_cap = total_needed - buf.len();
        let read_limit = tmp.len().min(remaining_cap.max(1));
        let n = match tokio::time::timeout(HTTP_READ_TIMEOUT, stream.read(&mut tmp[..read_limit]))
            .await
        {
            Ok(Ok(0)) | Ok(Err(_)) | Err(_) => {
                return Err(HttpReadError::Status(
                    400,
                    "Thiếu dữ liệu body theo Content-Length".into(),
                ));
            }
            Ok(Ok(n)) => n,
        };
        buf.extend_from_slice(&tmp[..n]);
    }

    let body = String::from_utf8(buf[body_start..total_needed].to_vec())
        .map_err(|_| HttpReadError::Status(400, "Body HTTP không phải UTF-8 hợp lệ".into()))?;

    Ok(ParsedHttpRequest {
        method,
        target,
        headers,
        body,
    })
}

fn is_localhost_host_header(host_val: &str) -> bool {
    let trimmed = host_val.trim();
    if trimmed.is_empty()
        || trimmed.bytes().any(|b| b <= 0x20 || b == 0x7f)
        || trimmed.contains(['@', '/', '?', '#', '\\'])
    {
        return false;
    }
    let (host_part, port_opt) = if let Some(rest) = trimmed.strip_prefix('[') {
        let Some((inside, after)) = rest.split_once(']') else {
            return false;
        };
        let port = if after.is_empty() {
            None
        } else if let Some(p) = after.strip_prefix(':') {
            Some(p)
        } else {
            return false;
        };
        (inside, port)
    } else if let Some((h, p)) = trimmed.split_once(':') {
        if h.contains(':') {
            return false;
        }
        (h, Some(p))
    } else {
        (trimmed, None)
    };
    if let Some(p) = port_opt {
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        if p.parse::<u16>().ok().filter(|n| *n > 0).is_none() {
            return false;
        }
    }
    matches!(
        host_part.to_ascii_lowercase().as_str(),
        "127.0.0.1" | "localhost" | "::1"
    )
}

fn is_bearer_authorized(headers: &HashMap<String, String>, expected_token: &str) -> bool {
    let expected = expected_token.trim();
    if expected.is_empty() {
        return false;
    }
    let Some(auth) = headers.get("authorization") else {
        return false;
    };
    let trimmed = auth.trim();
    let Some(prefix) = trimmed.get(..6) else {
        return false;
    };
    if !prefix.eq_ignore_ascii_case("bearer") {
        return false;
    }
    let Some(rest) = trimmed.get(6..) else {
        return false;
    };
    if !rest.starts_with([' ', '\t']) {
        return false;
    }
    let provided = rest.trim();
    !provided.is_empty() && constant_time_eq(provided.as_bytes(), expected.as_bytes())
}

fn local_cors_origin(headers: &HashMap<String, String>) -> Option<String> {
    let origin = headers.get("origin")?.trim();
    let (scheme, authority) = if let Some(rest) = origin.strip_prefix("http://") {
        ("http://", rest)
    } else {
        let rest = origin.strip_prefix("https://")?;
        ("https://", rest)
    };
    if is_localhost_host_header(authority) {
        Some(format!("{scheme}{authority}"))
    } else {
        None
    }
}

fn mcp_request_contains_initialize(raw: &Value) -> bool {
    match raw {
        Value::Object(obj) => obj.get("method").and_then(Value::as_str) == Some("initialize"),
        Value::Array(items) => {
            !items.is_empty()
                && items
                    .iter()
                    .any(|it| it.get("method").and_then(Value::as_str) == Some("initialize"))
        }
        _ => false,
    }
}

fn mcp_response_has_success(resp: &Option<Value>) -> bool {
    match resp {
        Some(Value::Object(obj)) => obj.get("result").is_some(),
        Some(Value::Array(arr)) => arr.iter().any(|item| item.get("result").is_some()),
        _ => false,
    }
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        408 => "Request Timeout",
        413 => "Payload Too Large",
        423 => "Locked",
        431 => "Request Header Fields Too Large",
        501 => "Not Implemented",
        _ => "Internal Server Error",
    }
}

async fn write_http_response<S: AsyncWrite + Unpin>(
    stream: &mut S,
    status: u16,
    body_bytes: &[u8],
    extra_headers: &[(&str, &str)],
    cors_origin: Option<&str>,
) {
    let mut head = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n",
        reason_phrase(status),
        body_bytes.len()
    );
    for (k, v) in extra_headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    if let Some(origin) = cors_origin {
        head.push_str(&format!(
            "Access-Control-Allow-Origin: {origin}\r\nVary: Origin\r\n"
        ));
        if extra_headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("Mcp-Session-Id"))
        {
            head.push_str("Access-Control-Expose-Headers: Mcp-Session-Id\r\n");
        }
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes()).await;
    if !body_bytes.is_empty() {
        let _ = stream.write_all(body_bytes).await;
    }
    let _ = stream.flush().await;
}

async fn write_sse_chunk<W: AsyncWrite + Unpin>(
    stream: &mut W,
    bytes: &[u8],
    shut: &mut tokio::sync::watch::Receiver<bool>,
    session_closed: &mut tokio::sync::watch::Receiver<bool>,
) -> bool {
    if *shut.borrow() || *session_closed.borrow() {
        return false;
    }
    let write_fut = tokio::time::timeout(Duration::from_secs(10), async {
        stream.write_all(bytes).await?;
        stream.flush().await
    });
    tokio::pin!(write_fut);
    loop {
        tokio::select! {
            _ = shut.changed() => {
                if *shut.borrow() {
                    return false;
                }
            }
            _ = session_closed.changed() => {
                if *session_closed.borrow() {
                    return false;
                }
            }
            res = &mut write_fut => {
                return matches!(res, Ok(Ok(())));
            }
        }
    }
}

async fn stream_sse_events<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    mut stream: S,
    runtime: Arc<McpRuntime>,
    session_id: String,
    mut session_closed_rx: tokio::sync::watch::Receiver<bool>,
    cors_origin: Option<String>,
) {
    let mut ev_rx = runtime.events.subscribe();
    let mut shut = runtime.subscribe_shutdown();
    if *shut.borrow() || *session_closed_rx.borrow() || runtime.is_app_locked() {
        return;
    }

    let mut head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: keep-alive\r\nMcp-Session-Id: {session_id}\r\n"
    );
    if let Some(ref origin) = cors_origin {
        head.push_str(&format!(
            "Access-Control-Allow-Origin: {origin}\r\nAccess-Control-Expose-Headers: Mcp-Session-Id\r\nVary: Origin\r\n"
        ));
    }
    head.push_str("\r\n");
    if !write_sse_chunk(
        &mut stream,
        head.as_bytes(),
        &mut shut,
        &mut session_closed_rx,
    )
    .await
    {
        return;
    }
    let init_frame = ": ctdozlite-mcp stream ready\nevent: endpoint\ndata: /mcp\n\n";
    if !write_sse_chunk(
        &mut stream,
        init_frame.as_bytes(),
        &mut shut,
        &mut session_closed_rx,
    )
    .await
    {
        return;
    }

    let mut keepalive = tokio::time::interval(Duration::from_secs(15));
    keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    keepalive.tick().await;

    let mut lock_check = tokio::time::interval(Duration::from_millis(250));
    lock_check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    lock_check.tick().await;

    loop {
        tokio::select! {
            _ = shut.changed() => {
                if *shut.borrow() {
                    break;
                }
            }
            _ = session_closed_rx.changed() => {
                if *session_closed_rx.borrow() {
                    break;
                }
            }
            _ = lock_check.tick() => {
                if runtime.is_app_locked() {
                    break;
                }
            }
            _ = keepalive.tick() => {
                if runtime.is_app_locked() {
                    break;
                }
                if !write_sse_chunk(&mut stream, b": keepalive\n\n", &mut shut, &mut session_closed_rx).await {
                    break;
                }
            }
            recv_res = ev_rx.recv() => {
                match recv_res {
                    Ok(ev) => {
                        if runtime.is_app_locked() {
                            break;
                        }
                        let bound_hint = if runtime.config.bound_thread.is_some() {
                            match runtime.resolve_bound_thread_is_group().await {
                                Ok(h) => h,
                                Err(_) => continue,
                            }
                        } else {
                            None
                        };
                        if !runtime.is_event_permitted(&ev, bound_hint) {
                            continue;
                        }
                        for uri in subscribed_uris_for_event(&runtime, &ev) {
                            let upd = json!({
                                "jsonrpc": "2.0",
                                "method": "notifications/resources/updated",
                                "params": { "uri": uri },
                            });
                            let sse_upd = format!("id: {}\nevent: message\ndata: {upd}\n\n", ev.cursor);
                            if !write_sse_chunk(&mut stream, sse_upd.as_bytes(), &mut shut, &mut session_closed_rx).await {
                                return;
                            }
                        }
                        let payload = json!({
                            "jsonrpc": "2.0",
                            "method": "notifications/zalo/event",
                            "params": ev,
                        });
                        let data_line = payload.to_string();
                        let sse = format!("id: {}\nevent: message\ndata: {data_line}\n\n", ev.cursor);
                        if !write_sse_chunk(&mut stream, sse.as_bytes(), &mut shut, &mut session_closed_rx).await {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
}

/// Process a single HTTP REST, Streamable HTTP (`/mcp`), or SSE connection over any async
/// byte stream (used by both the TCP listener and in-memory duplex transport tests).
pub async fn handle_http_stream<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(
    rt: Arc<McpRuntime>,
    mut stream: S,
) {
    let req = match read_http_request(&mut stream).await {
        Ok(r) => r,
        Err(HttpReadError::Closed) => return,
        Err(HttpReadError::Status(code, msg)) => {
            let body = json!({ "error": msg }).to_string();
            write_http_response(&mut stream, code, body.as_bytes(), &[], None).await;
            return;
        }
    };

    let cors = local_cors_origin(&req.headers);

    let host_ok = req
        .headers
        .get("host")
        .is_some_and(|h| is_localhost_host_header(h));
    if !host_ok {
        let body = json!({
            "error": "Từ chối Host header không phải localhost (bảo vệ DNS rebinding)"
        })
        .to_string();
        write_http_response(&mut stream, 403, body.as_bytes(), &[], cors.as_deref()).await;
        return;
    }

    if req.headers.contains_key("origin") && cors.is_none() {
        let body = json!({
            "error": "Từ chối Origin header không hợp lệ (MCP 2025-03-26)"
        })
        .to_string();
        write_http_response(&mut stream, 403, body.as_bytes(), &[], None).await;
        return;
    }

    let method_up = req.method.to_ascii_uppercase();
    if method_up == "OPTIONS" {
        let extra = [
            ("Access-Control-Allow-Methods", "GET, POST, DELETE, OPTIONS"),
            (
                "Access-Control-Allow-Headers",
                "Content-Type, Authorization, Mcp-Session-Id",
            ),
        ];
        write_http_response(&mut stream, 204, &[], &extra, cors.as_deref()).await;
        return;
    }

    let expected_token = rt.config.api_token.as_deref().unwrap_or("");
    if !is_bearer_authorized(&req.headers, expected_token) {
        let body = json!({ "error": "Thiếu hoặc sai Bearer token" }).to_string();
        write_http_response(
            &mut stream,
            401,
            body.as_bytes(),
            &[("WWW-Authenticate", "Bearer realm=\"ctdozlite-mcp\"")],
            cors.as_deref(),
        )
        .await;
        return;
    }

    let path_trimmed = req
        .target
        .split_once('?')
        .map(|(p, _)| p)
        .unwrap_or(&req.target)
        .trim_end_matches('/');
    let path = if path_trimmed.is_empty() {
        "/"
    } else {
        path_trimmed
    };

    if method_up == "DELETE" && matches!(path, "/mcp" | "/api/v1/mcp") {
        let Some(sid) = req
            .headers
            .get("mcp-session-id")
            .map(String::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            let body = json!({ "error": "Thiếu Mcp-Session-Id header" }).to_string();
            write_http_response(&mut stream, 400, body.as_bytes(), &[], cors.as_deref()).await;
            return;
        };
        if rt.terminate_mcp_session(sid) {
            write_http_response(&mut stream, 204, &[], &[], cors.as_deref()).await;
        } else {
            let body =
                json!({ "error": "Mcp-Session-Id không tồn tại hoặc đã kết thúc" }).to_string();
            write_http_response(&mut stream, 404, body.as_bytes(), &[], cors.as_deref()).await;
        }
        return;
    }

    if method_up == "GET" && matches!(path, "/mcp" | "/api/v1/mcp/events") {
        let Some(sid) = req
            .headers
            .get("mcp-session-id")
            .map(String::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            let body = json!({ "error": "Thiếu Mcp-Session-Id header" }).to_string();
            write_http_response(&mut stream, 400, body.as_bytes(), &[], cors.as_deref()).await;
            return;
        };
        let Some(closed_rx) = rt.subscribe_mcp_session_closed(sid) else {
            let body =
                json!({ "error": "Mcp-Session-Id không tồn tại hoặc đã kết thúc" }).to_string();
            write_http_response(&mut stream, 404, body.as_bytes(), &[], cors.as_deref()).await;
            return;
        };
        if let Err(e) = rt.check_app_unlocked() {
            let body = json!({ "error": e }).to_string();
            write_http_response(&mut stream, 423, body.as_bytes(), &[], cors.as_deref()).await;
            return;
        }
        stream_sse_events(stream, rt, sid.to_string(), closed_rx, cors).await;
        return;
    }

    if method_up == "POST" && matches!(path, "/mcp" | "/api/v1/mcp") {
        let parsed: Value = match serde_json::from_str(&req.body) {
            Ok(v) => v,
            Err(e) => {
                let err_payload = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("Parse error: {e}") }
                });
                let body_bytes = err_payload.to_string().into_bytes();
                write_http_response(&mut stream, 400, &body_bytes, &[], cors.as_deref()).await;
                return;
            }
        };

        let active_sid = match req.headers.get("mcp-session-id") {
            Some(raw_sid) => {
                let sid_trim = raw_sid.trim();
                if sid_trim.is_empty() {
                    let body =
                        json!({ "error": "Mcp-Session-Id header không được để trống" }).to_string();
                    write_http_response(&mut stream, 400, body.as_bytes(), &[], cors.as_deref())
                        .await;
                    return;
                }
                if !rt.is_mcp_session_active(sid_trim) {
                    let body = json!({ "error": "Mcp-Session-Id không tồn tại hoặc đã kết thúc" })
                        .to_string();
                    write_http_response(&mut stream, 404, body.as_bytes(), &[], cors.as_deref())
                        .await;
                    return;
                }
                Some(sid_trim.to_string())
            }
            None => {
                if !mcp_request_contains_initialize(&parsed) {
                    let body = json!({
                        "error": "Thiếu Mcp-Session-Id header cho yêu cầu không phải initialize"
                    })
                    .to_string();
                    write_http_response(&mut stream, 400, body.as_bytes(), &[], cors.as_deref())
                        .await;
                    return;
                }
                None
            }
        };

        let msg_opt = Box::pin(handle_mcp_message(&rt, &parsed)).await;
        let session_id_out = match active_sid {
            Some(existing) => Some(existing),
            None if mcp_response_has_success(&msg_opt) => match rt.create_mcp_session() {
                Ok(fresh) => Some(fresh),
                Err(e) => {
                    let body =
                        json!({ "error": format!("Không tạo được phiên MCP: {e}") }).to_string();
                    write_http_response(&mut stream, 500, body.as_bytes(), &[], cors.as_deref())
                        .await;
                    return;
                }
            },
            None => None,
        };

        match (msg_opt, session_id_out.as_deref()) {
            (None, Some(sid)) => {
                write_http_response(
                    &mut stream,
                    202,
                    &[],
                    &[("Mcp-Session-Id", sid)],
                    cors.as_deref(),
                )
                .await;
            }
            (None, None) => {
                write_http_response(&mut stream, 202, &[], &[], cors.as_deref()).await;
            }
            (Some(resp), Some(sid)) => {
                let status = if mcp_response_is_profile_denied(&resp) {
                    403
                } else {
                    200
                };
                let body_bytes = resp.to_string().into_bytes();
                write_http_response(
                    &mut stream,
                    status,
                    &body_bytes,
                    &[("Mcp-Session-Id", sid)],
                    cors.as_deref(),
                )
                .await;
            }
            (Some(resp), None) => {
                let status = if mcp_response_is_profile_denied(&resp) {
                    403
                } else {
                    400
                };
                let body_bytes = resp.to_string().into_bytes();
                write_http_response(&mut stream, status, &body_bytes, &[], cors.as_deref()).await;
            }
        }
        return;
    }

    let (status, payload) =
        handle_rest_request_with_runtime(&rt, &req.method, &req.target, &req.body).await;
    let body_bytes = payload.to_string().into_bytes();
    write_http_response(&mut stream, status, &body_bytes, &[], cors.as_deref()).await;
}

/// Validate `cfg.api_token` and bind the local HTTP REST + MCP TCP listener on `127.0.0.1:<port>`.
///
/// # Errors
/// Returns an error if `CTDOZLITE_API_TOKEN` is unset/empty or if binding the TCP socket fails.
pub async fn bind_local_http_listener(cfg: &McpConfig, port: u16) -> Result<TcpListener> {
    if !cfg
        .api_token
        .as_deref()
        .map(str::trim)
        .is_some_and(|t| !t.is_empty())
    {
        anyhow::bail!("Cần đặt CTDOZLITE_API_TOKEN để bật REST/MCP HTTP");
    }
    Ok(TcpListener::bind(("127.0.0.1", port)).await?)
}

/// Bind the local HTTP REST + Streamable HTTP (`/mcp`) + SSE server to `127.0.0.1:<port>`
/// and serve until runtime shutdown.
///
/// # Errors
/// Returns an error if `CTDOZLITE_API_TOKEN` is unset/empty or if binding the TCP socket fails.
pub async fn run_local_http_server_with_runtime(runtime: Arc<McpRuntime>, port: u16) -> Result<()> {
    let listener = bind_local_http_listener(&runtime.config, port).await?;
    serve_http_on_listener(runtime, listener).await
}

/// Serve HTTP REST + Streamable HTTP + SSE on an already-bound `TcpListener`.
///
/// # Errors
/// Returns an error if `api_token` is unset/empty or on fatal listener setup failures.
pub async fn serve_http_on_listener(runtime: Arc<McpRuntime>, listener: TcpListener) -> Result<()> {
    if !runtime
        .config
        .api_token
        .as_deref()
        .map(str::trim)
        .is_some_and(|t| !t.is_empty())
    {
        anyhow::bail!("Cần đặt CTDOZLITE_API_TOKEN để bật REST/MCP HTTP");
    }
    let mut shut = runtime.subscribe_shutdown();

    loop {
        tokio::select! {
            _ = shut.changed() => {
                if *shut.borrow() {
                    break;
                }
            }
            accept_res = listener.accept() => {
                let (stream, _) = match accept_res {
                    Ok(conn) => conn,
                    Err(_) => continue,
                };
                let rt = Arc::clone(&runtime);
                tokio::spawn(async move {
                    handle_http_stream(rt, stream).await;
                });
            }
        }
    }
    Ok(())
}
