//! End-to-end integration tests for the `ctdozlite` MCP stdio binary and local HTTP/SSE transport.

use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;

use zalo_rust::api_mcp::{
    handle_http_stream, handle_mcp_request_bound, serve_http_on_listener, McpConfig, McpRuntime,
};
use zalo_rust::session::{LoginInfo, Session};
use zalo_rust::store::{MessageStore, StoredMessage, StoredThread};
use zalo_rust::thread_script;

static E2E_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempFixture(PathBuf);

impl TempFixture {
    fn new(tag: &str) -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let seq = E2E_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "ctdozlite-mcp-e2e-{tag}-{}-{nonce}-{seq}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn wait_child_with_timeout(child: &mut std::process::Child, timeout: Duration) -> Output {
    let mut stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");
    let out_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let err_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf);
        buf
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait().expect("poll child status") {
            Some(st) => break st,
            None => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let out = out_handle.join().unwrap_or_default();
                    let err = err_handle.join().unwrap_or_default();
                    panic!(
                        "child process timed out after {:?}; stdout={:?}; stderr={:?}",
                        timeout,
                        String::from_utf8_lossy(&out),
                        String::from_utf8_lossy(&err)
                    );
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    };

    Output {
        status,
        stdout: out_handle.join().unwrap_or_default(),
        stderr: err_handle.join().unwrap_or_default(),
    }
}

async fn read_http_response<S: tokio::io::AsyncRead + Unpin>(
    stream: &mut S,
    deadline: Duration,
) -> (u16, String, String) {
    tokio::time::timeout(deadline, async {
        let mut raw = Vec::new();
        let mut tmp = [0u8; 4096];
        let header_end = loop {
            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos;
            }
            let n = stream.read(&mut tmp).await.unwrap();
            assert!(n > 0, "EOF before HTTP headers");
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
            assert!(
                n > 0,
                "unexpected EOF reading HTTP body: read {} of {} content-length bytes",
                raw.len().saturating_sub(body_start),
                cl
            );
            raw.extend_from_slice(&tmp[..n]);
        }
        let body = String::from_utf8_lossy(&raw[body_start..body_start + cl]).to_string();
        (status, head, body)
    })
    .await
    .expect("timed out reading HTTP response")
}

async fn send_http(addr: std::net::SocketAddr, req: &str) -> (u16, String, String) {
    let io_timeout = Duration::from_secs(5);
    let mut stream = tokio::time::timeout(io_timeout, TcpStream::connect(addr))
        .await
        .expect("timed out connecting loopback HTTP")
        .expect("connect loopback HTTP");
    tokio::time::timeout(io_timeout, stream.write_all(req.as_bytes()))
        .await
        .expect("timed out writing HTTP request")
        .unwrap();
    tokio::time::timeout(io_timeout, stream.flush())
        .await
        .expect("timed out flushing HTTP request")
        .unwrap();

    read_http_response(&mut stream, io_timeout).await
}

fn extract_http_header(head: &str, name: &str) -> Option<String> {
    head.lines().find_map(|line| {
        let (k, v) = line.split_once(':')?;
        if k.trim().eq_ignore_ascii_case(name) {
            Some(v.trim().to_string())
        } else {
            None
        }
    })
}

async fn init_mcp_http_session(addr: std::net::SocketAddr, host: &str, token: &str) -> String {
    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 9001,
        "method": "initialize",
        "params": { "protocolVersion": "2025-03-26" }
    })
    .to_string();
    let (st, head, _) = send_http(
        addr,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            init_req.len(),
            init_req
        ),
    )
    .await;
    assert_eq!(st, 200, "initialize failed with status {st}, head={head}");
    extract_http_header(&head, "mcp-session-id")
        .expect("initialize response must return Mcp-Session-Id")
}

fn seed_http_fixture_db(db_path: &str) {
    let mut st = MessageStore::open(db_path).unwrap();
    st.upsert_thread(&StoredThread {
        thread_id: "u_allow".into(),
        name: "Khách VIP".into(),
        is_group: false,
        last_ts: 1000,
        ..Default::default()
    })
    .unwrap();
    st.upsert_thread(&StoredThread {
        thread_id: "u_block".into(),
        name: "Riêng tư".into(),
        is_group: false,
        last_ts: 2000,
        ..Default::default()
    })
    .unwrap();
    st.upsert_message(&StoredMessage {
        msg_id: "m_ok".into(),
        thread_id: "u_allow".into(),
        sender_id: "u_allow".into(),
        sender_name: "VIP".into(),
        text: "Nhận dự toán tháng 5".into(),
        msg_type: "chat.text".into(),
        ts: 1000,
        is_outgoing: false,
        raw_json: "{}".into(),
    })
    .unwrap();
    st.upsert_message(&StoredMessage {
        msg_id: "m_hide".into(),
        thread_id: "u_block".into(),
        sender_id: "u_block".into(),
        sender_name: "Riêng tư".into(),
        text: "Bí mật không thuộc phạm vi".into(),
        msg_type: "chat.text".into(),
        ts: 2000,
        is_outgoing: false,
        raw_json: "{}".into(),
    })
    .unwrap();
}

struct LoopbackHttpHarness {
    _fixture: TempFixture,
    rt: Arc<McpRuntime>,
    addr: std::net::SocketAddr,
    srv: tokio::task::JoinHandle<()>,
}

impl LoopbackHttpHarness {
    async fn start(tag: &str, read_only: bool) -> Self {
        let fixture = TempFixture::new(tag);
        let db_path = fixture.0.join("e2e.db").display().to_string();
        seed_http_fixture_db(&db_path);

        let mut allowed = HashSet::new();
        allowed.insert("u_allow".into());
        let cfg = McpConfig {
            read_only,
            api_token: Some("tok-e2e".into()),
            allowed_threads: Some(allowed),
            download_dir: fixture.0.join("downloads"),
            autoreply_rules_path: Some(fixture.0.join("autoreply_rules.json")),
            app_lock_path: Some(fixture.0.join("app_lock.json")),
            ..McpConfig::default()
        };

        let sess = Session::new(false, false, false).unwrap();
        let rt = McpRuntime::new(Arc::new(Mutex::new(sess)), db_path, cfg);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let rt_srv = Arc::clone(&rt);
        let srv = tokio::spawn(async move {
            let _ = serve_http_on_listener(rt_srv, listener).await;
        });

        Self {
            _fixture: fixture,
            rt,
            addr,
            srv,
        }
    }

    async fn shutdown(self) {
        self.rt.shutdown();
        let _ = tokio::time::timeout(Duration::from_secs(2), self.srv).await;
    }
}

#[test]
fn stdio_binary_emits_only_valid_jsonrpc_when_started_in_dev_mode() {
    let fixture = TempFixture::new("stdio");
    let data_dir = fixture.0.join("data");
    std::fs::create_dir_all(&data_dir).unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_ctdozlite"))
        .args([
            "--data-dir",
            data_dir.to_str().unwrap(),
            "--mcp",
            "--dev",
            "--mcp-no-bg-sync",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn ctdozlite --mcp --dev --mcp-no-bg-sync");

    {
        let mut stdin = child.stdin.take().expect("piped stdin");
        let requests = [
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"zalo_status","arguments":{}}}"#,
        ];
        for line in requests {
            writeln!(stdin, "{line}").expect("write json-rpc line");
        }
        stdin.flush().expect("flush stdin");
    }

    let output = wait_child_with_timeout(&mut child, Duration::from_secs(10));
    let stderr_str = String::from_utf8_lossy(&output.stderr);
    let stdout_str = String::from_utf8_lossy(&output.stdout);

    assert!(
        output.status.success(),
        "ctdozlite --mcp exited non-zero ({:?}): stderr={stderr_str}",
        output.status.code()
    );
    assert!(
        stderr_str.contains("[DEV MODE ACTIVATED]"),
        "expected dev diagnostic banner on stderr, got: {stderr_str}"
    );

    let mut responses = Vec::new();
    for (idx, line) in stdout_str.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parsed: Value = serde_json::from_str(trimmed).unwrap_or_else(|e| {
            panic!("stdout line {idx} is not valid JSON-RPC ({e}): {trimmed:?}")
        });
        assert_eq!(parsed["jsonrpc"], "2.0");
        responses.push(parsed);
    }

    assert_eq!(
        responses.len(),
        3,
        "expected 3 JSON-RPC responses (notification must yield none), got stdout: {stdout_str}"
    );

    let init = responses.iter().find(|r| r["id"] == 1).unwrap();
    assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(init["result"]["serverInfo"]["name"], "ctdozlite-mcp");

    let list = responses.iter().find(|r| r["id"] == 2).unwrap();
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 41);
    assert!(tools.iter().any(|t| t["name"] == "zalo_privacy"));
    assert!(tools.iter().any(|t| t["name"] == "zalo_call_start"));
    assert!(tools.iter().any(|t| t["name"] == "zalo_call_capture_frame"));

    let status_call = responses.iter().find(|r| r["id"] == 3).unwrap();
    assert_eq!(status_call["result"]["isError"], false);
    assert_eq!(status_call["result"]["content"][0]["type"], "text");
    let status_payload: Value = serde_json::from_str(
        status_call["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(status_payload["app"], "ctdozlite");
    assert_eq!(status_payload["guardrails"]["background_sync"], false);
}

#[tokio::test]
async fn privacy_setting_persists_when_enabled_via_bound_mcp_request() {
    let fixture = TempFixture::new("bound-privacy");
    let db_path = fixture.0.join("bound.db").display().to_string();
    {
        let mut st = MessageStore::open(&db_path).unwrap();
        st.upsert_thread(&StoredThread {
            thread_id: "t_bound".into(),
            name: "Bound".into(),
            is_group: false,
            last_ts: 1000,
            ..Default::default()
        })
        .unwrap();
    }

    let sess = Arc::new(Mutex::new(Session::new(false, false, false).unwrap()));
    let bound = Some("t_bound".to_string());

    let priv_off = handle_mcp_request_bound(
        &sess,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "zalo_privacy",
                "arguments": { "action": "status", "thread_id": "t_bound" }
            }
        }),
        &db_path,
        &bound,
    )
    .await
    .unwrap();
    assert_eq!(priv_off["result"]["isError"], false);
    let off_json: Value =
        serde_json::from_str(priv_off["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(off_json["llm_read_attachments"], false);

    let priv_on = handle_mcp_request_bound(
        &sess,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "zalo_privacy",
                "arguments": { "action": "on", "thread_id": "t_bound" }
            }
        }),
        &db_path,
        &bound,
    )
    .await
    .unwrap();
    assert_eq!(priv_on["result"]["isError"], false);
    let on_json: Value =
        serde_json::from_str(priv_on["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(on_json["llm_read_attachments"], true);

    let readback = handle_mcp_request_bound(
        &sess,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "zalo_privacy",
                "arguments": { "action": "status", "thread_id": "t_bound" }
            }
        }),
        &db_path,
        &bound,
    )
    .await
    .unwrap();
    assert_eq!(readback["result"]["isError"], false);
    let rb_json: Value =
        serde_json::from_str(readback["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(rb_json["llm_read_attachments"], true);

    let st = MessageStore::open(&db_path).unwrap();
    assert!(thread_script::privacy_allowed(&st, "t_bound"));
}

#[tokio::test]
async fn bound_mode_allows_group_alias_with_group_prefix() {
    let fixture = TempFixture::new("bound-group-alias");
    let db_path = fixture.0.join("bound.db").display().to_string();
    {
        let mut st = MessageStore::open(&db_path).unwrap();
        st.upsert_thread(&StoredThread {
            thread_id: "group_12345".into(),
            name: "Group Bound".into(),
            is_group: true,
            last_ts: 1000,
            ..Default::default()
        })
        .unwrap();
    }

    let sess = Arc::new(Mutex::new(Session::new(false, false, false).unwrap()));
    let bound = Some("group_12345".to_string());

    let g_alias_ok = handle_mcp_request_bound(
        &sess,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "zalo_get_messages",
                "arguments": { "thread_id": "g12345" }
            }
        }),
        &db_path,
        &bound,
    )
    .await
    .unwrap();
    assert_eq!(g_alias_ok["result"]["isError"], false);
}

#[tokio::test]
async fn bound_group_rejects_bare_numeric_direct_and_allows_explicit_group() {
    let fixture = TempFixture::new("bound-group-typed");
    let db_path = fixture.0.join("bound.db").display().to_string();
    let sess = Arc::new(Mutex::new(Session::new(false, false, false).unwrap()));
    let bound = Some("g12345".to_string());

    let bare_direct = handle_mcp_request_bound(
        &sess,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "zalo_get_messages",
                "arguments": { "thread_id": "12345" }
            }
        }),
        &db_path,
        &bound,
    )
    .await
    .unwrap();
    assert_eq!(bare_direct["result"]["isError"], true);
    assert!(bare_direct["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("wrong_thread:"));

    let explicit_group = handle_mcp_request_bound(
        &sess,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "zalo_get_messages",
                "arguments": { "thread_id": "12345", "is_group": true }
            }
        }),
        &db_path,
        &bound,
    )
    .await
    .unwrap();
    assert_eq!(explicit_group["result"]["isError"], false);
}

#[tokio::test]
async fn bound_direct_rejects_group_flag_and_group_alias() {
    let fixture = TempFixture::new("bound-direct-typed");
    let db_path = fixture.0.join("bound.db").display().to_string();
    let sess = Arc::new(Mutex::new(Session::new(false, false, false).unwrap()));
    let bound = Some("12345".to_string());

    let group_flag = handle_mcp_request_bound(
        &sess,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "zalo_get_messages",
                "arguments": { "thread_id": "12345", "is_group": true }
            }
        }),
        &db_path,
        &bound,
    )
    .await
    .unwrap();
    assert_eq!(group_flag["result"]["isError"], true);
    assert!(group_flag["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("wrong_thread:"));

    let group_alias = handle_mcp_request_bound(
        &sess,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "zalo_get_messages",
                "arguments": { "thread_id": "g12345" }
            }
        }),
        &db_path,
        &bound,
    )
    .await
    .unwrap();
    assert_eq!(group_alias["result"]["isError"], true);
    assert!(group_alias["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("wrong_thread:"));
}

#[tokio::test]
async fn bound_mode_blocks_foreign_thread_messages() {
    let fixture = TempFixture::new("bound-foreign-msg");
    let db_path = fixture.0.join("bound.db").display().to_string();
    let sess = Arc::new(Mutex::new(Session::new(false, false, false).unwrap()));
    let bound = Some("group_12345".to_string());

    let wrong_tid = handle_mcp_request_bound(
        &sess,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "zalo_get_messages",
                "arguments": { "thread_id": "t_other" }
            }
        }),
        &db_path,
        &bound,
    )
    .await
    .unwrap();
    assert_eq!(wrong_tid["result"]["isError"], true);
    assert!(wrong_tid["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("wrong_thread:"));
}

#[tokio::test]
async fn bound_mode_blocks_global_search() {
    let fixture = TempFixture::new("bound-search");
    let db_path = fixture.0.join("bound.db").display().to_string();
    let sess = Arc::new(Mutex::new(Session::new(false, false, false).unwrap()));
    let bound = Some("group_12345".to_string());

    let blocked_search = handle_mcp_request_bound(
        &sess,
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "zalo_search_messages",
                "arguments": { "query": "test" }
            }
        }),
        &db_path,
        &bound,
    )
    .await
    .unwrap();
    assert_eq!(blocked_search["result"]["isError"], true);
    assert!(blocked_search["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("wrong_thread:"));
}

#[tokio::test]
async fn bound_mode_blocks_autoreply_resource() {
    let fixture = TempFixture::new("bound-autoreply");
    let db_path = fixture.0.join("bound.db").display().to_string();
    let sess = Arc::new(Mutex::new(Session::new(false, false, false).unwrap()));
    let bound = Some("group_12345".to_string());

    let blocked_autoreply_res = handle_mcp_request_bound(
        &sess,
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "resources/read",
            "params": { "uri": "zalo://autoreply" }
        }),
        &db_path,
        &bound,
    )
    .await
    .unwrap();
    assert_eq!(blocked_autoreply_res["error"]["code"], -32602);
    assert!(blocked_autoreply_res["error"]["message"]
        .as_str()
        .unwrap()
        .contains("wrong_thread:"));
}

#[tokio::test]
async fn bound_mode_blocks_cross_thread_friend_management() {
    let fixture = TempFixture::new("bound-friends");
    let db_path = fixture.0.join("bound.db").display().to_string();
    let sess = Arc::new(Mutex::new(Session::new(false, false, false).unwrap()));
    let bound = Some("group_12345".to_string());

    let blocked_friend = handle_mcp_request_bound(
        &sess,
        &json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "zalo_manage_friend",
                "arguments": { "action": "send_request", "user_id": "u_foreign" }
            }
        }),
        &db_path,
        &bound,
    )
    .await
    .unwrap();
    assert_eq!(blocked_friend["result"]["isError"], true);
    assert!(blocked_friend["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("wrong_thread:"));
}

#[tokio::test]
async fn bound_mode_blocks_phone_lookup() {
    let fixture = TempFixture::new("bound-phone");
    let db_path = fixture.0.join("bound.db").display().to_string();
    let sess = Arc::new(Mutex::new(Session::new(false, false, false).unwrap()));
    let bound = Some("group_12345".to_string());

    let blocked_phone = handle_mcp_request_bound(
        &sess,
        &json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "zalo_find_user_by_phone",
                "arguments": { "phone": "0912345678" }
            }
        }),
        &db_path,
        &bound,
    )
    .await
    .unwrap();
    assert_eq!(blocked_phone["result"]["isError"], true);
    assert!(blocked_phone["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("wrong_thread:"));
}

#[tokio::test]
async fn qr_login_rejects_when_invoked_on_single_request_wrapper() {
    let sess = Arc::new(Mutex::new(Session::new(false, false, false).unwrap()));
    let res = handle_mcp_request_bound(
        &sess,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "zalo_login_qr_start", "arguments": {} }
        }),
        "",
        &None,
    )
    .await
    .unwrap();
    assert_eq!(res["result"]["isError"], true);
    assert!(res["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("single-request"));
}

#[tokio::test]
async fn call_start_rejects_when_invoked_on_single_request_wrapper() {
    let sess = Arc::new(Mutex::new(Session::new(false, false, false).unwrap()));
    let res = handle_mcp_request_bound(
        &sess,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "zalo_call_start", "arguments": { "partner_id": "u1" } }
        }),
        "",
        &None,
    )
    .await
    .unwrap();
    assert_eq!(res["result"]["isError"], true);
    assert!(res["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("single-request"));
}

#[tokio::test]
async fn serve_http_on_listener_refuses_empty_api_token() {
    let fixture = TempFixture::new("http-notoken");
    let cfg = McpConfig {
        api_token: Some("   ".into()),
        download_dir: fixture.0.join("dl"),
        app_lock_path: Some(fixture.0.join("app_lock.json")),
        ..McpConfig::default()
    };
    let sess = Session::new(false, false, false).unwrap();
    let rt = McpRuntime::new(
        Arc::new(Mutex::new(sess)),
        fixture.0.join("d.db").display().to_string(),
        cfg,
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let res = tokio::time::timeout(
        Duration::from_secs(5),
        serve_http_on_listener(Arc::clone(&rt), listener),
    )
    .await;
    rt.shutdown();
    let err = res
        .expect("serve_http_on_listener should reject empty token without hanging")
        .unwrap_err();
    assert!(err.to_string().contains("CTDOZLITE_API_TOKEN"));
}

#[tokio::test]
async fn http_rejects_non_localhost_host_header_with_403() {
    let h = LoopbackHttpHarness::start("http-host", true).await;
    let (st, _, _) = send_http(
        h.addr,
        "GET /api/v1/status HTTP/1.1\r\nHost: evil.invalid\r\nAuthorization: Bearer tok-e2e\r\n\r\n",
    )
    .await;
    assert_eq!(st, 403);
    h.shutdown().await;
}

#[tokio::test]
async fn http_rejects_disallowed_origin_header_with_403() {
    let h = LoopbackHttpHarness::start("http-origin", true).await;
    let (st, _, _) = send_http(
        h.addr,
        &format!(
            "GET /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: https://evil.attacker.example\r\nAuthorization: Bearer tok-e2e\r\n\r\n",
            h.addr.port()
        ),
    )
    .await;
    assert_eq!(st, 403);
    h.shutdown().await;
}

#[tokio::test]
async fn http_allows_localhost_options_preflight_before_bearer_auth() {
    let h = LoopbackHttpHarness::start("http-cors", true).await;
    let (st, head, _) = send_http(
        h.addr,
        &format!(
            "OPTIONS /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nOrigin: http://localhost:3000\r\nAccess-Control-Request-Method: POST\r\n\r\n",
            h.addr.port()
        ),
    )
    .await;
    assert_eq!(st, 204);
    assert!(head
        .to_ascii_lowercase()
        .contains("access-control-allow-origin: http://localhost:3000"));
    h.shutdown().await;
}

#[tokio::test]
async fn http_rejects_missing_bearer_token_with_401() {
    let h = LoopbackHttpHarness::start("http-unauth", true).await;
    let (st, _, _) = send_http(
        h.addr,
        &format!(
            "GET /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n\r\n",
            h.addr.port()
        ),
    )
    .await;
    assert_eq!(st, 401);
    h.shutdown().await;
}

#[tokio::test]
async fn http_status_reports_read_only_and_blocks_send_with_403() {
    let h = LoopbackHttpHarness::start("http-ro", true).await;
    let (st_ok, _, status_body) = send_http(
        h.addr,
        &format!(
            "GET /api/v1/status HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer tok-e2e\r\n\r\n",
            h.addr.port()
        ),
    )
    .await;
    assert_eq!(st_ok, 200);
    let status_json: Value = serde_json::from_str(&status_body).unwrap();
    assert_eq!(status_json["guardrails"]["read_only"], true);

    let send_payload = r#"{"to_id":"u_allow","text":"test"}"#;
    let (st_ro, _, _) = send_http(
        h.addr,
        &format!(
            "POST /api/v1/messages/send HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer tok-e2e\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            h.addr.port(),
            send_payload.len(),
            send_payload
        ),
    )
    .await;
    assert_eq!(st_ro, 403);
    h.shutdown().await;
}

#[tokio::test]
async fn http_mcp_negotiates_protocol_and_returns_session_header() {
    let h = LoopbackHttpHarness::start("http-init", true).await;
    let init_req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": { "protocolVersion": "2025-03-26" }
    })
    .to_string();
    let (st_init, head_init, body_init) = send_http(
        h.addr,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: localhost:{}\r\nAuthorization: Bearer tok-e2e\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            h.addr.port(),
            init_req.len(),
            init_req
        ),
    )
    .await;
    assert_eq!(st_init, 200);
    assert!(head_init.to_ascii_lowercase().contains("mcp-session-id:"));
    let init_json: Value = serde_json::from_str(&body_init).unwrap();
    assert_eq!(init_json["result"]["protocolVersion"], "2025-03-26");
    h.shutdown().await;
}

fn seed_bulk_allow_messages(db_path: &str, count: usize) {
    let mut st = MessageStore::open(db_path).unwrap();
    for i in 0..count {
        st.upsert_message(&StoredMessage {
            msg_id: format!("bulk_{i}"),
            thread_id: "u_allow".into(),
            sender_id: "u_allow".into(),
            sender_name: "VIP".into(),
            text: format!("tin nhan thu {i}"),
            msg_type: "chat.text".into(),
            ts: 10_000 + i as i64,
            is_outgoing: false,
            raw_json: "{}".into(),
        })
        .unwrap();
    }
}

#[tokio::test]
async fn http_search_excludes_newer_blocked_messages_under_scope() {
    let h = LoopbackHttpHarness::start("http-search-scope", true).await;
    seed_bulk_allow_messages(&h.rt.db_path, 600);
    {
        let mut st = MessageStore::open(&h.rt.db_path).unwrap();
        st.upsert_message(&StoredMessage {
            msg_id: "m_hide_newest".into(),
            thread_id: "u_block".into(),
            sender_id: "u_block".into(),
            sender_name: "Riêng tư".into(),
            text: "tin nhan moi nhat can an".into(),
            msg_type: "chat.text".into(),
            ts: 20_000,
            is_outgoing: false,
            raw_json: "{}".into(),
        })
        .unwrap();
    }

    let host = format!("localhost:{}", h.addr.port());
    let sid = init_mcp_http_session(h.addr, &host, "tok-e2e").await;
    let search_req = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {
            "name": "zalo_search_messages",
            "arguments": { "query": "" }
        }
    })
    .to_string();
    let (st_search, _, body_search) = send_http(
        h.addr,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer tok-e2e\r\nMcp-Session-Id: {sid}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            search_req.len(),
            search_req
        ),
    )
    .await;
    assert_eq!(st_search, 200);
    let search_rpc: Value = serde_json::from_str(&body_search).unwrap();
    let text = search_rpc["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("u_allow"));
    assert!(!text.contains("u_block"));
    assert!(!text.contains("m_hide_newest"));
    h.shutdown().await;
}

#[tokio::test]
async fn http_get_thread_messages_uses_default_limit_100() {
    let h = LoopbackHttpHarness::start("http-default-limit", true).await;
    seed_bulk_allow_messages(&h.rt.db_path, 150);

    let (st_def, _, body_def) = send_http(
        h.addr,
        &format!(
            "GET /api/v1/threads/u_allow/messages HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer tok-e2e\r\n\r\n",
            h.addr.port()
        ),
    )
    .await;
    assert_eq!(st_def, 200);
    let def_json: Value = serde_json::from_str(&body_def).unwrap();
    assert_eq!(def_json["count"], 100);
    h.shutdown().await;
}

#[tokio::test]
async fn http_export_rejects_malformed_json_body_with_400() {
    let h = LoopbackHttpHarness::start("http-export-badjson", true).await;
    let bad_body = "{not-valid-json";
    let (st_bad_exp, _, _) = send_http(
        h.addr,
        &format!(
            "POST /api/v1/export HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer tok-e2e\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            h.addr.port(),
            bad_body.len(),
            bad_body
        ),
    )
    .await;
    assert_eq!(st_bad_exp, 400);
    h.shutdown().await;
}

#[tokio::test]
async fn http_export_rejects_non_string_and_whitespace_thread_id_with_400() {
    let h = LoopbackHttpHarness::start("http-export-badtid", true).await;

    for payload in [r#"{"thread_id":123}"#, r#"{"thread_id":"   "}"#] {
        let (st, _, _) = send_http(
            h.addr,
            &format!(
                "POST /api/v1/export HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer tok-e2e\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                h.addr.port(),
                payload.len(),
                payload
            ),
        )
        .await;
        assert_eq!(st, 400, "expected 400 for payload {payload}");
    }

    let (st_q, _, _) = send_http(
        h.addr,
        &format!(
            "GET /api/v1/export?thread_id= HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer tok-e2e\r\n\r\n",
            h.addr.port()
        ),
    )
    .await;
    assert_eq!(st_q, 400);
    h.shutdown().await;
}

#[tokio::test]
async fn http_export_single_thread_supports_limit_over_500() {
    let h = LoopbackHttpHarness::start("http-export-600", true).await;
    seed_bulk_allow_messages(&h.rt.db_path, 600);

    let exp_req = r#"{"thread_id":"u_allow","limit":600,"format":"json"}"#;
    let (st_exp, _, body_exp) = send_http(
        h.addr,
        &format!(
            "POST /api/v1/export HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer tok-e2e\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            h.addr.port(),
            exp_req.len(),
            exp_req
        ),
    )
    .await;
    assert_eq!(st_exp, 200);
    let exp_json: Value = serde_json::from_str(&body_exp).unwrap();
    assert_eq!(exp_json["count"], 600);
    h.shutdown().await;
}

#[tokio::test]
async fn http_autoreply_rejects_whitespace_padded_ids_with_400() {
    let h = LoopbackHttpHarness::start("http-autoreply-wsid", false).await;
    let payload = json!({
        "rules": [{
            "id": " padded ",
            "keyword": "hi",
            "match_mode": "contains",
            "reply_text": "hello",
            "enabled": true,
            "scope": "all"
        }]
    })
    .to_string();
    let (st, _, _) = send_http(
        h.addr,
        &format!(
            "POST /api/v1/autoreply HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer tok-e2e\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            h.addr.port(),
            payload.len(),
            payload
        ),
    )
    .await;
    assert_eq!(st, 400);
    h.shutdown().await;
}

static AUTOREPLY_CWD_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test]
async fn autoreply_rest_replace_recovers_corrupt_file() {
    struct CwdRestore {
        orig: PathBuf,
    }
    impl Drop for CwdRestore {
        fn drop(&mut self) {
            let _ = std::env::set_current_dir(&self.orig);
        }
    }

    let _cwd_lock = AUTOREPLY_CWD_LOCK.lock().await;
    let fixture = TempFixture::new("autoreply-corrupt-replace");
    let orig = std::env::current_dir().unwrap();
    let _cwd_guard = CwdRestore { orig };
    std::env::set_current_dir(&fixture.0).unwrap();

    let db_path = fixture.0.join("e2e.db").display().to_string();
    seed_http_fixture_db(&db_path);
    let mut allowed = HashSet::new();
    allowed.insert("u_allow".into());
    let cfg = McpConfig {
        api_token: Some("tok-e2e".into()),
        allowed_threads: Some(allowed),
        download_dir: fixture.0.join("downloads"),
        use_disk_thread_cache: false,
        app_lock_path: Some(fixture.0.join("app_lock.json")),
        ..McpConfig::default()
    };
    let sess = Session::new(false, false, false).unwrap();
    let rt = McpRuntime::new(Arc::new(Mutex::new(sess)), db_path, cfg);
    std::fs::write(zalo_rust::api_mcp::AUTOREPLY_FILE, "{corrupt-json").unwrap();

    let payload = json!({
        "rules": [{
            "id": "r_rec",
            "keyword": "ping",
            "match_mode": "exact",
            "reply_text": "pong",
            "enabled": true,
            "scope": "all"
        }]
    })
    .to_string();
    let (mut client_io, server_io) = tokio::io::duplex(16 * 1024);
    let srv = tokio::spawn(handle_http_stream(Arc::clone(&rt), server_io));
    let req = format!(
        "POST /api/v1/autoreply HTTP/1.1\r\nHost: 127.0.0.1:17890\r\nAuthorization: Bearer tok-e2e\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
        payload.len(),
        payload
    );
    client_io.write_all(req.as_bytes()).await.unwrap();
    client_io.flush().await.unwrap();

    let (st_rep, _, body_rep) = read_http_response(&mut client_io, Duration::from_secs(5)).await;

    assert_eq!(st_rep, 200, "body={body_rep}");
    let rep_json: Value = serde_json::from_str(&body_rep).unwrap();
    assert_eq!(rep_json["rules"].as_array().unwrap().len(), 1);
    let persisted = zalo_rust::api_mcp::load_autoreply_rules_strict()
        .expect("autoreply rules file must parse cleanly after REST replace");
    assert_eq!(persisted.len(), 1);
    assert_eq!(persisted[0].id, "r_rec");

    rt.shutdown();
    drop(client_io);
    let _ = tokio::time::timeout(Duration::from_secs(2), srv).await;
}

#[tokio::test]
async fn http_autoreply_clear_recovers_corrupt_rules_file_when_called() {
    struct CwdRestore {
        orig: PathBuf,
    }
    impl Drop for CwdRestore {
        fn drop(&mut self) {
            let _ = std::env::set_current_dir(&self.orig);
        }
    }

    let _cwd_lock = AUTOREPLY_CWD_LOCK.lock().await;
    let fixture = TempFixture::new("autoreply-corrupt-clear");
    let orig = std::env::current_dir().unwrap();
    let _cwd_guard = CwdRestore { orig };
    std::env::set_current_dir(&fixture.0).unwrap();

    let db_path = fixture.0.join("e2e.db").display().to_string();
    let cfg = McpConfig {
        read_only: false,
        download_dir: fixture.0.join("downloads"),
        use_disk_thread_cache: false,
        app_lock_path: Some(fixture.0.join("app_lock.json")),
        ..McpConfig::default()
    };
    let sess = Session::new(false, false, false).unwrap();
    let rt = McpRuntime::new(Arc::new(Mutex::new(sess)), db_path, cfg);
    std::fs::write(zalo_rust::api_mcp::AUTOREPLY_FILE, "{corrupt-again").unwrap();
    let clr = zalo_rust::api_mcp::execute_tool(
        &rt,
        "zalo_configure_autoreply",
        &json!({ "action": "clear" }),
    )
    .await;
    assert!(!clr.is_error, "clear error: {}", clr.json_payload);
    assert_eq!(clr.json_payload["rules"], json!([]));
    assert!(zalo_rust::api_mcp::load_autoreply_rules_strict()
        .unwrap()
        .is_empty());

    rt.shutdown();
}

#[tokio::test]
async fn sse_delivers_resource_updated_notifications_when_subscribed() {
    let h = LoopbackHttpHarness::start("http-sse-sub", true).await;
    {
        let mut subs = h.rt.subscriptions.lock().unwrap();
        subs.insert("zalo://scheduled".into());
        subs.insert("zalo://threads/u_allow/messages".into());
    }

    let sid =
        init_mcp_http_session(h.addr, &format!("127.0.0.1:{}", h.addr.port()), "tok-e2e").await;
    let s = TcpStream::connect(h.addr).await.unwrap();
    let (read_half, mut write_half) = s.into_split();
    let req = format!(
        "GET /mcp HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer tok-e2e\r\nMcp-Session-Id: {sid}\r\nAccept: text/event-stream\r\n\r\n",
        h.addr.port()
    );
    write_half.write_all(req.as_bytes()).await.unwrap();
    let mut reader = BufReader::new(read_half);
    let mut line = String::new();
    for _ in 0..16 {
        line.clear();
        let n = tokio::time::timeout(Duration::from_secs(2), reader.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        if n == 0 || line.starts_with("data: /mcp") {
            break;
        }
    }

    h.rt.events
        .publish("scheduled_updated", None, json!({ "id": 1 }));
    h.rt.events.publish(
        "message_received",
        Some("u_allow".into()),
        json!({ "text": "ping" }),
    );

    let mut saw_sched_upd = false;
    let mut saw_thread_upd = false;
    for _ in 0..30 {
        line.clear();
        let n = tokio::time::timeout(Duration::from_secs(2), reader.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        if n == 0 {
            break;
        }
        if line.contains("notifications/resources/updated") && line.contains("zalo://scheduled") {
            saw_sched_upd = true;
        }
        if line.contains("notifications/resources/updated")
            && line.contains("zalo://threads/u_allow/messages")
        {
            saw_thread_upd = true;
        }
        if saw_sched_upd && saw_thread_upd {
            break;
        }
    }
    assert!(
        saw_sched_upd,
        "expected resource update for zalo://scheduled"
    );
    assert!(
        saw_thread_upd,
        "expected resource update for zalo://threads/u_allow/messages"
    );

    h.shutdown().await;
}

#[tokio::test]
async fn download_file_omits_inline_image_and_base64_when_privacy_consent_is_off() {
    let fixture = TempFixture::new("dl-privacy");
    let db_path = fixture.0.join("dl.db").display().to_string();

    let mut sess = Session::new(false, false, false).unwrap();
    sess.login = Some(LoginInfo {
        uin: "100".into(),
        display_name: "Tester".into(),
        zpw_sek: "sek".into(),
        ..Default::default()
    });
    sess.zpw_sek = Some("sek".into());

    let png_bytes: Vec<u8> = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, b'I', b'D', b'A', b'T', 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, b'I',
        b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82,
    ];
    let png_srv = png_bytes.clone();
    {
        let mut st = MessageStore::open(&db_path).unwrap();
        st.upsert_message(&StoredMessage {
            msg_id: "img_1".into(),
            thread_id: "u1".into(),
            sender_id: "u1".into(),
            sender_name: "An".into(),
            text: "[Hình ảnh]".into(),
            msg_type: "chat.photo".into(),
            ts: 1234,
            is_outgoing: false,
            raw_json: json!({
                "photo_original_url": "https://media.zalo.me/img.png"
            })
            .to_string(),
        })
        .unwrap();
    }

    let cfg = McpConfig {
        download_dir: fixture.0.join("downloads"),
        app_lock_path: Some(fixture.0.join("app_lock.json")),
        ..McpConfig::default()
    };
    let rt = McpRuntime::new(Arc::new(Mutex::new(sess)), db_path, cfg);
    rt.set_download_hook(Some(Arc::new(move |_url| {
        let bytes = png_srv.clone();
        Box::pin(async move { Ok(bytes) })
    })));

    let denied = zalo_rust::api_mcp::execute_tool(
        &rt,
        "zalo_download_file",
        &json!({ "msg_id": "img_1", "return_image": true, "include_base64": true }),
    )
    .await;
    assert!(!denied.is_error);
    assert_eq!(denied.content.len(), 1);
    assert!(denied.json_payload.get("base64").is_none());
    assert!(std::path::Path::new(denied.json_payload["saved_path"].as_str().unwrap()).is_file());

    let priv_on = zalo_rust::api_mcp::execute_tool(
        &rt,
        "zalo_privacy",
        &json!({ "action": "on", "thread_id": "u1" }),
    )
    .await;
    assert!(!priv_on.is_error);

    let allowed = zalo_rust::api_mcp::execute_tool(
        &rt,
        "zalo_download_file",
        &json!({ "msg_id": "img_1", "return_image": true, "include_base64": true }),
    )
    .await;
    assert!(!allowed.is_error);
    assert_eq!(allowed.content.len(), 2);
    assert_eq!(allowed.content[1]["type"], "image");
    assert!(allowed.json_payload.get("base64").is_some());

    rt.set_download_hook(None);
    rt.shutdown();
}

#[tokio::test]
async fn download_file_rejects_url_override_when_bound() {
    let fixture = TempFixture::new("dl-override-bound");
    let db_path = fixture.0.join("dl.db").display().to_string();
    {
        let mut st = MessageStore::open(&db_path).unwrap();
        st.upsert_message(&StoredMessage {
            msg_id: "img_1".into(),
            thread_id: "u1".into(),
            sender_id: "u1".into(),
            sender_name: "An".into(),
            text: "[Hình ảnh]".into(),
            msg_type: "chat.photo".into(),
            ts: 1234,
            is_outgoing: false,
            raw_json: json!({
                "photo_original_url": "https://media.zalo.me/orig.png"
            })
            .to_string(),
        })
        .unwrap();
    }

    let sess = Session::new(false, false, false).unwrap();
    let cfg = McpConfig {
        bound_thread: Some("u1".into()),
        download_dir: fixture.0.join("downloads"),
        app_lock_path: Some(fixture.0.join("app_lock.json")),
        ..McpConfig::default()
    };
    let rt = McpRuntime::new(Arc::new(Mutex::new(sess)), db_path, cfg);

    let rejected = zalo_rust::api_mcp::execute_tool(
        &rt,
        "zalo_download_file",
        &json!({ "msg_id": "img_1", "url": "https://media.zalo.me/override.png" }),
    )
    .await;
    assert!(rejected.is_error);
    assert!(rejected.json_payload["error"]
        .as_str()
        .unwrap()
        .contains("wrong_thread:"));
    rt.shutdown();
}

#[tokio::test]
async fn download_file_strips_inline_consent_when_url_overridden_unbound() {
    let fixture = TempFixture::new("dl-override-unbound");
    let db_path = fixture.0.join("dl.db").display().to_string();

    let png_bytes: Vec<u8> = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, b'I', b'D', b'A', b'T', 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, b'I',
        b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82,
    ];
    let png_srv = png_bytes.clone();

    {
        let mut st = MessageStore::open(&db_path).unwrap();
        st.upsert_message(&StoredMessage {
            msg_id: "img_1".into(),
            thread_id: "u1".into(),
            sender_id: "u1".into(),
            sender_name: "An".into(),
            text: "[Hình ảnh]".into(),
            msg_type: "chat.photo".into(),
            ts: 1234,
            is_outgoing: false,
            raw_json: json!({
                "photo_original_url": "https://media.zalo.me/orig.png"
            })
            .to_string(),
        })
        .unwrap();
    }

    let sess = Session::new(false, false, false).unwrap();
    let cfg = McpConfig {
        download_dir: fixture.0.join("downloads"),
        app_lock_path: Some(fixture.0.join("app_lock.json")),
        ..McpConfig::default()
    };
    let rt = McpRuntime::new(Arc::new(Mutex::new(sess)), db_path, cfg);
    rt.set_download_hook(Some(Arc::new(move |_url| {
        let bytes = png_srv.clone();
        Box::pin(async move { Ok(bytes) })
    })));

    let priv_on = zalo_rust::api_mcp::execute_tool(
        &rt,
        "zalo_privacy",
        &json!({ "action": "on", "thread_id": "u1" }),
    )
    .await;
    assert!(!priv_on.is_error);

    let overridden = zalo_rust::api_mcp::execute_tool(
        &rt,
        "zalo_download_file",
        &json!({
            "msg_id": "img_1",
            "url": "https://media.zalo.me/other.png",
            "return_image": true,
            "include_base64": true
        }),
    )
    .await;
    assert!(!overridden.is_error, "err={}", overridden.json_payload);
    assert_eq!(overridden.content.len(), 1);
    assert!(overridden.json_payload.get("base64").is_none());
    assert!(
        std::path::Path::new(overridden.json_payload["saved_path"].as_str().unwrap()).is_file()
    );

    rt.set_download_hook(None);
    rt.shutdown();
}

#[tokio::test]
async fn http_app_lock_blocks_rest_with_423_and_cuts_off_live_sse_stream() {
    let h = LoopbackHttpHarness::start("http-app-lock", false).await;
    let host = format!("127.0.0.1:{}", h.addr.port());
    let sid = init_mcp_http_session(h.addr, &host, "tok-e2e").await;

    let s = TcpStream::connect(h.addr).await.unwrap();
    let (read_half, mut write_half) = s.into_split();
    let sse_req = format!(
        "GET /mcp HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer tok-e2e\r\nMcp-Session-Id: {sid}\r\nAccept: text/event-stream\r\n\r\n"
    );
    write_half.write_all(sse_req.as_bytes()).await.unwrap();
    write_half.flush().await.unwrap();

    let mut reader = BufReader::new(read_half);
    let mut line = String::new();
    let mut saw_endpoint = false;
    for _ in 0..16 {
        line.clear();
        let n = tokio::time::timeout(Duration::from_secs(2), reader.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        if n == 0 {
            break;
        }
        if line.starts_with("data: /mcp") {
            saw_endpoint = true;
            break;
        }
    }
    assert!(saw_endpoint, "expected SSE endpoint event before lock");

    let lock_path =
        h.rt.config
            .app_lock_path
            .clone()
            .expect("app_lock_path configured");
    let locked_cfg = zalo_rust::app_lock::AppLockConfig::create_enabled(
        zalo_rust::app_lock::PasscodeMode::Pin4,
        "1234",
    )
    .unwrap();
    locked_cfg.save_to_path(&lock_path).unwrap();

    let (st_rest, _, body_rest) = send_http(
        h.addr,
        &format!(
            "GET /api/v1/threads HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer tok-e2e\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(st_rest, 423, "REST must return 423 when App Lock enabled");
    assert!(body_rest.contains("app_locked:"));

    let (st_calls, _, body_calls) = send_http(
        h.addr,
        &format!(
            "GET /api/v1/calls/status HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer tok-e2e\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(
        st_calls, 423,
        "/api/v1/calls/status must return 423 when App Lock enabled"
    );
    assert!(body_calls.contains("app_locked:"));

    let (st_sse_new, _, _) = send_http(
        h.addr,
        &format!(
            "GET /mcp HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer tok-e2e\r\nMcp-Session-Id: {sid}\r\nAccept: text/event-stream\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(st_sse_new, 423, "new SSE must return 423 when locked");

    h.rt.events.publish(
        "message_received",
        Some("u_allow".into()),
        json!({ "text": "secret while locked" }),
    );

    let mut eof_or_locked = false;
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        line.clear();
        match tokio::time::timeout(Duration::from_millis(750), reader.read_line(&mut line)).await {
            Ok(Ok(0)) => {
                eof_or_locked = true;
                break;
            }
            Ok(Ok(_)) => {
                assert!(
                    !line.contains("secret while locked"),
                    "live SSE must not emit events after App Lock activates: {line}"
                );
            }
            Ok(Err(_)) => {
                eof_or_locked = true;
                break;
            }
            Err(_) => {}
        }
    }
    assert!(
        eof_or_locked,
        "live SSE stream must terminate after App Lock activates"
    );
    h.shutdown().await;
}

#[tokio::test]
async fn download_file_blocks_loopback_ssrf_without_connecting() {
    let fixture = TempFixture::new("dl-ssrf-no-connect");
    let db_path = fixture.0.join("dl.db").display().to_string();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let accepted = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let accepted_srv = Arc::clone(&accepted);
    let srv = tokio::spawn(async move {
        if let Ok((_s, _)) = listener.accept().await {
            accepted_srv.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    });

    let sess = Session::new(false, false, false).unwrap();
    let cfg = McpConfig {
        download_dir: fixture.0.join("downloads"),
        app_lock_path: Some(fixture.0.join("app_lock.json")),
        ..McpConfig::default()
    };
    let rt = McpRuntime::new(Arc::new(Mutex::new(sess)), db_path, cfg);

    let res = zalo_rust::api_mcp::execute_tool(
        &rt,
        "zalo_download_file",
        &json!({ "url": format!("http://127.0.0.1:{}/secret.png", addr.port()) }),
    )
    .await;
    assert!(res.is_error);
    assert!(!accepted.load(std::sync::atomic::Ordering::SeqCst));

    let res_meta = zalo_rust::api_mcp::execute_tool(
        &rt,
        "zalo_download_file",
        &json!({ "url": "http://169.254.169.254/latest/meta-data/" }),
    )
    .await;
    assert!(res_meta.is_error);

    srv.abort();
    rt.shutdown();
}

#[tokio::test]
async fn session_safe_download_client_strips_auth_and_disables_auto_redirect() {
    let mut sess = Session::new(false, false, false).unwrap();
    sess.zpw_sek = Some("sek-secret".into());
    sess.seed_zpw_sek_cookies("sek-secret");

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let req_heads = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let heads_srv = Arc::clone(&req_heads);
    let srv = tokio::spawn(async move {
        for _ in 0..2 {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let mut buf = [0u8; 4096];
            let n = sock.read(&mut buf).await.unwrap_or(0);
            heads_srv
                .lock()
                .unwrap()
                .push(String::from_utf8_lossy(&buf[..n]).to_string());
            let resp = "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/evil\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = sock.write_all(resp.as_bytes()).await;
            let _ = sock.flush().await;
        }
    });

    let no_auth_client = sess
        .build_safe_download_client(false, Some(("thirdparty.example", &[addr])))
        .unwrap();
    let r1 = no_auth_client
        .get(format!(
            "http://thirdparty.example:{}/file.png",
            addr.port()
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(r1.status(), reqwest::StatusCode::FOUND);

    let auth_client = sess
        .build_safe_download_client(true, Some(("media.zalo.me", &[addr])))
        .unwrap();
    let r2 = auth_client
        .get(format!("http://media.zalo.me:{}/file.png", addr.port()))
        .send()
        .await
        .unwrap();
    assert_eq!(r2.status(), reqwest::StatusCode::FOUND);

    let captured = req_heads.lock().unwrap().clone();
    assert_eq!(captured.len(), 2, "must not auto-follow 302 redirect");
    let third_party_low = captured[0].to_ascii_lowercase();
    assert!(!third_party_low.contains("cookie:"));
    assert!(!third_party_low.contains("referer:"));
    assert!(!third_party_low.contains("origin:"));
    assert!(!third_party_low.contains("sek-secret"));

    let zalo_low = captured[1].to_ascii_lowercase();
    assert!(zalo_low.contains("referer: https://chat.zalo.me/"));
    assert!(zalo_low.contains("origin: https://chat.zalo.me"));
    let _ = tokio::time::timeout(Duration::from_secs(2), srv).await;
}

#[tokio::test]
async fn http_mcp_session_lifecycle_validates_headers_and_delete_closes_sse() {
    let h = LoopbackHttpHarness::start("http-sess-life", true).await;
    let host = format!("127.0.0.1:{}", h.addr.port());

    let (st_opt, head_opt, _) = send_http(
        h.addr,
        &format!(
            "OPTIONS /mcp HTTP/1.1\r\nHost: {host}\r\nOrigin: http://localhost:5173\r\nAccess-Control-Request-Method: POST\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(st_opt, 204);
    assert!(
        extract_http_header(&head_opt, "mcp-session-id").is_none(),
        "OPTIONS preflight must not emit Mcp-Session-Id"
    );

    let ping_req = json!({ "jsonrpc": "2.0", "id": 10, "method": "ping" }).to_string();
    let (st_missing, _, _) = send_http(
        h.addr,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer tok-e2e\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            ping_req.len(),
            ping_req
        ),
    )
    .await;
    assert_eq!(st_missing, 400);

    let (st_unknown, _, _) = send_http(
        h.addr,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer tok-e2e\r\nMcp-Session-Id: deadbeef\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            ping_req.len(),
            ping_req
        ),
    )
    .await;
    assert_eq!(st_unknown, 404);

    let (st_sse_missing, _, _) = send_http(
        h.addr,
        &format!("GET /mcp HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer tok-e2e\r\n\r\n"),
    )
    .await;
    assert_eq!(st_sse_missing, 400);

    let sid1 = init_mcp_http_session(h.addr, &host, "tok-e2e").await;
    let sid2 = init_mcp_http_session(h.addr, &host, "tok-e2e").await;
    assert_ne!(sid1, sid2);
    assert_eq!(sid1.len(), 48);
    assert!(sid1.bytes().all(|b| b.is_ascii_hexdigit()));

    let s = TcpStream::connect(h.addr).await.unwrap();
    let (read_half, mut write_half) = s.into_split();
    write_half
        .write_all(
            format!(
                "GET /mcp HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer tok-e2e\r\nMcp-Session-Id: {sid1}\r\nAccept: text/event-stream\r\n\r\n"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    write_half.flush().await.unwrap();

    let mut reader = BufReader::new(read_half);
    let mut line = String::new();
    for _ in 0..16 {
        line.clear();
        let n = tokio::time::timeout(Duration::from_secs(2), reader.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        if n == 0 || line.starts_with("data: /mcp") {
            break;
        }
    }

    let (st_del, _, _) = send_http(
        h.addr,
        &format!(
            "DELETE /mcp HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer tok-e2e\r\nMcp-Session-Id: {sid1}\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(st_del, 204);

    let closed_eof = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            line.clear();
            let n = reader.read_line(&mut line).await.unwrap_or(0);
            if n == 0 {
                break;
            }
        }
    })
    .await;
    assert!(
        closed_eof.is_ok(),
        "DELETE /mcp must close active SSE stream"
    );

    let (st_del_again, _, _) = send_http(
        h.addr,
        &format!(
            "DELETE /mcp HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer tok-e2e\r\nMcp-Session-Id: {sid1}\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(st_del_again, 404);

    let (st_after_del, _, _) = send_http(
        h.addr,
        &format!(
            "POST /mcp HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer tok-e2e\r\nMcp-Session-Id: {sid1}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            ping_req.len(),
            ping_req
        ),
    )
    .await;
    assert_eq!(st_after_del, 404);

    h.shutdown().await;
}
