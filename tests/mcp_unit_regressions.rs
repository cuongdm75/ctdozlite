//! Focused unit and component regression tests migrated from `api_mcp`, `store`, and `scheduler`.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Barrier};
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use eframe::egui::{Color32, ColorImage};
use rusqlite::Connection;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::Mutex;

use zalo_rust::api_mcp::{
    autoreply_rules_path_for_account, constant_time_eq, execute_tool, handle_http_stream,
    handle_mcp_message, handle_rest_request_with_runtime, is_forbidden_ssrf_ip,
    match_autoreply_rule, request_is_mutating, resolve_db_for_uin_with_fallback,
    resolve_redirect_target, run_mcp_stdio_with_channels, should_attach_zalo_download_auth,
    validate_autoreply_rule, validate_download_url_static, AutoReplyRule, McpConfig, McpEventBus,
    McpRuntime,
};
use zalo_rust::app_lock::{AppLockConfig, PasscodeMode};
use zalo_rust::call::{CallEvent, CallSnapshot, SeedActiveCallParams};
use zalo_rust::chat::{PollState, Thread};
use zalo_rust::endpoints::is_zalo_trusted_host;
use zalo_rust::gui::{GuiEvent, GuiTx, HeadlessFrameMap};
use zalo_rust::media;
use zalo_rust::scheduler;
use zalo_rust::session::{LoginInfo, Session};
use zalo_rust::store::{
    self, MessageStore, SearchFilter, StoredMessage, StoredThread, ThreadKeyResolution,
};

static TEST_SEQ: AtomicU64 = AtomicU64::new(1);
static AUDIO_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct TempWorkspace {
    dir: PathBuf,
}

impl TempWorkspace {
    fn new(tag: &str) -> Self {
        let n = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("ctdozlite_mcp_u_{tag}_{}_{n}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        Self { dir }
    }

    fn db_path(&self) -> String {
        self.dir.join("test_history.db").display().to_string()
    }
}

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn seed_store(db_path: &str) {
    let mut st = MessageStore::open(db_path).expect("open seeded db");
    st.upsert_thread(&StoredThread {
        thread_id: "u1".into(),
        name: "Nguyễn Văn An".into(),
        is_group: false,
        last_ts: 1_700_000_003_000,
        ..Default::default()
    })
    .unwrap();
    st.upsert_thread(&StoredThread {
        thread_id: "u2".into(),
        name: "Trần Thị Bình".into(),
        is_group: false,
        last_ts: 1_700_000_004_000,
        ..Default::default()
    })
    .unwrap();
    st.upsert_message(&StoredMessage {
        msg_id: "m1".into(),
        thread_id: "u1".into(),
        sender_id: "u1".into(),
        sender_name: "An".into(),
        text: "Gửi báo cáo tiến độ quý này nhé".into(),
        msg_type: "chat.text".into(),
        ts: 1_700_000_001_000,
        is_outgoing: false,
        raw_json: "{}".into(),
    })
    .unwrap();
    st.upsert_message(&StoredMessage {
        msg_id: "m2".into(),
        thread_id: "u1".into(),
        sender_id: "0".into(),
        sender_name: "Tôi".into(),
        text: "[Tập tin] bao_cao_quy_4.pdf".into(),
        msg_type: "chat.file".into(),
        ts: 1_700_000_002_000,
        is_outgoing: true,
        raw_json: json!({
            "href": "https://cdn.example.invalid/bao_cao_quy_4.pdf",
            "title": "bao_cao_quy_4.pdf"
        })
        .to_string(),
    })
    .unwrap();
    st.upsert_message(&StoredMessage {
        msg_id: "m3".into(),
        thread_id: "u2".into(),
        sender_id: "u2".into(),
        sender_name: "Bình".into(),
        text: "Tin nhắn bí mật của u2".into(),
        msg_type: "chat.text".into(),
        ts: 1_700_000_004_000,
        is_outgoing: false,
        raw_json: "{}".into(),
    })
    .unwrap();
}

fn make_test_runtime(mut cfg: McpConfig, db_path: String) -> Arc<McpRuntime> {
    cfg.use_disk_thread_cache = false;
    if cfg.autoreply_rules_path.is_none() {
        cfg.autoreply_rules_path =
            Some(std::path::Path::new(&db_path).with_file_name("autoreply_rules.json"));
    }
    if cfg.app_lock_path.is_none() {
        cfg.app_lock_path = Some(std::path::Path::new(&db_path).with_file_name("app_lock.json"));
    }
    let sess = Session::new(false, false, false).expect("session init");
    let shared = Arc::new(Mutex::new(sess));
    McpRuntime::new(shared, db_path, cfg)
}

async fn read_raw_http_response<S: tokio::io::AsyncRead + Unpin>(
    stream: &mut S,
) -> (u16, String, String) {
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut raw = Vec::new();
        let mut tmp = [0u8; 2048];
        let header_end = loop {
            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos;
            }
            let n = stream.read(&mut tmp).await.unwrap();
            assert!(n > 0, "unexpected EOF waiting for HTTP response headers");
            raw.extend_from_slice(&tmp[..n]);
        };
        let head = String::from_utf8_lossy(&raw[..header_end]).to_string();
        let status: u16 = head
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let cl: usize = head
            .lines()
            .find_map(|l| {
                let (k, v) = l.split_once(':')?;
                if k.trim().eq_ignore_ascii_case("content-length") {
                    v.trim().parse().ok()
                } else {
                    None
                }
            })
            .unwrap_or(0);
        let body_start = header_end + 4;
        while raw.len() < body_start + cl {
            let n = stream.read(&mut tmp).await.unwrap();
            if n == 0 {
                break;
            }
            raw.extend_from_slice(&tmp[..n]);
        }
        let body_end = (body_start + cl).min(raw.len());
        let body = String::from_utf8_lossy(&raw[body_start..body_end]).to_string();
        (status, head, body)
    })
    .await
    .expect("stalled HTTP response")
}

#[test]
fn autoreply_rules_match_contains_exact_prefix_and_scope() {
    let rules = vec![
        AutoReplyRule {
            id: "r1".into(),
            keyword: "giá".into(),
            match_mode: "contains".into(),
            reply_text: "Bạn chờ chút nhé".into(),
            enabled: true,
            scope: "direct".into(),
        },
        AutoReplyRule {
            id: "r2".into(),
            keyword: "ping".into(),
            match_mode: "exact".into(),
            reply_text: "pong".into(),
            enabled: true,
            scope: "group".into(),
        },
        AutoReplyRule {
            id: "r3".into(),
            keyword: "/help".into(),
            match_mode: "prefix".into(),
            reply_text: "Danh sách lệnh".into(),
            enabled: true,
            scope: "all".into(),
        },
    ];
    assert_eq!(
        match_autoreply_rule(&rules, "Cho mình hỏi giá sản phẩm", false).map(|r| r.id),
        Some("r1".into())
    );
    assert!(match_autoreply_rule(&rules, "Cho mình hỏi giá", true).is_none());
    assert_eq!(
        match_autoreply_rule(&rules, "PING", true).map(|r| r.id),
        Some("r2".into())
    );
    assert_eq!(
        match_autoreply_rule(&rules, "/help bao cao", true).map(|r| r.id),
        Some("r3".into())
    );
}

#[test]
fn autoreply_scope_rejects_unrecognized_values_and_validates() {
    let invalid = vec![AutoReplyRule {
        id: "r_bad".into(),
        keyword: "hello".into(),
        match_mode: "contains".into(),
        reply_text: "world".into(),
        enabled: true,
        scope: "custom_invalid_scope".into(),
    }];
    assert!(match_autoreply_rule(&invalid, "hello", false).is_none());
    assert!(match_autoreply_rule(&invalid, "hello", true).is_none());
    assert!(validate_autoreply_rule(&invalid[0]).is_err());
}

#[tokio::test]
async fn mcp_initialize_negotiates_protocol_version_and_capabilities() {
    let ws = TempWorkspace::new("init");
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );

    let init_2025 = handle_mcp_message(
        &rt,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "protocolVersion": "2025-03-26" }
        }),
    )
    .await
    .expect("initialize response");
    assert_eq!(init_2025["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(
        init_2025["result"]["capabilities"]["resources"]["subscribe"],
        true
    );

    let init_2024 = handle_mcp_message(
        &rt,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "initialize",
            "params": { "protocolVersion": "2024-11-05" }
        }),
    )
    .await
    .expect("initialize 2024 response");
    assert_eq!(init_2024["result"]["protocolVersion"], "2024-11-05");
    rt.shutdown();
}

#[tokio::test]
async fn mcp_notification_returns_none_when_id_omitted() {
    let ws = TempWorkspace::new("notify");
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );

    assert!(handle_mcp_message(
        &rt,
        &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    )
    .await
    .is_none());
    rt.shutdown();
}

#[tokio::test]
async fn mcp_ping_returns_empty_object_when_requested() {
    let ws = TempWorkspace::new("ping");
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );

    let pong = handle_mcp_message(&rt, &json!({ "jsonrpc": "2.0", "id": 3, "method": "ping" }))
        .await
        .unwrap();
    assert_eq!(pong["result"], json!({}));
    rt.shutdown();
}

#[tokio::test]
async fn mcp_batch_drops_notifications_and_lists_all_tools() {
    let ws = TempWorkspace::new("tools-list");
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );

    let batch = handle_mcp_message(
        &rt,
        &json!([
            { "jsonrpc": "2.0", "method": "notifications/initialized" },
            { "jsonrpc": "2.0", "id": 10, "method": "tools/list" }
        ]),
    )
    .await
    .expect("batch response");
    let batch_arr = batch.as_array().expect("batch array");
    assert_eq!(batch_arr.len(), 1);
    let tools_arr = batch_arr[0]["result"]["tools"].as_array().unwrap();
    assert_eq!(
        tools_arr.len(),
        41,
        "INV: expected 41-tool Branch 2 MCP catalog, got {}",
        tools_arr.len()
    );
    assert!(
        tools_arr.iter().any(|t| t["name"] == "zalo_privacy"),
        "zalo_privacy must be present in tools/list"
    );
    assert!(
        tools_arr.iter().any(|t| t["name"] == "zalo_call_start"),
        "zalo_call_start must be present in tools/list"
    );
    assert!(
        tools_arr
            .iter()
            .any(|t| t["name"] == "zalo_call_capture_frame"),
        "zalo_call_capture_frame must be present in tools/list"
    );
    rt.shutdown();
}

#[tokio::test]
async fn mcp_resources_list_templates_read_and_subscribe_work() {
    let ws = TempWorkspace::new("resources");
    let db = ws.db_path();
    seed_store(&db);
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        db,
    );

    let res_list = handle_mcp_message(
        &rt,
        &json!({ "jsonrpc": "2.0", "id": 11, "method": "resources/list" }),
    )
    .await
    .unwrap();
    let resources = res_list["result"]["resources"].as_array().unwrap();
    assert_eq!(resources.len(), 6);
    assert!(resources.iter().any(|r| r["uri"] == "zalo://calls/active"));

    let tpl_list = handle_mcp_message(
        &rt,
        &json!({ "jsonrpc": "2.0", "id": 12, "method": "resources/templates/list" }),
    )
    .await
    .unwrap();
    assert_eq!(
        tpl_list["result"]["resourceTemplates"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    let read_msgs = handle_mcp_message(
        &rt,
        &json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "resources/read",
            "params": { "uri": "zalo://threads/u1/messages" }
        }),
    )
    .await
    .unwrap();
    let txt = read_msgs["result"]["contents"][0]["text"].as_str().unwrap();
    assert!(txt.contains("bao_cao_quy_4.pdf"));

    let read_unknown = handle_mcp_message(
        &rt,
        &json!({
            "jsonrpc": "2.0",
            "id": 14,
            "method": "resources/read",
            "params": { "uri": "zalo://nonexistent" }
        }),
    )
    .await
    .unwrap();
    assert_eq!(read_unknown["error"]["code"], -32602);

    let sub_ok = handle_mcp_message(
        &rt,
        &json!({
            "jsonrpc": "2.0",
            "id": 15,
            "method": "resources/subscribe",
            "params": { "uri": "zalo://threads/u1/messages" }
        }),
    )
    .await
    .unwrap();
    assert!(sub_ok.get("error").is_none());
    rt.shutdown();
}

#[tokio::test]
async fn mcp_prompts_list_and_get_summarize_thread() {
    let ws = TempWorkspace::new("prompts");
    let db = ws.db_path();
    seed_store(&db);
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        db,
    );

    let prompts_list = handle_mcp_message(
        &rt,
        &json!({ "jsonrpc": "2.0", "id": 16, "method": "prompts/list" }),
    )
    .await
    .unwrap();
    assert_eq!(
        prompts_list["result"]["prompts"].as_array().unwrap().len(),
        4
    );

    let prompt_get = handle_mcp_message(
        &rt,
        &json!({
            "jsonrpc": "2.0",
            "id": 17,
            "method": "prompts/get",
            "params": {
                "name": "zalo_summarize_thread",
                "arguments": { "thread_id": "u1", "limit": 10 }
            }
        }),
    )
    .await
    .unwrap();
    assert!(prompt_get["result"]["messages"][0]["content"]["text"]
        .as_str()
        .unwrap()
        .contains("tiến độ quý này"));
    rt.shutdown();
}

#[tokio::test]
async fn rest_search_is_diacritic_insensitive() {
    let ws = TempWorkspace::new("rest-search");
    let db = ws.db_path();
    seed_store(&db);
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        db,
    );

    let (st_search, search_body) =
        handle_rest_request_with_runtime(&rt, "GET", "/api/v1/search?q=bao%20cao%20tien%20do", "")
            .await;
    assert_eq!(st_search, 200);
    assert_eq!(search_body["count"], 1);
    assert_eq!(search_body["results"][0]["message"]["msg_id"], "m1");
    rt.shutdown();
}

#[tokio::test]
async fn rest_schedule_and_cancel_roundtrip() {
    let ws = TempWorkspace::new("rest-sched");
    let db = ws.db_path();
    seed_store(&db);
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        db,
    );

    let (st_sched, sched_body) = handle_rest_request_with_runtime(
        &rt,
        "POST",
        "/api/v1/messages/schedule",
        r#"{"to_id":"u1","text":"Nhắc họp","when":"+15m"}"#,
    )
    .await;
    assert_eq!(st_sched, 200);
    let sched_id = sched_body["scheduled"]["id"].as_i64().unwrap();

    let (st_cancel, cancel_body) = handle_rest_request_with_runtime(
        &rt,
        "DELETE",
        &format!("/api/v1/scheduled/{sched_id}"),
        "",
    )
    .await;
    assert_eq!(st_cancel, 200);
    assert_eq!(cancel_body["cancelled"], true);
    rt.shutdown();
}

#[test]
fn constant_time_eq_compares_bytes_accurately() {
    assert!(constant_time_eq(b"abc123", b"abc123"));
    assert!(!constant_time_eq(b"abc123", b"abc124"));
    assert!(!constant_time_eq(b"abc123", b"abc1234"));
}

#[test]
fn download_path_sanitizes_traversal_inputs() {
    let ws = TempWorkspace::new("dl-sanitize");
    let cfg = McpConfig {
        download_dir: ws.dir.join("dl"),
        ..McpConfig::default()
    };
    let safe_dl = cfg
        .resolve_safe_download_path("../../../../etc/passwd")
        .expect("resolve sanitized path");
    assert!(safe_dl.starts_with(cfg.download_dir.canonicalize().unwrap()));
    assert!(!safe_dl.to_string_lossy().contains(".."));
}

#[test]
fn upload_path_validates_roots() {
    let ws = TempWorkspace::new("upload-roots");
    let allowed_upload = ws.dir.join("allowed_uploads");
    let forbidden_upload = ws.dir.join("forbidden_uploads");
    std::fs::create_dir_all(&allowed_upload).unwrap();
    std::fs::create_dir_all(&forbidden_upload).unwrap();
    let ok_file = allowed_upload.join("note.txt");
    let bad_file = forbidden_upload.join("secret.txt");
    std::fs::write(&ok_file, b"hello").unwrap();
    std::fs::write(&bad_file, b"topsecret").unwrap();

    let cfg = McpConfig {
        upload_roots: Some(vec![allowed_upload]),
        ..McpConfig::default()
    };
    assert!(cfg
        .validate_upload_path(&ok_file.display().to_string())
        .is_ok());
    assert!(cfg
        .validate_upload_path(&bad_file.display().to_string())
        .is_err());
}

#[test]
fn config_check_thread_allowed_normalizes_group_aliases() {
    let mut allowed = HashSet::new();
    allowed.insert("u1".into());
    allowed.insert("12345".into());
    let cfg = McpConfig {
        allowed_threads: Some(allowed),
        ..McpConfig::default()
    };
    assert!(cfg.check_thread_allowed("g12345").is_ok());
    assert!(cfg.check_thread_allowed("group_12345").is_ok());
    assert!(cfg.check_thread_allowed("u2").is_err());
}

#[tokio::test]
async fn read_only_blocks_send_and_sync_tools() {
    let ws = TempWorkspace::new("read-only");
    let db = ws.db_path();
    seed_store(&db);
    let rt = make_test_runtime(
        McpConfig {
            read_only: true,
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        db,
    );

    let send_res = execute_tool(
        &rt,
        "zalo_send_message",
        &json!({ "to_id": "u1", "text": "hi" }),
    )
    .await;
    assert!(send_res.is_error);
    assert!(send_res.json_payload["error"]
        .as_str()
        .unwrap()
        .contains("--mcp-read-only"));

    let sync_msg_res = execute_tool(
        &rt,
        "zalo_get_messages",
        &json!({ "thread_id": "u1", "sync_remote": true }),
    )
    .await;
    assert!(sync_msg_res.is_error);
    assert!(sync_msg_res.json_payload["error"]
        .as_str()
        .unwrap()
        .contains("--mcp-read-only"));

    let sync_res = execute_tool(&rt, "zalo_sync_messages", &json!({ "thread_id": "u1" })).await;
    assert!(sync_res.is_error);
    assert!(sync_res.json_payload["error"]
        .as_str()
        .unwrap()
        .contains("--mcp-read-only"));

    let dl_res = execute_tool(
        &rt,
        "zalo_download_file",
        &json!({ "url": "https://media.zalo.me/file.png" }),
    )
    .await;
    assert!(dl_res.is_error);
    assert!(dl_res.json_payload["error"]
        .as_str()
        .unwrap()
        .contains("--mcp-read-only"));

    let call_res = execute_tool(&rt, "zalo_call_start", &json!({ "partner_id": "u1" })).await;
    assert!(call_res.is_error);
    assert!(call_res.json_payload["error"]
        .as_str()
        .unwrap()
        .contains("--mcp-read-only"));

    let save_frame_res = execute_tool(
        &rt,
        "zalo_call_capture_frame",
        &json!({ "source": "remote", "save_to_disk": true }),
    )
    .await;
    assert!(save_frame_res.is_error);
    assert!(save_frame_res.json_payload["error"]
        .as_str()
        .unwrap()
        .contains("--mcp-read-only"));

    let mem_frame_res = execute_tool(
        &rt,
        "zalo_call_capture_frame",
        &json!({ "source": "remote", "save_to_disk": false }),
    )
    .await;
    assert!(mem_frame_res.is_error);
    assert!(!mem_frame_res.json_payload["error"]
        .as_str()
        .unwrap()
        .contains("--mcp-read-only"));
    rt.shutdown();
}

#[tokio::test]
async fn allowed_threads_blocks_disallowed_messages_resource_and_search() {
    let ws = TempWorkspace::new("allow-threads");
    let db = ws.db_path();
    seed_store(&db);
    let mut allowed = HashSet::new();
    allowed.insert("u1".into());
    let rt = make_test_runtime(
        McpConfig {
            allowed_threads: Some(allowed),
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        db,
    );

    let u1_res = execute_tool(&rt, "zalo_get_messages", &json!({ "thread_id": "u1" })).await;
    assert!(!u1_res.is_error);
    let u2_res = execute_tool(&rt, "zalo_get_messages", &json!({ "thread_id": "u2" })).await;
    assert!(u2_res.is_error);

    let u2_resource = handle_mcp_message(
        &rt,
        &json!({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "resources/read",
            "params": { "uri": "zalo://threads/u2/messages" }
        }),
    )
    .await
    .unwrap();
    assert!(u2_resource.get("error").is_some());

    let global_search = execute_tool(&rt, "zalo_search_messages", &json!({ "query": "" })).await;
    let results = global_search.json_payload["results"].as_array().unwrap();
    let ids: HashSet<&str> = results
        .iter()
        .filter_map(|r| r["message"]["msg_id"].as_str())
        .collect();
    assert!(ids.contains("m1"), "expected seeded u1 msg m1 in results");
    assert!(ids.contains("m2"), "expected seeded u1 msg m2 in results");
    assert!(!ids.contains("m3"), "disallowed u2 msg m3 must be excluded");
    assert!(results.iter().all(|r| r["message"]["thread_id"] != "u2"));
    rt.shutdown();
}

#[tokio::test]
async fn event_bus_wait_for_events_filters_kind_and_group_alias() {
    let bus = Arc::new(McpEventBus::new());
    let bus_pub = Arc::clone(&bus);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(30)).await;
        bus_pub.publish("status", None, json!({ "message": "ignored kind" }));
        bus_pub.publish(
            "message_received",
            Some("g9988".into()),
            json!({ "text": "xin chao" }),
        );
    });

    let kinds = vec!["message_received".to_string()];
    let hits = bus
        .wait_for_events(0, Some(&kinds), Some("group_9988"), 10, 2000)
        .await;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].kind, "message_received");
    assert_eq!(hits[0].thread_id.as_deref(), Some("g9988"));
}

#[test]
fn event_bus_scoped_pagination_does_not_skip_allowed_events() {
    let bus = McpEventBus::new();
    bus.publish("message_received", Some("u_ok".into()), json!({ "n": 1 }));
    bus.publish("message_received", Some("u_bad".into()), json!({ "n": 2 }));
    bus.publish("message_received", Some("u_ok".into()), json!({ "n": 3 }));
    let (page1, latest) = bus.events_since_scoped(0, None, None, 1, |tid| tid == "u_ok");
    assert_eq!(latest, 3);
    assert_eq!(page1.len(), 1);
    assert_eq!(page1[0].cursor, 1);
    let (page2, _) = bus.events_since_scoped(page1[0].cursor, None, None, 10, |tid| tid == "u_ok");
    assert_eq!(page2.len(), 1);
    assert_eq!(page2[0].cursor, 3);
}

#[tokio::test]
async fn http_transport_rejects_dns_rebinding_host_with_403() {
    let ws = TempWorkspace::new("http-host");
    let rt = make_test_runtime(
        McpConfig {
            api_token: Some("secret-token-xyz".into()),
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );
    let (mut client_io, server_io) = tokio::io::duplex(64 * 1024);
    let srv_task = tokio::spawn(handle_http_stream(Arc::clone(&rt), server_io));

    let req = "GET /api/v1/status HTTP/1.1\r\nHost: evil.attacker.example\r\nAuthorization: Bearer secret-token-xyz\r\n\r\n";
    client_io.write_all(req.as_bytes()).await.unwrap();
    client_io.flush().await.unwrap();
    let (status, _, _) = read_raw_http_response(&mut client_io).await;
    assert_eq!(status, 403);

    rt.shutdown();
    drop(client_io);
    tokio::time::timeout(Duration::from_secs(1), srv_task)
        .await
        .expect("http stream task exited cleanly")
        .unwrap();
}

#[tokio::test]
async fn http_transport_rejects_wrong_bearer_with_401() {
    let ws = TempWorkspace::new("http-auth");
    let rt = make_test_runtime(
        McpConfig {
            api_token: Some("secret-token-xyz".into()),
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );
    let (mut client_io, server_io) = tokio::io::duplex(64 * 1024);
    let srv_task = tokio::spawn(handle_http_stream(Arc::clone(&rt), server_io));

    let req = "GET /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1:17890\r\nAuthorization: Bearer wrong\r\n\r\n";
    client_io.write_all(req.as_bytes()).await.unwrap();
    client_io.flush().await.unwrap();
    let (status, _, _) = read_raw_http_response(&mut client_io).await;
    assert_eq!(status, 401);

    rt.shutdown();
    drop(client_io);
    tokio::time::timeout(Duration::from_secs(1), srv_task)
        .await
        .expect("http stream task exited cleanly")
        .unwrap();
}

#[tokio::test]
async fn http_transport_reassembles_fragmented_post_and_sets_session_id() {
    let ws = TempWorkspace::new("http-frag");
    let rt = make_test_runtime(
        McpConfig {
            api_token: Some("secret-token-xyz".into()),
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );
    let (mut client_io, server_io) = tokio::io::duplex(64 * 1024);
    let srv_task = tokio::spawn(handle_http_stream(Arc::clone(&rt), server_io));

    let init_payload = r#"{"jsonrpc":"2.0","id":76,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#;
    let init_part1 = format!(
        "POST /mcp HTTP/1.1\r\nHost: localhost:17890\r\nAuthorization: Bearer secret-token-xyz\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
        init_payload.len(),
        &init_payload[..16]
    );
    client_io.write_all(init_part1.as_bytes()).await.unwrap();
    client_io.flush().await.unwrap();
    tokio::task::yield_now().await;
    client_io
        .write_all(&init_payload.as_bytes()[16..])
        .await
        .unwrap();
    client_io.flush().await.unwrap();

    let (init_status, init_head, _) = read_raw_http_response(&mut client_io).await;
    assert_eq!(init_status, 200);
    let sid = init_head
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            if k.trim().eq_ignore_ascii_case("mcp-session-id") {
                Some(v.trim().to_string())
            } else {
                None
            }
        })
        .expect("expected Mcp-Session-Id header on initialize");
    assert_eq!(sid.len(), 48);
    assert!(sid.bytes().all(|b| b.is_ascii_hexdigit()));
    drop(client_io);
    tokio::time::timeout(Duration::from_secs(1), srv_task)
        .await
        .expect("init http stream task exited cleanly")
        .unwrap();

    let (mut client_io2, server_io2) = tokio::io::duplex(64 * 1024);
    let srv_task2 = tokio::spawn(handle_http_stream(Arc::clone(&rt), server_io2));

    let payload = r#"{"jsonrpc":"2.0","id":77,"method":"ping"}"#;
    let part1 = format!(
        "POST /mcp HTTP/1.1\r\nHost: localhost:17890\r\nAuthorization: Bearer secret-token-xyz\r\nMcp-Session-Id: {sid}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
        payload.len(),
        &payload[..12]
    );
    client_io2.write_all(part1.as_bytes()).await.unwrap();
    client_io2.flush().await.unwrap();
    tokio::task::yield_now().await;
    client_io2
        .write_all(&payload.as_bytes()[12..])
        .await
        .unwrap();
    client_io2.flush().await.unwrap();

    let (status, head, body) = read_raw_http_response(&mut client_io2).await;
    assert_eq!(status, 200);
    assert!(head
        .to_ascii_lowercase()
        .contains(&format!("mcp-session-id: {sid}")));
    let parsed: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(parsed["id"], 77);
    assert_eq!(parsed["result"], json!({}));

    rt.shutdown();
    drop(client_io2);
    tokio::time::timeout(Duration::from_secs(1), srv_task2)
        .await
        .expect("http stream task exited cleanly")
        .unwrap();
}

#[tokio::test]
async fn http_transport_delivers_live_events_over_sse() {
    let ws = TempWorkspace::new("http-sse");
    let rt = make_test_runtime(
        McpConfig {
            api_token: Some("secret-token-xyz".into()),
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );
    let (mut init_client, init_server) = tokio::io::duplex(64 * 1024);
    let init_task = tokio::spawn(handle_http_stream(Arc::clone(&rt), init_server));

    let init_payload = r#"{"jsonrpc":"2.0","id":78,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#;
    let init_req = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:17890\r\nAuthorization: Bearer secret-token-xyz\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
        init_payload.len(),
        init_payload
    );
    init_client.write_all(init_req.as_bytes()).await.unwrap();
    init_client.flush().await.unwrap();
    let (init_st, init_head, _) = read_raw_http_response(&mut init_client).await;
    assert_eq!(init_st, 200);
    let sid = init_head
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            if k.trim().eq_ignore_ascii_case("mcp-session-id") {
                Some(v.trim().to_string())
            } else {
                None
            }
        })
        .expect("initialize Mcp-Session-Id");
    drop(init_client);
    tokio::time::timeout(Duration::from_secs(1), init_task)
        .await
        .expect("init task exited cleanly")
        .unwrap();

    let (client_io, server_io) = tokio::io::duplex(64 * 1024);
    let srv_task = tokio::spawn(handle_http_stream(Arc::clone(&rt), server_io));

    let (read_half, mut write_half) = tokio::io::split(client_io);
    let req = format!(
        "GET /mcp HTTP/1.1\r\nHost: 127.0.0.1:17890\r\nAuthorization: Bearer secret-token-xyz\r\nMcp-Session-Id: {sid}\r\nAccept: text/event-stream\r\n\r\n"
    );
    write_half.write_all(req.as_bytes()).await.unwrap();
    write_half.flush().await.unwrap();
    let mut reader = BufReader::new(read_half);
    let mut line = String::new();
    let mut saw_sse_header = false;
    for _ in 0..20 {
        line.clear();
        let n = tokio::time::timeout(Duration::from_secs(2), reader.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        if n == 0 {
            break;
        }
        if line.to_ascii_lowercase().contains("text/event-stream") {
            saw_sse_header = true;
        }
        if line.starts_with("data: /mcp") {
            break;
        }
    }
    assert!(saw_sse_header, "expected text/event-stream SSE header");

    rt.events.publish(
        "message_received",
        Some("u1".into()),
        json!({ "text": "sse hello" }),
    );

    let mut saw_event = false;
    for _ in 0..10 {
        line.clear();
        let n = tokio::time::timeout(Duration::from_secs(2), reader.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        if n == 0 {
            break;
        }
        if line.contains("sse hello") {
            saw_event = true;
            break;
        }
    }
    assert!(saw_event, "expected live event delivered over SSE");

    rt.shutdown();
    drop(write_half);
    drop(reader);
    tokio::time::timeout(Duration::from_secs(1), srv_task)
        .await
        .expect("sse stream task exited cleanly")
        .unwrap();
}

#[test]
fn config_rejects_empty_cli_flags() {
    assert!(McpConfig::from_cli_and_env(&["z".into(), "--mcp-allow-threads=".into()]).is_err());
    assert!(
        McpConfig::from_cli_and_env(&["z".into(), "--mcp-allow-threads".into(), "".into()])
            .is_err()
    );
    assert!(McpConfig::from_cli_and_env(&["z".into(), "--mcp-upload-dir=".into()]).is_err());
    assert!(McpConfig::from_cli_and_env(&["z".into(), "--thread=".into()]).is_err());
}

#[test]
fn config_normalizes_bound_group_ids() {
    let cfg = McpConfig {
        bound_thread: Some("group_12345".into()),
        ..McpConfig::default()
    };
    assert!(cfg
        .check_thread_bound("zalo_get_messages", Some("g12345"))
        .is_ok());
    assert!(cfg
        .check_thread_bound("zalo_get_messages", Some("12345"))
        .is_ok());
    assert!(cfg
        .check_thread_bound("zalo_get_messages", Some("99999"))
        .is_err());
}

#[test]
fn config_check_thread_bound_typed_enforces_group_vs_direct() {
    let group_cfg = McpConfig {
        bound_thread: Some("group_12345".into()),
        ..McpConfig::default()
    };
    assert!(group_cfg
        .check_thread_bound_typed("zalo_send_message", Some("12345"), false)
        .is_err());
    assert!(group_cfg
        .check_thread_bound_typed("zalo_send_message", Some("12345"), true)
        .is_ok());
    assert!(group_cfg
        .check_thread_bound_typed("zalo_send_message", Some("g12345"), true)
        .is_ok());

    let direct_cfg = McpConfig {
        bound_thread: Some("12345".into()),
        ..McpConfig::default()
    };
    assert!(direct_cfg
        .check_thread_bound_typed("zalo_send_message", Some("12345"), false)
        .is_ok());
    assert!(direct_cfg
        .check_thread_bound_typed("zalo_send_message", Some("12345"), true)
        .is_err());
    assert!(direct_cfg
        .check_thread_bound_typed("zalo_send_message", Some("g12345"), false)
        .is_err());
}

#[test]
fn concurrent_download_file_allocation_never_overwrites() {
    let ws = TempWorkspace::new("concurrent_dl");
    let cfg = Arc::new(McpConfig {
        download_dir: ws.dir.join("dl"),
        ..McpConfig::default()
    });
    let barrier = Arc::new(Barrier::new(8));
    let mut handles = Vec::new();
    for i in 0..8 {
        let c = Arc::clone(&cfg);
        let b = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            b.wait();
            c.write_unique_download_bytes("report.txt", format!("payload-{i}").as_bytes())
                .expect("unique write")
        }));
    }
    let mut paths = HashSet::new();
    for h in handles {
        let p = h.join().unwrap();
        assert!(paths.insert(p));
    }
    assert_eq!(paths.len(), 8);
}

#[tokio::test]
async fn runtime_replace_session_advances_generation_and_resets_poll_state() {
    let ws = TempWorkspace::new("replace-sess");
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );
    let gen0 = rt.current_session_gen();
    {
        let mut ps = rt.poll_state.lock().await;
        ps.1.last_action_id = "99999".into();
        ps.1.last_action_id_other = "88888".into();
    }

    let next_sess = Session::new(false, false, false).unwrap();
    rt.replace_session(next_sess).await;

    let gen1 = rt.current_session_gen();
    assert_eq!(gen1, gen0 + 1);
    let ps = rt.poll_state.lock().await;
    assert_eq!(ps.0, gen1);
    assert_ne!(ps.1.last_action_id, "99999");
    assert_ne!(ps.1.last_action_id_other, "88888");
    assert_eq!(ps.1.last_action_id, PollState::default().last_action_id);
    rt.shutdown();
}

fn seed_mixed_threads(db_path: &str) {
    let mut st = MessageStore::open(db_path).unwrap();
    st.upsert_message(&StoredMessage {
        msg_id: "m1".into(),
        thread_id: "t1".into(),
        sender_id: "t1".into(),
        sender_name: "One".into(),
        text: "alpha target".into(),
        msg_type: "chat.photo".into(),
        ts: 100,
        is_outgoing: false,
        raw_json: json!({ "photo_original_url": "https://cdn.example.invalid/pic.jpg" })
            .to_string(),
    })
    .unwrap();
    st.upsert_message(&StoredMessage {
        msg_id: "m2".into(),
        thread_id: "t2".into(),
        sender_id: "t2".into(),
        sender_name: "Two".into(),
        text: "alpha secret".into(),
        msg_type: "chat.voice".into(),
        ts: 200,
        is_outgoing: false,
        raw_json:
            json!({ "link_url": "https://cdn.example.invalid/v.aac", "link_src": "Thoại Zalo" })
                .to_string(),
    })
    .unwrap();
}

#[test]
fn store_search_filtered_scoped_respects_limit_and_scope() {
    let ws = TempWorkspace::new("store-search");
    let db = ws.db_path();
    seed_mixed_threads(&db);
    let st = MessageStore::open(&db).unwrap();
    let hits = st
        .search_messages_filtered_scoped(
            &SearchFilter {
                query: "alpha".into(),
                limit: 1,
                ..Default::default()
            },
            |tid| tid == "t1",
        )
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].message.thread_id, "t1");
}

#[test]
fn store_list_attachments_scoped_filters_voice_and_scope() {
    let ws = TempWorkspace::new("store-att");
    let db = ws.db_path();
    seed_mixed_threads(&db);
    let st = MessageStore::open(&db).unwrap();

    let atts = st
        .list_attachments_scoped(None, None, 1, 0, |tid| tid == "t1")
        .unwrap();
    assert_eq!(atts.len(), 1);
    assert_eq!(
        atts[0].attachment.url,
        "https://cdn.example.invalid/pic.jpg"
    );

    let voice_atts = st
        .list_attachments_scoped(Some("t2"), Some("voice"), 1, 0, |_| true)
        .unwrap();
    assert_eq!(voice_atts.len(), 1);
    assert_eq!(voice_atts[0].attachment.kind, "voice");
    assert_eq!(
        voice_atts[0].attachment.url,
        "https://cdn.example.invalid/v.aac"
    );
}

#[test]
fn store_delete_message_exact_requires_matching_thread() {
    let ws = TempWorkspace::new("store-del");
    let db = ws.db_path();
    seed_mixed_threads(&db);
    let mut st = MessageStore::open(&db).unwrap();

    assert_eq!(st.delete_message_exact("t1", "m2").unwrap(), 0);
    assert_eq!(st.delete_message_exact("t1", "m1").unwrap(), 1);
    assert_eq!(
        st.messages_for_window("t2", None, None, 10).unwrap().len(),
        1
    );
}

#[test]
fn store_explain_query_plans_use_ts_indexes_without_temp_btree() {
    let ws = TempWorkspace::new("store-idx");
    let db = ws.db_path();
    let st = MessageStore::open(&db).unwrap();

    for with_cursor in [false, true] {
        let plan = st.explain_global_history_plan(with_cursor).unwrap();
        let joined = plan.join(" | ").to_ascii_uppercase();
        assert!(
            joined.contains("IDX_MESSAGES_TS"),
            "expected IDX_MESSAGES_TS in global history plan (with_cursor={with_cursor}): {joined}"
        );
        assert!(
            !joined.contains("TEMP B-TREE"),
            "unexpected TEMP B-TREE sort in global history plan (with_cursor={with_cursor}): {joined}"
        );
    }

    for cursor in [None, Some((1_700_000_002_000_i64, 42_i64))] {
        let global_search = SearchFilter {
            query: "báo cáo".into(),
            ..Default::default()
        };
        let g_plan = st
            .explain_search_messages_plan(&global_search, cursor)
            .unwrap()
            .join(" | ")
            .to_ascii_uppercase();
        assert!(
            g_plan.contains("IDX_MESSAGES_TS"),
            "expected IDX_MESSAGES_TS in global search plan (cursor={cursor:?}): {g_plan}"
        );
        assert!(
            !g_plan.contains("TEMP B-TREE"),
            "unexpected TEMP B-TREE in global search plan (cursor={cursor:?}): {g_plan}"
        );

        let thread_search = SearchFilter {
            query: "báo cáo".into(),
            thread_id: Some("u1".into()),
            ..Default::default()
        };
        let t_plan = st
            .explain_search_messages_plan(&thread_search, cursor)
            .unwrap()
            .join(" | ")
            .to_ascii_uppercase();
        assert!(
            t_plan.contains("IDX_THREAD_TS"),
            "expected IDX_THREAD_TS in thread search plan (cursor={cursor:?}): {t_plan}"
        );
        assert!(
            !t_plan.contains("TEMP B-TREE"),
            "unexpected TEMP B-TREE in thread search plan (cursor={cursor:?}): {t_plan}"
        );

        let g_att = st
            .explain_list_attachments_plan(None, cursor)
            .unwrap()
            .join(" | ")
            .to_ascii_uppercase();
        assert!(
            g_att.contains("IDX_MESSAGES_TS"),
            "expected IDX_MESSAGES_TS in global attachments plan (cursor={cursor:?}): {g_att}"
        );
        assert!(
            !g_att.contains("TEMP B-TREE"),
            "unexpected TEMP B-TREE in global attachments plan (cursor={cursor:?}): {g_att}"
        );

        let t_att = st
            .explain_list_attachments_plan(Some("u1"), cursor)
            .unwrap()
            .join(" | ")
            .to_ascii_uppercase();
        assert!(
            t_att.contains("IDX_THREAD_TS"),
            "expected IDX_THREAD_TS in thread attachments plan (cursor={cursor:?}): {t_att}"
        );
        assert!(
            !t_att.contains("TEMP B-TREE"),
            "unexpected TEMP B-TREE in thread attachments plan (cursor={cursor:?}): {t_att}"
        );
    }
}

#[test]
fn store_persist_threads_preserving_local_keeps_existing_vanish_timer() {
    let ws = TempWorkspace::new("store-vanish");
    let db = ws.db_path();
    let mut st = MessageStore::open(&db).unwrap();
    st.upsert_thread_vanish("u1", 3600, 1_700_000_000).unwrap();

    let incoming = vec![Thread {
        id: "u1".into(),
        name: "An".into(),
        preview: "hi".into(),
        vanish: None,
        ..Default::default()
    }];
    store::persist_threads_returning_new_preserving_local(&mut st, &incoming).unwrap();

    assert_eq!(st.load_thread_vanish("u1"), Some((3600, 1_700_000_000)));
}

#[tokio::test]
async fn zalo_delete_message_resolves_group_alias_to_bare_id_and_deletes_row() {
    let ws = TempWorkspace::new("del-grp-alias");
    let db = ws.db_path();
    {
        let mut st = MessageStore::open(&db).unwrap();
        st.upsert_thread(&StoredThread {
            thread_id: "778899".into(),
            name: "Group 778899".into(),
            is_group: true,
            last_ts: 5000,
            ..Default::default()
        })
        .unwrap();
        st.upsert_message(&StoredMessage {
            msg_id: "m_grp".into(),
            thread_id: "778899".into(),
            sender_id: "1".into(),
            sender_name: "An".into(),
            text: "msg".into(),
            msg_type: "chat.text".into(),
            ts: 5000,
            is_outgoing: false,
            raw_json: "{}".into(),
        })
        .unwrap();
    }

    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        db.clone(),
    );

    let res = execute_tool(
        &rt,
        "zalo_delete_message",
        &json!({
            "thread_id": "group_778899",
            "msg_id": "m_grp",
            "local_only": true
        }),
    )
    .await;
    assert!(!res.is_error, "err={}", res.json_payload);
    assert_eq!(res.json_payload["local_deleted"], 1);

    let st = MessageStore::open(&db).unwrap();
    assert!(st.get_message_by_id("m_grp").unwrap().is_none());
    rt.shutdown();
}

#[tokio::test]
async fn zalo_delete_message_local_only_missing_row_returns_error() {
    let ws = TempWorkspace::new("del-missing");
    let db = ws.db_path();
    {
        let mut st = MessageStore::open(&db).unwrap();
        st.upsert_thread(&StoredThread {
            thread_id: "u1".into(),
            name: "An".into(),
            is_group: false,
            last_ts: 1000,
            ..Default::default()
        })
        .unwrap();
    }

    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        db,
    );

    let res = execute_tool(
        &rt,
        "zalo_delete_message",
        &json!({
            "thread_id": "u1",
            "msg_id": "does_not_exist",
            "local_only": true
        }),
    )
    .await;
    assert!(res.is_error);
    rt.shutdown();
}

#[test]
fn scheduler_scoped_claim_cancel_and_owner_recovery_isolate_threads() {
    let ws = TempWorkspace::new("sched_scoped");
    let db = ws.db_path();
    let s1 = scheduler::schedule_message(&db, "u1", "U1", false, "hi 1", 100, 10).unwrap();
    let s2 = scheduler::schedule_message(&db, "u2", "U2", false, "hi 2", 100, 10).unwrap();

    let cancel_bad =
        scheduler::cancel_scheduled_message_scoped(&db, s2.id, |tid| tid == "u1").unwrap();
    assert_eq!(
        cancel_bad,
        scheduler::CancelScheduledOutcome::Disallowed("u2".into())
    );

    let claimed =
        scheduler::claim_next_due_scheduled_message_scoped(&db, 200, "mcp-test", |tid| tid == "u2")
            .unwrap()
            .unwrap();
    assert_eq!(claimed.id, s2.id);

    assert_eq!(
        scheduler::cancel_scheduled_message_scoped(&db, s2.id, |_| true).unwrap(),
        scheduler::CancelScheduledOutcome::AlreadyInFlightOrSent
    );
    assert_eq!(
        scheduler::cancel_scheduled_message_scoped(&db, s1.id, |tid| tid == "u1").unwrap(),
        scheduler::CancelScheduledOutcome::Cancelled("u1".into())
    );

    let recovered =
        scheduler::recover_stale_sending_messages_for_owner(&db, "mcp-test", 200, |tid| {
            tid == "u2"
        })
        .unwrap();
    assert_eq!(recovered, 1);
}

#[test]
fn scheduler_concurrent_legacy_init_upgrades_without_duplicate_column_error() {
    let ws = TempWorkspace::new("sched-legacy");
    let db = ws.db_path();
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE scheduled_messages (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                thread_id TEXT NOT NULL,
                thread_name TEXT NOT NULL DEFAULT '',
                is_group INTEGER NOT NULL DEFAULT 0,
                text TEXT NOT NULL,
                deliver_at INTEGER NOT NULL,
                created_at INTEGER NOT NULL,
                status TEXT NOT NULL DEFAULT 'pending',
                error_msg TEXT NOT NULL DEFAULT ''
            );",
        )
        .unwrap();
    }

    let barrier = Arc::new(Barrier::new(6));
    let mut handles = Vec::new();
    for i in 0..6 {
        let db_cl = db.clone();
        let b = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            b.wait();
            let conn = Connection::open(&db_cl).unwrap();
            conn.busy_timeout(Duration::from_millis(5000)).unwrap();
            scheduler::init_scheduler_schema(&conn).expect("upgrade legacy schema safely");
            scheduler::schedule_message(&db_cl, "u1", "U1", false, &format!("msg {i}"), 100, 10)
                .expect("schedule after upgrade");
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
}

#[test]
fn scheduler_gui_recovery_preserves_fresh_mcp_claims() {
    let ws = TempWorkspace::new("sched-gui-rec");
    let db = ws.db_path();
    let mcp_item =
        scheduler::schedule_message(&db, "u1", "U1", false, "from mcp", 100, 10).unwrap();
    let gui_item =
        scheduler::schedule_message(&db, "u2", "U2", false, "from gui", 100, 10).unwrap();

    let now_ts = zalo_rust::login::unix_now();
    scheduler::claim_next_due_scheduled_message_scoped(&db, now_ts, "mcp-999", |tid| tid == "u1")
        .unwrap()
        .unwrap();
    scheduler::claim_next_due_scheduled_message_scoped(&db, now_ts, "gui", |tid| tid == "u2")
        .unwrap()
        .unwrap();

    let recovered = scheduler::recover_stale_sending_messages(&db).unwrap();
    assert_eq!(recovered, 1);

    let conn = Connection::open(&db).unwrap();
    let mcp_status: String = conn
        .query_row(
            "SELECT status FROM scheduled_messages WHERE id = ?1",
            [mcp_item.id],
            |r| r.get(0),
        )
        .unwrap();
    let gui_status: String = conn
        .query_row(
            "SELECT status FROM scheduled_messages WHERE id = ?1",
            [gui_item.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(mcp_status, "sending");
    assert_eq!(gui_status, "failed");
}

#[tokio::test]
async fn zalo_manage_scheduled_cancel_publishes_thread_id_and_hides_disallowed_existence() {
    let ws = TempWorkspace::new("sched-cancel-priv");
    let db = ws.db_path();
    let allow_item =
        scheduler::schedule_message(&db, "u1", "U1", false, "allowed", 2_000_000_000, 10).unwrap();
    let secret_item = scheduler::schedule_message(
        &db,
        "u_secret",
        "Secret",
        false,
        "secret",
        2_000_000_000,
        10,
    )
    .unwrap();

    let mut allowed = HashSet::new();
    allowed.insert("u1".into());
    let rt = make_test_runtime(
        McpConfig {
            allowed_threads: Some(allowed),
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        db,
    );

    let cancel_ok = execute_tool(
        &rt,
        "zalo_manage_scheduled",
        &json!({ "action": "cancel", "id": allow_item.id }),
    )
    .await;
    assert!(!cancel_ok.is_error);
    assert_eq!(cancel_ok.json_payload["cancelled"], true);

    let (evs, _) = rt.events.events_since_scoped(
        0,
        Some(&["scheduled_updated".to_string()]),
        Some("u1"),
        10,
        |_| true,
    );
    assert_eq!(evs.len(), 1);
    assert_eq!(evs[0].thread_id.as_deref(), Some("u1"));

    let cancel_disallowed = execute_tool(
        &rt,
        "zalo_manage_scheduled",
        &json!({ "action": "cancel", "id": secret_item.id }),
    )
    .await;
    let cancel_missing = execute_tool(
        &rt,
        "zalo_manage_scheduled",
        &json!({ "action": "cancel", "id": 999_999 }),
    )
    .await;

    assert!(!cancel_disallowed.is_error);
    assert!(!cancel_missing.is_error);
    assert_eq!(cancel_disallowed.json_payload["cancelled"], json!(false));
    assert_eq!(cancel_disallowed.json_payload["id"], json!(secret_item.id));
    assert_eq!(cancel_missing.json_payload["id"], json!(999_999));
    let mut disallowed_norm = cancel_disallowed.json_payload.clone();
    let mut missing_norm = cancel_missing.json_payload.clone();
    disallowed_norm["id"] = json!(0);
    missing_norm["id"] = json!(0);
    assert_eq!(
        disallowed_norm, missing_norm,
        "disallowed scheduled cancel response must be identical to missing item"
    );
    let dump = cancel_disallowed.json_payload.to_string();
    assert!(!dump.contains("u_secret"));

    rt.shutdown();
}

#[test]
fn scheduler_delivered_pending_delete_not_reclaimed_and_cleans_up() {
    let ws = TempWorkspace::new("sched-unrec");
    let db = ws.db_path();
    let item = scheduler::schedule_message(&db, "u1", "U1", false, "msg", 100, 10).unwrap();

    scheduler::claim_next_due_scheduled_message_scoped(&db, 200, "mcp-1", |_| true)
        .unwrap()
        .unwrap();
    scheduler::mark_scheduled_delivered_unreconciled(&db, item.id, "disk full").unwrap();

    assert_eq!(scheduler::recover_stale_sending_messages(&db).unwrap(), 0);
    assert!(
        scheduler::claim_next_due_scheduled_message_scoped(&db, 300, "mcp-1", |_| true)
            .unwrap()
            .is_none()
    );
    assert_eq!(scheduler::cleanup_delivered_pending_delete(&db).unwrap(), 1);
    assert_eq!(scheduler::cleanup_delivered_pending_delete(&db).unwrap(), 0);
}

#[tokio::test]
async fn stdio_channels_eof_drain_reports_unknown_for_started_mutating_tool() {
    let ws = TempWorkspace::new("stdio-mut");
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );

    let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
    let started_tx = Arc::new(std::sync::Mutex::new(Some(started_tx)));
    rt.set_download_hook(Some(Arc::new(move |_url| {
        let tx = Arc::clone(&started_tx);
        Box::pin(async move {
            if let Some(ch) = tx.lock().unwrap().take() {
                let _ = ch.send(());
            }
            std::future::pending::<Result<Vec<u8>, String>>().await
        })
    })));

    let (in_tx, in_rx) = tokio::sync::mpsc::channel::<String>(16);
    let (out_tx, out_rx) = std::sync::mpsc::channel::<String>();
    let rt_run = Arc::clone(&rt);
    let runner = tokio::spawn(async move {
        run_mcp_stdio_with_channels(rt_run, in_rx, out_tx, Duration::from_millis(200)).await
    });

    let req = json!({
        "jsonrpc": "2.0",
        "id": 70,
        "method": "tools/call",
        "params": {
            "name": "zalo_download_file",
            "arguments": { "url": "https://cdn.example.invalid/slow.bin" }
        }
    })
    .to_string();
    in_tx.send(req).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), started_rx)
        .await
        .expect("mutating download reached hook")
        .unwrap();
    drop(in_tx);

    tokio::time::timeout(Duration::from_secs(10), runner)
        .await
        .expect("stdio runner finished")
        .unwrap()
        .unwrap();
    let line = out_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let resp: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(resp["id"], 70);
    assert_eq!(resp["error"]["code"], -32000);
    assert!(resp["error"]["message"]
        .as_str()
        .unwrap()
        .contains("Request outcome unknown"));

    rt.set_download_hook(None);
    rt.shutdown();
}

#[tokio::test]
async fn stdio_channels_eof_drain_preserves_completed_batch_member_and_cancels_wait() {
    let ws = TempWorkspace::new("stdio-batch");
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );

    let (in_tx, in_rx) = tokio::sync::mpsc::channel::<String>(16);
    let (out_tx, out_rx) = std::sync::mpsc::channel::<String>();
    let rt_run = Arc::clone(&rt);
    let runner = tokio::spawn(async move {
        run_mcp_stdio_with_channels(rt_run, in_rx, out_tx, Duration::from_millis(200)).await
    });

    in_tx
        .send(json!({ "jsonrpc": "2.0", "id": 0, "method": "ping" }).to_string())
        .await
        .unwrap();
    let ping_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while out_rx.try_recv().is_err() {
        assert!(
            tokio::time::Instant::now() < ping_deadline,
            "timed out waiting for stdio warmup ping reply"
        );
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let baseline_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while rt.events.subscriber_count() == 0 {
        assert!(
            tokio::time::Instant::now() < baseline_deadline,
            "timed out waiting for stdio loop baseline subscriber"
        );
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let baseline_subs = rt.events.subscriber_count();

    let batch_req = json!([
        {
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "zalo_status", "arguments": {} }
        },
        {
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "zalo_wait_for_events",
                "arguments": { "since_cursor": 999, "timeout_ms": 30_000 }
            }
        }
    ])
    .to_string();
    in_tx.send(batch_req).await.unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while rt.events.subscriber_count() <= baseline_subs {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for zalo_wait_for_events to register SSE subscriber"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    drop(in_tx);

    tokio::time::timeout(Duration::from_secs(10), runner)
        .await
        .expect("stdio runner finished")
        .unwrap()
        .unwrap();
    let line = out_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let arr: Vec<Value> = serde_json::from_str(&line).unwrap();
    assert_eq!(arr.len(), 2);
    assert_eq!(arr[0]["id"], 1);
    assert!(
        arr[0].get("result").is_some(),
        "completed batch member must be preserved"
    );
    assert_eq!(arr[1]["id"], 2);
    assert_eq!(arr[1]["error"]["code"], -32000);
    assert!(arr[1]["error"]["message"]
        .as_str()
        .unwrap()
        .contains("Request cancelled"));
    rt.shutdown();
}

#[tokio::test]
async fn stdio_channels_rejects_nested_array_batch_element_with_invalid_request() {
    let ws = TempWorkspace::new("stdio-nested");
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );

    let (in_tx, in_rx) = tokio::sync::mpsc::channel::<String>(16);
    let (out_tx, out_rx) = std::sync::mpsc::channel::<String>();
    let rt_run = Arc::clone(&rt);
    let runner = tokio::spawn(async move {
        run_mcp_stdio_with_channels(rt_run, in_rx, out_tx, Duration::from_secs(5)).await
    });

    let batch_req = json!([
        {
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": { "name": "zalo_status", "arguments": {} }
        },
        [{ "jsonrpc": "2.0", "id": 11, "method": "ping" }]
    ])
    .to_string();
    in_tx.send(batch_req).await.unwrap();
    drop(in_tx);

    tokio::time::timeout(Duration::from_secs(10), runner)
        .await
        .expect("stdio runner finished")
        .unwrap()
        .unwrap();
    let line = out_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let arr: Vec<Value> = serde_json::from_str(&line).unwrap();
    assert_eq!(arr.len(), 2);
    assert_eq!(arr[0]["id"], 10);
    assert!(arr[0].get("result").is_some());
    assert_eq!(arr[1]["error"]["code"], -32600);
    rt.shutdown();
}

#[test]
fn resolve_thread_id_typed_returns_type_mismatch_when_opposite_kind_exists() {
    let mut st = MessageStore::open(":memory:").expect("open in-memory store");
    st.upsert_thread(&StoredThread {
        thread_id: "12345".into(),
        name: "Direct User".into(),
        is_group: false,
        last_ts: 1_000,
        ..Default::default()
    })
    .unwrap();
    st.upsert_thread(&StoredThread {
        thread_id: "99887".into(),
        name: "Bare Group".into(),
        is_group: true,
        last_ts: 2_000,
        ..Default::default()
    })
    .unwrap();

    assert_eq!(
        st.resolve_thread_id_typed("12345", Some(true)).unwrap(),
        ThreadKeyResolution::TypeMismatch {
            existing_key: "12345".into(),
            existing_is_group: false,
        }
    );
    assert_eq!(
        st.resolve_thread_id_typed("group_12345", Some(true))
            .unwrap(),
        ThreadKeyResolution::TypeMismatch {
            existing_key: "12345".into(),
            existing_is_group: false,
        }
    );
    assert_eq!(
        st.resolve_thread_id_typed("99887", Some(false)).unwrap(),
        ThreadKeyResolution::TypeMismatch {
            existing_key: "99887".into(),
            existing_is_group: true,
        }
    );
}

#[test]
fn resolve_thread_id_typed_matches_uppercase_group_prefix_when_stored() {
    let mut st = MessageStore::open(":memory:").expect("open in-memory store");
    st.upsert_thread(&StoredThread {
        thread_id: "G778899".into(),
        name: "Uppercase Prefix Group".into(),
        is_group: true,
        last_ts: 1_000,
        ..Default::default()
    })
    .unwrap();

    assert_eq!(
        st.resolve_thread_id_typed("group_778899", Some(true))
            .unwrap(),
        ThreadKeyResolution::Matched("G778899".into())
    );
}

#[test]
fn get_thread_is_group_returns_none_when_is_group_is_null() {
    let ws = TempWorkspace::new("null-is-group");
    let db = ws.db_path();
    let st = MessageStore::open(&db).expect("init schema");
    let raw_conn = Connection::open(&db).expect("open raw sqlite");
    raw_conn
        .execute(
            "INSERT INTO threads (thread_id, name, is_group, last_ts) VALUES (?1, ?2, NULL, ?3)",
            rusqlite::params!["u_null", "Legacy Null", 1_000i64],
        )
        .unwrap();

    assert_eq!(st.get_thread_is_group("u_null").unwrap(), None);
}

#[test]
fn canonical_storage_thread_id_preserves_bare_group_key_when_present() {
    let mut st = MessageStore::open(":memory:").expect("open in-memory store");
    st.upsert_thread(&StoredThread {
        thread_id: "554433".into(),
        name: "Bare Existing Group".into(),
        is_group: true,
        last_ts: 1_000,
        ..Default::default()
    })
    .unwrap();

    assert_eq!(
        st.canonical_storage_thread_id("group_554433", true)
            .unwrap(),
        "554433"
    );
    assert_eq!(
        st.canonical_storage_thread_id("665544", true).unwrap(),
        "group_665544"
    );
}

#[tokio::test]
async fn zalo_get_messages_allows_bound_bare_group_id_when_stored_as_group() {
    let ws = TempWorkspace::new("bound-bare-grp");
    let db = ws.db_path();
    {
        let mut st = MessageStore::open(&db).unwrap();
        st.upsert_thread(&StoredThread {
            thread_id: "998877".into(),
            name: "Group 998877".into(),
            is_group: true,
            last_ts: 5_000,
            ..Default::default()
        })
        .unwrap();
        st.upsert_message(&StoredMessage {
            msg_id: "m_grp".into(),
            thread_id: "998877".into(),
            sender_id: "u9".into(),
            sender_name: "Linh".into(),
            text: "Tin nhắn nhóm".into(),
            msg_type: "chat.text".into(),
            ts: 5_000,
            is_outgoing: false,
            raw_json: "{}".into(),
        })
        .unwrap();
    }
    let rt = make_test_runtime(
        McpConfig {
            bound_thread: Some("998877".into()),
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        db,
    );

    let res = execute_tool(
        &rt,
        "zalo_get_messages",
        &json!({ "thread_id": "998877", "is_group": true }),
    )
    .await;
    assert!(!res.is_error, "expected success, got: {}", res.json_payload);
    let msgs = res.json_payload["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 1);
    assert_eq!(msgs[0]["msg_id"], "m_grp");

    let mismatch_res = execute_tool(
        &rt,
        "zalo_get_messages",
        &json!({ "thread_id": "998877", "is_group": false }),
    )
    .await;
    assert!(
        mismatch_res.is_error,
        "direct call against bare bound group must fail"
    );
    rt.shutdown();
}

#[tokio::test]
async fn zalo_get_messages_does_not_leak_direct_messages_when_group_id_collides() {
    let ws = TempWorkspace::new("msg-type-mismatch");
    let db = ws.db_path();
    {
        let mut st = MessageStore::open(&db).unwrap();
        st.upsert_thread(&StoredThread {
            thread_id: "112233".into(),
            name: "Direct 112233".into(),
            is_group: false,
            last_ts: 5_000,
            ..Default::default()
        })
        .unwrap();
        st.upsert_message(&StoredMessage {
            msg_id: "m_dir".into(),
            thread_id: "112233".into(),
            sender_id: "112233".into(),
            sender_name: "Nam".into(),
            text: "Direct msg".into(),
            msg_type: "chat.text".into(),
            ts: 5_000,
            is_outgoing: false,
            raw_json: "{}".into(),
        })
        .unwrap();
    }
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        db,
    );

    let res = execute_tool(&rt, "zalo_get_messages", &json!({ "thread_id": "g112233" })).await;
    assert!(!res.is_error, "unexpected error: {}", res.json_payload);
    assert_eq!(res.json_payload["count"], 0);
    assert!(res.json_payload["messages"].as_array().unwrap().is_empty());
    rt.shutdown();
}

#[tokio::test]
async fn zalo_delete_message_rejects_when_opposite_thread_kind_stored() {
    let ws = TempWorkspace::new("del-type-mismatch");
    let db = ws.db_path();
    {
        let mut st = MessageStore::open(&db).unwrap();
        st.upsert_thread(&StoredThread {
            thread_id: "112233".into(),
            name: "Direct 112233".into(),
            is_group: false,
            last_ts: 5_000,
            ..Default::default()
        })
        .unwrap();
        st.upsert_message(&StoredMessage {
            msg_id: "m_dir".into(),
            thread_id: "112233".into(),
            sender_id: "112233".into(),
            sender_name: "Nam".into(),
            text: "Do not delete across type".into(),
            msg_type: "chat.text".into(),
            ts: 5_000,
            is_outgoing: false,
            raw_json: "{}".into(),
        })
        .unwrap();
    }
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        db.clone(),
    );

    let res = execute_tool(
        &rt,
        "zalo_delete_message",
        &json!({ "thread_id": "g112233", "msg_id": "m_dir", "local_only": true }),
    )
    .await;
    assert!(res.is_error, "opposite thread type delete must fail");
    let err_msg = res.json_payload["error"].as_str().unwrap_or("");
    assert!(
        err_msg.contains("Loại hội thoại (is_group) không khớp"),
        "unexpected error: {err_msg}"
    );
    assert!(
        !err_msg.to_lowercase().contains("chưa đăng nhập"),
        "local_only should fail on thread-type mismatch rather than login gate: {err_msg}"
    );

    let st = MessageStore::open(&db).unwrap();
    assert!(
        st.get_message_by_id("m_dir").unwrap().is_some(),
        "message row must remain untouched when thread type mismatches"
    );
    rt.shutdown();
}

#[test]
fn request_is_mutating_respects_handler_defaults_and_option_flags_when_checked() {
    let call = |name: &str, args: Value| {
        request_is_mutating(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": name, "arguments": args }
        }))
    };

    assert!(!call("zalo_accounts", json!({})));
    assert!(!call("zalo_accounts", json!({ "action": "list" })));
    assert!(call("zalo_accounts", json!({ "action": "switch" })));

    assert!(!call("zalo_configure_autoreply", json!({})));
    assert!(!call(
        "zalo_configure_autoreply",
        json!({ "action": "list" })
    ));
    assert!(call("zalo_configure_autoreply", json!({ "action": "add" })));
    assert!(call(
        "zalo_configure_autoreply",
        json!({ "action": "clear" })
    ));

    assert!(!call("zalo_manage_scheduled", json!({ "action": "list" })));
    assert!(call("zalo_manage_scheduled", json!({})));
    assert!(call("zalo_manage_scheduled", json!({ "action": "cancel" })));

    assert!(!call("zalo_privacy", json!({ "thread_id": "u1" })));
    assert!(!call(
        "zalo_privacy",
        json!({ "thread_id": "u1", "action": "status" })
    ));
    assert!(call(
        "zalo_privacy",
        json!({ "thread_id": "u1", "action": "on" })
    ));

    assert!(!call("zalo_get_messages", json!({ "thread_id": "u1" })));
    assert!(call(
        "zalo_get_messages",
        json!({ "thread_id": "u1", "sync_remote": true })
    ));
    assert!(call("zalo_sync_messages", json!({ "thread_id": "u1" })));
    assert!(call(
        "zalo_download_file",
        json!({ "url": "https://media.zalo.me/x.png" })
    ));

    assert!(!call("zalo_call_status", json!({})));
    assert!(!call("zalo_call_list_devices", json!({})));
    assert!(!call(
        "zalo_call_record_audio",
        json!({ "action": "status" })
    ));
    assert!(call("zalo_call_record_audio", json!({ "action": "start" })));
    assert!(!call("zalo_call_capture_frame", json!({})));
    assert!(!call(
        "zalo_call_capture_frame",
        json!({ "save_to_disk": false })
    ));
    assert!(call(
        "zalo_call_capture_frame",
        json!({ "save_to_disk": true })
    ));
}

#[tokio::test]
async fn rest_export_caps_account_export_to_50_threads_and_50_messages_when_unscoped() {
    let ws = TempWorkspace::new("export-cap");
    let db = ws.db_path();
    {
        let mut st = MessageStore::open(&db).unwrap();
        for i in 1..=55i64 {
            let tid = format!("t{i:03}");
            st.upsert_thread(&StoredThread {
                thread_id: tid.clone(),
                name: format!("Thread {i:03}"),
                is_group: false,
                last_ts: 1_700_000_000_000 + i * 1000,
                ..Default::default()
            })
            .unwrap();
            if i < 55 {
                st.upsert_message(&StoredMessage {
                    msg_id: format!("seed_{i:03}"),
                    thread_id: tid.clone(),
                    sender_id: tid,
                    sender_name: "Peer".into(),
                    text: format!("seed {i}"),
                    msg_type: "chat.text".into(),
                    ts: 1_700_000_000_000 + i * 1000,
                    is_outgoing: false,
                    raw_json: "{}".into(),
                })
                .unwrap();
            }
        }
        for j in 1..=55i64 {
            st.upsert_message(&StoredMessage {
                msg_id: format!("m_{j:03}"),
                thread_id: "t055".into(),
                sender_id: "t055".into(),
                sender_name: "Newest".into(),
                text: format!("msg {j}"),
                msg_type: "chat.text".into(),
                ts: 1_700_000_100_000 + j * 1000,
                is_outgoing: false,
                raw_json: "{}".into(),
            })
            .unwrap();
        }
    }
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        db,
    );

    let (status, body) = handle_rest_request_with_runtime(&rt, "GET", "/api/v1/export", "").await;
    assert_eq!(status, 200);
    let threads = body["threads"].as_array().unwrap();
    assert_eq!(threads.len(), 50);
    assert_eq!(threads[0]["id"], "t055");
    assert_eq!(threads[49]["id"], "t006");

    let msgs = threads[0]["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 50);
    assert_eq!(msgs[0]["id"], "m_006");
    assert_eq!(msgs[49]["id"], "m_055");
    rt.shutdown();
}

#[tokio::test]
async fn flush_pending_sent_cleanup_suppresses_event_when_session_generation_stale() {
    let ws = TempWorkspace::new("stale-cleanup");
    let db = ws.db_path();
    let item = scheduler::schedule_message(&db, "u1", "An", false, "hi", 100, 10).unwrap();
    scheduler::claim_next_due_scheduled_message_scoped(&db, 200, "mcp-test", |_| true)
        .unwrap()
        .unwrap();

    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        db.clone(),
    );
    let mut sub = rt.events.subscribe();
    let stale_gen = rt.current_session_gen();
    rt.enqueue_pending_sent_cleanup_for_test(stale_gen, db.clone(), item.id, "u1".into())
        .await;
    rt.replace_session(Session::new(false, false, false).expect("new session"))
        .await;

    rt.flush_pending_sent_cleanup().await;

    assert!(
        sub.try_recv().is_err(),
        "stale session generation cleanup must not publish scheduled_updated"
    );
    assert!(scheduler::list_pending_scheduled(&db, None)
        .unwrap()
        .is_empty());
    rt.shutdown();
}

#[test]
fn resolve_db_for_uin_with_fallback_only_falls_back_when_enabled() {
    if std::env::var_os("CTDOZLITE_TEST_CHILD_DB_PATH").is_some() {
        assert_eq!(
            resolve_db_for_uin_with_fallback("1234", "", false),
            Some("accounts/1234_history.db".into())
        );
        assert!(std::path::Path::new("accounts").is_dir());
        return;
    }

    assert_eq!(resolve_db_for_uin_with_fallback("", "", false), None);
    assert!(resolve_db_for_uin_with_fallback("", "", true).is_some());
    let ws = TempWorkspace::new("uin-db-fallback");
    let exe = std::env::current_exe().expect("test binary path");
    let out = std::process::Command::new(exe)
        .env("CTDOZLITE_TEST_CHILD_DB_PATH", "1")
        .current_dir(&ws.dir)
        .arg("--exact")
        .arg("resolve_db_for_uin_with_fallback_only_falls_back_when_enabled")
        .output()
        .expect("spawn child test process");
    assert!(
        out.status.success(),
        "child db path check failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(ws.dir.join("accounts").is_dir());
    assert_eq!(
        resolve_db_for_uin_with_fallback("1234", "/tmp/explicit.db", false),
        Some("/tmp/explicit.db".into())
    );
    assert_eq!(
        resolve_db_for_uin_with_fallback("", "/tmp/explicit.db", false),
        Some("/tmp/explicit.db".into())
    );
}

#[test]
fn recover_aged_foreign_sending_messages_reclaims_aged_while_protecting_fresh() {
    let ws = TempWorkspace::new("sched-aged-foreign");
    let db = ws.db_path();
    let aged_foreign =
        scheduler::schedule_message(&db, "u1", "U1", false, "aged", 100, 10).unwrap();
    let fresh_foreign =
        scheduler::schedule_message(&db, "u1", "U1", false, "fresh", 100, 10).unwrap();
    let aged_own = scheduler::schedule_message(&db, "u1", "U1", false, "own", 100, 10).unwrap();

    let c1 = scheduler::claim_next_due_scheduled_message_scoped(&db, 200, "foreign-a", |_| true)
        .unwrap()
        .unwrap();
    assert_eq!(c1.id, aged_foreign.id);
    let c2 = scheduler::claim_next_due_scheduled_message_scoped(&db, 950, "foreign-b", |_| true)
        .unwrap()
        .unwrap();
    assert_eq!(c2.id, fresh_foreign.id);
    let c3 = scheduler::claim_next_due_scheduled_message_scoped(&db, 200, "self-worker", |_| true)
        .unwrap()
        .unwrap();
    assert_eq!(c3.id, aged_own.id);

    let recovered =
        scheduler::recover_aged_foreign_sending_messages(&db, "self-worker", 700).unwrap();
    assert_eq!(recovered, 1);

    let conn = Connection::open(&db).unwrap();
    let status_of = |id: i64| -> String {
        conn.query_row(
            "SELECT status FROM scheduled_messages WHERE id = ?1",
            rusqlite::params![id],
            |r| r.get(0),
        )
        .unwrap()
    };
    assert_eq!(status_of(aged_foreign.id), "failed");
    assert_eq!(status_of(fresh_foreign.id), "sending");
    assert_eq!(status_of(aged_own.id), "sending");
}

#[test]
fn canonical_storage_thread_id_rejects_direct_when_legacy_bare_group_owns_key() {
    let ws = TempWorkspace::new("canonical-legacy-bare-group");
    let db = ws.db_path();
    let mut st = MessageStore::open(&db).unwrap();
    st.upsert_thread(&StoredThread {
        thread_id: "420".into(),
        name: "Legacy Group".into(),
        is_group: true,
        last_ts: 1000,
        ..Default::default()
    })
    .unwrap();

    assert_eq!(st.canonical_storage_thread_id("420", true).unwrap(), "420");
    let err = st
        .canonical_storage_thread_id("420", false)
        .expect_err("direct write must not overwrite legacy bare group key");
    assert!(!err.to_string().is_empty());
}

#[test]
fn get_thread_is_group_does_not_borrow_direct_type_for_explicit_group_alias() {
    let ws = TempWorkspace::new("thread-is-group-explicit-alias");
    let db = ws.db_path();
    {
        let mut st = MessageStore::open(&db).unwrap();
        st.upsert_thread(&StoredThread {
            thread_id: "420".into(),
            name: "Direct 420".into(),
            is_group: false,
            last_ts: 1000,
            ..Default::default()
        })
        .unwrap();
        st.upsert_thread(&StoredThread {
            thread_id: "group_420".into(),
            name: "Group 420".into(),
            is_group: true,
            last_ts: 2000,
            ..Default::default()
        })
        .unwrap();
    }
    let conn = Connection::open(&db).unwrap();
    conn.execute(
        "UPDATE threads SET is_group = NULL WHERE thread_id = 'group_420'",
        [],
    )
    .unwrap();
    drop(conn);

    let st = MessageStore::open(&db).unwrap();
    assert_eq!(st.get_thread_is_group("420").unwrap(), Some(false));
    assert_eq!(st.get_thread_is_group("group_420").unwrap(), None);
}

#[test]
fn rich_link_persists_as_chat_recommended_and_parses_chat_link_alias() {
    use zalo_rust::chat::ChatMessage;
    use zalo_rust::message_model::MessageKind;

    assert_eq!(MessageKind::from_wire_name("chat.link"), MessageKind::Link);
    assert_eq!(
        MessageKind::from_wire_name("chat.recommended"),
        MessageKind::Link
    );

    let link_msg = ChatMessage {
        id: "m_rich_link".into(),
        sender: "An".into(),
        text: "https://example.com".into(),
        time: "10:00".into(),
        is_outgoing: false,
        ts: 1_700_000_000_000,
        link_url: Some("https://example.com".into()),
        link_title: Some("Example Domain".into()),
        ..ChatMessage::default()
    };
    let stored = StoredMessage::from(&link_msg);
    assert_eq!(stored.msg_type, "chat.recommended");

    let ws = TempWorkspace::new("rich-link-roundtrip");
    let mut st = MessageStore::open(&ws.db_path()).unwrap();
    let thread = Thread {
        id: "u_link".into(),
        name: "An".into(),
        is_group: false,
        messages: vec![link_msg],
        ..Thread::default()
    };
    store::persist_threads(&mut st, &[thread]).unwrap();

    let rows = st.messages_for_normalized("u_link", 10).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].msg_type, "chat.recommended");

    let mut hydrated = vec![Thread {
        id: "u_link".into(),
        name: "An".into(),
        is_group: false,
        ..Thread::default()
    }];
    st.hydrate_threads_normalized(&mut hydrated, 10).unwrap();
    assert_eq!(hydrated[0].messages.len(), 1);
    assert_eq!(hydrated[0].messages[0].kind, MessageKind::Link);
    assert_eq!(
        hydrated[0].messages[0].link_url.as_deref(),
        Some("https://example.com")
    );
}

#[tokio::test]
async fn bare_bound_thread_latches_direct_and_rejects_ambiguous_store() {
    let ws_dir = TempWorkspace::new("bound-latch-direct");
    let db_dir = ws_dir.db_path();
    {
        let mut st = MessageStore::open(&db_dir).unwrap();
        st.upsert_thread(&StoredThread {
            thread_id: "420".into(),
            name: "Direct 420".into(),
            is_group: false,
            last_ts: 1000,
            ..Default::default()
        })
        .unwrap();
        st.upsert_message(&StoredMessage {
            msg_id: "m_dir_420".into(),
            thread_id: "420".into(),
            sender_id: "420".into(),
            sender_name: "Direct 420".into(),
            text: "hi direct".into(),
            msg_type: "chat.text".into(),
            ts: 1000,
            is_outgoing: false,
            raw_json: "{}".into(),
        })
        .unwrap();
    }
    let rt_dir = make_test_runtime(
        McpConfig {
            bound_thread: Some("420".into()),
            download_dir: ws_dir.dir.join("dl"),
            ..McpConfig::default()
        },
        db_dir.clone(),
    );
    assert_eq!(
        rt_dir.resolve_bound_thread_is_group().await.unwrap(),
        Some(false)
    );
    {
        let mut st = MessageStore::open(&db_dir).unwrap();
        st.upsert_thread(&StoredThread {
            thread_id: "group_420".into(),
            name: "Later Group 420".into(),
            is_group: true,
            last_ts: 2000,
            ..Default::default()
        })
        .unwrap();
    }
    assert_eq!(
        rt_dir.resolve_bound_thread_is_group().await.unwrap(),
        Some(false)
    );
    let mismatch = execute_tool(
        &rt_dir,
        "zalo_send_message",
        &json!({ "to_id": "420", "is_group": true, "text": "wrong type" }),
    )
    .await;
    assert!(mismatch.is_error);
    assert!(mismatch.json_payload["error"]
        .as_str()
        .unwrap_or("")
        .contains("wrong_thread"));
    rt_dir.shutdown();

    let ws_ambig = TempWorkspace::new("bound-latch-ambig");
    let db_ambig = ws_ambig.db_path();
    {
        let mut st = MessageStore::open(&db_ambig).unwrap();
        st.upsert_thread(&StoredThread {
            thread_id: "420".into(),
            name: "Direct 420".into(),
            is_group: false,
            last_ts: 1000,
            ..Default::default()
        })
        .unwrap();
        st.upsert_thread(&StoredThread {
            thread_id: "group_420".into(),
            name: "Group 420".into(),
            is_group: true,
            last_ts: 2000,
            ..Default::default()
        })
        .unwrap();
    }
    let rt_ambig = make_test_runtime(
        McpConfig {
            bound_thread: Some("420".into()),
            download_dir: ws_ambig.dir.join("dl"),
            ..McpConfig::default()
        },
        db_ambig,
    );
    let err = rt_ambig
        .resolve_bound_thread_is_group()
        .await
        .expect_err("ambiguous bare bound_thread must be rejected");
    assert!(err.contains("group_420"));
    let send_ambig = execute_tool(
        &rt_ambig,
        "zalo_send_message",
        &json!({ "to_id": "420", "text": "ambiguous" }),
    )
    .await;
    assert!(send_ambig.is_error);
    assert!(send_ambig.json_payload["error"]
        .as_str()
        .unwrap_or("")
        .contains("group_420"));
    rt_ambig.shutdown();
}

#[tokio::test]
async fn zalo_get_messages_infers_unambiguous_stored_group_and_rejects_ambiguous() {
    let ws_grp = TempWorkspace::new("get-msgs-infer-group");
    let db_grp = ws_grp.db_path();
    {
        let mut st = MessageStore::open(&db_grp).unwrap();
        st.upsert_thread(&StoredThread {
            thread_id: "group_777".into(),
            name: "Group 777".into(),
            is_group: true,
            last_ts: 1500,
            ..Default::default()
        })
        .unwrap();
        st.upsert_message(&StoredMessage {
            msg_id: "m_grp_777".into(),
            thread_id: "group_777".into(),
            sender_id: "u9".into(),
            sender_name: "Lan".into(),
            text: "group hello".into(),
            msg_type: "chat.text".into(),
            ts: 1500,
            is_outgoing: false,
            raw_json: "{}".into(),
        })
        .unwrap();
    }
    let rt_grp = make_test_runtime(
        McpConfig {
            download_dir: ws_grp.dir.join("dl"),
            ..McpConfig::default()
        },
        db_grp,
    );
    let grp_res = execute_tool(&rt_grp, "zalo_get_messages", &json!({ "thread_id": "777" })).await;
    assert!(
        !grp_res.is_error,
        "unexpected err: {}",
        grp_res.json_payload
    );
    assert_eq!(grp_res.json_payload["messages"][0]["msg_id"], "m_grp_777");
    rt_grp.shutdown();

    let ws_ambig = TempWorkspace::new("get-msgs-infer-ambig");
    let db_ambig = ws_ambig.db_path();
    {
        let mut st = MessageStore::open(&db_ambig).unwrap();
        st.upsert_thread(&StoredThread {
            thread_id: "777".into(),
            name: "Direct 777".into(),
            is_group: false,
            last_ts: 1000,
            ..Default::default()
        })
        .unwrap();
        st.upsert_message(&StoredMessage {
            msg_id: "m_dir_777".into(),
            thread_id: "777".into(),
            sender_id: "777".into(),
            sender_name: "Direct 777".into(),
            text: "direct hello".into(),
            msg_type: "chat.text".into(),
            ts: 1000,
            is_outgoing: false,
            raw_json: "{}".into(),
        })
        .unwrap();
        st.upsert_thread(&StoredThread {
            thread_id: "group_777".into(),
            name: "Group 777".into(),
            is_group: true,
            last_ts: 2000,
            ..Default::default()
        })
        .unwrap();
        st.upsert_message(&StoredMessage {
            msg_id: "m_grp_777b".into(),
            thread_id: "group_777".into(),
            sender_id: "u9".into(),
            sender_name: "Lan".into(),
            text: "group hello b".into(),
            msg_type: "chat.text".into(),
            ts: 2000,
            is_outgoing: false,
            raw_json: "{}".into(),
        })
        .unwrap();
    }
    let rt_ambig = make_test_runtime(
        McpConfig {
            download_dir: ws_ambig.dir.join("dl"),
            ..McpConfig::default()
        },
        db_ambig,
    );
    let ambig_res = execute_tool(
        &rt_ambig,
        "zalo_get_messages",
        &json!({ "thread_id": "777" }),
    )
    .await;
    assert!(ambig_res.is_error);
    assert!(ambig_res.json_payload["error"]
        .as_str()
        .unwrap_or("")
        .contains("is_group"));

    let dir_res = execute_tool(
        &rt_ambig,
        "zalo_get_messages",
        &json!({ "thread_id": "777", "is_group": false }),
    )
    .await;
    assert!(!dir_res.is_error);
    let dir_ids: Vec<&str> = dir_res.json_payload["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["msg_id"].as_str().unwrap())
        .collect();
    assert_eq!(dir_ids, vec!["m_dir_777"]);

    let grp_explicit = execute_tool(
        &rt_ambig,
        "zalo_get_messages",
        &json!({ "thread_id": "777", "is_group": true }),
    )
    .await;
    assert!(!grp_explicit.is_error);
    let grp_ids: Vec<&str> = grp_explicit.json_payload["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["msg_id"].as_str().unwrap())
        .collect();
    assert_eq!(grp_ids, vec!["m_grp_777b"]);
    rt_ambig.shutdown();
}

#[tokio::test]
async fn export_selects_newest_second_based_message_among_older_millisecond_messages() {
    let ws = TempWorkspace::new("export-mixed-ts");
    let db = ws.db_path();
    {
        let mut st = MessageStore::open(&db).unwrap();
        st.upsert_thread(&StoredThread {
            thread_id: "u_exp".into(),
            name: "Mixed Ts".into(),
            is_group: false,
            last_ts: 1_800_000_000,
            ..Default::default()
        })
        .unwrap();
        for i in 0..55i64 {
            st.upsert_message(&StoredMessage {
                msg_id: format!("m_old_{i}"),
                thread_id: "u_exp".into(),
                sender_id: "u_exp".into(),
                sender_name: "Mixed Ts".into(),
                text: format!("old-{i}"),
                msg_type: "chat.text".into(),
                ts: 1_700_000_000_000 + i * 1000,
                is_outgoing: false,
                raw_json: "{}".into(),
            })
            .unwrap();
        }
        st.upsert_message(&StoredMessage {
            msg_id: "m_new_sec".into(),
            thread_id: "u_exp".into(),
            sender_id: "u_exp".into(),
            sender_name: "Mixed Ts".into(),
            text: "newest-sec".into(),
            msg_type: "chat.text".into(),
            ts: 1_800_000_000,
            is_outgoing: false,
            raw_json: "{}".into(),
        })
        .unwrap();
    }

    let rt = make_test_runtime(
        McpConfig {
            api_token: Some("tok-export-mix".into()),
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        db,
    );
    let (mut client_io, server_io) = tokio::io::duplex(64 * 1024);
    let srv_task = tokio::spawn(handle_http_stream(Arc::clone(&rt), server_io));
    let req = "GET /api/v1/export HTTP/1.1\r\nHost: 127.0.0.1:17890\r\nAuthorization: Bearer tok-export-mix\r\n\r\n";
    client_io.write_all(req.as_bytes()).await.unwrap();
    client_io.flush().await.unwrap();

    let (status, _, body) = read_raw_http_response(&mut client_io).await;
    assert_eq!(status, 200, "body={body}");
    let parsed: Value = serde_json::from_str(&body).unwrap();
    let threads = parsed["threads"].as_array().unwrap();
    let exp_thread = threads
        .iter()
        .find(|t| t["id"] == "u_exp")
        .expect("u_exp present in export");
    let msgs = exp_thread["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 50);
    let last = msgs.last().unwrap();
    assert_eq!(last["id"], "m_new_sec");
    assert_eq!(last["text"], "newest-sec");
    drop(client_io);
    tokio::time::timeout(Duration::from_secs(1), srv_task)
        .await
        .expect("http stream task exited cleanly")
        .unwrap();

    let (mut single_client, single_server) = tokio::io::duplex(64 * 1024);
    let single_task = tokio::spawn(handle_http_stream(Arc::clone(&rt), single_server));
    let single_req = "GET /api/v1/export?thread_id=u_exp&limit=50 HTTP/1.1\r\nHost: 127.0.0.1:17890\r\nAuthorization: Bearer tok-export-mix\r\n\r\n";
    single_client
        .write_all(single_req.as_bytes())
        .await
        .unwrap();
    single_client.flush().await.unwrap();

    let (single_status, _, single_body) = read_raw_http_response(&mut single_client).await;
    assert_eq!(single_status, 200, "body={single_body}");
    let single_parsed: Value = serde_json::from_str(&single_body).unwrap();
    let single_msgs = single_parsed["messages"].as_array().unwrap();
    assert_eq!(single_msgs.len(), 50);
    let single_last = single_msgs.last().unwrap();
    assert_eq!(single_last["msg_id"], "m_new_sec");
    assert_eq!(single_last["text"], "newest-sec");

    rt.shutdown();
    drop(single_client);
    tokio::time::timeout(Duration::from_secs(1), single_task)
        .await
        .expect("single-thread export stream task exited cleanly")
        .unwrap();
}

#[tokio::test]
async fn mcp_http_exposes_session_id_header_to_permitted_cors_origin() {
    let ws = TempWorkspace::new("http-cors-expose");
    let rt = make_test_runtime(
        McpConfig {
            api_token: Some("secret-token-xyz".into()),
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );
    let (mut client_io, server_io) = tokio::io::duplex(64 * 1024);
    let srv_task = tokio::spawn(handle_http_stream(Arc::clone(&rt), server_io));

    let init_payload = r#"{"jsonrpc":"2.0","id":87,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#;
    let init_req = format!(
        "POST /mcp HTTP/1.1\r\nHost: localhost:17890\r\nOrigin: http://localhost:3000\r\nAuthorization: Bearer secret-token-xyz\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
        init_payload.len(),
        init_payload
    );
    client_io.write_all(init_req.as_bytes()).await.unwrap();
    client_io.flush().await.unwrap();

    let (status, head, body) = read_raw_http_response(&mut client_io).await;
    assert_eq!(status, 200, "body={body}");
    let head_lower = head.to_ascii_lowercase();
    assert!(head_lower.contains("access-control-allow-origin: http://localhost:3000"));
    assert!(head_lower.contains("access-control-expose-headers: mcp-session-id"));
    let sid = head
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once(':')?;
            if k.trim().eq_ignore_ascii_case("mcp-session-id") {
                Some(v.trim().to_string())
            } else {
                None
            }
        })
        .expect("expected Mcp-Session-Id header on initialize");
    assert_eq!(sid.len(), 48);
    assert!(sid.bytes().all(|b| b.is_ascii_hexdigit()));
    drop(client_io);
    tokio::time::timeout(Duration::from_secs(1), srv_task)
        .await
        .expect("init stream task exited cleanly")
        .unwrap();

    let (mut client_io2, server_io2) = tokio::io::duplex(64 * 1024);
    let srv_task2 = tokio::spawn(handle_http_stream(Arc::clone(&rt), server_io2));
    let ping_payload = r#"{"jsonrpc":"2.0","id":88,"method":"ping"}"#;
    let ping_req = format!(
        "POST /mcp HTTP/1.1\r\nHost: localhost:17890\r\nOrigin: http://localhost:3000\r\nAuthorization: Bearer secret-token-xyz\r\nMcp-Session-Id: {sid}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
        ping_payload.len(),
        ping_payload
    );
    client_io2.write_all(ping_req.as_bytes()).await.unwrap();
    client_io2.flush().await.unwrap();
    let (ping_status, ping_head, ping_body) = read_raw_http_response(&mut client_io2).await;
    assert_eq!(ping_status, 200, "body={ping_body}");
    let ping_head_lower = ping_head.to_ascii_lowercase();
    assert!(ping_head_lower.contains("access-control-allow-origin: http://localhost:3000"));
    assert!(ping_head_lower.contains("access-control-expose-headers: mcp-session-id"));
    assert!(ping_head_lower.contains(&format!("mcp-session-id: {sid}")));

    rt.shutdown();
    drop(client_io2);
    tokio::time::timeout(Duration::from_secs(1), srv_task2)
        .await
        .expect("http stream task exited cleanly")
        .unwrap();
}

#[test]
fn classify_polling_fetch_distinguishes_idle_timeout_from_response_and_error() {
    use zalo_rust::chat::{classify_polling_fetch, PollingFetchOutcome};

    let idle = classify_polling_fetch(Err(())).expect("idle timeout must be Ok");
    assert!(matches!(idle, PollingFetchOutcome::IdleTimeout));

    let payload = json!({ "error_code": 0, "data": {} });
    let resp = classify_polling_fetch(Ok(Ok(payload.clone()))).expect("ok payload");
    match resp {
        PollingFetchOutcome::Response(v) => assert_eq!(v, payload),
        PollingFetchOutcome::IdleTimeout => panic!("expected response variant"),
    }

    let err = classify_polling_fetch(Ok(Err(anyhow::anyhow!("network reset"))))
        .expect_err("inner error must propagate");
    assert!(err.to_string().contains("network reset"));
}

#[test]
fn classify_polling_response_handles_success_and_session_error_codes() {
    use zalo_rust::chat::classify_polling_response;
    use zalo_rust::session::SessionError;

    let ok = json!({ "error_code": 0, "data": { "msgs": [] } });
    let parsed = classify_polling_response(&ok).expect("error_code 0 succeeds");
    assert_eq!(parsed, ok);

    let bad = json!({ "error_code": -401, "error_message": "session expired" });
    let err = classify_polling_response(&bad).expect_err("nonzero error_code fails");
    let sess_err = err
        .downcast_ref::<SessionError>()
        .expect("must return SessionError");
    assert_eq!(sess_err.code, -401);
    assert_eq!(sess_err.message, "session expired");
}

#[tokio::test]
async fn bound_export_isolates_opposite_type_and_scheduled_messages() {
    let ws = TempWorkspace::new("bound-export-isolation");
    let db = ws.db_path();
    let rules_path = ws.dir.join("autoreply_rules.json");
    {
        let mut st = MessageStore::open(&db).unwrap();
        st.upsert_thread(&StoredThread {
            thread_id: "420".into(),
            name: "Direct 420".into(),
            is_group: false,
            last_ts: 1000,
            ..Default::default()
        })
        .unwrap();
        st.upsert_message(&StoredMessage {
            msg_id: "m_dir".into(),
            thread_id: "420".into(),
            sender_id: "420".into(),
            sender_name: "Direct 420".into(),
            text: "direct secret".into(),
            msg_type: "chat.text".into(),
            ts: 1000,
            is_outgoing: false,
            raw_json: "{}".into(),
        })
        .unwrap();
        st.upsert_thread(&StoredThread {
            thread_id: "group_420".into(),
            name: "Group 420".into(),
            is_group: true,
            last_ts: 2000,
            ..Default::default()
        })
        .unwrap();
        st.upsert_message(&StoredMessage {
            msg_id: "m_grp".into(),
            thread_id: "group_420".into(),
            sender_id: "u2".into(),
            sender_name: "Mem".into(),
            text: "group hello".into(),
            msg_type: "chat.text".into(),
            ts: 2000,
            is_outgoing: false,
            raw_json: "{}".into(),
        })
        .unwrap();
    }
    let now = zalo_rust::login::unix_now() as i64;
    scheduler::schedule_message(&db, "420", "Direct 420", false, "dir sched", now + 300, now)
        .unwrap();
    scheduler::schedule_message(
        &db,
        "group_420",
        "Group 420",
        true,
        "grp sched",
        now + 300,
        now,
    )
    .unwrap();
    zalo_rust::api_mcp::replace_autoreply_rules_at(
        &rules_path,
        &[AutoReplyRule {
            id: "r1".into(),
            keyword: "hi".into(),
            match_mode: "contains".into(),
            reply_text: "hello".into(),
            enabled: true,
            scope: "all".into(),
        }],
    )
    .unwrap();

    let rt_grp = make_test_runtime(
        McpConfig {
            bound_thread: Some("group_420".into()),
            download_dir: ws.dir.join("dl"),
            autoreply_rules_path: Some(rules_path.clone()),
            ..McpConfig::default()
        },
        db.clone(),
    );

    let (st_acct, acct) =
        handle_rest_request_with_runtime(&rt_grp, "GET", "/api/v1/export", "").await;
    assert_eq!(st_acct, 200, "acct={acct}");
    let t_ids: Vec<&str> = acct["threads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    assert_eq!(t_ids, vec!["group_420"]);
    let s_ids: Vec<&str> = acct["scheduled_messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["thread_id"].as_str().unwrap())
        .collect();
    assert_eq!(s_ids, vec!["group_420"]);
    assert_eq!(acct["autoreply_rules"], json!([]));

    let (st_single, single) = handle_rest_request_with_runtime(
        &rt_grp,
        "GET",
        "/api/v1/export?thread_id=420&limit=50",
        "",
    )
    .await;
    assert_eq!(st_single, 200, "single={single}");
    let m_ids: Vec<&str> = single["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["msg_id"].as_str().unwrap())
        .collect();
    assert_eq!(m_ids, vec!["m_grp"]);

    let (st_bad, _) = handle_rest_request_with_runtime(
        &rt_grp,
        "GET",
        "/api/v1/export?thread_id=420&is_group=false",
        "",
    )
    .await;
    assert_eq!(st_bad, 403);
    rt_grp.shutdown();

    let ws_dir = TempWorkspace::new("bound-direct-latch-export");
    let db_dir = ws_dir.db_path();
    {
        let mut st = MessageStore::open(&db_dir).unwrap();
        st.upsert_thread(&StoredThread {
            thread_id: "420".into(),
            name: "Direct 420".into(),
            is_group: false,
            last_ts: 1000,
            ..Default::default()
        })
        .unwrap();
        st.upsert_message(&StoredMessage {
            msg_id: "m_dir_only".into(),
            thread_id: "420".into(),
            sender_id: "420".into(),
            sender_name: "Direct 420".into(),
            text: "direct message".into(),
            msg_type: "chat.text".into(),
            ts: 1000,
            is_outgoing: false,
            raw_json: "{}".into(),
        })
        .unwrap();
    }
    let rt_dir = make_test_runtime(
        McpConfig {
            bound_thread: Some("420".into()),
            download_dir: ws_dir.dir.join("dl"),
            ..McpConfig::default()
        },
        db_dir.clone(),
    );
    assert_eq!(
        rt_dir.resolve_bound_thread_is_group().await,
        Ok(Some(false))
    );
    {
        let mut st = MessageStore::open(&db_dir).unwrap();
        st.upsert_thread(&StoredThread {
            thread_id: "group_420".into(),
            name: "Group 420".into(),
            is_group: true,
            last_ts: 5000,
            ..Default::default()
        })
        .unwrap();
        st.upsert_message(&StoredMessage {
            msg_id: "m_grp_later".into(),
            thread_id: "group_420".into(),
            sender_id: "u9".into(),
            sender_name: "Later".into(),
            text: "group message".into(),
            msg_type: "chat.text".into(),
            ts: 5000,
            is_outgoing: false,
            raw_json: "{}".into(),
        })
        .unwrap();
    }
    scheduler::schedule_message(
        &db_dir,
        "420",
        "Direct 420",
        false,
        "dir sched",
        now + 300,
        now,
    )
    .unwrap();
    scheduler::schedule_message(
        &db_dir,
        "group_420",
        "Group 420",
        true,
        "grp sched",
        now + 300,
        now,
    )
    .unwrap();
    let (st_dir_acct, dir_acct) =
        handle_rest_request_with_runtime(&rt_dir, "GET", "/api/v1/export", "").await;
    assert_eq!(st_dir_acct, 200);
    let dir_threads: Vec<&str> = dir_acct["threads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    assert_eq!(dir_threads, vec!["420"]);
    let dir_scheds: Vec<&str> = dir_acct["scheduled_messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["thread_id"].as_str().unwrap())
        .collect();
    assert_eq!(dir_scheds, vec!["420"]);
    let (st_dir_single, dir_single) = handle_rest_request_with_runtime(
        &rt_dir,
        "GET",
        "/api/v1/export?thread_id=420&limit=50",
        "",
    )
    .await;
    assert_eq!(st_dir_single, 200);
    let dir_single_msgs: Vec<&str> = dir_single["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["msg_id"].as_str().unwrap())
        .collect();
    assert_eq!(dir_single_msgs, vec!["m_dir_only"]);
    rt_dir.shutdown();
}

#[tokio::test]
async fn account_export_reads_autoreply_rules_when_disk_thread_cache_disabled() {
    let ws = TempWorkspace::new("export-autoreply-no-cache");
    let custom_rules = ws.dir.join("custom_autoreply.json");
    zalo_rust::api_mcp::replace_autoreply_rules_at(
        &custom_rules,
        &[AutoReplyRule {
            id: "r_nocache".into(),
            keyword: "ping".into(),
            match_mode: "exact".into(),
            reply_text: "pong".into(),
            enabled: true,
            scope: "all".into(),
        }],
    )
    .unwrap();

    let rt = make_test_runtime(
        McpConfig {
            use_disk_thread_cache: false,
            download_dir: ws.dir.join("dl"),
            autoreply_rules_path: Some(custom_rules),
            ..McpConfig::default()
        },
        ws.db_path(),
    );
    let (status, payload) =
        handle_rest_request_with_runtime(&rt, "GET", "/api/v1/export", "").await;
    assert_eq!(status, 200, "payload={payload}");
    let rules = payload["autoreply_rules"].as_array().unwrap();
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0]["id"], "r_nocache");
    rt.shutdown();
}

#[tokio::test]
async fn bound_direct_thread_latch_survives_ambiguous_group_addition_and_concurrent_resolution() {
    let ws = TempWorkspace::new("bound-latch-conc");
    let db = ws.db_path();
    {
        let mut st = MessageStore::open(&db).unwrap();
        st.upsert_thread(&StoredThread {
            thread_id: "420".into(),
            name: "Direct 420".into(),
            is_group: false,
            last_ts: 1000,
            ..Default::default()
        })
        .unwrap();
        st.upsert_message(&StoredMessage {
            msg_id: "m_direct_420".into(),
            thread_id: "420".into(),
            sender_id: "420".into(),
            sender_name: "Direct 420".into(),
            text: "direct msg".into(),
            msg_type: "chat.text".into(),
            ts: 1000,
            is_outgoing: false,
            raw_json: "{}".into(),
        })
        .unwrap();
    }

    let rt = make_test_runtime(
        McpConfig {
            bound_thread: Some("420".into()),
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        db.clone(),
    );

    let (r1, r2, r3, r4) = tokio::join!(
        rt.resolve_bound_thread_is_group(),
        rt.resolve_bound_thread_is_group(),
        rt.resolve_bound_thread_is_group(),
        rt.resolve_bound_thread_is_group(),
    );
    assert_eq!(r1, Ok(Some(false)));
    assert_eq!(r2, Ok(Some(false)));
    assert_eq!(r3, Ok(Some(false)));
    assert_eq!(r4, Ok(Some(false)));

    {
        let mut st = MessageStore::open(&db).unwrap();
        st.upsert_thread(&StoredThread {
            thread_id: "group_420".into(),
            name: "Group 420".into(),
            is_group: true,
            last_ts: 9000,
            ..Default::default()
        })
        .unwrap();
        st.upsert_message(&StoredMessage {
            msg_id: "m_group_420".into(),
            thread_id: "group_420".into(),
            sender_id: "u8".into(),
            sender_name: "Group Member".into(),
            text: "group msg".into(),
            msg_type: "chat.text".into(),
            ts: 9000,
            is_outgoing: false,
            raw_json: "{}".into(),
        })
        .unwrap();
    }

    let msgs = execute_tool(&rt, "zalo_get_messages", &json!({ "thread_id": "420" })).await;
    assert!(!msgs.is_error, "err={}", msgs.json_payload);
    let ids: Vec<&str> = msgs.json_payload["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["msg_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["m_direct_420"]);

    let bad_grp = execute_tool(
        &rt,
        "zalo_get_messages",
        &json!({ "thread_id": "420", "is_group": true }),
    )
    .await;
    assert!(bad_grp.is_error);
    rt.shutdown();
}

#[test]
fn classify_polling_response_handles_cloud_stop_retry_codes() {
    use zalo_rust::chat::{classify_polling_response, is_cloud_stop_retry};

    let stop_payload = json!({ "error_code": -69, "error_message": "cloud sync complete" });
    let err = classify_polling_response(&stop_payload).expect_err("-69 must return Err");
    assert!(is_cloud_stop_retry(&err));

    let auth_payload = json!({ "error_code": 114, "error_message": "invalid param" });
    let err_114 = classify_polling_response(&auth_payload).expect_err("114 must return Err");
    assert!(!is_cloud_stop_retry(&err_114));
}

#[test]
fn scheduler_gui_startup_skips_foreign_claims_and_blocks_post_recovery_edit_race() {
    let ws = TempWorkspace::new("sched-foreign-edit-race");
    let db = ws.db_path();
    let foreign_item =
        scheduler::schedule_message(&db, "u1", "U1", false, "foreign-sending", 100, 10).unwrap();
    let gui_item =
        scheduler::schedule_message(&db, "u1", "U1", false, "gui-sending", 110, 10).unwrap();
    let unowned_item =
        scheduler::schedule_message(&db, "u1", "U1", false, "unowned-sending", 120, 10).unwrap();
    let pending_item =
        scheduler::schedule_message(&db, "u1", "U1", false, "stays-pending", 500, 10).unwrap();

    let c_foreign =
        scheduler::claim_next_due_scheduled_message_scoped(&db, 150, "mcp-999", |_| true)
            .unwrap()
            .unwrap();
    assert_eq!(c_foreign.id, foreign_item.id);
    let c_gui = scheduler::claim_next_due_scheduled_message_scoped(&db, 150, "gui", |_| true)
        .unwrap()
        .unwrap();
    assert_eq!(c_gui.id, gui_item.id);
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute(
            "UPDATE scheduled_messages SET status = 'sending', claim_owner = '', claim_at = 50 WHERE id = ?1",
            rusqlite::params![unowned_item.id],
        )
        .unwrap();
    }

    let startup_recovered = scheduler::recover_stale_sending_messages(&db).unwrap();
    assert_eq!(startup_recovered, 2);

    let conn = Connection::open(&db).unwrap();
    let status_of = |id: i64| -> String {
        conn.query_row(
            "SELECT status FROM scheduled_messages WHERE id = ?1",
            rusqlite::params![id],
            |r| r.get(0),
        )
        .unwrap()
    };
    assert_eq!(status_of(foreign_item.id), "sending");
    assert_eq!(status_of(gui_item.id), "failed");
    assert_eq!(status_of(unowned_item.id), "failed");

    assert!(
        scheduler::update_scheduled_message(&db, gui_item.id, "gui edited", 600).unwrap(),
        "own-recovered item must remain editable"
    );
    assert_eq!(status_of(gui_item.id), "pending");

    let aged_recovered = scheduler::recover_aged_foreign_sending_messages(&db, "gui", 200).unwrap();
    assert_eq!(aged_recovered, 1);
    assert_eq!(status_of(foreign_item.id), "failed");

    assert!(
        scheduler::update_scheduled_message(&db, foreign_item.id, "unsafe edit", 700).is_err(),
        "foreign-recovered failed row must refuse in-place editing"
    );

    assert!(
        scheduler::mark_scheduled_sent_for_owner(&db, foreign_item.id, "mcp-999").unwrap(),
        "foreign-recovered row must be deleted by owner completion"
    );
    let remaining_foreign: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM scheduled_messages WHERE id = ?1",
            rusqlite::params![foreign_item.id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(remaining_foreign, 0);

    assert!(
        !scheduler::mark_scheduled_sent_for_owner(&db, pending_item.id, "mcp-999").unwrap(),
        "unrelated pending row must not be deleted"
    );
    assert_eq!(status_of(pending_item.id), "pending");
}

#[test]
fn default_upload_roots_are_fail_closed_and_sensitive_app_files_are_denied() {
    let default_cfg = McpConfig::default();
    assert_eq!(default_cfg.upload_roots, Some(Vec::new()));

    let ws = TempWorkspace::new("upload-denylist");
    let root = ws.dir.join("shared");
    let accts = root.join("accounts");
    std::fs::create_dir_all(&accts).unwrap();

    let safe_file = root.join("invoice.pdf");
    std::fs::write(&safe_file, b"ok").unwrap();

    assert!(
        default_cfg
            .validate_upload_path(&safe_file.display().to_string())
            .is_err(),
        "default McpConfig must reject all upload file paths (fail-closed)"
    );

    let cfg = McpConfig {
        upload_roots: Some(vec![root.clone()]),
        ..McpConfig::default()
    };
    assert!(cfg
        .validate_upload_path(&safe_file.display().to_string())
        .is_ok());

    for rel in [
        "session.json",
        "accounts/100_history.db",
        "accounts/100_session.json",
        "zalo_history.db",
        "zalo_history.db-wal",
        "zalo_history.db-shm",
        "app_lock.json",
        "autoreply_rules.json",
        "10001_autoreply_rules.json",
    ] {
        let p = root.join(rel);
        std::fs::write(&p, b"secret").unwrap();
        assert!(
            cfg.validate_upload_path(&p.display().to_string()).is_err(),
            "sensitive app file {rel} must be denied even inside allowed upload_root"
        );
    }

    assert_eq!(
        zalo_rust::api_mcp::config::parse_upload_roots_for_platform(r"C:\a,b;D:\c", true),
        Some(vec![PathBuf::from(r"C:\a,b"), PathBuf::from(r"D:\c")])
    );
    assert_eq!(
        zalo_rust::api_mcp::config::parse_upload_roots_for_platform("/a,/b,/c", false),
        Some(vec![
            PathBuf::from("/a"),
            PathBuf::from("/b"),
            PathBuf::from("/c"),
        ])
    );
}

#[tokio::test]
async fn app_lock_blocks_mcp_tools_resources_prompts_and_rest_when_enabled_corrupt_or_external() {
    let ws = TempWorkspace::new("app-lock-gate");
    let db = ws.db_path();
    seed_store(&db);
    let lock_path = ws.dir.join("app_lock.json");
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            app_lock_path: Some(lock_path.clone()),
            ..McpConfig::default()
        },
        db.clone(),
    );

    let ok_res = execute_tool(&rt, "zalo_status", &json!({})).await;
    assert!(!ok_res.is_error);

    let locked = zalo_rust::app_lock::AppLockConfig::create_enabled(
        zalo_rust::app_lock::PasscodeMode::Pin4,
        "1234",
    )
    .unwrap();
    locked.save_to_path(&lock_path).unwrap();

    for rpc in [
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "zalo_status", "arguments": {} } }),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "resources/read", "params": { "uri": "zalo://status" } }),
        json!({ "jsonrpc": "2.0", "id": 3, "method": "resources/subscribe", "params": { "uri": "zalo://status" } }),
        json!({ "jsonrpc": "2.0", "id": 4, "method": "prompts/get", "params": { "name": "zalo_triage_unread", "arguments": {} } }),
    ] {
        let resp = handle_mcp_message(&rt, &rpc).await.unwrap();
        assert_eq!(
            resp["error"]["code"], -32001,
            "expected -32001 when App Lock active for {rpc}: {resp}"
        );
    }

    let (st_locked, body_locked) =
        handle_rest_request_with_runtime(&rt, "GET", "/api/v1/threads", "").await;
    assert_eq!(st_locked, 423);
    assert!(body_locked["error"]
        .as_str()
        .unwrap_or("")
        .contains("app_locked:"));

    std::fs::write(&lock_path, b"{not valid json").unwrap();
    let (st_corrupt, _) = handle_rest_request_with_runtime(&rt, "GET", "/api/v1/threads", "").await;
    assert_eq!(st_corrupt, 423, "corrupt app_lock.json must fail closed");
    rt.shutdown();

    let ext_flag = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let rt_ext = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl2"),
            external_app_locked: Some(Arc::clone(&ext_flag)),
            ..McpConfig::default()
        },
        db,
    );
    let (st_ext_locked, _) =
        handle_rest_request_with_runtime(&rt_ext, "GET", "/api/v1/status", "").await;
    assert_eq!(st_ext_locked, 423);
    ext_flag.store(false, Ordering::Release);
    let (st_ext_unlocked, _) =
        handle_rest_request_with_runtime(&rt_ext, "GET", "/api/v1/status", "").await;
    assert_eq!(st_ext_unlocked, 200);
    rt_ext.shutdown();
}

#[tokio::test]
async fn http_parser_rejects_malformed_requests_transfer_encoding_and_bad_cors() {
    let ws = TempWorkspace::new("http-strict");
    let rt = make_test_runtime(
        McpConfig {
            api_token: Some("tok-strict".into()),
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );

    let cases: &[(&str, u16)] = &[
        (
            "GET /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1:17890\r\nHost: localhost:17890\r\nAuthorization: Bearer tok-strict\r\n\r\n",
            400,
        ),
        (
            "GET /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1:17890\r\nAuthorization: Bearer tok-strict\r\nAuthorization: Bearer other\r\n\r\n",
            400,
        ),
        (
            "POST /api/v1/export HTTP/1.1\r\nHost: 127.0.0.1:17890\r\nAuthorization: Bearer tok-strict\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{}",
            400,
        ),
        (
            "POST /api/v1/export HTTP/1.1\r\nHost: 127.0.0.1:17890\r\nAuthorization: Bearer tok-strict\r\nContent-Length: 2abc\r\n\r\n{}",
            400,
        ),
        (
            "POST /api/v1/export HTTP/1.1\r\nHost: 127.0.0.1:17890\r\nAuthorization: Bearer tok-strict\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
            501,
        ),
        (
            "GET /api/v1/status HTTP/1.1\r\nHost : 127.0.0.1:17890\r\nAuthorization: Bearer tok-strict\r\n\r\n",
            400,
        ),
        (
            "GET /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1:17890\r\n folded: value\r\n\r\n",
            400,
        ),
        (
            "GET /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1:17890\r\nX-Bad: a\x07b\r\n\r\n",
            400,
        ),
        (
            "GET /api/v1/status HTTP/1.1\nHost: 127.0.0.1:17890\r\n\r\n",
            400,
        ),
        (
            "GET /api/v1/status extra HTTP/1.1\r\nHost: 127.0.0.1:17890\r\n\r\n",
            400,
        ),
        (
            "GET /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1:17890\r\nOrigin: http://localhost:3000/path\r\nAuthorization: Bearer tok-strict\r\n\r\n",
            403,
        ),
        (
            "GET /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1:17890\r\nOrigin: http://user@localhost:3000\r\nAuthorization: Bearer tok-strict\r\n\r\n",
            403,
        ),
        (
            "GET /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1:17890\r\nOrigin: http://localhost:bad\r\nAuthorization: Bearer tok-strict\r\n\r\n",
            403,
        ),
        (
            "GET /api/v1/status HTTP/1.1\r\nHost: [::1]@evil.com\r\nAuthorization: Bearer tok-strict\r\n\r\n",
            403,
        ),
        (
            "GET /api/v1/status HTTP/1.1\r\nHost: localhost:99999\r\nAuthorization: Bearer tok-strict\r\n\r\n",
            403,
        ),
        (
            "GET /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1:17890\r\nAuthorization: Bearé tok-strict\r\n\r\n",
            401,
        ),
    ];

    for (raw_req, expected_status) in cases {
        let (mut client_io, server_io) = tokio::io::duplex(16 * 1024);
        let srv_task = tokio::spawn(handle_http_stream(Arc::clone(&rt), server_io));
        client_io.write_all(raw_req.as_bytes()).await.unwrap();
        client_io.flush().await.unwrap();
        let (status, _, _) = read_raw_http_response(&mut client_io).await;
        assert_eq!(status, *expected_status, "request: {raw_req:?}");
        drop(client_io);
        tokio::time::timeout(Duration::from_secs(2), srv_task)
            .await
            .expect("http stream task exited")
            .unwrap();
    }

    rt.shutdown();
}

#[test]
fn ssrf_validators_block_internal_ips_schemes_and_untrusted_zalo_auth() {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    for blocked in [
        IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
        IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)),
        IpAddr::V4(Ipv4Addr::new(172, 16, 0, 1)),
        IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1)),
        IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
        IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1)),
        IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
        IpAddr::V6("fc00::1".parse().unwrap()),
        IpAddr::V6("fe80::1".parse().unwrap()),
        IpAddr::V6("::ffff:127.0.0.1".parse().unwrap()),
        IpAddr::V6("::ffff:169.254.169.254".parse().unwrap()),
        IpAddr::V6("2002:7f00:0001::".parse().unwrap()),
        IpAddr::V6("::127.0.0.1".parse().unwrap()),
    ] {
        assert!(
            is_forbidden_ssrf_ip(blocked),
            "expected SSRF block for {blocked}"
        );
    }

    assert!(!is_forbidden_ssrf_ip(IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8))));
    assert!(!is_forbidden_ssrf_ip(IpAddr::V6(
        "2606:4700:4700::1111".parse().unwrap()
    )));

    assert!(validate_download_url_static("file:///etc/passwd").is_err());
    assert!(validate_download_url_static("ftp://media.zalo.me/f").is_err());
    assert!(validate_download_url_static("http://127.0.0.1/f").is_err());
    assert!(validate_download_url_static("http://[::1]/f").is_err());
    assert!(validate_download_url_static("https://user:pass@media.zalo.me/f").is_err());
    let ok_zalo = validate_download_url_static("https://media.zalo.me/img.png").unwrap();

    assert!(is_zalo_trusted_host("media.zalo.me"));
    assert!(is_zalo_trusted_host("wpa.zaloapp.com"));
    assert!(!is_zalo_trusted_host("f1.zdn.vn"));
    assert!(!is_zalo_trusted_host("evil-zalo.me"));
    assert!(should_attach_zalo_download_auth(&ok_zalo));
    let http_zalo = validate_download_url_static("http://media.zalo.me/img.png").unwrap();
    assert!(!should_attach_zalo_download_auth(&http_zalo));
    let third_party = validate_download_url_static("https://cdn.example.invalid/a.png").unwrap();
    assert!(!should_attach_zalo_download_auth(&third_party));

    let rel = resolve_redirect_target(&ok_zalo, "/next/img.png").unwrap();
    assert_eq!(rel.as_str(), "https://media.zalo.me/next/img.png");
    assert!(resolve_redirect_target(&ok_zalo, "http://127.0.0.1/pwn").is_err());
}

#[tokio::test]
async fn bound_group_thread_enforces_typed_scope_blocks_qr_accounts_and_resets_session() {
    let ws = TempWorkspace::new("bound-typed-full");
    let db = ws.db_path();
    {
        let mut st = MessageStore::open(&db).unwrap();
        st.upsert_thread(&StoredThread {
            thread_id: "420".into(),
            name: "Direct 420".into(),
            is_group: false,
            last_ts: 1000,
            ..Default::default()
        })
        .unwrap();
        st.upsert_thread(&StoredThread {
            thread_id: "group_420".into(),
            name: "Group 420".into(),
            is_group: true,
            last_ts: 2000,
            ..Default::default()
        })
        .unwrap();
        st.upsert_message(&StoredMessage {
            msg_id: "md_1".into(),
            thread_id: "420".into(),
            sender_id: "420".into(),
            sender_name: "Direct 420".into(),
            text: "direct".into(),
            msg_type: "chat.photo".into(),
            ts: 1000,
            is_outgoing: false,
            raw_json: json!({ "photo_original_url": "https://media.zalo.me/d.png" }).to_string(),
        })
        .unwrap();
        st.upsert_message(&StoredMessage {
            msg_id: "mg_1".into(),
            thread_id: "group_420".into(),
            sender_id: "u1".into(),
            sender_name: "Member".into(),
            text: "group".into(),
            msg_type: "chat.photo".into(),
            ts: 2000,
            is_outgoing: false,
            raw_json: json!({ "photo_original_url": "https://media.zalo.me/g.png" }).to_string(),
        })
        .unwrap();
    }
    scheduler::schedule_message(&db, "420", "Direct 420", false, "s_dir", 2_000_000_000, 10)
        .unwrap();
    scheduler::schedule_message(
        &db,
        "group_420",
        "Group 420",
        true,
        "s_grp",
        2_000_000_000,
        10,
    )
    .unwrap();

    let rt = make_test_runtime(
        McpConfig {
            bound_thread: Some("group_420".into()),
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        db,
    );

    let list_threads = execute_tool(&rt, "zalo_list_threads", &json!({})).await;
    let listed: Vec<&str> = list_threads.json_payload["threads"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    assert_eq!(listed, vec!["group_420"]);

    let atts_omitted = execute_tool(&rt, "zalo_list_attachments", &json!({})).await;
    assert!(atts_omitted.is_error);
    let atts_dir = execute_tool(
        &rt,
        "zalo_list_attachments",
        &json!({ "thread_id": "420", "is_group": false }),
    )
    .await;
    assert!(atts_dir.is_error);
    let list_atts = execute_tool(
        &rt,
        "zalo_list_attachments",
        &json!({ "thread_id": "g420" }),
    )
    .await;
    let att_threads: Vec<&str> = list_atts.json_payload["attachments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["thread_id"].as_str().unwrap())
        .collect();
    assert_eq!(att_threads, vec!["group_420"]);

    let list_sched = execute_tool(&rt, "zalo_manage_scheduled", &json!({ "action": "list" })).await;
    let sched_threads: Vec<&str> = list_sched.json_payload["scheduled"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["thread_id"].as_str().unwrap())
        .collect();
    assert_eq!(sched_threads, vec!["group_420"]);

    let priv_dir = execute_tool(
        &rt,
        "zalo_privacy",
        &json!({ "action": "status", "thread_id": "420", "is_group": false }),
    )
    .await;
    assert!(priv_dir.is_error);
    let priv_grp = execute_tool(
        &rt,
        "zalo_privacy",
        &json!({ "action": "status", "thread_id": "g420" }),
    )
    .await;
    assert!(!priv_grp.is_error);

    for blocked_tool in [
        ("zalo_accounts", json!({ "action": "list" })),
        ("zalo_login_qr_start", json!({})),
        ("zalo_login_qr_complete", json!({})),
    ] {
        let res = execute_tool(&rt, blocked_tool.0, &blocked_tool.1).await;
        assert!(
            res.is_error,
            "{} must reject in --thread mode",
            blocked_tool.0
        );
        assert!(res.json_payload["error"]
            .as_str()
            .unwrap_or("")
            .contains("wrong_thread:"));
    }

    let read_dir_res = handle_mcp_message(
        &rt,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "resources/read",
            "params": { "uri": "zalo://threads/420/messages" }
        }),
    )
    .await
    .unwrap();
    assert!(read_dir_res.get("error").is_some());

    let sub_dir_res = handle_mcp_message(
        &rt,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "resources/subscribe",
            "params": { "uri": "zalo://threads/420/messages" }
        }),
    )
    .await
    .unwrap();
    assert!(sub_dir_res.get("error").is_some());

    let prompt_dir = handle_mcp_message(
        &rt,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "prompts/get",
            "params": { "name": "zalo_summarize_thread", "arguments": { "thread_id": "420" } }
        }),
    )
    .await
    .unwrap();
    assert!(prompt_dir.get("error").is_some());

    let ev_dir = zalo_rust::api_mcp::McpEvent {
        cursor: 1,
        kind: "message_received".into(),
        thread_id: Some("420".into()),
        is_group: Some(false),
        ts: 1,
        data: json!({}),
    };
    let ev_grp = zalo_rust::api_mcp::McpEvent {
        cursor: 2,
        kind: "message_received".into(),
        thread_id: Some("420".into()),
        is_group: Some(true),
        ts: 2,
        data: json!({}),
    };
    let bound_hint = rt.resolve_bound_thread_is_group().await.ok().flatten();
    assert!(!rt.is_event_permitted(&ev_dir, bound_hint));
    assert!(rt.is_event_permitted(&ev_grp, bound_hint));

    {
        let mut pqr = rt.pending_qr.lock().await;
        *pqr = Some(zalo_rust::qr::QrLogin {
            token_id: "tok".into(),
            qr_payload: "qr".into(),
            base64_png: None,
            chk_wait_scan: String::new(),
            chk_wait_cfirm: String::new(),
            qr_timeout: 60,
            qr_retry: 1,
        });
    }
    rt.subscriptions
        .lock()
        .unwrap()
        .insert("zalo://status".into());
    rt.events.publish("status", None, json!({ "msg": "old" }));
    let sid = rt.create_mcp_session().unwrap();
    assert!(rt.is_mcp_session_active(&sid));

    rt.replace_session(Session::new(false, false, false).unwrap())
        .await;

    assert!(rt.pending_qr.lock().await.is_none());
    assert!(rt.subscriptions.lock().unwrap().is_empty());
    assert!(rt.events.events_since(0, None, None, 10).is_empty());
    assert!(!rt.is_mcp_session_active(&sid));
    rt.shutdown();
}

#[test]
fn per_account_autoreply_rules_are_isolated_by_uin() {
    if std::env::var_os("CTDOZLITE_TEST_CHILD_AUTOREPLY_UIN").is_some() {
        assert_eq!(
            autoreply_rules_path_for_account(""),
            PathBuf::from("autoreply_rules.json")
        );
        assert_eq!(
            autoreply_rules_path_for_account("10001"),
            PathBuf::from("accounts/10001_autoreply_rules.json")
        );
        assert_eq!(
            autoreply_rules_path_for_account("20002"),
            PathBuf::from("accounts/20002_autoreply_rules.json")
        );

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let mut s1 = Session::new(false, false, false).unwrap();
            s1.login = Some(LoginInfo {
                uin: "10001".into(),
                ..Default::default()
            });
            let runtime = McpRuntime::new(
                Arc::new(Mutex::new(s1)),
                "accounts/10001_history.db".into(),
                McpConfig {
                    use_disk_thread_cache: false,
                    app_lock_path: Some(PathBuf::from("app_lock.json")),
                    ..McpConfig::default()
                },
            );
            let add_1 = execute_tool(
                &runtime,
                "zalo_configure_autoreply",
                &json!({ "action": "add", "id": "r1", "keyword": "ping1", "reply_text": "pong1" }),
            )
            .await;
            assert!(!add_1.is_error, "add_1 err={}", add_1.json_payload);

            let mut s2 = Session::new(false, false, false).unwrap();
            s2.login = Some(LoginInfo {
                uin: "20002".into(),
                ..Default::default()
            });
            runtime.replace_session(s2).await;

            let list_2 = execute_tool(
                &runtime,
                "zalo_configure_autoreply",
                &json!({ "action": "list" }),
            )
            .await;
            assert_eq!(list_2.json_payload["rules"], json!([]));
            runtime.shutdown();
        });
        assert!(std::path::Path::new("accounts/10001_autoreply_rules.json").is_file());
        return;
    }

    let ws = TempWorkspace::new("uin-autoreply");
    let exe = std::env::current_exe().expect("test binary path");
    let out = std::process::Command::new(exe)
        .env("CTDOZLITE_TEST_CHILD_AUTOREPLY_UIN", "1")
        .current_dir(&ws.dir)
        .arg("--exact")
        .arg("per_account_autoreply_rules_are_isolated_by_uin")
        .output()
        .expect("spawn child test process");
    assert!(
        out.status.success(),
        "child autoreply isolation check failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[tokio::test]
async fn stdio_channels_eof_drain_returns_invalid_request_for_non_object_batch_element() {
    let ws = TempWorkspace::new("stdio-drain-invalid-el");
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );

    let (in_tx, in_rx) = tokio::sync::mpsc::channel::<String>(16);
    let (out_tx, out_rx) = std::sync::mpsc::channel::<String>();
    let rt_run = Arc::clone(&rt);
    let runner = tokio::spawn(async move {
        run_mcp_stdio_with_channels(rt_run, in_rx, out_tx, Duration::from_millis(200)).await
    });

    in_tx
        .send(json!({ "jsonrpc": "2.0", "id": 0, "method": "ping" }).to_string())
        .await
        .unwrap();
    let ping_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while out_rx.try_recv().is_err() {
        assert!(tokio::time::Instant::now() < ping_deadline);
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    let baseline_subs = rt.events.subscriber_count();

    let batch_req = json!([
        "not-an-object",
        {
            "jsonrpc": "2.0",
            "id": 99,
            "method": "tools/call",
            "params": {
                "name": "zalo_wait_for_events",
                "arguments": { "since_cursor": 999, "timeout_ms": 30_000 }
            }
        }
    ])
    .to_string();
    in_tx.send(batch_req).await.unwrap();
    let wait_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while rt.events.subscriber_count() <= baseline_subs {
        assert!(tokio::time::Instant::now() < wait_deadline);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    drop(in_tx);

    tokio::time::timeout(Duration::from_secs(10), runner)
        .await
        .expect("stdio runner finished")
        .unwrap()
        .unwrap();
    let line = out_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let arr: Vec<Value> = serde_json::from_str(&line).unwrap();
    assert_eq!(arr.len(), 2);
    assert_eq!(arr[0]["id"], Value::Null);
    assert_eq!(arr[0]["error"]["code"], -32600);
    assert_eq!(arr[1]["id"], 99);
    assert_eq!(arr[1]["error"]["code"], -32000);
    rt.shutdown();
}

#[tokio::test]
async fn call_events_update_status_and_capture_png_frame() {
    let ws = TempWorkspace::new("call-png");
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );

    rt.ingest_call_event(CallEvent::IncomingCall {
        call_id: 4242,
        caller_id: "u1".into(),
        caller_name: "An".into(),
        is_video: true,
        is_group: false,
    });
    rt.ingest_call_event(CallEvent::VideoFrame {
        call_id: Some(4242),
        key: "call_remote_video".into(),
        width: 2,
        height: 2,
        rgba: vec![
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
        ],
    });

    let status = execute_tool(&rt, "zalo_call_status", &json!({})).await;
    assert!(!status.is_error);
    assert_eq!(status.json_payload["call_state"]["state"], "incoming");
    assert_eq!(status.json_payload["call_state"]["call_id"], 4242);

    let frame_res = execute_tool(
        &rt,
        "zalo_call_capture_frame",
        &json!({ "source": "remote", "save_to_disk": true, "file_name": "frame.png" }),
    )
    .await;
    assert!(
        !frame_res.is_error,
        "capture frame err: {}",
        frame_res.json_payload
    );
    assert_eq!(frame_res.content.len(), 2);
    assert_eq!(frame_res.content[1]["type"], "image");
    assert_eq!(frame_res.content[1]["mimeType"], "image/png");
    let png_bytes = B64
        .decode(frame_res.content[1]["data"].as_str().unwrap())
        .unwrap();
    assert!(png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert!(std::path::Path::new(frame_res.json_payload["saved_path"].as_str().unwrap()).is_file());
    rt.shutdown();
}

#[tokio::test]
async fn call_send_audio_and_clear_with_active_owner() {
    let _audio_lock = AUDIO_TEST_LOCK.lock().await;
    media::reset_call_audio_buffers();
    let ws = TempWorkspace::new("call-send-aud");
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );
    rt.ingest_call_event(CallEvent::IncomingCall {
        call_id: 4242,
        caller_id: "u1".into(),
        caller_name: "An".into(),
        is_video: false,
        is_group: false,
    });
    media::set_active_media_call_id(Some(4242));

    let wav_bytes = media::encode_pcm_16k_to_wav(&[0.25f32; 320]);
    let send_audio = execute_tool(
        &rt,
        "zalo_call_send_audio",
        &json!({
            "action": "play",
            "audio_base64": B64.encode(&wav_bytes),
        }),
    )
    .await;
    assert!(
        !send_audio.is_error,
        "send audio err: {}",
        send_audio.json_payload
    );
    assert_eq!(send_audio.json_payload["enqueued_ms"], 20);
    assert_eq!(send_audio.json_payload["tx_queue_ms"], 20);

    let clear_audio =
        execute_tool(&rt, "zalo_call_send_audio", &json!({ "action": "clear" })).await;
    assert!(!clear_audio.is_error);
    assert_eq!(clear_audio.json_payload["tx_queue_ms"], 0);

    media::reset_call_audio_buffers();
    rt.shutdown();
}

#[tokio::test]
async fn call_record_audio_start_and_stop_writes_wav() {
    let _audio_lock = AUDIO_TEST_LOCK.lock().await;
    media::reset_call_audio_buffers();
    media::clear_failed_rx_exports();
    let ws = TempWorkspace::new("call-rec-aud");
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );
    rt.ingest_call_event(CallEvent::IncomingCall {
        call_id: 4242,
        caller_id: "u1".into(),
        caller_name: "An".into(),
        is_video: false,
        is_group: false,
    });
    media::set_active_media_call_id(Some(4242));

    let rec_start =
        execute_tool(&rt, "zalo_call_record_audio", &json!({ "action": "start" })).await;
    assert!(!rec_start.is_error);
    let rec_stop = execute_tool(
        &rt,
        "zalo_call_record_audio",
        &json!({ "action": "stop", "file_name": "rx_cap.wav", "include_base64": true }),
    )
    .await;
    assert!(
        !rec_stop.is_error,
        "rec stop err: {}",
        rec_stop.json_payload
    );
    let saved_wav = PathBuf::from(
        rec_stop.json_payload["file"]["path"]
            .as_str()
            .or_else(|| rec_stop.json_payload["file"]["saved_path"].as_str())
            .expect("recorded WAV path in payload"),
    );
    assert!(saved_wav.is_file());
    assert!(std::fs::read(&saved_wav).unwrap().starts_with(b"RIFF"));
    let wav_b64 = rec_stop.json_payload["audio_base64"].as_str().unwrap();
    assert!(B64.decode(wav_b64).unwrap().starts_with(b"RIFF"));

    media::reset_call_audio_buffers();
    media::clear_failed_rx_exports();
    rt.shutdown();
}

#[tokio::test]
async fn capture_frame_rejects_mismatched_call_id() {
    let ws = TempWorkspace::new("call-mismatch");
    let mut allowed = HashSet::new();
    allowed.insert("u1".into());
    let rt = make_test_runtime(
        McpConfig {
            allowed_threads: Some(allowed),
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );

    rt.ingest_call_event(CallEvent::IncomingCall {
        call_id: 1001,
        caller_id: "u1".into(),
        caller_name: "Allowed".into(),
        is_video: true,
        is_group: false,
    });
    rt.ingest_call_event(CallEvent::VideoFrame {
        call_id: Some(999),
        key: "call_remote_video".into(),
        width: 1,
        height: 1,
        rgba: vec![255, 255, 255, 255],
    });
    let stale_err = execute_tool(
        &rt,
        "zalo_call_capture_frame",
        &json!({ "source": "remote" }),
    )
    .await;
    assert!(stale_err.is_error);
    rt.shutdown();
}

#[tokio::test]
async fn status_and_answer_redact_excluded_call() {
    let ws = TempWorkspace::new("call-redact");
    let mut allowed = HashSet::new();
    allowed.insert("u1".into());
    let rt = make_test_runtime(
        McpConfig {
            allowed_threads: Some(allowed),
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );

    rt.ingest_call_event(CallEvent::IncomingCall {
        call_id: 2002,
        caller_id: "u_blocked".into(),
        caller_name: "Secret".into(),
        is_video: true,
        is_group: false,
    });
    let st = execute_tool(&rt, "zalo_status", &json!({})).await;
    assert_eq!(st.json_payload["call_state"]["state"], "free");
    assert!(st.json_payload["call_state"]["call_id"].is_null());
    let ans = execute_tool(&rt, "zalo_call_answer", &json!({ "accept": true })).await;
    assert!(ans.is_error);
    rt.shutdown();
}

#[tokio::test]
async fn runtime_ingest_video_frame_cleared_removes_only_matching_call_frame() {
    let ws = TempWorkspace::new("frame-cleared");
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );

    rt.ingest_call_event(CallEvent::IncomingCall {
        call_id: 10,
        caller_id: "u1".into(),
        caller_name: "An".into(),
        is_video: true,
        is_group: false,
    });
    rt.ingest_call_event(CallEvent::VideoFrame {
        call_id: Some(10),
        key: "call_remote_video".into(),
        width: 1,
        height: 1,
        rgba: vec![255, 0, 0, 255],
    });

    rt.ingest_call_event(CallEvent::VideoFrameCleared {
        call_id: Some(99),
        key: "call_remote_video".into(),
    });
    let kept = execute_tool(
        &rt,
        "zalo_call_capture_frame",
        &json!({ "source": "remote" }),
    )
    .await;
    assert!(!kept.is_error);

    rt.ingest_call_event(CallEvent::VideoFrameCleared {
        call_id: Some(10),
        key: "call_remote_video".into(),
    });
    let cleared = execute_tool(
        &rt,
        "zalo_call_capture_frame",
        &json!({ "source": "remote" }),
    )
    .await;
    assert!(cleared.is_error);
    rt.shutdown();
}

#[tokio::test]
async fn runtime_ingest_call_event_with_none_id_does_not_inherit_active_call() {
    let ws = TempWorkspace::new("none-owner");
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );

    rt.ingest_call_event(CallEvent::IncomingCall {
        call_id: 10,
        caller_id: "u1".into(),
        caller_name: "An".into(),
        is_video: false,
        is_group: false,
    });
    rt.ingest_call_event(CallEvent::StateChanged {
        state: "free".into(),
        call_id: None,
        thread_id: None,
    });
    rt.ingest_call_event(CallEvent::Rejected {
        code: 486,
        reason: "Busy".into(),
        call_id: None,
        thread_id: None,
    });

    let cs = rt.call_state.read().unwrap().clone();
    assert_eq!(cs.call_id, Some(10));
    assert_eq!(cs.state, "incoming");
    rt.shutdown();
}

#[tokio::test]
async fn filtered_call_view_keeps_group_leg_call_ids() {
    let ws = TempWorkspace::new("leg-cids");
    let mut allowed = HashSet::new();
    allowed.insert("u_allow".into());
    let rt = make_test_runtime(
        McpConfig {
            allowed_threads: Some(allowed),
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );

    rt.ingest_call_event(CallEvent::IncomingCall {
        call_id: 500,
        caller_id: "u_allow".into(),
        caller_name: "Group".into(),
        is_video: true,
        is_group: true,
    });

    let snap = CallSnapshot {
        call_id: 500,
        thread_id: "u_allow".into(),
        partner_id: "u_allow".into(),
        partner_name: "Group".into(),
        is_video: true,
        is_group: true,
        is_caller: true,
        is_connected: true,
        duration_sec: 1,
        group_active_uids: vec![1, 2],
        leg_call_ids: vec![500, 501],
    };
    let (_, filtered, _) = rt.filtered_call_view(Some(snap));
    assert_eq!(filtered.unwrap().leg_call_ids, vec![500, 501]);

    let excluded = CallSnapshot {
        call_id: 600,
        thread_id: "u_blocked".into(),
        partner_id: "u_blocked".into(),
        partner_name: "Blocked".into(),
        is_video: false,
        is_group: false,
        is_caller: false,
        is_connected: true,
        duration_sec: 1,
        group_active_uids: vec![],
        leg_call_ids: vec![600],
    };
    let (_, denied, _) = rt.filtered_call_view(Some(excluded));
    assert!(denied.is_none());
    rt.shutdown();
}

#[tokio::test]
async fn video_frame_cleared_without_call_id_removes_owned_frames_when_published() {
    let ws = TempWorkspace::new("frame-clr");
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );

    rt.ingest_call_event(CallEvent::VideoFrame {
        call_id: Some(901),
        key: "call_remote".into(),
        width: 2,
        height: 2,
        rgba: vec![0; 16],
    });
    assert!(rt.video_frames.read().unwrap().contains_key("call_remote"));

    rt.ingest_call_event(CallEvent::VideoFrameCleared {
        call_id: None,
        key: "call_remote".into(),
    });
    assert!(!rt.video_frames.read().unwrap().contains_key("call_remote"));
    rt.shutdown();
}

#[test]
fn headless_frame_slot_preserves_pending_clear_when_frame_arrives_before_drain() {
    let frames: HeadlessFrameMap =
        Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
    let notify = Arc::new(tokio::sync::Notify::new());
    let (dummy_tx, _dummy_rx) = std::sync::mpsc::channel();
    let tx_base = GuiTx::headless_with_frames(dummy_tx, Arc::clone(&frames), Arc::clone(&notify));

    tx_base
        .with_call_id(101)
        .send(GuiEvent::StickerImageFailed {
            key: "call_partner".into(),
            permanent: true,
        })
        .unwrap();
    tx_base
        .with_call_id(101)
        .send(GuiEvent::StickerImageReady {
            key: "call_partner".into(),
            image: ColorImage::new([1, 1], Color32::WHITE),
        })
        .unwrap();

    {
        let guard = frames.lock().unwrap();
        let slot = guard.get("call_partner").expect("slot created");
        assert_eq!(slot.pending_clear, Some(Some(101)));
        assert_eq!(
            slot.latest_frame.as_ref().map(|(cid, _)| *cid),
            Some(Some(101))
        );
    }

    tx_base
        .with_call_id(202)
        .send(GuiEvent::StickerImageFailed {
            key: "call_partner".into(),
            permanent: true,
        })
        .unwrap();
    let guard = frames.lock().unwrap();
    let slot = guard.get("call_partner").unwrap();
    assert_eq!(slot.pending_clear, Some(None));
    assert!(slot.latest_frame.is_none());
}

#[tokio::test]
async fn call_bridge_answer_rejects_outbound_call_when_is_caller_true() {
    let _audio_lock = AUDIO_TEST_LOCK.lock().await;
    media::reset_call_audio_buffers();
    let ws = TempWorkspace::new("answer-outbound");
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );

    rt.call_bridge
        .seed_active_call_for_test(SeedActiveCallParams {
            call_id: 5001,
            partner_id: "u1",
            is_caller: true,
            is_video: false,
            is_group: false,
            mic_enabled: true,
            cam_enabled: false,
        })
        .await;
    let res = rt.call_bridge.answer_call_for_ack(5001, true, false).await;
    assert!(res.is_err(), "outbound call must reject AnswerCall");

    rt.call_bridge.clear_active_call_for_test().await;
    rt.shutdown();
}

#[tokio::test]
async fn call_bridge_set_media_state_merges_partial_flags_when_toggled_separately() {
    let _audio_lock = AUDIO_TEST_LOCK.lock().await;
    media::reset_call_audio_buffers();
    let ws = TempWorkspace::new("media-merge");
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );

    rt.call_bridge
        .seed_active_call_for_test(SeedActiveCallParams {
            call_id: 5002,
            partner_id: "u1",
            is_caller: false,
            is_video: true,
            is_group: false,
            mic_enabled: true,
            cam_enabled: true,
        })
        .await;

    let first = rt
        .call_bridge
        .set_media_state_for_ack(Some(5002), Some(false), None)
        .await
        .unwrap();
    assert_eq!(first, Some((false, true)));

    let second = rt
        .call_bridge
        .set_media_state_for_ack(Some(5002), None, Some(false))
        .await
        .unwrap();
    assert_eq!(second, Some((false, false)));

    rt.call_bridge.clear_active_call_for_test().await;
    rt.shutdown();
}

#[tokio::test]
async fn zalo_call_record_audio_start_rejects_when_no_active_call() {
    let _audio_lock = AUDIO_TEST_LOCK.lock().await;
    media::reset_call_audio_buffers();
    media::clear_failed_rx_exports();
    let ws = TempWorkspace::new("rec-no-call");
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );
    rt.call_bridge.clear_active_call_for_test().await;

    let res = execute_tool(&rt, "zalo_call_record_audio", &json!({ "action": "start" })).await;
    assert!(res.is_error, "start without active call must reject");
    assert!(!media::call_audio_recording_status().0);

    media::reset_call_audio_buffers();
    media::clear_failed_rx_exports();
    rt.shutdown();
}

#[tokio::test]
async fn zalo_call_record_audio_retry_recovers_failed_export_after_call_teardown() {
    let _audio_lock = AUDIO_TEST_LOCK.lock().await;
    media::reset_call_audio_buffers();
    media::clear_failed_rx_exports();
    let ws = TempWorkspace::new("rec-retry-teardown");
    let ro_path = ws.dir.join("readonly_probe.bin");
    std::fs::write(&ro_path, b"probe").unwrap();

    media::set_active_media_call_owner(Some(6001), 701);
    media::start_call_audio_recording_for_call(6001, Some("u1".into()), false).unwrap();
    media::push_rx_audio_tap_samples_for_gen(701, &[0.25f32; 1600]);
    let mut ro_file = std::fs::File::open(&ro_path).unwrap();
    assert!(
        media::write_call_audio_recording_to_file_for_call_with_meta(
            Some(6001),
            Some("u1".into()),
            false,
            &mut ro_file,
            &ro_path,
            true,
            true,
        )
        .is_err()
    );

    media::reset_call_audio_buffers();

    let rt = make_test_runtime(
        McpConfig {
            bound_thread: Some("u1".into()),
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );
    let res = execute_tool(
        &rt,
        "zalo_call_record_audio",
        &json!({ "action": "retry", "call_id": 6001, "file_name": "recovered_6001.wav" }),
    )
    .await;
    assert!(!res.is_error, "retry failed: {}", res.json_payload);
    assert_eq!(res.json_payload["action"], "retry");
    assert_eq!(res.json_payload["call_id"], 6001);
    let saved = PathBuf::from(res.json_payload["file"]["path"].as_str().unwrap());
    assert!(std::fs::read(&saved).unwrap().starts_with(b"RIFF"));

    media::reset_call_audio_buffers();
    media::clear_failed_rx_exports();
    rt.shutdown();
}

#[tokio::test]
async fn zalo_call_record_audio_status_hides_other_thread_failed_exports_when_scoped() {
    let _audio_lock = AUDIO_TEST_LOCK.lock().await;
    media::reset_call_audio_buffers();
    media::clear_failed_rx_exports();
    let ws = TempWorkspace::new("rec-status-scope");
    let ro_path = ws.dir.join("readonly_probe.bin");
    std::fs::write(&ro_path, b"probe").unwrap();

    for (cid, tid, gen) in [(6101i64, "u1", 801u64), (6102i64, "u2", 802u64)] {
        media::set_active_media_call_owner(Some(cid), gen);
        media::start_call_audio_recording_for_call(cid, Some(tid.into()), false).unwrap();
        media::push_rx_audio_tap_samples_for_gen(gen, &[0.2f32; 800]);
        let mut ro_file = std::fs::File::open(&ro_path).unwrap();
        assert!(
            media::write_call_audio_recording_to_file_for_call_with_meta(
                Some(cid),
                Some(tid.into()),
                false,
                &mut ro_file,
                &ro_path,
                true,
                true,
            )
            .is_err()
        );
    }
    media::reset_call_audio_buffers();

    let rt = make_test_runtime(
        McpConfig {
            bound_thread: Some("u1".into()),
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );
    let res = execute_tool(
        &rt,
        "zalo_call_record_audio",
        &json!({ "action": "status" }),
    )
    .await;
    assert!(!res.is_error, "status err: {}", res.json_payload);
    let exports = res.json_payload["failed_exports"].as_array().unwrap();
    assert_eq!(exports.len(), 1);
    assert_eq!(exports[0]["call_id"], 6101);
    assert!(res.json_payload.get("global_failed_exports_ms").is_none());

    media::reset_call_audio_buffers();
    media::clear_failed_rx_exports();
    rt.shutdown();
}

#[tokio::test]
async fn zalo_call_status_redacts_audio_activity_when_call_is_outside_allowed_threads() {
    let _audio_lock = AUDIO_TEST_LOCK.lock().await;
    media::reset_call_audio_buffers();
    media::clear_failed_rx_exports();
    let ws = TempWorkspace::new("call-status-redact-audio");
    let rt = make_test_runtime(
        McpConfig {
            allowed_threads: Some(HashSet::from(["u_allow".into()])),
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );

    rt.ingest_call_event(CallEvent::IncomingCall {
        call_id: 9191,
        caller_id: "u_secret".into(),
        caller_name: "Secret".into(),
        is_video: false,
        is_group: false,
    });
    media::set_active_media_call_owner(Some(9191), 91);
    media::start_call_audio_recording_for_call(9191, Some("u_secret".into()), false).unwrap();
    assert_eq!(
        media::enqueue_call_audio_pcm_for_call(9191, &[0.3f32; 320]).unwrap(),
        320
    );
    assert_eq!(media::call_audio_queue_ms(), 20);

    let status = execute_tool(&rt, "zalo_call_status", &json!({})).await;
    assert!(!status.is_error, "status err: {}", status.json_payload);
    assert_eq!(status.json_payload["call_state"]["state"], "free");
    assert_eq!(
        status.json_payload["audio"]["is_remote_speaking"],
        json!(false)
    );
    assert_eq!(status.json_payload["audio"]["tx_queue_ms"], json!(0));
    assert_eq!(status.json_payload["audio"]["rx_recording"], json!(false));
    assert_eq!(status.json_payload["audio"]["rx_recorded_ms"], json!(0));

    media::reset_call_audio_buffers();
    media::clear_failed_rx_exports();
    rt.shutdown();
}

#[tokio::test]
async fn cancelled_reserved_dial_stays_rejected_after_more_than_64_cancellations() {
    use zalo_rust::call::MakeCallAckError;

    let ws = TempWorkspace::new("dial-cancel-retention-64");
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );

    let mut dial_ids = Vec::with_capacity(70);
    for _ in 0..70 {
        dial_ids.push(rt.call_bridge.reserve_dial_id());
    }
    for &id in &dial_ids {
        assert_eq!(rt.call_bridge.cancel_dial_ack(id).await, Ok(true));
    }

    let res = rt
        .call_bridge
        .make_call_with_reserved_id(dial_ids[0], "u1", "U1", None, false, false)
        .await;
    match res {
        Err(MakeCallAckError::Rejected(msg)) => {
            assert!(
                msg.contains("đã bị hủy trước khi khởi tạo"),
                "unexpected rejection reason: {msg}"
            );
        }
        other => panic!(
            "expected Rejected for cancelled dial ID {}, got {:?}",
            dial_ids[0], other
        ),
    }

    rt.shutdown();
}

#[tokio::test]
async fn pending_media_state_overlays_unlinked_call_and_clears_on_reject() {
    let _audio_lock = AUDIO_TEST_LOCK.lock().await;
    media::reset_call_audio_buffers();
    let ws = TempWorkspace::new("pending-media-sync");
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );

    rt.call_bridge
        .seed_active_call_for_test(SeedActiveCallParams {
            call_id: 5101,
            partner_id: "u1",
            is_caller: false,
            is_video: true,
            is_group: false,
            mic_enabled: true,
            cam_enabled: false,
        })
        .await;
    rt.ingest_call_event(CallEvent::StateChanged {
        state: "calling".into(),
        call_id: None,
        thread_id: Some("u1".into()),
    });

    let set_res = execute_tool(
        &rt,
        "zalo_call_set_media",
        &json!({ "is_on_mic": false, "is_on_cam": true }),
    )
    .await;
    assert!(!set_res.is_error, "err={}", set_res.json_payload);

    let (overlay_cs, _, _, redacted) =
        rt.filtered_call_view_redacted(rt.call_bridge.snapshot().await);
    assert!(!redacted);
    assert!(!overlay_cs.mic_on);
    assert!(overlay_cs.cam_on);

    rt.ingest_call_event(CallEvent::StateChanged {
        state: "in_call".into(),
        call_id: Some(5101),
        thread_id: Some("u1".into()),
    });
    let (adopted_cs, _, _, _) = rt.filtered_call_view_redacted(None);
    assert_eq!(adopted_cs.call_id, Some(5101));
    assert!(!adopted_cs.mic_on);
    assert!(adopted_cs.cam_on);

    rt.ingest_call_event(CallEvent::StateChanged {
        state: "free".into(),
        call_id: Some(5101),
        thread_id: Some("u1".into()),
    });
    rt.call_bridge
        .seed_active_call_for_test(SeedActiveCallParams {
            call_id: 5102,
            partner_id: "u1",
            is_caller: false,
            is_video: true,
            is_group: false,
            mic_enabled: true,
            cam_enabled: false,
        })
        .await;
    rt.ingest_call_event(CallEvent::StateChanged {
        state: "calling".into(),
        call_id: None,
        thread_id: Some("u1".into()),
    });
    let set_2 = execute_tool(
        &rt,
        "zalo_call_set_media",
        &json!({ "is_on_mic": false, "is_on_cam": true }),
    )
    .await;
    assert!(!set_2.is_error);
    rt.ingest_call_event(CallEvent::Rejected {
        code: -1,
        reason: "busy".into(),
        call_id: Some(5102),
        thread_id: Some("u1".into()),
    });
    rt.ingest_call_event(CallEvent::StateChanged {
        state: "in_call".into(),
        call_id: Some(5102),
        thread_id: Some("u1".into()),
    });
    let (after_reject, _, _, _) = rt.filtered_call_view_redacted(None);
    assert!(after_reject.mic_on);
    assert!(!after_reject.cam_on);

    rt.call_bridge.clear_active_call_for_test().await;
    rt.shutdown();
}

#[tokio::test]
async fn decline_call_dismisses_locally_when_remote_fails_and_teardown_helper_is_fail_closed() {
    use zalo_rust::call::{answer_teardown_commands, AnswerSignalProgress};

    let _audio_lock = AUDIO_TEST_LOCK.lock().await;
    media::reset_call_audio_buffers();
    let ws = TempWorkspace::new("answer-teardown");
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );

    rt.call_bridge
        .seed_active_call_for_test(SeedActiveCallParams {
            call_id: 5301,
            partner_id: "u1",
            is_caller: false,
            is_video: false,
            is_group: false,
            mic_enabled: true,
            cam_enabled: false,
        })
        .await;
    let res = rt.call_bridge.answer_call_for_ack(5301, false, false).await;
    assert!(
        res.is_err(),
        "decline with logged-out session must return Err"
    );
    assert!(
        rt.call_bridge.snapshot().await.is_none(),
        "local incoming call must still be dismissed immediately on decline"
    );

    assert_eq!(
        answer_teardown_commands(
            false,
            AnswerSignalProgress {
                attempted_402: true,
                ..AnswerSignalProgress::default()
            },
            true
        ),
        vec![409, 406, 402]
    );
    assert_eq!(
        answer_teardown_commands(
            false,
            AnswerSignalProgress {
                succeeded_402: true,
                ..AnswerSignalProgress::default()
            },
            false
        ),
        vec![409, 406]
    );
    assert_eq!(
        answer_teardown_commands(
            false,
            AnswerSignalProgress {
                attempted_402: true,
                ..AnswerSignalProgress::default()
            },
            false
        ),
        Vec::<i64>::new()
    );
    assert_eq!(
        answer_teardown_commands(
            true,
            AnswerSignalProgress {
                joined_12043: true,
                ..AnswerSignalProgress::default()
            },
            false
        ),
        vec![12438]
    );
    assert_eq!(
        answer_teardown_commands(
            true,
            AnswerSignalProgress {
                attempted_12043: true,
                joined_12436: true,
                ..AnswerSignalProgress::default()
            },
            true
        ),
        vec![12438, 12437]
    );
    assert_eq!(
        answer_teardown_commands(
            true,
            AnswerSignalProgress {
                joined_12436: true,
                ..AnswerSignalProgress::default()
            },
            false
        ),
        vec![12437]
    );
    assert_eq!(
        answer_teardown_commands(
            true,
            AnswerSignalProgress {
                attempted_12436: true,
                ..AnswerSignalProgress::default()
            },
            true
        ),
        vec![12437]
    );

    rt.shutdown();
}

#[tokio::test]
async fn read_only_allows_in_memory_capture_frame_but_blocks_save_to_disk() {
    let ws = TempWorkspace::new("ro-capture-frame");
    let dl_dir = ws.dir.join("dl");
    let rt = make_test_runtime(
        McpConfig {
            read_only: true,
            download_dir: dl_dir.clone(),
            ..McpConfig::default()
        },
        ws.db_path(),
    );

    rt.ingest_call_event(CallEvent::IncomingCall {
        call_id: 4243,
        caller_id: "u1".into(),
        caller_name: "An".into(),
        is_video: true,
        is_group: false,
    });
    rt.ingest_call_event(CallEvent::VideoFrame {
        call_id: Some(4243),
        key: "call_remote_video".into(),
        width: 2,
        height: 2,
        rgba: vec![255; 16],
    });

    let blocked = execute_tool(
        &rt,
        "zalo_call_capture_frame",
        &json!({ "source": "remote", "save_to_disk": true, "file_name": "blocked.png" }),
    )
    .await;
    assert!(blocked.is_error);
    assert!(blocked.json_payload["error"]
        .as_str()
        .unwrap()
        .contains("--mcp-read-only"));
    assert!(!dl_dir.join("blocked.png").exists());

    let allowed = execute_tool(
        &rt,
        "zalo_call_capture_frame",
        &json!({ "source": "remote", "save_to_disk": false }),
    )
    .await;
    assert!(
        !allowed.is_error,
        "in-memory capture_frame failed under read_only: {}",
        allowed.json_payload
    );
    assert!(allowed.json_payload["saved_path"].is_null());
    assert_eq!(allowed.content[1]["type"], "image");
    assert_eq!(allowed.content[1]["mimeType"], "image/png");
    let png_bytes = B64
        .decode(allowed.content[1]["data"].as_str().unwrap())
        .unwrap();
    assert!(png_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    rt.shutdown();
}

#[tokio::test]
async fn app_lock_blocks_voip_tools_and_active_calls_resource_with_minus_32001() {
    let ws = TempWorkspace::new("applock-voip");
    let lock_path = ws.dir.join("app_lock.json");
    let cfg_lock = AppLockConfig::create_enabled(PasscodeMode::Pin4, "1234").unwrap();
    cfg_lock.save_to_path(&lock_path).unwrap();

    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            app_lock_path: Some(lock_path),
            ..McpConfig::default()
        },
        ws.db_path(),
    );

    let st_resp = handle_mcp_message(
        &rt,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "zalo_call_status", "arguments": {} }
        }),
    )
    .await
    .unwrap();
    assert_eq!(st_resp["error"]["code"], -32001);

    let start_resp = handle_mcp_message(
        &rt,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": { "name": "zalo_call_start", "arguments": { "partner_id": "u1" } }
        }),
    )
    .await
    .unwrap();
    assert_eq!(start_resp["error"]["code"], -32001);

    let res_resp = handle_mcp_message(
        &rt,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "resources/read",
            "params": { "uri": "zalo://calls/active" }
        }),
    )
    .await
    .unwrap();
    assert_eq!(res_resp["error"]["code"], -32001);
    rt.shutdown();
}

#[tokio::test]
async fn replace_session_clears_seeded_call_video_frames_audio_buffers_and_virtual_video() {
    let _audio_lock = AUDIO_TEST_LOCK.lock().await;
    media::reset_call_audio_buffers();
    media::clear_failed_rx_exports();
    media::set_virtual_video_source(None);

    let ws = TempWorkspace::new("replace-session-voip");
    let rt = make_test_runtime(
        McpConfig {
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        ws.db_path(),
    );

    rt.call_bridge
        .seed_active_call_for_test(SeedActiveCallParams {
            call_id: 7777,
            partner_id: "u1",
            is_caller: false,
            is_video: true,
            is_group: false,
            mic_enabled: true,
            cam_enabled: true,
        })
        .await;
    rt.ingest_call_event(CallEvent::IncomingCall {
        call_id: 7777,
        caller_id: "u1".into(),
        caller_name: "An".into(),
        is_video: true,
        is_group: false,
    });
    rt.ingest_call_event(CallEvent::VideoFrame {
        call_id: Some(7777),
        key: "call_remote_video".into(),
        width: 2,
        height: 2,
        rgba: vec![255; 16],
    });
    media::set_virtual_video_source(Some("/tmp/fake_virtual_cam.png"));
    assert_eq!(
        media::enqueue_call_audio_pcm_for_call(7777, &[0.25f32; 320]).unwrap(),
        320
    );
    media::start_call_audio_recording_for_call(7777, Some("u1".into()), false).unwrap();

    assert!(rt.call_bridge.snapshot().await.is_some());
    assert!(!rt.video_frames.read().unwrap().is_empty());
    assert_eq!(media::call_audio_queue_ms(), 20);
    assert!(media::call_audio_recording_status().0);
    assert!(media::virtual_video_source().is_some());

    rt.replace_session(Session::new(false, false, false).unwrap())
        .await;

    assert!(rt.call_bridge.snapshot().await.is_none());
    let cs = rt.call_state.read().unwrap().clone();
    assert_eq!(cs.state, "free");
    assert!(cs.call_id.is_none());
    assert!(rt.video_frames.read().unwrap().is_empty());
    assert_eq!(media::call_audio_queue_ms(), 0);
    assert!(!media::call_audio_recording_status().0);
    assert!(media::virtual_video_source().is_none());

    media::reset_call_audio_buffers();
    media::clear_failed_rx_exports();
    rt.shutdown();
}

#[tokio::test]
async fn typed_bound_thread_redacts_opposite_type_call_and_tags_call_state_changed_is_group() {
    let ws = TempWorkspace::new("typed-thread-voip");
    let db = ws.db_path();
    {
        let mut st = MessageStore::open(&db).unwrap();
        st.upsert_thread(&StoredThread {
            thread_id: "1001".into(),
            name: "Direct 1001".into(),
            is_group: false,
            last_ts: 1000,
            ..Default::default()
        })
        .unwrap();
    }

    let rt = make_test_runtime(
        McpConfig {
            bound_thread: Some("1001".into()),
            download_dir: ws.dir.join("dl"),
            ..McpConfig::default()
        },
        db,
    );

    rt.ingest_call_event(CallEvent::IncomingCall {
        call_id: 8801,
        caller_id: "1001".into(),
        caller_name: "Group 1001".into(),
        is_video: false,
        is_group: true,
    });
    let redacted_st = execute_tool(&rt, "zalo_call_status", &json!({})).await;
    assert!(!redacted_st.is_error);
    assert_eq!(redacted_st.json_payload["call_state"]["state"], "free");
    assert!(redacted_st.json_payload["call_state"]["call_id"].is_null());

    rt.ingest_call_event(CallEvent::IncomingCall {
        call_id: 8802,
        caller_id: "1001".into(),
        caller_name: "Direct 1001".into(),
        is_video: false,
        is_group: false,
    });
    rt.ingest_call_event(CallEvent::StateChanged {
        state: "in_call".into(),
        call_id: Some(8802),
        thread_id: Some("1001".into()),
    });
    let direct_evs = rt.events.events_since(0, None, None, 100);
    let state_ev = direct_evs
        .iter()
        .find(|e| e.kind == "call_state_changed" && e.data.get("call_id") == Some(&json!(8802)))
        .expect("direct call_state_changed event emitted");
    assert_eq!(state_ev.is_group, Some(false));
    assert_eq!(state_ev.data["is_group"], json!(false));
    assert!(
        !direct_evs
            .iter()
            .any(|e| e.data.get("call_id") == Some(&json!(8801))),
        "opposite-type group call must not emit event"
    );
    rt.shutdown();

    let ws_grp = TempWorkspace::new("typed-thread-voip-grp");
    let rt_grp = make_test_runtime(
        McpConfig {
            bound_thread: Some("group_999".into()),
            download_dir: ws_grp.dir.join("dl"),
            ..McpConfig::default()
        },
        ws_grp.db_path(),
    );
    rt_grp.ingest_call_event(CallEvent::IncomingCall {
        call_id: 8803,
        caller_id: "999".into(),
        caller_name: "Direct 999".into(),
        is_video: false,
        is_group: false,
    });
    let grp_redacted = execute_tool(&rt_grp, "zalo_call_status", &json!({})).await;
    assert_eq!(grp_redacted.json_payload["call_state"]["state"], "free");

    rt_grp.ingest_call_event(CallEvent::IncomingCall {
        call_id: 8804,
        caller_id: "999".into(),
        caller_name: "Group 999".into(),
        is_video: false,
        is_group: true,
    });
    rt_grp.ingest_call_event(CallEvent::StateChanged {
        state: "in_call".into(),
        call_id: Some(8804),
        thread_id: Some("999".into()),
    });
    let grp_evs = rt_grp.events.events_since(0, None, None, 100);
    let grp_state_ev = grp_evs
        .iter()
        .find(|e| e.kind == "call_state_changed" && e.data.get("call_id") == Some(&json!(8804)))
        .expect("group call_state_changed event emitted");
    assert_eq!(grp_state_ev.is_group, Some(true));
    assert_eq!(grp_state_ev.data["is_group"], json!(true));
    rt_grp.shutdown();
}
