//! Shared headless runtime owning Zalo session, WebSocket/polling sync, and auto-reply rules.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use anyhow::Result;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::{mpsc, watch, Mutex};

use crate::call::{CallBridge, CallEvent, CallSnapshot, CtrlPollState};
use crate::chat::{self, PollState, Thread};
use crate::qr::QrLogin;
use crate::scheduler;
use crate::session::Session;
use crate::store::{self, MessageStore, StoredMessage};

use super::config::McpConfig;
use super::events::{McpEvent, McpEventBus};

static AUTOREPLY_IO_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Canonical error message returned when a configured SQLite profile belongs to another account.
pub const PROFILE_ACCESS_ERROR: &str = "Hồ sơ dữ liệu thuộc tài khoản khác hoặc chưa đăng nhập";
/// JSON-RPC error code returned when a configured SQLite profile fails ownership checks.
pub const PROFILE_ACCESS_RPC_CODE: i64 = -32000;

/// Error marker returned by [`McpRuntime::with_history_for_ctx`] when `profile_owner` rejects access.
#[derive(Debug)]
pub struct ProfileAccessDenied;

impl std::fmt::Display for ProfileAccessDenied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(PROFILE_ACCESS_ERROR)
    }
}

impl std::error::Error for ProfileAccessDenied {}

/// Access mode controlling schema migration and SQLite lock acquisition inside [`McpRuntime::with_history_for_ctx`].
#[derive(Clone, Copy)]
pub enum HistoryAccess {
    ReadMessages,
    ReadScheduled,
    WriteMessages,
    WriteScheduled,
}

fn check_configured_history_owner(conn: &rusqlite::Connection, uin: &str) -> Result<()> {
    let has_owner_table: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'profile_owner')",
        [],
        |row| row.get(0),
    )?;
    if has_owner_table {
        let owner: Option<String> = conn
            .query_row(
                "SELECT account_id FROM profile_owner WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        if owner
            .as_deref()
            .is_some_and(|owner| uin.is_empty() || owner != uin)
        {
            return Err(ProfileAccessDenied.into());
        }
    }
    Ok(())
}

/// Return `true` when an [`anyhow::Error`] carries [`ProfileAccessDenied`].
pub fn is_profile_access_denied_err(err: &anyhow::Error) -> bool {
    err.is::<ProfileAccessDenied>()
}

/// Return current Unix epoch timestamp in milliseconds.
pub fn unix_now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or_else(|_| crate::login::unix_now() * 1000)
}

/// Resolve the SQLite path for an active UIN, respecting an explicit non-empty `configured_db`
/// and optionally falling back to the empty-account DB when `allow_empty_fallback` is `true`.
pub fn resolve_db_for_uin_with_fallback(
    uin: &str,
    configured_db: &str,
    allow_empty_fallback: bool,
) -> Option<String> {
    if !configured_db.is_empty() {
        Some(configured_db.to_string())
    } else if !uin.is_empty() {
        Some(store::db_path_for_account(uin))
    } else if allow_empty_fallback {
        Some(store::db_path_for_account(""))
    } else {
        None
    }
}

/// Resolve the SQLite path for an active UIN, respecting an explicit non-empty `configured_db`.
pub fn resolve_db_for_uin(uin: &str, configured_db: &str) -> Option<String> {
    resolve_db_for_uin_with_fallback(uin, configured_db, false)
}

/// Injectable async downloader hook used by tests to stub HTTP attachment fetches without sockets.
pub type DownloadHook = Arc<
    dyn Fn(
            String,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = std::result::Result<Vec<u8>, String>> + Send>,
        > + Send
        + Sync,
>;

/// Load account-scoped cached threads and merge SQLite message history on an opened [`MessageStore`].
pub fn load_account_threads_on_store(
    uin: &str,
    store: &MessageStore,
    max_msgs: usize,
) -> Vec<Thread> {
    let mut threads = if !uin.is_empty() {
        chat::load_threads_cache_for(uin)
    } else {
        chat::load_threads_cache()
    };
    let _ = store.hydrate_threads(&mut threads, max_msgs);
    threads
}

/// Load account-scoped cached threads and merge SQLite message history.
pub fn load_account_threads(uin: &str, db_path: &str, max_msgs: usize) -> Vec<Thread> {
    let mut threads = if !uin.is_empty() {
        chat::load_threads_cache_for(uin)
    } else {
        chat::load_threads_cache()
    };
    store::load_history_into_threads(db_path, &mut threads, max_msgs);
    threads
}

/// Load account threads for `/api/v1/export` on an already-authorized [`MessageStore`],
/// hydrating with unit-normalized (`ms`) SQLite message ordering.
pub fn load_account_threads_for_export_on_store(
    uin: &str,
    store: &MessageStore,
    max_msgs: usize,
    use_disk_thread_cache: bool,
) -> Vec<Thread> {
    let mut threads = if !use_disk_thread_cache {
        Vec::new()
    } else if !uin.is_empty() {
        chat::load_threads_cache_for(uin)
    } else {
        chat::load_threads_cache()
    };
    let _ = store.hydrate_threads_normalized(&mut threads, max_msgs);
    threads
}

/// Load account threads for `/api/v1/export`, hydrating with unit-normalized (`ms`) SQLite
/// message ordering and optionally skipping on-disk session thread caches for test isolation.
pub fn load_account_threads_for_export(
    uin: &str,
    db_path: &str,
    max_msgs: usize,
    use_disk_thread_cache: bool,
) -> Vec<Thread> {
    let mut threads = if !use_disk_thread_cache {
        Vec::new()
    } else if !uin.is_empty() {
        chat::load_threads_cache_for(uin)
    } else {
        chat::load_threads_cache()
    };
    if let Ok(store) = MessageStore::open(db_path) {
        let _ = store.hydrate_threads_normalized(&mut threads, max_msgs);
    }
    threads
}

/// Default auto-reply configuration filename inside the active data directory.
pub const AUTOREPLY_FILE: &str = "autoreply_rules.json";
/// Default local HTTP API & MCP server port.
pub const DEFAULT_API_PORT: u16 = 17890;

/// Keyword-triggered automatic reply rule stored in `autoreply_rules.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AutoReplyRule {
    pub id: String,
    pub keyword: String,
    /// `"contains"` (default), `"exact"`, or `"prefix"`.
    #[serde(default = "default_match_mode")]
    pub match_mode: String,
    pub reply_text: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Optional filter: `"all"`, `"direct"`, or `"group"`.
    #[serde(default = "default_scope")]
    pub scope: String,
}

fn default_match_mode() -> String {
    "contains".into()
}

fn default_true() -> bool {
    true
}

fn default_scope() -> String {
    "all".into()
}

/// Validate auto-reply rule fields (`keyword`, `reply_text`, `match_mode`, and `scope`).
///
/// # Errors
/// Returns a descriptive Vietnamese validation message when any field is invalid.
pub fn validate_autoreply_rule(rule: &AutoReplyRule) -> std::result::Result<(), String> {
    if rule.keyword.trim().is_empty() || rule.reply_text.trim().is_empty() {
        return Err("Cần cung cấp cả keyword và reply_text khác rỗng".into());
    }
    if !matches!(rule.match_mode.as_str(), "contains" | "exact" | "prefix") {
        return Err(format!("match_mode không hợp lệ: '{}'", rule.match_mode));
    }
    if !matches!(rule.scope.as_str(), "all" | "direct" | "group") {
        return Err(format!("scope không hợp lệ: '{}'", rule.scope));
    }
    Ok(())
}

/// Strictly load saved auto-reply rules from `path`, returning an empty vector only when the file
/// does not exist and propagating IO or JSON parse failures.
///
/// # Errors
/// Returns an error if reading fails (other than `NotFound`) or JSON parsing fails.
pub fn load_autoreply_rules_strict_from(path: &std::path::Path) -> Result<Vec<AutoReplyRule>> {
    match std::fs::read_to_string(path) {
        Ok(s) => Ok(serde_json::from_str::<Vec<AutoReplyRule>>(&s)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.into()),
    }
}

/// Resolve the on-disk auto-reply configuration path for an account `uin`,
/// storing authenticated accounts under `accounts/<uin>_autoreply_rules.json`
/// and falling back to [`AUTOREPLY_FILE`] when signed out or invalid.
pub fn autoreply_rules_path_for_account(uin: &str) -> PathBuf {
    let clean = uin.trim();
    let safe = !clean.is_empty()
        && clean
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if safe {
        crate::account_manager::accounts_dir().join(format!("{clean}_{AUTOREPLY_FILE}"))
    } else {
        PathBuf::from(AUTOREPLY_FILE)
    }
}

/// Strictly load saved auto-reply rules for the active account, returning an empty
/// vector only when the file does not exist and propagating IO or JSON parse failures.
///
/// # Errors
/// Returns an error if reading fails (other than `NotFound`) or JSON parsing fails.
pub fn load_autoreply_rules_strict() -> Result<Vec<AutoReplyRule>> {
    let uin = crate::account_manager::active_uin();
    load_autoreply_rules_strict_from(&autoreply_rules_path_for_account(&uin))
}

/// Load saved auto-reply rules for the active account (best-effort for GUI callers).
pub fn load_autoreply_rules() -> Vec<AutoReplyRule> {
    load_autoreply_rules_strict().unwrap_or_default()
}

/// Atomically persist auto-reply rules for the active account with private permissions.
///
/// # Errors
/// Returns an error if serialization or atomic file replacement fails.
pub fn save_autoreply_rules(rules: &[AutoReplyRule]) -> Result<()> {
    replace_autoreply_rules(rules)
}

/// Atomically load, mutate, and persist auto-reply rules at `path` under one serialization lock.
///
/// # Errors
/// Returns an error if strict loading, `f`, JSON serialization, or atomic write fails.
pub fn edit_autoreply_rules_at<F, T>(path: &Path, f: F) -> Result<T>
where
    F: FnOnce(&mut Vec<AutoReplyRule>) -> Result<T>,
{
    let _guard = AUTOREPLY_IO_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut rules = load_autoreply_rules_strict_from(path)?;
    let out = f(&mut rules)?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let text = serde_json::to_string_pretty(&rules)?;
    crate::data_dir::write_private_atomic(path, text.as_bytes())?;
    Ok(out)
}

/// Atomically load, mutate, and persist the active account's auto-reply rules under one serialization lock.
///
/// # Errors
/// Returns an error if strict loading, `f`, JSON serialization, or atomic write fails.
pub fn edit_autoreply_rules<F, T>(f: F) -> Result<T>
where
    F: FnOnce(&mut Vec<AutoReplyRule>) -> Result<T>,
{
    let uin = crate::account_manager::active_uin();
    edit_autoreply_rules_at(&autoreply_rules_path_for_account(&uin), f)
}

/// Atomically overwrite auto-reply rules at `path` under the auto-reply lock without parsing
/// existing disk contents, allowing corrupted files to be cleared or replaced cleanly.
///
/// # Errors
/// Returns an error if JSON serialization or atomic file replacement fails.
pub fn replace_autoreply_rules_at(path: &Path, rules: &[AutoReplyRule]) -> Result<()> {
    let _guard = AUTOREPLY_IO_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let text = serde_json::to_string_pretty(rules)?;
    crate::data_dir::write_private_atomic(path, text.as_bytes())?;
    Ok(())
}

/// Atomically overwrite the active account's auto-reply rules under the auto-reply lock without parsing
/// existing disk contents, allowing corrupted files to be cleared or replaced cleanly.
///
/// # Errors
/// Returns an error if JSON serialization or atomic file replacement fails.
pub fn replace_autoreply_rules(rules: &[AutoReplyRule]) -> Result<()> {
    let uin = crate::account_manager::active_uin();
    replace_autoreply_rules_at(&autoreply_rules_path_for_account(&uin), rules)
}

/// Match an incoming message against active auto-reply rules.
pub fn match_autoreply_rule(
    rules: &[AutoReplyRule],
    incoming_text: &str,
    is_group: bool,
) -> Option<AutoReplyRule> {
    let msg_lower = incoming_text.trim().to_lowercase();
    if msg_lower.is_empty() {
        return None;
    }
    for rule in rules {
        if !rule.enabled {
            continue;
        }
        let kw = rule.keyword.trim().to_lowercase();
        if kw.is_empty() || rule.reply_text.trim().is_empty() {
            continue;
        }
        match rule.scope.as_str() {
            "all" => {}
            "direct" if !is_group => {}
            "group" if is_group => {}
            _ => continue,
        }
        let matched = match rule.match_mode.as_str() {
            "exact" => msg_lower == kw,
            "prefix" => msg_lower.starts_with(&kw),
            _ => msg_lower.contains(&kw),
        };
        if matched {
            return Some(rule.clone());
        }
    }
    None
}

/// Cached decoded RGBA video frame captured from local or remote VoIP streams.
#[derive(Debug, Clone)]
pub struct CapturedVideoFrame {
    pub call_id: Option<i64>,
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
    pub captured_at_unix: i64,
    pub captured_at_ms: i64,
}

/// Point-in-time session snapshot tying `session`, `uin`, `db_path`, and generation counter together.
#[derive(Clone)]
pub struct SessionContext {
    pub gen: u64,
    pub session: Session,
    pub uin: String,
    pub db_path: Option<String>,
}

/// Live VoIP call status tracked by [`McpRuntime`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CallRuntimeState {
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_dial_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partner_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partner_name: Option<String>,
    pub is_video: bool,
    pub is_group: bool,
    pub mic_on: bool,
    pub cam_on: bool,
    pub last_status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_reject_code: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_reject_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<i64>,
}

impl Default for CallRuntimeState {
    fn default() -> Self {
        Self {
            state: "free".into(),
            call_id: None,
            pending_dial_id: None,
            partner_id: None,
            partner_name: None,
            is_video: false,
            is_group: false,
            mic_on: true,
            cam_on: false,
            last_status: String::new(),
            last_reject_code: None,
            last_reject_reason: None,
            started_at_ms: None,
        }
    }
}

const MAX_MCP_HTTP_SESSIONS: usize = 128;

#[derive(Default)]
struct McpSessionStore {
    sessions: HashMap<String, watch::Sender<bool>>,
    order: std::collections::VecDeque<String>,
}

#[derive(Clone)]
struct PendingPollBatch {
    gen: u64,
    db_path: String,
    next_poll_state: PollState,
    threads: Vec<Thread>,
    fetched_remote: bool,
    is_baseline: bool,
}

/// Outcome returned by [`McpRuntime::poll_sync_once`].
pub struct PollSyncOutcome {
    pub inserted: Vec<(String, String, bool, StoredMessage)>,
    pub thread_count: usize,
    pub fetched_remote: bool,
    pub is_baseline: bool,
}

type PendingSentCleanupItem = (u64, String, i64, String, bool);

/// Shared headless runtime powering the MCP server and local REST API.
pub struct McpRuntime {
    pub session: Arc<Mutex<Session>>,
    pub db_path: String,
    pub config: Arc<McpConfig>,
    pub events: Arc<McpEventBus>,
    pub call_bridge: Arc<CallBridge>,
    pub call_state: Arc<RwLock<CallRuntimeState>>,
    pub video_frames: Arc<RwLock<HashMap<String, CapturedVideoFrame>>>,
    /// Generation-tagged `lp_chat` cursor `(session_gen, PollState)` reset atomically on account switches.
    pub poll_state: Arc<Mutex<(u64, PollState)>>,
    pub poll_lock: Arc<Mutex<()>>,
    pub pending_qr: Arc<Mutex<Option<QrLogin>>>,
    pub subscriptions: Arc<std::sync::Mutex<HashSet<String>>>,
    pub log_level: Arc<std::sync::Mutex<String>>,
    pub download_hook: RwLock<Option<DownloadHook>>,
    bound_thread_is_group: RwLock<Option<(u64, bool)>>,
    pending_media_state: RwLock<Option<(i64, bool, bool)>>,
    session_gen: AtomicU64,
    pending_poll_batch: Arc<Mutex<Option<PendingPollBatch>>>,
    poll_baseline: Arc<Mutex<(u64, String)>>,
    pending_sent_cleanup: Arc<Mutex<Vec<PendingSentCleanupItem>>>,
    live_receipt_seen: Arc<std::sync::Mutex<(String, HashSet<String>)>>,
    mcp_sessions: std::sync::Mutex<McpSessionStore>,
    scheduler_owner: String,
    workers_started: AtomicBool,
    shutdown_tx: watch::Sender<bool>,
}

impl McpRuntime {
    /// Initialize a headless `McpRuntime`, spawning `CallBridge::spawn_headless` and wiring [`CallEvent`] ingestion.
    pub fn new(session: Arc<Mutex<Session>>, db_path: String, config: McpConfig) -> Arc<Self> {
        let (ev_tx, mut ev_rx) = mpsc::channel::<CallEvent>(128);
        let call_bridge = Arc::new(CallBridge::spawn_headless(session.clone(), ev_tx));
        let (shutdown_tx, mut shutdown_rx) = watch::channel(false);

        let runtime = Arc::new(Self {
            session,
            db_path,
            config: Arc::new(config),
            events: Arc::new(McpEventBus::new()),
            call_bridge,
            call_state: Arc::new(RwLock::new(CallRuntimeState::default())),
            video_frames: Arc::new(RwLock::new(HashMap::new())),
            poll_state: Arc::new(Mutex::new((1, PollState::default()))),
            poll_lock: Arc::new(Mutex::new(())),
            pending_qr: Arc::new(Mutex::new(None)),
            subscriptions: Arc::new(std::sync::Mutex::new(HashSet::new())),
            log_level: Arc::new(std::sync::Mutex::new("info".to_string())),
            download_hook: RwLock::new(None),
            bound_thread_is_group: RwLock::new(None),
            pending_media_state: RwLock::new(None),
            session_gen: AtomicU64::new(1),
            pending_poll_batch: Arc::new(Mutex::new(None)),
            poll_baseline: Arc::new(Mutex::new((0, String::new()))),
            pending_sent_cleanup: Arc::new(Mutex::new(Vec::new())),
            live_receipt_seen: Arc::new(std::sync::Mutex::new((String::new(), HashSet::new()))),
            mcp_sessions: std::sync::Mutex::new(McpSessionStore::default()),
            scheduler_owner: format!("mcp-{}", std::process::id()),
            workers_started: AtomicBool::new(false),
            shutdown_tx,
        });

        let rt_ev = Arc::clone(&runtime);
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                    }
                    maybe_ev = ev_rx.recv() => {
                        match maybe_ev {
                            Some(ev) => rt_ev.ingest_call_event(ev),
                            None => break,
                        }
                    }
                }
            }
        });

        runtime
    }

    /// Return `true` after [`Self::shutdown`] has signaled runtime shutdown.
    pub fn is_shutdown(&self) -> bool {
        *self.shutdown_tx.borrow()
    }

    /// Run a blocking SQLite operation against `ctx`'s database using PR #255 profile-ownership
    /// verification and explicit [`HistoryAccess`] locking/schema discipline.
    ///
    /// # Errors
    /// Returns [`ProfileAccessDenied`] when `profile_owner` denies access, or any underlying SQLite/task error.
    pub async fn with_history_for_ctx<T: Send + 'static>(
        &self,
        ctx: &SessionContext,
        access: HistoryAccess,
        operation: impl FnOnce(&mut MessageStore, &str) -> Result<T> + Send + 'static,
    ) -> Result<Option<T>> {
        let Some(path) = ctx.db_path.clone() else {
            return Ok(None);
        };
        let configured = !self.db_path.is_empty();
        let uin = ctx.uin.clone();
        tokio::task::spawn_blocking(move || {
            let mut store = MessageStore::open_no_migrate_checked(&path, |conn| {
                if configured {
                    let tx = conn.unchecked_transaction()?;
                    check_configured_history_owner(&tx, &uin)?;
                    tx.commit()?;
                }
                Ok(())
            })?;
            if matches!(
                access,
                HistoryAccess::ReadMessages | HistoryAccess::WriteMessages
            ) {
                store.ensure_schema()?;
            }
            store.conn.execute_batch(match access {
                HistoryAccess::WriteMessages | HistoryAccess::WriteScheduled => "BEGIN IMMEDIATE",
                HistoryAccess::ReadMessages | HistoryAccess::ReadScheduled => "BEGIN DEFERRED",
            })?;
            if configured {
                check_configured_history_owner(&store.conn, &uin)?;
            }
            if matches!(access, HistoryAccess::WriteScheduled) {
                scheduler::init_scheduler_schema_in_tx(&store.conn)?;
            }
            let result = operation(&mut store, &uin)?;
            store.conn.execute_batch("COMMIT")?;
            Ok(Some(result))
        })
        .await?
    }

    /// Resolve and latch the direct-vs-group identity of `--thread` using a caller-supplied
    /// [`SessionContext`] snapshot, ensuring authorization and DB queries share one session generation.
    ///
    /// # Errors
    /// Returns an error if SQLite lookup fails, `profile_owner` rejects access, or the bound bare ID is ambiguous across direct and group rows.
    pub async fn resolve_bound_thread_is_group_for_ctx(
        &self,
        ctx: &SessionContext,
    ) -> std::result::Result<Option<bool>, String> {
        let Some(ref bound) = self.config.bound_thread else {
            return Ok(None);
        };
        if super::config::is_group_thread_alias(bound) {
            return Ok(Some(true));
        }
        if let Ok(guard) = self.bound_thread_is_group.read() {
            if let Some((gen, latched)) = *guard {
                if gen == ctx.gen {
                    return Ok(Some(latched));
                }
            }
        }
        let resolved = if ctx.db_path.is_some() {
            let bound_owned = bound.clone();
            let inferred = self
                .with_history_for_ctx(ctx, HistoryAccess::ReadMessages, move |st, _| {
                    st.infer_unambiguous_thread_type(&bound_owned)
                })
                .await
                .map_err(|e| {
                    if is_profile_access_denied_err(&e) {
                        PROFILE_ACCESS_ERROR.to_string()
                    } else {
                        format!("Không thể xác định loại hội thoại ràng buộc: {e}")
                    }
                })?
                .unwrap_or(store::InferredThreadType::Unknown);
            match inferred {
                store::InferredThreadType::Direct | store::InferredThreadType::Unknown => false,
                store::InferredThreadType::Group => true,
                store::InferredThreadType::Ambiguous => {
                    return Err(format!(
                        "wrong_thread: Ràng buộc --thread '{bound}' không xác định rõ cá nhân hay nhóm (tồn tại cả hai loại trong SQLite); hãy chỉ định rõ 'group_{}' cho nhóm.",
                        super::config::normalize_thread_key(bound)
                    ));
                }
            }
        } else {
            false
        };
        if let Ok(mut guard) = self.bound_thread_is_group.write() {
            if let Some((gen, existing)) = *guard {
                if gen == ctx.gen {
                    return Ok(Some(existing));
                }
            }
            if self.current_session_gen() == ctx.gen {
                *guard = Some((ctx.gen, resolved));
            }
        }
        Ok(Some(resolved))
    }

    /// Resolve and latch the direct-vs-group identity of `--thread` for the current session generation.
    /// Rejects an ambiguous bare ID when SQLite stores both direct and group rows for it.
    ///
    /// # Errors
    /// Returns an error if SQLite lookup fails or the bound bare ID is ambiguous across direct and group rows.
    pub async fn resolve_bound_thread_is_group(&self) -> std::result::Result<Option<bool>, String> {
        let Some(ref bound) = self.config.bound_thread else {
            return Ok(None);
        };
        if super::config::is_group_thread_alias(bound) {
            return Ok(Some(true));
        }
        let ctx = self.snapshot_session_context().await;
        self.resolve_bound_thread_is_group_for_ctx(&ctx).await
    }

    /// Install or clear a test download hook used instead of live HTTP sockets in `zalo_download_file`.
    pub fn set_download_hook(&self, hook: Option<DownloadHook>) {
        if let Ok(mut guard) = self.download_hook.write() {
            *guard = hook;
        }
    }

    /// Return the current monotonic session generation counter.
    pub fn current_session_gen(&self) -> u64 {
        self.session_gen.load(Ordering::SeqCst)
    }

    /// Atomically snapshot the active session, UIN, resolved SQLite path, and session generation.
    pub async fn snapshot_session_context(&self) -> SessionContext {
        let s = self.session.lock().await;
        let gen = self.session_gen.load(Ordering::SeqCst);
        let uin = s.login.as_ref().map(|l| l.uin.clone()).unwrap_or_default();
        let db_path = resolve_db_for_uin_with_fallback(
            &uin,
            &self.db_path,
            self.config.allow_empty_account_db_fallback,
        );
        SessionContext {
            gen,
            session: s.clone(),
            uin,
            db_path,
        }
    }

    /// Resolve the active session's UIN and effective SQLite database path dynamically.
    pub async fn resolve_session_context(&self) -> (String, Option<String>) {
        let ctx = self.snapshot_session_context().await;
        (ctx.uin, ctx.db_path)
    }

    /// Atomically install a new logged-in or switched session, acquiring all polling locks
    /// upfront (`session -> poll_state -> pending_poll_batch -> poll_baseline`) so cancellation
    /// cannot split `session_gen` and cursor state.
    pub async fn replace_session(&self, new_session: Session) {
        let mut s = self.session.lock().await;
        let mut ps = self.poll_state.lock().await;
        let mut pending = self.pending_poll_batch.lock().await;
        let mut baseline = self.poll_baseline.lock().await;
        *s = new_session;
        let new_gen = self.session_gen.fetch_add(1, Ordering::SeqCst) + 1;
        *ps = (new_gen, PollState::default());
        *pending = None;
        *baseline = (0, String::new());
        if let Ok(mut guard) = self.bound_thread_is_group.write() {
            *guard = None;
        }
        if let Ok(mut seen) = self.live_receipt_seen.lock() {
            seen.0.clear();
            seen.1.clear();
        }
        drop(baseline);
        drop(pending);
        drop(ps);
        drop(s);
        *self.pending_qr.lock().await = None;
        if let Ok(mut subs) = self.subscriptions.lock() {
            subs.clear();
        }
        self.events.clear_buffer();
        self.clear_mcp_sessions();
        self.call_bridge.reset_for_session_change().await;
        if let Ok(mut pending) = self.pending_media_state.write() {
            *pending = None;
        }
        if let Ok(mut cs) = self.call_state.write() {
            *cs = CallRuntimeState::default();
        }
        if let Ok(mut vf) = self.video_frames.write() {
            vf.clear();
        }
    }

    /// Execute one serialized message-polling cycle under `poll_lock`, retaining fetched batches across
    /// SQLite write failures and only committing the `PollState` cursor on persistence success.
    ///
    /// # Errors
    /// Returns an error if the session is logged out, changed mid-sync, or SQLite/remote fetch fails.
    pub async fn poll_sync_once(
        self: &Arc<Self>,
        is_baseline: bool,
    ) -> Result<(SessionContext, PollSyncOutcome)> {
        self.poll_sync_once_with_cancel_emit(is_baseline, false)
            .await
    }

    /// Variant of [`Self::poll_sync_once`] that survives caller future cancellation during SQLite
    /// persistence and publishes committed live events even when the caller drops the future.
    ///
    /// # Errors
    /// Returns an error if the session is logged out, changed mid-sync, or SQLite/remote fetch fails.
    pub async fn poll_sync_once_with_cancel_emit(
        self: &Arc<Self>,
        force_baseline: bool,
        emit_autoreply_on_cancel: bool,
    ) -> Result<(SessionContext, PollSyncOutcome)> {
        let poll_guard = Arc::clone(&self.poll_lock).lock_owned().await;
        let ctx = self.snapshot_session_context().await;
        if ctx.session.login.is_none() {
            anyhow::bail!("Chưa đăng nhập phiên Zalo");
        }
        let Some(db) = ctx.db_path.clone() else {
            anyhow::bail!("Chưa xác định được cơ sở dữ liệu tài khoản");
        };

        let effective_baseline = {
            let bl = self.poll_baseline.lock().await;
            force_baseline || bl.0 != ctx.gen || bl.1 != ctx.uin
        };

        let pending_opt = {
            let mut slot = self.pending_poll_batch.lock().await;
            if slot
                .as_ref()
                .is_some_and(|p| p.gen != ctx.gen || p.db_path != db)
            {
                *slot = None;
            }
            slot.clone()
        };

        let (threads, ps, fetched_remote, was_pending, batch_is_baseline) = if let Some(pending) =
            pending_opt
        {
            (
                pending.threads,
                pending.next_poll_state,
                pending.fetched_remote,
                true,
                pending.is_baseline || effective_baseline,
            )
        } else {
            let mut threads = self
                .with_history_for_ctx(&ctx, HistoryAccess::ReadMessages, |st, uin| {
                    Ok(load_account_threads_on_store(uin, st, 10))
                })
                .await?
                .unwrap_or_default();

            let mut ps = {
                let ps_guard = self.poll_state.lock().await;
                if ps_guard.0 != ctx.gen || self.current_session_gen() != ctx.gen {
                    anyhow::bail!("Phiên Zalo vừa thay đổi trong khi đồng bộ");
                }
                if effective_baseline {
                    PollState::default()
                } else {
                    ps_guard.1.clone()
                }
            };

            let fetched_remote =
                chat::poll_new_messages_fetch_remote(&ctx.session, &mut ps, &mut threads).await?;
            if self.current_session_gen() != ctx.gen {
                anyhow::bail!("Phiên Zalo vừa thay đổi trong khi đồng bộ");
            }
            (threads, ps, fetched_remote, false, effective_baseline)
        };

        let (tx, rx) = tokio::sync::oneshot::channel();
        let rt = Arc::clone(self);
        tokio::spawn(async move {
            let _hold_poll_lock = poll_guard;
            let threads_to_save = threads.clone();
            let save_res = rt
                .with_history_for_ctx(&ctx, HistoryAccess::WriteMessages, move |store, _| {
                    store::persist_threads_returning_new_preserving_local(store, &threads_to_save)
                })
                .await;

            let final_res: Result<(SessionContext, PollSyncOutcome)> = match save_res {
                Ok(inserted_opt) => {
                    let inserted = inserted_opt.unwrap_or_default();
                    let mut ps_guard = rt.poll_state.lock().await;
                    let mut pending_guard = rt.pending_poll_batch.lock().await;
                    let mut baseline_guard = rt.poll_baseline.lock().await;
                    if ps_guard.0 != ctx.gen || rt.current_session_gen() != ctx.gen {
                        Err(anyhow::anyhow!("Phiên Zalo vừa thay đổi trong khi đồng bộ"))
                    } else {
                        *ps_guard = (ctx.gen, ps);
                        *pending_guard = None;
                        if fetched_remote {
                            *baseline_guard = (ctx.gen, ctx.uin.clone());
                        }
                        drop(baseline_guard);
                        drop(pending_guard);
                        drop(ps_guard);
                        let (bound_ok, bound_hint) =
                            match rt.resolve_bound_thread_is_group_for_ctx(&ctx).await {
                                Ok(h) => (true, h),
                                Err(_) => (false, None),
                            };
                        let thread_count = if bound_ok {
                            threads
                                .iter()
                                .filter(|t| {
                                    rt.config
                                        .is_thread_allowed_typed(&t.id, t.is_group, bound_hint)
                                })
                                .count()
                        } else {
                            0
                        };
                        Ok((
                            ctx.clone(),
                            PollSyncOutcome {
                                inserted,
                                thread_count,
                                fetched_remote,
                                is_baseline: batch_is_baseline,
                            },
                        ))
                    }
                }
                Err(e) => {
                    if !was_pending && fetched_remote && rt.current_session_gen() == ctx.gen {
                        *rt.pending_poll_batch.lock().await = Some(PendingPollBatch {
                            gen: ctx.gen,
                            db_path: db,
                            next_poll_state: ps,
                            threads,
                            fetched_remote,
                            is_baseline: batch_is_baseline,
                        });
                    }
                    Err(e)
                }
            };
            drop(_hold_poll_lock);

            if let Ok((ref done_ctx, ref outcome)) = final_res {
                if rt.current_session_gen() == done_ctx.gen && !rt.is_app_locked() {
                    if let Ok(bound_hint) = rt.resolve_bound_thread_is_group_for_ctx(done_ctx).await
                    {
                        let allowed_added = outcome
                            .inserted
                            .iter()
                            .filter(|(tid, _, is_group, _)| {
                                rt.config
                                    .is_thread_allowed_typed(tid, *is_group, bound_hint)
                            })
                            .count();
                        if !outcome.is_baseline && !outcome.inserted.is_empty() {
                            emit_live_messages(
                                &rt,
                                done_ctx,
                                outcome.inserted.clone(),
                                emit_autoreply_on_cancel,
                            )
                            .await;
                        }
                        if allowed_added > 0 {
                            rt.events.publish(
                                "messages_synced",
                                None,
                                json!({ "added": allowed_added, "thread_count": outcome.thread_count }),
                            );
                        }
                    }
                }
            }
            let _ = tx.send(final_res);
        });

        match rx.await {
            Ok(res) => res,
            Err(_) => anyhow::bail!("Tác vụ đồng bộ bị hủy"),
        }
    }

    /// Return `true` when App Lock currently blocks MCP/REST access.
    pub fn is_app_locked(&self) -> bool {
        self.config.is_app_locked()
    }

    /// Reject requests when App Lock is enabled or unreadable.
    ///
    /// # Errors
    /// Returns an `app_locked:` error when PIN lock protection is active.
    pub fn check_app_unlocked(&self) -> std::result::Result<(), String> {
        self.config.check_app_unlocked()
    }

    /// Return `true` when `ev` is permitted under current App Lock and typed thread scope.
    pub fn is_event_permitted(&self, ev: &McpEvent, bound_is_group_hint: Option<bool>) -> bool {
        if self.is_app_locked() {
            return false;
        }
        if let Some(ref tid) = ev.thread_id {
            if !self.config.is_thread_allowed(tid) {
                return false;
            }
            if self.config.bound_thread.is_some() {
                let ev_is_group = ev
                    .is_group
                    .unwrap_or_else(|| super::config::is_group_thread_alias(tid));
                if !self
                    .config
                    .is_thread_allowed_typed(tid, ev_is_group, bound_is_group_hint)
                {
                    return false;
                }
            }
            return true;
        }
        !(self.config.bound_thread.is_some()
            && matches!(
                ev.kind.as_str(),
                "autoreply_updated" | "account_switched" | "session_logged_in"
            ))
    }

    /// Mint a new CSPRNG HTTP `Mcp-Session-Id` token, evicting the oldest session if full.
    ///
    /// # Errors
    /// Returns an error if the OS CSPRNG fails.
    pub fn create_mcp_session(&self) -> Result<String> {
        let mut raw = [0_u8; 24];
        getrandom::fill(&mut raw).map_err(|e| anyhow::anyhow!("CSPRNG error: {e}"))?;
        let sid: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        let mut evicted_tx = None;
        {
            let mut reg = self
                .mcp_sessions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if reg.order.len() >= MAX_MCP_HTTP_SESSIONS {
                while reg.order.len() >= MAX_MCP_HTTP_SESSIONS {
                    if let Some(old_id) = reg.order.pop_front() {
                        if let Some(tx) = reg.sessions.remove(&old_id) {
                            evicted_tx = Some(tx);
                            break;
                        }
                    }
                }
            }
            let (closed_tx, _) = watch::channel(false);
            reg.sessions.insert(sid.clone(), closed_tx);
            reg.order.push_back(sid.clone());
        }
        if let Some(tx) = evicted_tx {
            let _ = tx.send(true);
        }
        Ok(sid)
    }

    /// Return `true` when `session_id` is currently active in the HTTP session registry.
    pub fn is_mcp_session_active(&self, session_id: &str) -> bool {
        let reg = self
            .mcp_sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        reg.sessions.get(session_id).is_some_and(|tx| !*tx.borrow())
    }

    /// Subscribe to closure notifications for `session_id`, returning `None` if unknown/closed.
    pub fn subscribe_mcp_session_closed(&self, session_id: &str) -> Option<watch::Receiver<bool>> {
        let reg = self
            .mcp_sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        reg.sessions
            .get(session_id)
            .filter(|tx| !*tx.borrow())
            .map(watch::Sender::subscribe)
    }

    /// Terminate an active HTTP `Mcp-Session-Id` and notify any open SSE stream to close.
    pub fn terminate_mcp_session(&self, session_id: &str) -> bool {
        let removed = {
            let mut reg = self
                .mcp_sessions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            reg.order.retain(|id| id != session_id);
            reg.sessions.remove(session_id)
        };
        if let Some(tx) = removed {
            let _ = tx.send(true);
            true
        } else {
            false
        }
    }

    /// Close and clear all registered HTTP `Mcp-Session-Id` sessions.
    pub fn clear_mcp_sessions(&self) {
        let drained = {
            let mut reg = self
                .mcp_sessions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            reg.order.clear();
            std::mem::take(&mut reg.sessions)
        };
        for (_, tx) in drained {
            let _ = tx.send(true);
        }
    }

    fn cached_bound_thread_is_group(&self) -> Option<bool> {
        let cur_gen = self.current_session_gen();
        self.bound_thread_is_group
            .read()
            .ok()
            .and_then(|g| *g)
            .and_then(|(gen, latched)| (gen == cur_gen).then_some(latched))
            .or_else(|| {
                self.config
                    .bound_thread
                    .as_deref()
                    .filter(|b| super::config::is_group_thread_alias(b))
                    .map(|_| true)
            })
    }

    /// Return thread-authorized `(call_state, live_snapshot, available_frame_keys)` with disallowed
    /// call details and stale video frames redacted.
    pub fn filtered_call_view(
        &self,
        live: Option<CallSnapshot>,
    ) -> (CallRuntimeState, Option<CallSnapshot>, Vec<String>) {
        let (cs, live_out, frames, _) = self.filtered_call_view_redacted(live);
        (cs, live_out, frames)
    }

    /// Record acknowledged mic/cam flags for `call_id` or stage them until `StateChanged` assigns
    /// `call_state.call_id`, ignoring stale acknowledgements for ended or different calls.
    pub(crate) fn record_acked_media_state(&self, call_id: i64, mic_on: bool, cam_on: bool) {
        if let Ok(mut cs) = self.call_state.write() {
            if let Ok(mut pending) = self.pending_media_state.write() {
                if cs.state != "free" && cs.call_id == Some(call_id) {
                    cs.mic_on = mic_on;
                    cs.cam_on = cam_on;
                    if pending.is_some_and(|(cid, _, _)| cid == call_id) {
                        *pending = None;
                    }
                } else if cs.state != "free" && cs.call_id.is_none() {
                    *pending = Some((call_id, mic_on, cam_on));
                }
            }
        }
    }

    /// Thread-authorized view helper returning `(call_state, live_snapshot, available_frame_keys, redacted)`
    /// where `redacted` is `true` whenever a disallowed live or cached call was stripped.
    pub fn filtered_call_view_redacted(
        &self,
        live: Option<CallSnapshot>,
    ) -> (CallRuntimeState, Option<CallSnapshot>, Vec<String>, bool) {
        self.filtered_call_view_redacted_with_hint(live, self.cached_bound_thread_is_group())
    }

    /// Type-aware variant of [`Self::filtered_call_view_redacted`] taking an explicit `bound_hint`.
    pub fn filtered_call_view_redacted_with_hint(
        &self,
        live: Option<CallSnapshot>,
        bound_hint: Option<bool>,
    ) -> (CallRuntimeState, Option<CallSnapshot>, Vec<String>, bool) {
        let live_forbidden = live.as_ref().is_some_and(|snap| {
            let tid = if snap.thread_id.is_empty() {
                snap.partner_id.as_str()
            } else {
                snap.thread_id.as_str()
            };
            !self.config.is_thread_allowed(tid)
                || !self
                    .config
                    .is_thread_allowed_typed(tid, snap.is_group, bound_hint)
        });
        let mut cs = self
            .call_state
            .read()
            .map(|c| c.clone())
            .unwrap_or_default();
        let cs_forbidden = cs.partner_id.as_deref().is_some_and(|tid| {
            !self.config.is_thread_allowed(tid)
                || !self
                    .config
                    .is_thread_allowed_typed(tid, cs.is_group, bound_hint)
        });

        if live_forbidden || cs_forbidden {
            let redacted = CallRuntimeState {
                mic_on: cs.mic_on,
                cam_on: cs.cam_on,
                ..CallRuntimeState::default()
            };
            return (redacted, None, Vec::new(), true);
        }

        if cs.state != "free" && cs.call_id.is_none() {
            if let Some(ref snap) = live {
                if let Ok(pending) = self.pending_media_state.read() {
                    if let Some((p_cid, p_mic, p_cam)) = *pending {
                        if p_cid == snap.call_id {
                            cs.mic_on = p_mic;
                            cs.cam_on = p_cam;
                        }
                    }
                }
            }
        }

        let mut visible_cids: Vec<i64> = Vec::new();
        if let Some(ref snap) = live {
            if !visible_cids.contains(&snap.call_id) {
                visible_cids.push(snap.call_id);
            }
            for &leg_cid in &snap.leg_call_ids {
                if !visible_cids.contains(&leg_cid) {
                    visible_cids.push(leg_cid);
                }
            }
        }
        if let Some(cid) = cs.call_id {
            if !visible_cids.contains(&cid) {
                visible_cids.push(cid);
            }
        }
        let started_ms = cs.started_at_ms;
        let frame_keys = if visible_cids.is_empty() {
            Vec::new()
        } else {
            self.video_frames
                .read()
                .ok()
                .map(|frames| {
                    let mut keys: Vec<String> = frames
                        .iter()
                        .filter(|(_, f)| {
                            f.call_id.is_some_and(|cid| visible_cids.contains(&cid))
                                && started_ms.is_none_or(|start| f.captured_at_ms >= start)
                        })
                        .map(|(k, _)| k.clone())
                        .collect();
                    keys.sort();
                    keys
                })
                .unwrap_or_default()
        };
        (cs, live, frame_keys, false)
    }

    /// Signal all background loops and the call bridge to stop cleanly and terminate active HTTP MCP sessions.
    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
        self.call_bridge.shutdown();
        self.clear_mcp_sessions();
    }

    /// Ingest a [`CallEvent`] emitted by `CallBridge`, updating live call state,
    /// caching video frames, and publishing [`super::events::McpEvent`] entries when unlocked.
    pub fn ingest_call_event(&self, ev: CallEvent) {
        let bound_hint = self.cached_bound_thread_is_group();
        match ev {
            CallEvent::IncomingCall {
                call_id,
                caller_id,
                caller_name,
                is_video,
                is_group,
            } => {
                if let Ok(mut frames) = self.video_frames.write() {
                    frames.retain(|_, f| f.call_id == Some(call_id));
                }
                if let Ok(mut cs) = self.call_state.write() {
                    cs.state = "incoming".into();
                    cs.call_id = Some(call_id);
                    cs.pending_dial_id = None;
                    cs.partner_id = Some(caller_id.clone());
                    cs.partner_name = Some(caller_name.clone());
                    cs.is_video = is_video;
                    cs.is_group = is_group;
                    cs.cam_on = is_video;
                    cs.started_at_ms = Some(unix_now_ms());
                    cs.last_reject_code = None;
                    cs.last_reject_reason = None;
                    if let Ok(mut pending) = self.pending_media_state.write() {
                        if let Some((p_cid, p_mic, p_cam)) = *pending {
                            if p_cid == call_id {
                                cs.mic_on = p_mic;
                                cs.cam_on = p_cam;
                                *pending = None;
                            }
                        }
                    }
                }
                let allowed = self.config.is_thread_allowed(&caller_id)
                    && self
                        .config
                        .is_thread_allowed_typed(&caller_id, is_group, bound_hint);
                if !self.is_app_locked() && allowed {
                    self.events.publish(
                        "call_incoming",
                        Some(caller_id.clone()),
                        json!({
                            "call_id": call_id,
                            "caller_id": caller_id,
                            "caller_name": caller_name,
                            "is_video": is_video,
                            "is_group": is_group,
                        }),
                    );
                }
            }
            CallEvent::StateChanged {
                state,
                call_id,
                thread_id,
            } => {
                let (eff_cid, partner_tid, ev_is_group, tid_allowed, owns_active) =
                    if let Ok(mut cs) = self.call_state.write() {
                        let eff_cid = call_id;
                        let owns_active = match (call_id, cs.call_id) {
                            (Some(ev_cid), Some(cur_cid)) => ev_cid == cur_cid,
                            (Some(_), None) => {
                                thread_id.is_none()
                                    || cs.partner_id.is_none()
                                    || cs.partner_id == thread_id
                            }
                            (None, Some(_)) => false,
                            (None, None) => {
                                if thread_id.is_none() {
                                    cs.pending_dial_id.is_none() && cs.partner_id.is_none()
                                } else {
                                    cs.partner_id.is_none() || cs.partner_id == thread_id
                                }
                            }
                        };
                        let eff_tid = thread_id.or_else(|| {
                            if call_id.is_some() && owns_active {
                                cs.partner_id.clone()
                            } else {
                                None
                            }
                        });
                        let ev_is_group = if owns_active {
                            cs.is_group
                                || eff_tid
                                    .as_deref()
                                    .is_some_and(super::config::is_group_thread_alias)
                        } else {
                            eff_tid
                                .as_deref()
                                .is_some_and(super::config::is_group_thread_alias)
                        };
                        let allowed = eff_tid.as_deref().is_none_or(|tid| {
                            self.config.is_thread_allowed(tid)
                                && self
                                    .config
                                    .is_thread_allowed_typed(tid, ev_is_group, bound_hint)
                        });
                        if owns_active {
                            if state == "free" {
                                cs.state = "free".into();
                                cs.call_id = None;
                                cs.pending_dial_id = None;
                                cs.partner_id = None;
                                cs.partner_name = None;
                                cs.is_video = false;
                                cs.is_group = false;
                                cs.mic_on = true;
                                cs.cam_on = false;
                                cs.started_at_ms = None;
                                if let Ok(mut pending) = self.pending_media_state.write() {
                                    *pending = None;
                                }
                            } else {
                                cs.state = state.clone();
                                if let Some(ev_cid) = call_id {
                                    cs.call_id = Some(ev_cid);
                                    cs.pending_dial_id = None;
                                    if let Ok(mut pending) = self.pending_media_state.write() {
                                        if let Some((p_cid, p_mic, p_cam)) = *pending {
                                            if p_cid == ev_cid {
                                                cs.mic_on = p_mic;
                                                cs.cam_on = p_cam;
                                                *pending = None;
                                            }
                                        }
                                    }
                                }
                                if eff_tid.is_some() && cs.partner_id.is_none() {
                                    cs.partner_id = eff_tid.clone();
                                }
                                if cs.started_at_ms.is_none() {
                                    cs.started_at_ms = Some(unix_now_ms());
                                }
                            }
                        } else if state == "free" {
                            if let Some(ev_cid) = call_id {
                                if let Ok(mut pending) = self.pending_media_state.write() {
                                    if pending.is_some_and(|(p_cid, _, _)| p_cid == ev_cid) {
                                        *pending = None;
                                    }
                                }
                            }
                        }
                        (eff_cid, eff_tid, ev_is_group, allowed, owns_active)
                    } else {
                        let ev_is_group = thread_id
                            .as_deref()
                            .is_some_and(super::config::is_group_thread_alias);
                        (call_id, thread_id, ev_is_group, false, false)
                    };
                if state == "free" {
                    if let Ok(mut frames) = self.video_frames.write() {
                        if let Some(ev_cid) = call_id {
                            frames.retain(|_, f| f.call_id != Some(ev_cid));
                        } else if owns_active {
                            frames.retain(|_, f| f.call_id.is_some());
                        }
                    }
                }
                if !self.is_app_locked() && tid_allowed {
                    let mut data = json!({ "state": state, "is_group": ev_is_group });
                    if let Some(cid) = eff_cid {
                        data["call_id"] = json!(cid);
                    }
                    self.events.publish("call_state_changed", partner_tid, data);
                }
            }
            CallEvent::Rejected {
                code,
                reason,
                call_id,
                thread_id,
            } => {
                let (eff_cid, partner_tid, ev_is_group, tid_allowed, owns_active) =
                    if let Ok(mut cs) = self.call_state.write() {
                        let eff_cid = call_id;
                        let owns_active = match (call_id, cs.call_id) {
                            (Some(ev_cid), Some(cur_cid)) => ev_cid == cur_cid,
                            (Some(_), None) => {
                                thread_id.is_none()
                                    || cs.partner_id.is_none()
                                    || cs.partner_id == thread_id
                            }
                            (None, Some(_)) => false,
                            (None, None) => {
                                if thread_id.is_none() {
                                    cs.pending_dial_id.is_none() && cs.partner_id.is_none()
                                } else {
                                    cs.partner_id.is_none() || cs.partner_id == thread_id
                                }
                            }
                        };
                        let eff_tid = thread_id.or_else(|| {
                            if call_id.is_some() && owns_active {
                                cs.partner_id.clone()
                            } else {
                                None
                            }
                        });
                        let ev_is_group = if owns_active {
                            cs.is_group
                                || eff_tid
                                    .as_deref()
                                    .is_some_and(super::config::is_group_thread_alias)
                        } else {
                            eff_tid
                                .as_deref()
                                .is_some_and(super::config::is_group_thread_alias)
                        };
                        let allowed = eff_tid.as_deref().is_none_or(|tid| {
                            self.config.is_thread_allowed(tid)
                                && self
                                    .config
                                    .is_thread_allowed_typed(tid, ev_is_group, bound_hint)
                        });
                        if owns_active {
                            cs.state = "free".into();
                            cs.call_id = None;
                            cs.pending_dial_id = None;
                            cs.partner_id = None;
                            cs.partner_name = None;
                            cs.is_video = false;
                            cs.is_group = false;
                            cs.mic_on = true;
                            cs.cam_on = false;
                            cs.started_at_ms = None;
                            if allowed {
                                cs.last_reject_code = Some(code);
                                cs.last_reject_reason = Some(reason.clone());
                            }
                        }
                        if let Ok(mut pending) = self.pending_media_state.write() {
                            if owns_active
                                || call_id.is_some_and(|ev_cid| {
                                    pending.is_some_and(|(p_cid, _, _)| p_cid == ev_cid)
                                })
                            {
                                *pending = None;
                            }
                        }
                        (eff_cid, eff_tid, ev_is_group, allowed, owns_active)
                    } else {
                        let ev_is_group = thread_id
                            .as_deref()
                            .is_some_and(super::config::is_group_thread_alias);
                        (call_id, thread_id, ev_is_group, false, false)
                    };
                if let Ok(mut frames) = self.video_frames.write() {
                    if let Some(ev_cid) = call_id {
                        frames.retain(|_, f| f.call_id != Some(ev_cid));
                    } else if owns_active {
                        frames.retain(|_, f| f.call_id.is_some());
                    }
                }
                if !self.is_app_locked() && tid_allowed {
                    let mut data =
                        json!({ "code": code, "reason": reason, "is_group": ev_is_group });
                    if let Some(cid) = eff_cid {
                        data["call_id"] = json!(cid);
                    }
                    self.events.publish("call_rejected", partner_tid, data);
                }
            }
            CallEvent::VideoFrame {
                call_id,
                key,
                width,
                height,
                rgba,
            } => {
                if let Ok(mut frames) = self.video_frames.write() {
                    frames.insert(
                        key,
                        CapturedVideoFrame {
                            call_id,
                            width,
                            height,
                            rgba,
                            captured_at_unix: crate::login::unix_now(),
                            captured_at_ms: unix_now_ms(),
                        },
                    );
                }
            }
            CallEvent::VideoFrameCleared { call_id, key } => {
                if let Ok(mut frames) = self.video_frames.write() {
                    if call_id.is_none() || frames.get(&key).is_some_and(|f| f.call_id == call_id) {
                        frames.remove(&key);
                    }
                }
            }
            CallEvent::StatusUpdate {
                message,
                call_id,
                thread_id,
            } => {
                let (eff_cid, eff_tid, ev_is_group, tid_allowed) =
                    if let Ok(mut cs) = self.call_state.write() {
                        let owns_active = match (call_id, cs.call_id) {
                            (Some(ev_cid), Some(cur_cid)) => ev_cid == cur_cid,
                            (Some(_), None) => {
                                thread_id.is_none()
                                    || cs.partner_id.is_none()
                                    || cs.partner_id == thread_id
                            }
                            (None, Some(_)) => false,
                            (None, None) => {
                                if thread_id.is_none() {
                                    cs.pending_dial_id.is_none() && cs.partner_id.is_none()
                                } else {
                                    cs.partner_id.is_none() || cs.partner_id == thread_id
                                }
                            }
                        };
                        let eff_tid = thread_id.or_else(|| {
                            if call_id.is_some() && owns_active {
                                cs.partner_id.clone()
                            } else {
                                None
                            }
                        });
                        let ev_is_group = if owns_active {
                            cs.is_group
                                || eff_tid
                                    .as_deref()
                                    .is_some_and(super::config::is_group_thread_alias)
                        } else {
                            eff_tid
                                .as_deref()
                                .is_some_and(super::config::is_group_thread_alias)
                        };
                        let allowed = eff_tid.as_deref().is_none_or(|tid| {
                            self.config.is_thread_allowed(tid)
                                && self
                                    .config
                                    .is_thread_allowed_typed(tid, ev_is_group, bound_hint)
                        });
                        if allowed && owns_active {
                            cs.last_status = message.clone();
                        }
                        (call_id, eff_tid, ev_is_group, allowed)
                    } else {
                        let ev_is_group = thread_id
                            .as_deref()
                            .is_some_and(super::config::is_group_thread_alias);
                        (call_id, thread_id, ev_is_group, false)
                    };
                if !tid_allowed || self.is_app_locked() {
                    return;
                }
                let mut payload = json!({ "message": message, "is_group": ev_is_group });
                if let Some(cid) = eff_cid {
                    payload["call_id"] = json!(cid);
                }
                self.events.publish("status", eff_tid, payload);
            }
        }
    }

    /// Subscribe to runtime shutdown notifications.
    pub fn subscribe_shutdown(&self) -> watch::Receiver<bool> {
        self.shutdown_tx.subscribe()
    }

    /// Retry pending SQLite scheduled-message cleanup items, suppressing stale-session events
    /// after session replacement.
    pub async fn flush_pending_sent_cleanup(&self) {
        let pending_cleanup = {
            let mut guard = self.pending_sent_cleanup.lock().await;
            std::mem::take(&mut *guard)
        };
        if pending_cleanup.is_empty() {
            return;
        }
        let mut remaining = Vec::new();
        for (item_gen, item_db, item_id, item_tid, item_is_group) in pending_cleanup {
            let db_ret = item_db.clone();
            let ok = tokio::task::spawn_blocking(move || {
                scheduler::mark_scheduled_sent(&db_ret, item_id).is_ok()
            })
            .await
            .unwrap_or(false);
            if ok {
                if !self.is_app_locked() && self.current_session_gen() == item_gen {
                    let bound_hint = self.resolve_bound_thread_is_group().await.ok().flatten();
                    if self
                        .config
                        .is_thread_allowed_typed(&item_tid, item_is_group, bound_hint)
                    {
                        self.events.publish(
                            "scheduled_updated",
                            Some(item_tid),
                            json!({
                                "id": item_id,
                                "is_group": item_is_group,
                                "status": "sent",
                            }),
                        );
                    }
                }
            } else {
                remaining.push((item_gen, item_db, item_id, item_tid, item_is_group));
            }
        }
        if !remaining.is_empty() {
            let mut guard = self.pending_sent_cleanup.lock().await;
            remaining.extend(std::mem::take(&mut *guard));
            *guard = remaining;
        }
    }

    /// Queue a pending sent cleanup item for deterministic unit testing of stale-session suppression.
    pub async fn enqueue_pending_sent_cleanup_for_test(
        &self,
        gen: u64,
        db_path: String,
        item_id: i64,
        thread_id: String,
    ) {
        let is_group = super::config::is_group_thread_alias(&thread_id);
        self.pending_sent_cleanup
            .lock()
            .await
            .push((gen, db_path, item_id, thread_id, is_group));
    }

    /// Spawn headless WebSocket, periodic message polling, and scheduler tasks
    /// when `config.enable_background_sync` is enabled.
    pub fn start_background_workers(self: &Arc<Self>) {
        if !self.config.enable_background_sync {
            return;
        }
        if self.workers_started.swap(true, Ordering::SeqCst) {
            return;
        }

        {
            let rt = Arc::clone(self);
            tokio::spawn(async move {
                let ctx = rt.snapshot_session_context().await;
                if ctx.session.login.is_none() {
                    return;
                }
                let mut s = ctx.session;
                if let Ok(resp) = crate::login::get_server_info(&s).await {
                    if let Some(d) = resp.get("data") {
                        s.apply_server_info(d);
                        let mut lock = rt.session.lock().await;
                        if rt.current_session_gen() == ctx.gen {
                            lock.domains = s.domains;
                        }
                    }
                }
            });
        }

        {
            let rt = Arc::clone(self);
            let mut shut = self.shutdown_tx.subscribe();
            tokio::spawn(async move {
                let mut ws_rx: Option<mpsc::UnboundedReceiver<crate::socket::WsEvent>> = None;
                let mut ws_sek = String::new();
                let mut ws_gen: u64 = 0;
                loop {
                    if *shut.borrow() {
                        break;
                    }
                    let ctx = rt.snapshot_session_context().await;
                    if ctx.session.login.is_some() {
                        let cur_sek = ctx.session.zpw_sek.clone().unwrap_or_default();
                        if !cur_sek.is_empty()
                            && (ws_rx.is_none() || ws_sek != cur_sek || ws_gen != ctx.gen)
                        {
                            ws_sek = cur_sek;
                            ws_gen = ctx.gen;
                            ws_rx = Some(crate::socket::spawn(ctx.session.clone()));
                        }
                        if let Some(rx) = ws_rx.as_mut() {
                            tokio::select! {
                                _ = shut.changed() => {
                                    if *shut.borrow() {
                                        break;
                                    }
                                }
                                item = tokio::time::timeout(Duration::from_millis(1500), rx.recv()) => {
                                    match item {
                                        Ok(Some(ev)) => {
                                            if rt.current_session_gen() != ctx.gen {
                                                continue;
                                            }
                                            let data_node = ev.payload.get("data").unwrap_or(&ev.payload);
                                            if !rt.is_app_locked() {
                                                for voip_ev in crate::call::extract_voip_controls(data_node) {
                                                    rt.call_bridge.handle_control_event(voip_ev);
                                                }
                                            }
                                            crate::chat::dispatch_file_done_controls(data_node);
                                            if ev.is_chat_ish() {
                                                let mut ws_threads = Vec::new();
                                                if let Some(li) = ctx.session.login.as_ref() {
                                                    if !li.send2me_id.is_empty() {
                                                        ws_threads.push(Thread {
                                                            id: li.send2me_id.clone(),
                                                            name: "Cloud của tôi (Lưu trữ)".into(),
                                                            ..Default::default()
                                                        });
                                                    }
                                                }
                                                chat::merge_previews(&mut ws_threads, &ev.payload);
                                                ws_threads.retain(|t| !t.messages.is_empty());
                                                if !ws_threads.is_empty() {
                                                    chat::resolve_thread_names(&ctx.session, &mut ws_threads).await;
                                                    persist_and_emit_threads(&rt, &ctx, ws_threads, true).await;
                                                }
                                            }
                                        }
                                        Ok(None) => {
                                            ws_rx = None;
                                            tokio::time::sleep(Duration::from_secs(2)).await;
                                        }
                                        Err(_) => {}
                                    }
                                }
                            }
                        } else {
                            tokio::time::sleep(Duration::from_secs(2)).await;
                        }
                    } else {
                        ws_rx = None;
                        ws_sek.clear();
                        ws_gen = 0;
                        tokio::select! {
                            _ = shut.changed() => break,
                            _ = tokio::time::sleep(Duration::from_secs(3)) => {}
                        }
                    }
                }
            });
        }

        {
            let rt = Arc::clone(self);
            let mut shut = self.shutdown_tx.subscribe();
            let cps = Arc::new(Mutex::new(CtrlPollState::default()));
            tokio::spawn(async move {
                let mut last_uin = String::new();
                let mut last_gen: u64 = 0;
                loop {
                    if *shut.borrow() {
                        break;
                    }
                    if rt.is_app_locked() {
                        tokio::select! {
                            _ = shut.changed() => break,
                            _ = tokio::time::sleep(Duration::from_secs(2)) => {}
                        }
                        continue;
                    }
                    let ctx = rt.snapshot_session_context().await;
                    if ctx.gen != last_gen || ctx.uin != last_uin {
                        *cps.lock().await = CtrlPollState::default();
                        last_gen = ctx.gen;
                        last_uin = ctx.uin.clone();
                    }
                    if ctx.session.login.is_some() {
                        let poll_fut = async {
                            let mut st = cps.lock().await;
                            crate::call::poll_control_events_full(&ctx.session, &mut st).await
                        };
                        tokio::select! {
                            _ = shut.changed() => break,
                            res = poll_fut => {
                                if rt.current_session_gen() != ctx.gen || rt.is_app_locked() {
                                    continue;
                                }
                                if let Ok(polled) = res {
                                    for ev in polled.voip {
                                        rt.call_bridge.handle_control_event(ev);
                                    }
                                } else {
                                    tokio::time::sleep(Duration::from_secs(5)).await;
                                }
                            }
                        }
                    } else {
                        tokio::select! {
                            _ = shut.changed() => break,
                            _ = tokio::time::sleep(Duration::from_secs(3)) => {}
                        }
                    }
                }
            });
        }

        {
            let rt = Arc::clone(self);
            let mut shut = self.shutdown_tx.subscribe();
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(Duration::from_secs(15));
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                tick.tick().await;
                loop {
                    tokio::select! {
                        _ = shut.changed() => break,
                        _ = tick.tick() => {}
                    }
                    if rt.is_app_locked() {
                        continue;
                    }
                    let ctx_peek = rt.snapshot_session_context().await;
                    if ctx_peek.session.login.is_none() || ctx_peek.db_path.is_none() {
                        continue;
                    }
                    let _ = rt.poll_sync_once_with_cancel_emit(false, true).await;
                }
            });
        }

        {
            let rt = Arc::clone(self);
            let mut shut = self.shutdown_tx.subscribe();
            tokio::spawn(async move {
                let mut tick = tokio::time::interval(Duration::from_secs(2));
                tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                let mut last_recovered_key: Option<(u64, String, i64)> = None;
                loop {
                    tokio::select! {
                        _ = shut.changed() => break,
                        _ = tick.tick() => {}
                    }
                    if rt.config.read_only || rt.is_app_locked() {
                        continue;
                    }
                    let ctx = rt.snapshot_session_context().await;
                    let Some(db) = ctx.db_path.clone() else {
                        continue;
                    };

                    rt.flush_pending_sent_cleanup().await;
                    if !rt.db_path.is_empty()
                        && rt
                            .with_history_for_ctx(&ctx, HistoryAccess::ReadScheduled, |_, _| Ok(()))
                            .await
                            .is_err()
                    {
                        continue;
                    }
                    let db_clean = db.clone();
                    let _ = tokio::task::spawn_blocking(move || {
                        let _ = scheduler::cleanup_delivered_pending_delete(&db_clean);
                    })
                    .await;

                    let bound_hint = match rt.resolve_bound_thread_is_group_for_ctx(&ctx).await {
                        Ok(hint) => hint,
                        Err(_) => continue,
                    };
                    let now_ts = crate::login::unix_now();

                    let should_recover = last_recovered_key
                        .as_ref()
                        .is_none_or(|(g, d, ts)| *g != ctx.gen || *d != db || now_ts - *ts >= 30);
                    if should_recover {
                        let db_rec = db.clone();
                        let owner_rec = rt.scheduler_owner.clone();
                        let cfg_rec = Arc::clone(&rt.config);
                        let recovered = tokio::task::spawn_blocking(move || {
                            scheduler::recover_stale_sending_messages_for_owner_typed(
                                &db_rec,
                                &owner_rec,
                                now_ts - scheduler::FOREIGN_STALE_CLAIM_SECS,
                                |tid, is_grp| {
                                    cfg_rec.is_thread_allowed_typed(tid, is_grp, bound_hint)
                                },
                            )
                            .unwrap_or(0)
                        })
                        .await
                        .unwrap_or(0);
                        last_recovered_key = Some((ctx.gen, db.clone(), now_ts));
                        if recovered > 0
                            && rt.current_session_gen() == ctx.gen
                            && !rt.is_app_locked()
                        {
                            rt.events.publish(
                                "scheduled_updated",
                                None,
                                json!({ "recovered_stale": recovered }),
                            );
                        }
                    }

                    if ctx.session.login.is_none() || rt.is_app_locked() {
                        continue;
                    }

                    loop {
                        if *shut.borrow()
                            || rt.current_session_gen() != ctx.gen
                            || rt.is_app_locked()
                        {
                            break;
                        }
                        let db_claim = db.clone();
                        let owner_claim = rt.scheduler_owner.clone();
                        let cfg_claim = Arc::clone(&rt.config);
                        let claim_now = crate::login::unix_now();
                        let claim_res = tokio::task::spawn_blocking(move || {
                            scheduler::claim_next_due_scheduled_message_scoped_typed(
                                &db_claim,
                                claim_now,
                                &owner_claim,
                                |tid, is_grp| {
                                    cfg_claim.is_thread_allowed_typed(tid, is_grp, bound_hint)
                                },
                            )
                        })
                        .await;
                        let Some(item) = claim_res.ok().and_then(Result::ok).flatten() else {
                            break;
                        };

                        if *shut.borrow()
                            || rt.current_session_gen() != ctx.gen
                            || rt.is_app_locked()
                        {
                            let db_rel = db.clone();
                            let owner_rel = rt.scheduler_owner.clone();
                            let _ = tokio::task::spawn_blocking(move || {
                                let _ = scheduler::release_claimed_scheduled_message(
                                    &db_rel, item.id, &owner_rel,
                                );
                            })
                            .await;
                            break;
                        }

                        if rt.config.read_only
                            || rt.is_app_locked()
                            || !rt.config.is_thread_allowed_typed(
                                &item.thread_id,
                                item.is_group,
                                bound_hint,
                            )
                        {
                            let db_rel = db.clone();
                            let owner_rel = rt.scheduler_owner.clone();
                            let _ = tokio::task::spawn_blocking(move || {
                                let _ = scheduler::release_claimed_scheduled_message(
                                    &db_rel, item.id, &owner_rel,
                                );
                            })
                            .await;
                            continue;
                        }

                        let send_fut = async {
                            if item.is_group {
                                chat::send_group_message(&ctx.session, &item.thread_id, &item.text)
                                    .await
                            } else {
                                chat::send_message(&ctx.session, &item.thread_id, &item.text).await
                            }
                        };
                        let send_res = match tokio::time::timeout(
                            Duration::from_secs(scheduler::SCHEDULED_SEND_TIMEOUT_SECS),
                            send_fut,
                        )
                        .await
                        {
                            Ok(r) => r,
                            Err(_) => Err(anyhow::anyhow!("Quá thời gian gửi tin nhắn hẹn giờ")),
                        };
                        let db_upd = db.clone();
                        let owner_upd = rt.scheduler_owner.clone();
                        match send_res {
                            Ok(resp) => {
                                let err_code = resp
                                    .get("error_code")
                                    .and_then(Value::as_i64)
                                    .filter(|c| *c != 0);
                                if let Some(code) = err_code {
                                    let _ = tokio::task::spawn_blocking(move || {
                                        let _ = scheduler::mark_scheduled_failed_for_owner(
                                            &db_upd,
                                            item.id,
                                            &owner_upd,
                                            &format!("Mã lỗi Zalo {code}"),
                                        );
                                    })
                                    .await;
                                    if rt.current_session_gen() == ctx.gen && !rt.is_app_locked() {
                                        rt.events.publish(
                                            "scheduled_updated",
                                            Some(item.thread_id.clone()),
                                            json!({
                                                "id": item.id,
                                                "is_group": item.is_group,
                                                "status": "failed",
                                            }),
                                        );
                                    }
                                } else {
                                    let msg_id = resp
                                        .pointer("/data/msgId")
                                        .and_then(|v| match v {
                                            Value::String(s) => Some(s.clone()),
                                            Value::Number(n) => Some(n.to_string()),
                                            _ => None,
                                        })
                                        .unwrap_or_default();
                                    if rt.current_session_gen() == ctx.gen && !rt.is_app_locked() {
                                        rt.events.publish(
                                            "message_sent",
                                            Some(item.thread_id.clone()),
                                            json!({
                                                "msg_id": msg_id,
                                                "thread_id": item.thread_id,
                                                "is_group": item.is_group,
                                                "text": item.text,
                                                "scheduled": true,
                                            }),
                                        );
                                    }
                                    let mark_ok = tokio::task::spawn_blocking(move || {
                                        if let Err(e) = scheduler::mark_scheduled_sent_for_owner(
                                            &db_upd, item.id, &owner_upd,
                                        ) {
                                            let _ =
                                                scheduler::mark_scheduled_delivered_unreconciled(
                                                    &db_upd,
                                                    item.id,
                                                    &format!("Đã gửi nhưng lỗi xóa lịch hẹn: {e}"),
                                                );
                                            return false;
                                        }
                                        true
                                    })
                                    .await
                                    .unwrap_or(false);
                                    if mark_ok {
                                        if rt.current_session_gen() == ctx.gen
                                            && !rt.is_app_locked()
                                        {
                                            rt.events.publish(
                                                "scheduled_updated",
                                                Some(item.thread_id.clone()),
                                                json!({
                                                    "id": item.id,
                                                    "is_group": item.is_group,
                                                    "status": "sent",
                                                }),
                                            );
                                        }
                                    } else {
                                        rt.pending_sent_cleanup.lock().await.push((
                                            ctx.gen,
                                            db.clone(),
                                            item.id,
                                            item.thread_id.clone(),
                                            item.is_group,
                                        ));
                                        if rt.current_session_gen() == ctx.gen
                                            && !rt.is_app_locked()
                                        {
                                            rt.events.publish(
                                                "scheduled_updated",
                                                Some(item.thread_id.clone()),
                                                json!({
                                                    "id": item.id,
                                                    "is_group": item.is_group,
                                                    "status": "sent",
                                                    "reconcile_pending": true,
                                                }),
                                            );
                                        }
                                    }
                                }
                            }
                            Err(e) => {
                                let err_s = e.to_string();
                                let _ = tokio::task::spawn_blocking(move || {
                                    let _ = scheduler::mark_scheduled_failed_for_owner(
                                        &db_upd, item.id, &owner_upd, &err_s,
                                    );
                                })
                                .await;
                                if rt.current_session_gen() == ctx.gen && !rt.is_app_locked() {
                                    rt.events.publish(
                                        "scheduled_updated",
                                        Some(item.thread_id.clone()),
                                        json!({
                                            "id": item.id,
                                            "is_group": item.is_group,
                                            "status": "failed",
                                        }),
                                    );
                                }
                            }
                        }
                    }
                }
            });
        }
    }
}

async fn persist_and_emit_threads(
    rt: &Arc<McpRuntime>,
    ctx: &SessionContext,
    threads: Vec<Thread>,
    trigger_autoreply: bool,
) {
    if ctx.db_path.is_none() {
        return;
    }
    let inserted = rt
        .with_history_for_ctx(ctx, HistoryAccess::WriteMessages, move |store, _| {
            store::persist_threads_returning_new_preserving_local(store, &threads)
        })
        .await
        .ok()
        .flatten()
        .unwrap_or_default();

    if rt.current_session_gen() != ctx.gen || inserted.is_empty() {
        return;
    }
    emit_live_messages(rt, ctx, inserted, trigger_autoreply).await;
}

async fn emit_live_messages(
    rt: &Arc<McpRuntime>,
    ctx: &SessionContext,
    inserted: Vec<(String, String, bool, StoredMessage)>,
    trigger_autoreply: bool,
) {
    if rt.current_session_gen() != ctx.gen || inserted.is_empty() || rt.is_app_locked() {
        return;
    }
    let bound_hint = match rt.resolve_bound_thread_is_group_for_ctx(ctx).await {
        Ok(hint) => hint,
        Err(_) => return,
    };
    let unseen = if let Ok(mut seen_guard) = rt.live_receipt_seen.lock() {
        if seen_guard.0 != ctx.uin {
            seen_guard.0 = ctx.uin.clone();
            seen_guard.1.clear();
        }
        let mut fresh = Vec::with_capacity(inserted.len());
        for item in inserted {
            let dedup_key = if item.3.msg_id.is_empty() {
                format!("{}_{}_{}", item.0, item.3.ts, item.3.text)
            } else {
                item.3.msg_id.clone()
            };
            if seen_guard.1.insert(dedup_key) {
                if seen_guard.1.len() > 4096 {
                    seen_guard.1.clear();
                }
                fresh.push(item);
            }
        }
        fresh
    } else {
        inserted
    };

    if unseen.is_empty() {
        return;
    }

    let allow_autoreply = trigger_autoreply
        && !rt.config.read_only
        && rt.config.bound_thread.is_none()
        && !rt.is_shutdown()
        && !rt.is_app_locked();
    let rules = if allow_autoreply {
        let rules_path = rt.config.autoreply_rules_file_path_for_uin(&ctx.uin);
        tokio::task::spawn_blocking(move || {
            load_autoreply_rules_strict_from(&rules_path).unwrap_or_default()
        })
        .await
        .unwrap_or_default()
    } else {
        Vec::new()
    };

    for (tid, tname, is_group, sm) in unseen {
        if rt.current_session_gen() != ctx.gen || rt.is_app_locked() {
            break;
        }
        if !rt
            .config
            .is_thread_allowed_typed(&tid, is_group, bound_hint)
        {
            continue;
        }
        let att = store::extract_attachment_info(&sm);
        rt.events.publish(
            "message_received",
            Some(tid.clone()),
            json!({
                "msg_id": sm.msg_id,
                "thread_id": tid,
                "thread_name": tname,
                "is_group": is_group,
                "sender_id": sm.sender_id,
                "sender_name": sm.sender_name,
                "text": sm.text,
                "msg_type": sm.msg_type,
                "ts": sm.ts,
                "is_outgoing": sm.is_outgoing,
                "attachment": att,
            }),
        );

        if allow_autoreply && !sm.is_outgoing && !rt.is_shutdown() && !rt.is_app_locked() {
            if let Some(matched) = match_autoreply_rule(&rules, &sm.text, is_group) {
                if rt.current_session_gen() != ctx.gen || rt.is_shutdown() || rt.is_app_locked() {
                    break;
                }
                let reply_text = matched.reply_text;
                let res = if is_group {
                    chat::send_group_message(&ctx.session, &tid, &reply_text).await
                } else {
                    chat::send_message(&ctx.session, &tid, &reply_text).await
                };
                if rt.current_session_gen() != ctx.gen {
                    break;
                }
                if let Ok(resp) = res {
                    let msg_id = resp
                        .pointer("/data/msgId")
                        .and_then(|v| match v {
                            Value::String(s) => Some(s.clone()),
                            Value::Number(n) => Some(n.to_string()),
                            _ => None,
                        })
                        .unwrap_or_default();
                    rt.events.publish(
                        "message_sent",
                        Some(tid.clone()),
                        json!({
                            "msg_id": msg_id,
                            "thread_id": tid,
                            "is_group": is_group,
                            "text": reply_text,
                            "autoreply_rule": matched.id,
                        }),
                    );
                }
            }
        }
    }
}
