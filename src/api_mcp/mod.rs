//! Modular Model Context Protocol (MCP) server, local HTTP REST API, and headless Zalo runtime.

pub mod config;
pub mod events;
pub mod protocol;
pub mod runtime;
pub mod tools;
pub mod transport;

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use anyhow::Result;
use serde_json::Value;
use tokio::sync::Mutex;

use crate::session::Session;

pub use config::{
    constant_time_eq, default_download_dir, is_group_thread_alias, normalize_thread_key,
    BoundThread, McpConfig,
};
pub use events::{McpEvent, McpEventBus};
pub use protocol::handle_mcp_message;
pub use runtime::{
    autoreply_rules_path_for_account, edit_autoreply_rules, edit_autoreply_rules_at,
    load_account_threads, load_account_threads_for_export, load_autoreply_rules,
    load_autoreply_rules_strict, load_autoreply_rules_strict_from, match_autoreply_rule,
    replace_autoreply_rules, replace_autoreply_rules_at, resolve_db_for_uin_with_fallback,
    save_autoreply_rules, validate_autoreply_rule, AutoReplyRule, CallRuntimeState,
    CapturedVideoFrame, DownloadHook, McpRuntime, SessionContext, AUTOREPLY_FILE, DEFAULT_API_PORT,
};
pub use tools::{
    execute_tool, is_forbidden_ssrf_ip, list_tool_definitions, resolve_redirect_target,
    should_attach_zalo_download_auth, validate_download_url_static, ToolResult,
};
pub use transport::{
    bind_local_http_listener, handle_http_stream, handle_rest_request_with_runtime,
    request_is_mutating, run_local_http_server_with_runtime, run_mcp_stdio_server_with_runtime,
    run_mcp_stdio_with_channels, serve_http_on_listener,
};

/// RAII guard that signals [`McpRuntime::shutdown`] when dropped, stopping background workers on
/// normal exit, cancellation, or startup error.
pub struct RuntimeShutdownGuard(Arc<McpRuntime>);

impl RuntimeShutdownGuard {
    /// Wrap `runtime` in a guard that calls [`McpRuntime::shutdown`] on drop.
    pub fn new(runtime: Arc<McpRuntime>) -> Self {
        Self(runtime)
    }
}

impl Drop for RuntimeShutdownGuard {
    fn drop(&mut self) {
        self.0.shutdown();
    }
}

/// Backwards-compatible wrapper dispatching a single MCP JSON-RPC 2.0 request without persistent
/// background sync tasks.
pub async fn handle_mcp_request(
    session: &Arc<Mutex<Session>>,
    req: &Value,
    db_path: &str,
) -> Option<Value> {
    handle_mcp_request_bound(session, req, db_path, &None).await
}

/// Bound variant of [`handle_mcp_request`]: when `bound` is `Some(thread_id)`, thread-scoped
/// tools and prompts are restricted to that thread.
pub async fn handle_mcp_request_bound(
    session: &Arc<Mutex<Session>>,
    req: &Value,
    db_path: &str,
    bound: &BoundThread,
) -> Option<Value> {
    let cfg = McpConfig {
        bound_thread: bound.clone(),
        single_request: true,
        ..McpConfig::default()
    };
    let runtime = McpRuntime::new(Arc::clone(session), db_path.to_string(), cfg);
    let _guard = RuntimeShutdownGuard::new(Arc::clone(&runtime));
    protocol::handle_mcp_message(&runtime, req).await
}

/// Backwards-compatible wrapper dispatching a single local HTTP REST or MCP request.
pub async fn handle_rest_request(
    session: &Arc<Mutex<Session>>,
    method: &str,
    path_and_query: &str,
    body: &str,
    db_path: &str,
) -> (u16, Value) {
    let cfg = McpConfig {
        single_request: true,
        ..McpConfig::default()
    };
    let runtime = McpRuntime::new(Arc::clone(session), db_path.to_string(), cfg);
    let _guard = RuntimeShutdownGuard::new(Arc::clone(&runtime));
    transport::handle_rest_request_with_runtime(&runtime, method, path_and_query, body).await
}

/// Backwards-compatible entry point running the MCP stdio server with background sync enabled.
///
/// # Errors
/// Returns an error if CLI/env config is invalid or the stdio transport exits unexpectedly.
pub async fn run_mcp_stdio_server(session: Arc<Mutex<Session>>, db_path: &str) -> Result<()> {
    run_mcp_stdio_server_bound(session, db_path, None).await
}

/// Bound variant of [`run_mcp_stdio_server`] for `--mcp --thread <id>` per-thread agent sessions.
///
/// # Errors
/// Returns an error if CLI/env config is invalid or the stdio transport exits unexpectedly.
pub async fn run_mcp_stdio_server_bound(
    session: Arc<Mutex<Session>>,
    db_path: &str,
    bound: BoundThread,
) -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let mut cfg = McpConfig::from_cli_and_env(&args).map_err(|e| anyhow::anyhow!("{e}"))?;
    cfg.enable_background_sync = !McpConfig::background_sync_disabled(&args);
    if bound.is_some() {
        cfg.bound_thread = bound;
    }
    let runtime = McpRuntime::new(session, db_path.to_string(), cfg);
    let _guard = RuntimeShutdownGuard::new(Arc::clone(&runtime));
    runtime.start_background_workers();
    transport::run_mcp_stdio_server_with_runtime(runtime).await
}

/// Backwards-compatible entry point starting the local HTTP REST & MCP server on `127.0.0.1:<port>`.
///
/// Background sync stays disabled (`enable_background_sync: false`) so GUI/TUI hosts that already
/// own WebSocket and polling loops do not duplicate work. Standalone HTTP callers that need
/// background WebSocket, polling, and scheduler workers must set `cfg.enable_background_sync = true`
/// before calling [`McpRuntime::new`], wrap the runtime in [`RuntimeShutdownGuard::new`] so early
/// bind/token failures or cancellations stop background tasks, invoke
/// [`McpRuntime::start_background_workers`], and pass the runtime to
/// [`run_local_http_server_with_runtime`].
///
/// # Errors
/// Returns an error if CLI/env config is invalid, `CTDOZLITE_API_TOKEN` is missing, or binding
/// `127.0.0.1:<port>` fails.
pub async fn run_local_http_server(
    session: Arc<Mutex<Session>>,
    port: u16,
    db_path: String,
) -> Result<()> {
    run_local_http_server_with_app_lock(session, port, db_path, None).await
}

/// Start the local HTTP REST & MCP server while observing an external GUI `app_locked` flag.
///
/// # Errors
/// Returns an error if CLI/env config is invalid, `CTDOZLITE_API_TOKEN` is missing, or binding
/// `127.0.0.1:<port>` fails.
pub async fn run_local_http_server_with_app_lock(
    session: Arc<Mutex<Session>>,
    port: u16,
    db_path: String,
    external_app_locked: Option<Arc<AtomicBool>>,
) -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let mut cfg = McpConfig::from_cli_and_env(&args).map_err(|e| anyhow::anyhow!("{e}"))?;
    cfg.external_app_locked = external_app_locked;
    let runtime = McpRuntime::new(session, db_path, cfg);
    let _guard = RuntimeShutdownGuard::new(Arc::clone(&runtime));
    transport::run_local_http_server_with_runtime(runtime, port).await
}
