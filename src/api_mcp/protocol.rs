//! MCP JSON-RPC 2.0 protocol dispatcher covering `initialize`, tools, resources, prompts, and logging.

use std::sync::Arc;

use serde_json::{json, Value};

use crate::scheduler;
use crate::store::{self, SearchFilter, ThreadKeyResolution};

use super::config::is_group_thread_alias;
use super::runtime::{
    is_profile_access_denied_err, load_account_threads_on_store, load_autoreply_rules_strict_from,
    HistoryAccess, McpRuntime, PROFILE_ACCESS_ERROR, PROFILE_ACCESS_RPC_CODE,
};

fn rpc_profile_or_param(msg: String) -> (i64, String) {
    if msg == PROFILE_ACCESS_ERROR {
        (PROFILE_ACCESS_RPC_CODE, msg)
    } else {
        (-32602, msg)
    }
}

const SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2025-03-26", "2024-11-05"];
const DEFAULT_PROTOCOL_VERSION: &str = "2025-03-26";
const LOG_LEVELS: &[&str] = &[
    "debug",
    "info",
    "notice",
    "warning",
    "error",
    "critical",
    "alert",
    "emergency",
];

fn rpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

fn rpc_err(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message.into(),
        }
    })
}

/// Dispatch an incoming JSON-RPC 2.0 payload (single message or batch array) against [`McpRuntime`].
///
/// Returns `None` when the incoming payload consists solely of JSON-RPC notifications.
pub async fn handle_mcp_message(runtime: &Arc<McpRuntime>, raw: &Value) -> Option<Value> {
    match raw {
        Value::Object(_) => Box::pin(handle_single_request(runtime, raw)).await,
        Value::Array(items) => {
            if items.is_empty() {
                return Some(rpc_err(Value::Null, -32600, "Invalid Request: empty batch"));
            }
            let mut responses = Vec::with_capacity(items.len());
            for item in items {
                if !item.is_object() {
                    responses.push(rpc_err(
                        Value::Null,
                        -32600,
                        "Invalid Request: batch element must be a JSON object",
                    ));
                    continue;
                }
                if let Some(resp) = Box::pin(handle_single_request(runtime, item)).await {
                    responses.push(resp);
                }
            }
            if responses.is_empty() {
                None
            } else {
                Some(Value::Array(responses))
            }
        }
        _ => Some(rpc_err(
            Value::Null,
            -32600,
            "Invalid Request: expected JSON object or batch array",
        )),
    }
}

async fn handle_single_request(runtime: &Arc<McpRuntime>, req: &Value) -> Option<Value> {
    let id_opt = req.get("id");
    let method_opt = req.get("method").and_then(Value::as_str);

    let is_notification = id_opt.is_none()
        || (id_opt == Some(&Value::Null)
            && method_opt.is_some_and(|m| m.starts_with("notifications/")));
    if is_notification {
        return None;
    }

    let id = id_opt.cloned().unwrap_or(Value::Null);

    if let Some(ver) = req.get("jsonrpc").and_then(Value::as_str) {
        if ver != "2.0" {
            return Some(rpc_err(
                id,
                -32600,
                "Invalid Request: jsonrpc must be '2.0'",
            ));
        }
    }

    let Some(method) = method_opt.filter(|m| !m.trim().is_empty()) else {
        return Some(rpc_err(id, -32600, "Invalid Request: missing method"));
    };
    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

    match method {
        "initialize" => {
            let requested_ver = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(DEFAULT_PROTOCOL_VERSION);
            let negotiated = if SUPPORTED_PROTOCOL_VERSIONS.contains(&requested_ver) {
                requested_ver
            } else {
                DEFAULT_PROTOCOL_VERSION
            };
            Some(rpc_ok(
                id,
                json!({
                    "protocolVersion": negotiated,
                    "capabilities": {
                        "tools": { "listChanged": false },
                        "resources": { "subscribe": true, "listChanged": false },
                        "prompts": { "listChanged": false },
                        "logging": {},
                    },
                    "serverInfo": {
                        "name": "ctdozlite-mcp",
                        "title": "ctdozlite Zalo MCP Server",
                        "version": env!("CARGO_PKG_VERSION"),
                    },
                    "instructions": "Máy chủ MCP của ctdozlite hỗ trợ đọc/gửi tin nhắn Zalo, gửi/tải tệp và hình ảnh, tìm kiếm nội dung nâng cao, hẹn giờ và tự động trả lời. Hãy gọi zalo_status trước để kiểm tra trạng thái đăng nhập và các giới hạn bảo vệ.",
                }),
            ))
        }
        "ping" => Some(rpc_ok(id, json!({}))),
        "logging/setLevel" => {
            let Some(level) = params
                .get("level")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_ascii_lowercase())
            else {
                return Some(rpc_err(id, -32602, "Thiếu tham số bắt buộc: level"));
            };
            if !LOG_LEVELS.contains(&level.as_str()) {
                return Some(rpc_err(
                    id,
                    -32602,
                    format!(
                        "Mức log không hợp lệ '{level}' (hợp lệ: {})",
                        LOG_LEVELS.join(", ")
                    ),
                ));
            }
            if let Ok(mut guard) = runtime.log_level.lock() {
                *guard = level;
            }
            Some(rpc_ok(id, json!({})))
        }
        "tools/list" => Some(rpc_ok(
            id,
            json!({ "tools": super::tools::list_tool_definitions() }),
        )),
        "tools/call" => {
            if let Err(msg) = runtime.check_app_unlocked() {
                return Some(rpc_err(id, -32001, msg));
            }
            let Some(name) = params
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return Some(rpc_err(id, -32602, "Thiếu tham số bắt buộc: name"));
            };
            let args = params
                .get("arguments")
                .filter(|v| !v.is_null())
                .cloned()
                .unwrap_or_else(|| json!({}));
            if !args.is_object() {
                return Some(rpc_err(
                    id,
                    -32602,
                    "Tham số 'arguments' phải là một JSON object",
                ));
            }
            let res = Box::pin(super::tools::execute_tool(runtime, name, &args)).await;
            if res.profile_access_denied {
                return Some(rpc_err(id, PROFILE_ACCESS_RPC_CODE, PROFILE_ACCESS_ERROR));
            }
            Some(rpc_ok(
                id,
                json!({
                    "content": res.content,
                    "isError": res.is_error,
                }),
            ))
        }
        "resources/list" => Some(rpc_ok(id, json!({ "resources": list_static_resources() }))),
        "resources/templates/list" => Some(rpc_ok(
            id,
            json!({ "resourceTemplates": list_resource_templates() }),
        )),
        "resources/read" => {
            if let Err(msg) = runtime.check_app_unlocked() {
                return Some(rpc_err(id, -32001, msg));
            }
            let Some(uri) = params
                .get("uri")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return Some(rpc_err(id, -32602, "Thiếu tham số bắt buộc: uri"));
            };
            match Box::pin(read_resource(runtime, uri)).await {
                Ok(payload) => Some(rpc_ok(
                    id,
                    json!({
                        "contents": [{
                            "uri": uri,
                            "mimeType": "application/json",
                            "text": serde_json::to_string_pretty(&payload)
                                .unwrap_or_else(|_| payload.to_string()),
                        }]
                    }),
                )),
                Err((code, msg)) => Some(rpc_err(id, code, msg)),
            }
        }
        "resources/subscribe" => {
            if let Err(msg) = runtime.check_app_unlocked() {
                return Some(rpc_err(id, -32001, msg));
            }
            let Some(uri) = params
                .get("uri")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return Some(rpc_err(id, -32602, "Thiếu tham số bắt buộc: uri"));
            };
            if let Err(msg) = validate_subscription_uri(runtime, uri).await {
                let (code, msg) = rpc_profile_or_param(msg);
                return Some(rpc_err(id, code, msg));
            }
            if let Ok(mut subs) = runtime.subscriptions.lock() {
                subs.insert(uri.to_string());
            }
            Some(rpc_ok(id, json!({})))
        }
        "resources/unsubscribe" => {
            let Some(uri) = params
                .get("uri")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return Some(rpc_err(id, -32602, "Thiếu tham số bắt buộc: uri"));
            };
            if let Ok(mut subs) = runtime.subscriptions.lock() {
                subs.remove(uri);
            }
            Some(rpc_ok(id, json!({})))
        }
        "prompts/list" => Some(rpc_ok(id, json!({ "prompts": list_prompts() }))),
        "prompts/get" => {
            if let Err(msg) = runtime.check_app_unlocked() {
                return Some(rpc_err(id, -32001, msg));
            }
            let Some(name) = params
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return Some(rpc_err(id, -32602, "Thiếu tham số bắt buộc: name"));
            };
            let args = params
                .get("arguments")
                .filter(|v| !v.is_null())
                .cloned()
                .unwrap_or_else(|| json!({}));
            match Box::pin(get_prompt(runtime, name, &args)).await {
                Ok(prompt_res) => Some(rpc_ok(id, prompt_res)),
                Err(msg) => {
                    let (code, msg) = rpc_profile_or_param(msg);
                    Some(rpc_err(id, code, msg))
                }
            }
        }
        other => Some(rpc_err(id, -32601, format!("Method not found: {other}"))),
    }
}

fn list_static_resources() -> Vec<Value> {
    vec![
        json!({
            "uri": "zalo://status",
            "name": "Trạng thái hệ thống Zalo & MCP",
            "description": "Thông tin đăng nhập hiện tại, thống kê SQLite và các cấu hình giới hạn bảo vệ",
            "mimeType": "application/json",
        }),
        json!({
            "uri": "zalo://threads",
            "name": "Danh sách hội thoại Zalo",
            "description": "Các hội thoại cá nhân và nhóm được lưu cục bộ hoặc trong cache (đã lọc theo allow-list)",
            "mimeType": "application/json",
        }),
        json!({
            "uri": "zalo://inbox/events",
            "name": "Dòng sự kiện thời gian thực",
            "description": "Các sự kiện mới nhất trong bộ đệm vòng (tin nhắn đến, file_done, cuộc gọi, trạng thái)",
            "mimeType": "application/json",
        }),
        json!({
            "uri": "zalo://calls/active",
            "name": "Trạng thái cuộc gọi VoIP/Video",
            "description": "Thông tin cuộc gọi hiện tại, hàng đợi phát âm thanh TTS và bộ đệm ghi âm STT",
            "mimeType": "application/json",
        }),
        json!({
            "uri": "zalo://scheduled",
            "name": "Tin nhắn hẹn giờ đang chờ",
            "description": "Danh sách các tin nhắn đã đặt lịch nhưng chưa đến giờ gửi",
            "mimeType": "application/json",
        }),
        json!({
            "uri": "zalo://autoreply",
            "name": "Quy tắc tự động trả lời",
            "description": "Danh sách quy tắc auto-reply theo từ khóa của tài khoản hiện tại",
            "mimeType": "application/json",
        }),
    ]
}

fn list_resource_templates() -> Vec<Value> {
    vec![
        json!({
            "uriTemplate": "zalo://threads/{thread_id}/messages",
            "name": "Lịch sử tin nhắn theo hội thoại",
            "description": "Đọc các tin nhắn gần nhất của hội thoại thread_id từ cơ sở dữ liệu SQLite cục bộ",
            "mimeType": "application/json",
        }),
        json!({
            "uriTemplate": "zalo://threads/{thread_id}/attachments",
            "name": "Danh sách tệp đính kèm theo hội thoại",
            "description": "Đọc danh sách ảnh, tài liệu, video, tin nhắn thoại và liên kết trong hội thoại thread_id",
            "mimeType": "application/json",
        }),
    ]
}

fn parse_thread_resource_uri(uri: &str) -> Option<(&str, &str, Option<&str>)> {
    let (base, query) = match uri.split_once('?') {
        Some((b, q)) => (b, Some(q)),
        None => (uri, None),
    };
    let rest = base.strip_prefix("zalo://threads/")?;
    if let Some(tid) = rest.strip_suffix("/messages") {
        if !tid.is_empty() && !tid.contains('/') {
            return Some((tid, "messages", query));
        }
    }
    if let Some(tid) = rest.strip_suffix("/attachments") {
        if !tid.is_empty() && !tid.contains('/') {
            return Some((tid, "attachments", query));
        }
    }
    None
}

fn query_param_usize(query: Option<&str>, key: &str) -> Option<usize> {
    let q = query?;
    for pair in q.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                if let Ok(parsed) = v.parse::<usize>() {
                    return Some(parsed);
                }
            }
        }
    }
    None
}

fn query_param_bool(query: Option<&str>, key: &str) -> Result<Option<bool>, String> {
    let Some(q) = query else {
        return Ok(None);
    };
    for pair in q.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return match v.trim().to_ascii_lowercase().as_str() {
                    "true" | "1" => Ok(Some(true)),
                    "false" | "0" => Ok(Some(false)),
                    _ => Err(format!("Tham số '{key}' phải là boolean (true/false)")),
                };
            }
        }
    }
    Ok(None)
}

async fn validate_subscription_uri(runtime: &McpRuntime, uri: &str) -> Result<(), String> {
    if uri == "zalo://autoreply" {
        if runtime.config.bound_thread.is_some() {
            return Err("wrong_thread: autoreply is global-only (run unbound --mcp)".into());
        }
        return Ok(());
    }
    if matches!(
        uri,
        "zalo://status"
            | "zalo://threads"
            | "zalo://inbox/events"
            | "zalo://calls/active"
            | "zalo://scheduled"
    ) {
        return Ok(());
    }
    if let Some((tid, _, query)) = parse_thread_resource_uri(uri) {
        runtime.config.check_thread_allowed(tid)?;
        let explicit_is_group = query_param_bool(query, "is_group")?;
        if runtime.config.bound_thread.is_some() {
            let bound_hint = runtime.resolve_bound_thread_is_group().await?;
            let bound_is_explicit_group = runtime
                .config
                .bound_thread
                .as_deref()
                .is_some_and(is_group_thread_alias);
            let effective_is_group = explicit_is_group.unwrap_or_else(|| {
                if is_group_thread_alias(tid) {
                    true
                } else if bound_is_explicit_group {
                    false
                } else {
                    bound_hint.unwrap_or(false)
                }
            });
            runtime.config.check_thread_bound_typed_with_hint(
                "resources/subscribe",
                Some(tid),
                effective_is_group,
                bound_hint,
            )?;
        } else if is_group_thread_alias(tid) && explicit_is_group == Some(false) {
            return Err("Tham số is_group=false xung đột với tiền tố group_".into());
        }
        return Ok(());
    }
    Err(format!(
        "URI tài nguyên không hợp lệ hoặc không được hỗ trợ: {uri}"
    ))
}

async fn read_resource(runtime: &Arc<McpRuntime>, uri: &str) -> Result<Value, (i64, String)> {
    match uri {
        "zalo://status" => {
            let status_tool = super::tools::execute_tool(runtime, "zalo_status", &json!({})).await;
            if status_tool.profile_access_denied {
                Err((PROFILE_ACCESS_RPC_CODE, PROFILE_ACCESS_ERROR.to_string()))
            } else if status_tool.is_error {
                Err((-32602, status_tool.json_payload.to_string()))
            } else {
                Ok(status_tool.json_payload)
            }
        }
        "zalo://threads" => {
            let ctx = runtime.snapshot_session_context().await;
            let bound_hint = if runtime.config.bound_thread.is_some() {
                runtime
                    .resolve_bound_thread_is_group_for_ctx(&ctx)
                    .await
                    .map_err(rpc_profile_or_param)?
            } else {
                None
            };
            let threads = runtime
                .with_history_for_ctx(&ctx, HistoryAccess::ReadMessages, |store, uin| {
                    Ok(load_account_threads_on_store(uin, store, 20))
                })
                .await
                .map_err(|e| {
                    if is_profile_access_denied_err(&e) {
                        (PROFILE_ACCESS_RPC_CODE, PROFILE_ACCESS_ERROR.to_string())
                    } else {
                        (-32602, format!("Lỗi tác vụ SQLite: {e}"))
                    }
                })?
                .unwrap_or_default();
            let filtered: Vec<_> = threads
                .into_iter()
                .filter(|t| {
                    runtime
                        .config
                        .is_thread_allowed_typed(&t.id, t.is_group, bound_hint)
                })
                .collect();
            Ok(json!(filtered))
        }
        "zalo://inbox/events" => {
            let bound_hint = if runtime.config.bound_thread.is_some() {
                runtime
                    .resolve_bound_thread_is_group()
                    .await
                    .map_err(rpc_profile_or_param)?
            } else {
                None
            };
            let (events, latest_cursor) =
                runtime
                    .events
                    .events_since_filtered(0, None, None, 100, |ev| {
                        runtime.is_event_permitted(ev, bound_hint)
                    });
            Ok(json!({
                "latest_cursor": latest_cursor,
                "count": events.len(),
                "events": events,
            }))
        }
        "zalo://calls/active" => {
            let call_res =
                super::tools::execute_tool(runtime, "zalo_call_status", &json!({})).await;
            Ok(call_res.json_payload)
        }
        "zalo://scheduled" => {
            let ctx = runtime.snapshot_session_context().await;
            let bound_hint = if runtime.config.bound_thread.is_some() {
                runtime
                    .resolve_bound_thread_is_group_for_ctx(&ctx)
                    .await
                    .map_err(rpc_profile_or_param)?
            } else {
                None
            };
            let pending = runtime
                .with_history_for_ctx(&ctx, HistoryAccess::ReadScheduled, |store, _| {
                    scheduler::list_pending_scheduled_on(&store.conn, None)
                })
                .await
                .map_err(|e| {
                    if is_profile_access_denied_err(&e) {
                        (PROFILE_ACCESS_RPC_CODE, PROFILE_ACCESS_ERROR.to_string())
                    } else {
                        (-32602, format!("Không đọc được tin nhắn hẹn giờ: {e}"))
                    }
                })?
                .unwrap_or_default();
            let filtered: Vec<_> = pending
                .into_iter()
                .filter(|item| {
                    runtime.config.is_thread_allowed_typed(
                        &item.thread_id,
                        item.is_group,
                        bound_hint,
                    )
                })
                .collect();
            Ok(json!({
                "count": filtered.len(),
                "scheduled": filtered,
            }))
        }
        "zalo://autoreply" => {
            if runtime.config.bound_thread.is_some() {
                return Err((
                    -32602,
                    "wrong_thread: autoreply is global-only (run unbound --mcp)".into(),
                ));
            }
            let ctx = runtime.snapshot_session_context().await;
            let rules_path = runtime.config.autoreply_rules_file_path_for_uin(&ctx.uin);
            let rules =
                tokio::task::spawn_blocking(move || load_autoreply_rules_strict_from(&rules_path))
                    .await
                    .map_err(|e| (-32602, format!("Lỗi đọc quy tắc tự động trả lời: {e}")))?
                    .map_err(|e| (-32602, format!("Lỗi đọc autoreply_rules.json: {e}")))?;
            Ok(json!({
                "count": rules.len(),
                "rules": rules,
            }))
        }
        other => {
            let Some((tid, kind, query)) = parse_thread_resource_uri(other) else {
                return Err((-32602, format!("Resource không tồn tại: {other}")));
            };
            runtime
                .config
                .check_thread_allowed(tid)
                .map_err(|e| (-32602, e))?;
            let explicit_is_group = query_param_bool(query, "is_group").map_err(|e| (-32602, e))?;
            let limit = query_param_usize(query, "limit")
                .unwrap_or(50)
                .clamp(1, 500);
            let ctx = runtime.snapshot_session_context().await;
            let bound_hint = if runtime.config.bound_thread.is_some() {
                runtime
                    .resolve_bound_thread_is_group_for_ctx(&ctx)
                    .await
                    .map_err(rpc_profile_or_param)?
            } else {
                None
            };
            let expected_is_group = resolve_effective_is_group(
                runtime,
                &ctx,
                "resources/read",
                tid,
                explicit_is_group,
                bound_hint,
            )
            .await
            .map_err(rpc_profile_or_param)?;
            let tid_owned = tid.to_string();
            match kind {
                "messages" => {
                    let msgs = runtime
                        .with_history_for_ctx(&ctx, HistoryAccess::ReadMessages, move |st, _| {
                            match st.resolve_thread_id_typed(&tid_owned, expected_is_group)? {
                                ThreadKeyResolution::Matched(lookup_tid) => {
                                    st.messages_for_window(&lookup_tid, None, None, limit)
                                }
                                ThreadKeyResolution::TypeMismatch { .. }
                                | ThreadKeyResolution::NotFound => Ok(Vec::new()),
                            }
                        })
                        .await
                        .map_err(|e| {
                            if is_profile_access_denied_err(&e) {
                                (PROFILE_ACCESS_RPC_CODE, PROFILE_ACCESS_ERROR.to_string())
                            } else {
                                (-32602, format!("Không đọc được tin nhắn: {e}"))
                            }
                        })?
                        .unwrap_or_default();
                    let enriched: Vec<Value> = msgs
                        .into_iter()
                        .map(|m| {
                            let att = store::extract_attachment_info(&m);
                            json!({
                                "msg_id": m.msg_id,
                                "thread_id": m.thread_id,
                                "sender_id": m.sender_id,
                                "sender_name": m.sender_name,
                                "text": m.text,
                                "msg_type": m.msg_type,
                                "ts": m.ts,
                                "is_outgoing": m.is_outgoing,
                                "attachment": att,
                            })
                        })
                        .collect();
                    Ok(json!({
                        "thread_id": tid,
                        "count": enriched.len(),
                        "messages": enriched,
                    }))
                }
                "attachments" => {
                    let cfg = Arc::clone(&runtime.config);
                    let atts = runtime
                        .with_history_for_ctx(&ctx, HistoryAccess::ReadMessages, move |st, _| {
                            st.list_attachments_scoped_typed(
                                Some(&tid_owned),
                                expected_is_group,
                                None,
                                limit,
                                0,
                                |t, is_group| cfg.is_thread_allowed_typed(t, is_group, bound_hint),
                            )
                        })
                        .await
                        .map_err(|e| {
                            if is_profile_access_denied_err(&e) {
                                (PROFILE_ACCESS_RPC_CODE, PROFILE_ACCESS_ERROR.to_string())
                            } else {
                                (-32602, format!("Không đọc được tệp đính kèm: {e}"))
                            }
                        })?
                        .unwrap_or_default();
                    Ok(json!({
                        "thread_id": tid,
                        "count": atts.len(),
                        "attachments": atts,
                    }))
                }
                _ => Err((-32602, format!("Resource không tồn tại: {other}"))),
            }
        }
    }
}

fn list_prompts() -> Vec<Value> {
    vec![
        json!({
            "name": "zalo_summarize_thread",
            "description": "Tóm tắt nội dung, quyết định và việc cần làm trong một cuộc trò chuyện Zalo",
            "arguments": [
                {
                    "name": "thread_id",
                    "description": "ID hội thoại Zalo cần tóm tắt",
                    "required": true,
                },
                {
                    "name": "is_group",
                    "description": "true nếu là nhóm, false nếu là chat cá nhân (bỏ qua nếu dùng group_<id>)",
                    "required": false,
                },
                {
                    "name": "limit",
                    "description": "Số lượng tin nhắn gần nhất đưa vào ngữ cảnh (mặc định 50)",
                    "required": false,
                }
            ]
        }),
        json!({
            "name": "zalo_draft_reply",
            "description": "Soạn thảo câu trả lời phù hợp ngữ cảnh dựa trên các tin nhắn gần nhất",
            "arguments": [
                {
                    "name": "thread_id",
                    "description": "ID hội thoại Zalo cần soạn phản hồi",
                    "required": true,
                },
                {
                    "name": "is_group",
                    "description": "true nếu là nhóm, false nếu là chat cá nhân (bỏ qua nếu dùng group_<id>)",
                    "required": false,
                },
                {
                    "name": "tone",
                    "description": "Giọng điệu mong muốn (ví dụ: 'lịch sự', 'thân mật', 'ngắn gọn')",
                    "required": false,
                },
                {
                    "name": "goal",
                    "description": "Mục tiêu hoặc thông tin chính muốn truyền đạt trong phản hồi",
                    "required": false,
                }
            ]
        }),
        json!({
            "name": "zalo_search_and_answer",
            "description": "Tìm kiếm lịch sử tin nhắn theo từ khóa và tổng hợp câu trả lời có trích dẫn nguồn",
            "arguments": [
                {
                    "name": "query",
                    "description": "Từ khóa hoặc câu hỏi cần tra cứu trong lịch sử tin nhắn",
                    "required": true,
                },
                {
                    "name": "thread_id",
                    "description": "ID hội thoại cụ thể (bỏ trống để tìm toàn bộ lịch sử)",
                    "required": false,
                },
                {
                    "name": "is_group",
                    "description": "Lọc theo loại hội thoại khi truyền thread_id (true = nhóm, false = cá nhân)",
                    "required": false,
                }
            ]
        }),
        json!({
            "name": "zalo_triage_unread",
            "description": "Phân loại mức độ ưu tiên các hội thoại chưa đọc hoặc hoạt động gần đây",
            "arguments": [
                {
                    "name": "max_threads",
                    "description": "Số hội thoại tối đa đưa vào bảng phân loại (mặc định 15)",
                    "required": false,
                }
            ]
        }),
    ]
}

fn prompt_arg_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn prompt_arg_bool(args: &Value, key: &str) -> Result<Option<bool>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" => Ok(Some(true)),
            "false" | "0" => Ok(Some(false)),
            _ => Err(format!("Tham số '{key}' phải là boolean (true/false)")),
        },
        Some(_) => Err(format!("Tham số '{key}' phải là boolean (true/false)")),
    }
}

fn prompt_arg_usize(args: &Value, key: &str, default: usize) -> usize {
    args.get(key)
        .and_then(|v| {
            v.as_u64()
                .map(|n| n as usize)
                .or_else(|| v.as_str().and_then(|s| s.trim().parse::<usize>().ok()))
        })
        .unwrap_or(default)
}

async fn resolve_effective_is_group(
    runtime: &Arc<McpRuntime>,
    ctx: &super::runtime::SessionContext,
    tool_or_surface: &str,
    tid: &str,
    explicit_is_group: Option<bool>,
    bound_hint: Option<bool>,
) -> Result<Option<bool>, String> {
    if runtime.config.bound_thread.is_some() {
        let bound_is_explicit_group = runtime
            .config
            .bound_thread
            .as_deref()
            .is_some_and(is_group_thread_alias);
        let eff = explicit_is_group.unwrap_or_else(|| {
            if is_group_thread_alias(tid) {
                true
            } else if bound_is_explicit_group {
                false
            } else {
                bound_hint.unwrap_or(false)
            }
        });
        runtime.config.check_thread_bound_typed_with_hint(
            tool_or_surface,
            Some(tid),
            eff,
            bound_hint,
        )?;
        Ok(Some(eff))
    } else if is_group_thread_alias(tid) {
        if explicit_is_group == Some(false) {
            return Err("Tham số is_group=false xung đột với tiền tố group_".into());
        }
        Ok(Some(true))
    } else if explicit_is_group.is_some() {
        Ok(explicit_is_group)
    } else if ctx.db_path.is_some() {
        let tid_inf = tid.to_string();
        match runtime
            .with_history_for_ctx(ctx, HistoryAccess::ReadMessages, move |st, _| {
                st.infer_unambiguous_thread_type(&tid_inf)
            })
            .await
            .map_err(|e| {
                if is_profile_access_denied_err(&e) {
                    PROFILE_ACCESS_ERROR.to_string()
                } else {
                    format!("Lỗi truy vấn SQLite: {e}")
                }
            })?
            .unwrap_or(store::InferredThreadType::Unknown)
        {
            store::InferredThreadType::Direct => Ok(Some(false)),
            store::InferredThreadType::Group => Ok(Some(true)),
            store::InferredThreadType::Unknown => Ok(None),
            store::InferredThreadType::Ambiguous => Err(format!(
                "Hội thoại '{tid}' trùng ID giữa cá nhân và nhóm; vui lòng truyền rõ is_group (true/false)"
            )),
        }
    } else {
        Ok(None)
    }
}

async fn get_prompt(runtime: &Arc<McpRuntime>, name: &str, args: &Value) -> Result<Value, String> {
    match name {
        "zalo_summarize_thread" => {
            let Some(tid) = prompt_arg_str(args, "thread_id") else {
                return Err("Thiếu tham số bắt buộc: thread_id".into());
            };
            runtime.config.check_thread_allowed(tid)?;
            let explicit_is_group = prompt_arg_bool(args, "is_group")?;
            let ctx = runtime.snapshot_session_context().await;
            let bound_hint = if runtime.config.bound_thread.is_some() {
                runtime.resolve_bound_thread_is_group_for_ctx(&ctx).await?
            } else {
                None
            };
            let expected_is_group = resolve_effective_is_group(
                runtime,
                &ctx,
                "zalo_summarize_thread",
                tid,
                explicit_is_group,
                bound_hint,
            )
            .await?;
            let limit = prompt_arg_usize(args, "limit", 50).clamp(1, 200);
            let tid_owned = tid.to_string();
            let msgs = runtime
                .with_history_for_ctx(&ctx, HistoryAccess::ReadMessages, move |st, _| {
                    match st.resolve_thread_id_typed(&tid_owned, expected_is_group)? {
                        ThreadKeyResolution::Matched(lookup_tid) => {
                            st.messages_for_window(&lookup_tid, None, None, limit)
                        }
                        ThreadKeyResolution::TypeMismatch { .. }
                        | ThreadKeyResolution::NotFound => Ok(Vec::new()),
                    }
                })
                .await
                .map_err(|e| {
                    if is_profile_access_denied_err(&e) {
                        PROFILE_ACCESS_ERROR.to_string()
                    } else {
                        format!("Lỗi tác vụ SQLite: {e}")
                    }
                })?
                .unwrap_or_default();

            let mut transcript = String::new();
            for m in &msgs {
                let who = if m.is_outgoing {
                    "Tôi"
                } else if !m.sender_name.is_empty() {
                    &m.sender_name
                } else {
                    &m.sender_id
                };
                transcript.push_str(&format!("[{}] {who}: {}\n", m.ts, m.text));
            }
            if transcript.is_empty() {
                transcript = "(Chưa có tin nhắn nào trong cơ sở dữ liệu cục bộ; hãy dùng zalo_get_messages với sync_remote=true nếu cần đồng bộ.)".into();
            }

            let prompt_text = format!(
                "Hãy tóm tắt cuộc trò chuyện Zalo '{tid}' dựa trên {} tin nhắn gần nhất dưới đây:\n\n{transcript}\nYêu cầu trình bày:\n1. Chủ đề chính & bối cảnh\n2. Các quyết định đã chốt hoặc thông tin quan trọng (mốc thời gian, tệp tin, con số)\n3. Danh sách việc cần làm (ai làm gì, hạn chót nếu có).",
                msgs.len()
            );
            Ok(json!({
                "description": format!("Tóm tắt hội thoại Zalo {tid}"),
                "messages": [{
                    "role": "user",
                    "content": { "type": "text", "text": prompt_text }
                }]
            }))
        }
        "zalo_draft_reply" => {
            let Some(tid) = prompt_arg_str(args, "thread_id") else {
                return Err("Thiếu tham số bắt buộc: thread_id".into());
            };
            runtime.config.check_thread_allowed(tid)?;
            let explicit_is_group = prompt_arg_bool(args, "is_group")?;
            let ctx = runtime.snapshot_session_context().await;
            let bound_hint = if runtime.config.bound_thread.is_some() {
                runtime.resolve_bound_thread_is_group_for_ctx(&ctx).await?
            } else {
                None
            };
            let expected_is_group = resolve_effective_is_group(
                runtime,
                &ctx,
                "zalo_draft_reply",
                tid,
                explicit_is_group,
                bound_hint,
            )
            .await?;
            let tone = prompt_arg_str(args, "tone").unwrap_or("lịch sự, tự nhiên, rõ ràng");
            let goal = prompt_arg_str(args, "goal")
                .unwrap_or("phản hồi phù hợp với câu hỏi/nội dung mới nhất");
            let tid_owned = tid.to_string();
            let msgs = runtime
                .with_history_for_ctx(&ctx, HistoryAccess::ReadMessages, move |st, _| {
                    match st.resolve_thread_id_typed(&tid_owned, expected_is_group)? {
                        ThreadKeyResolution::Matched(lookup_tid) => {
                            st.messages_for_window(&lookup_tid, None, None, 20)
                        }
                        ThreadKeyResolution::TypeMismatch { .. }
                        | ThreadKeyResolution::NotFound => Ok(Vec::new()),
                    }
                })
                .await
                .map_err(|e| {
                    if is_profile_access_denied_err(&e) {
                        PROFILE_ACCESS_ERROR.to_string()
                    } else {
                        format!("Lỗi tác vụ SQLite: {e}")
                    }
                })?
                .unwrap_or_default();

            let mut transcript = String::new();
            for m in &msgs {
                let who = if m.is_outgoing {
                    "Tôi"
                } else if !m.sender_name.is_empty() {
                    &m.sender_name
                } else {
                    &m.sender_id
                };
                transcript.push_str(&format!("[{}] {who}: {}\n", m.ts, m.text));
            }
            if transcript.is_empty() {
                transcript =
                    "(Chưa có lịch sử cục bộ — hãy gọi zalo_get_messages trước khi gửi.)".into();
            }

            let prompt_text = format!(
                "Dựa trên ngữ cảnh cuộc trò chuyện Zalo '{tid}' dưới đây, hãy soạn 2 phương án trả lời để người dùng duyệt trước khi gọi zalo_send_message:\n- Giọng điệu: {tone}\n- Mục tiêu: {goal}\n\nNgữ cảnh gần nhất:\n{transcript}"
            );
            Ok(json!({
                "description": format!("Soạn thảo phản hồi cho hội thoại {tid}"),
                "messages": [{
                    "role": "user",
                    "content": { "type": "text", "text": prompt_text }
                }]
            }))
        }
        "zalo_search_and_answer" => {
            let Some(query) = prompt_arg_str(args, "query") else {
                return Err("Thiếu tham số bắt buộc: query".into());
            };
            let thread_id = prompt_arg_str(args, "thread_id").map(str::to_string);
            let explicit_is_group = prompt_arg_bool(args, "is_group")?;
            if runtime.config.bound_thread.is_some() && thread_id.is_none() {
                return Err(
                    "wrong_thread: zalo_search_and_answer requires thread_id in bound mode".into(),
                );
            }
            if let Some(ref tid) = thread_id {
                runtime.config.check_thread_allowed(tid)?;
            }
            let ctx = runtime.snapshot_session_context().await;
            let bound_hint = if runtime.config.bound_thread.is_some() {
                runtime.resolve_bound_thread_is_group_for_ctx(&ctx).await?
            } else {
                None
            };
            let expected_is_group = if let Some(ref tid) = thread_id {
                if runtime.config.bound_thread.is_some() {
                    let bound_is_explicit_group = runtime
                        .config
                        .bound_thread
                        .as_deref()
                        .is_some_and(is_group_thread_alias);
                    let eff = explicit_is_group.unwrap_or_else(|| {
                        if is_group_thread_alias(tid) {
                            true
                        } else if bound_is_explicit_group {
                            false
                        } else {
                            bound_hint.unwrap_or(false)
                        }
                    });
                    runtime.config.check_thread_bound_typed_with_hint(
                        "zalo_search_and_answer",
                        Some(tid),
                        eff,
                        bound_hint,
                    )?;
                    Some(eff)
                } else if is_group_thread_alias(tid) {
                    if explicit_is_group == Some(false) {
                        return Err("Tham số is_group=false xung đột với tiền tố group_".into());
                    }
                    Some(true)
                } else {
                    explicit_is_group
                }
            } else {
                explicit_is_group
            };
            let q_owned = query.to_string();
            let filter = SearchFilter {
                query: q_owned,
                thread_id,
                diacritic_insensitive: true,
                context_before: 1,
                context_after: 1,
                limit: 20,
                ..Default::default()
            };
            let cfg = Arc::clone(&runtime.config);
            let hits = runtime
                .with_history_for_ctx(&ctx, HistoryAccess::ReadMessages, move |st, _| {
                    st.search_messages_filtered_scoped_typed(
                        &filter,
                        expected_is_group,
                        |tid, is_group| cfg.is_thread_allowed_typed(tid, is_group, bound_hint),
                    )
                })
                .await
                .map_err(|e| {
                    if is_profile_access_denied_err(&e) {
                        PROFILE_ACCESS_ERROR.to_string()
                    } else {
                        format!("Lỗi tìm kiếm SQLite: {e}")
                    }
                })?
                .unwrap_or_default();

            let context_json = serde_json::to_string_pretty(&hits).unwrap_or_else(|_| "[]".into());
            let prompt_text = format!(
                "Hãy trả lời câu hỏi/truy vấn sau bằng tiếng Việt dựa trên kết quả tìm kiếm từ lịch sử Zalo. Nếu thông tin còn thiếu, hãy gọi thêm zalo_search_messages hoặc zalo_get_messages để kiểm tra.\n\nTruy vấn: {query}\n\nKết quả khớp ({} mục):\n{context_json}",
                hits.len()
            );
            Ok(json!({
                "description": format!("Tìm kiếm & giải đáp: {query}"),
                "messages": [{
                    "role": "user",
                    "content": { "type": "text", "text": prompt_text }
                }]
            }))
        }
        "zalo_triage_unread" => {
            let max_threads = prompt_arg_usize(args, "max_threads", 15).clamp(1, 50);
            let ctx = runtime.snapshot_session_context().await;
            let bound_hint = if runtime.config.bound_thread.is_some() {
                runtime.resolve_bound_thread_is_group_for_ctx(&ctx).await?
            } else {
                None
            };
            let mut threads = runtime
                .with_history_for_ctx(&ctx, HistoryAccess::ReadMessages, |st, uin| {
                    Ok(load_account_threads_on_store(uin, st, 5))
                })
                .await
                .map_err(|e| {
                    if is_profile_access_denied_err(&e) {
                        PROFILE_ACCESS_ERROR.to_string()
                    } else {
                        format!("Lỗi đọc danh sách hội thoại: {e}")
                    }
                })?
                .unwrap_or_default();

            threads.retain(|t| {
                runtime
                    .config
                    .is_thread_allowed_typed(&t.id, t.is_group, bound_hint)
            });
            threads.sort_by_key(|t| std::cmp::Reverse(t.unread.count()));
            threads.truncate(max_threads);

            let summary_list: Vec<Value> = threads
                .iter()
                .map(|t| {
                    json!({
                        "thread_id": t.id,
                        "name": t.name,
                        "is_group": t.is_group,
                        "unread_count": t.unread.count(),
                        "is_muted": t.unread.is_muted(),
                        "preview": t.preview,
                        "time": t.time,
                    })
                })
                .collect();
            let json_str =
                serde_json::to_string_pretty(&summary_list).unwrap_or_else(|_| "[]".into());
            let prompt_text = format!(
                "Hãy phân loại mức độ ưu tiên (Khẩn cấp / Cần phản hồi hôm nay / Có thể xem sau) cho các hội thoại Zalo sau, và đề xuất hội thoại nào cần dùng zalo_get_messages để đọc chi tiết trước:\n\n{json_str}"
            );
            Ok(json!({
                "description": "Phân loại ưu tiên hội thoại Zalo",
                "messages": [{
                    "role": "user",
                    "content": { "type": "text", "text": prompt_text }
                }]
            }))
        }
        other => Err(format!("Prompt không tồn tại: {other}")),
    }
}
