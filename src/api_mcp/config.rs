//! Configuration, sandboxing, and safety guardrails for the `ctdozlite` MCP server.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Bound thread scope for a per-thread agent session (`--mcp --thread <id>`).
/// `None` permits all threads (subject to `allowed_threads`); `Some(tid)` locks to a single thread.
pub type BoundThread = Option<String>;

/// Runtime security and guardrail configuration for the MCP & local REST server.
#[derive(Debug, Clone)]
pub struct McpConfig {
    /// When `true`, blocks all outbound writes, calls, file sends, and mutating actions.
    pub read_only: bool,
    /// Optional allow-list of thread IDs (`None` permits all conversations).
    pub allowed_threads: Option<HashSet<String>>,
    /// Optional single-thread lock enforced when started with `--thread <id>`.
    pub bound_thread: BoundThread,
    /// Sandboxed directory where downloaded attachments and call recordings are saved.
    pub download_dir: PathBuf,
    /// Allow-list of parent directories from which files may be uploaded (`Some([])` fails closed by default).
    pub upload_roots: Option<Vec<PathBuf>>,
    /// Maximum size in bytes permitted for a single file download.
    pub max_download_bytes: u64,
    /// Maximum size in bytes permitted for a single file upload.
    pub max_upload_bytes: u64,
    /// Optional Bearer token required on HTTP requests.
    pub api_token: Option<String>,
    /// Whether headless WebSocket/polling/scheduler background loops should run inside `McpRuntime`.
    pub enable_background_sync: bool,
    /// When `true`, rejects multi-request stateful flows such as two-step QR login.
    pub single_request: bool,
    /// When `true`, falls back to the empty-account database while no UIN is logged in yet.
    pub allow_empty_account_db_fallback: bool,
    /// When `true` (default), account exports also merge cached threads from disk.
    pub use_disk_thread_cache: bool,
    /// Optional path override for `autoreply_rules.json` (defaults to per-account `accounts/<uin>_autoreply_rules.json`).
    pub autoreply_rules_path: Option<PathBuf>,
    /// Optional override for `app_lock.json` used when `external_app_locked` is `None`.
    pub app_lock_path: Option<PathBuf>,
    /// Optional live lock-state mirror shared with the GUI `--api-port` host.
    pub external_app_locked: Option<Arc<AtomicBool>>,
}

impl Default for McpConfig {
    fn default() -> Self {
        Self {
            read_only: false,
            allowed_threads: None,
            bound_thread: None,
            download_dir: default_download_dir(),
            upload_roots: Some(Vec::new()),
            max_download_bytes: 100 * 1024 * 1024,
            max_upload_bytes: 100 * 1024 * 1024,
            api_token: None,
            enable_background_sync: false,
            single_request: false,
            allow_empty_account_db_fallback: false,
            use_disk_thread_cache: true,
            autoreply_rules_path: None,
            app_lock_path: None,
            external_app_locked: None,
        }
    }
}

/// Resolve the default attachment download directory.
pub fn default_download_dir() -> PathBuf {
    std::env::var("USERPROFILE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|p| {
            PathBuf::from(p)
                .join("Downloads")
                .join("Zalo Received Files")
        })
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .map(|h| {
                    PathBuf::from(h)
                        .join("Downloads")
                        .join("Zalo Received Files")
                })
        })
        .unwrap_or_else(|| PathBuf::from("mcp_downloads"))
}

/// Normalize a Zalo thread ID for allow-list comparisons (stripping `group_` / `g` prefix on numeric group IDs).
pub fn normalize_thread_key(tid: &str) -> String {
    let trimmed = tid.trim();
    if let Some(rest) = trimmed.strip_prefix("group_") {
        if !rest.is_empty() {
            return rest.to_string();
        }
    }
    if let Some(rest) = trimmed
        .strip_prefix('g')
        .or_else(|| trimmed.strip_prefix('G'))
    {
        if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
            return rest.to_string();
        }
    }
    trimmed.to_string()
}

/// Return `true` when `raw` carries an explicit group-thread alias prefix (`group_...`, `g<digits>`, `G<digits>`).
pub fn is_group_thread_alias(raw: &str) -> bool {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("group_") {
        return !rest.is_empty();
    }
    if let Some(rest) = trimmed
        .strip_prefix('g')
        .or_else(|| trimmed.strip_prefix('G'))
    {
        return !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit());
    }
    false
}

/// Constant-time byte-slice equality check for Bearer token verification.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let max_len = a.len().max(b.len());
    let mut diff: u8 = u8::from(a.len() != b.len());
    for i in 0..max_len {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        diff |= x ^ y;
    }
    diff == 0
}

fn parse_bool_env(name: &str) -> Option<bool> {
    std::env::var(name).ok().map(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

fn cli_flag_value(args: &[String], flag: &str) -> Result<Option<String>, String> {
    let prefix = format!("{flag}=");
    if let Some(v) = args.iter().find_map(|a| a.strip_prefix(&prefix)) {
        return Ok(Some(v.to_string()));
    }
    if let Some(idx) = args.iter().position(|a| a == flag) {
        let Some(val) = args.get(idx + 1) else {
            return Err(format!("Cờ '{flag}' yêu cầu một giá trị hợp lệ"));
        };
        if val.starts_with("--") {
            return Err(format!("Cờ '{flag}' yêu cầu một giá trị hợp lệ"));
        }
        return Ok(Some(val.clone()));
    }
    Ok(None)
}

fn cli_flag_values(args: &[String], flag: &str) -> Result<Vec<String>, String> {
    let prefix = format!("{flag}=");
    let mut values = Vec::new();
    let mut i = 0usize;
    while i < args.len() {
        let arg = &args[i];
        if let Some(v) = arg.strip_prefix(&prefix) {
            values.push(v.to_string());
        } else if arg == flag {
            let Some(val) = args.get(i + 1) else {
                return Err(format!("Cờ '{flag}' yêu cầu một giá trị hợp lệ"));
            };
            if val.starts_with("--") {
                return Err(format!("Cờ '{flag}' yêu cầu một giá trị hợp lệ"));
            }
            values.push(val.clone());
            i += 1;
        }
        i += 1;
    }
    Ok(values)
}

fn parse_csv_set(raw: &str) -> Option<HashSet<String>> {
    let items: HashSet<String> = raw
        .split(',')
        .map(normalize_thread_key)
        .filter(|s| !s.is_empty())
        .collect();
    if items.is_empty() {
        None
    } else {
        Some(items)
    }
}

/// Split an upload root list using `;` on Windows (preserving commas inside paths) and `,` on Unix.
pub fn parse_upload_roots_for_platform(raw: &str, is_windows: bool) -> Option<Vec<PathBuf>> {
    let sep = if is_windows { ';' } else { ',' };
    let roots: Vec<PathBuf> = raw
        .split(sep)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .collect();
    if roots.is_empty() {
        None
    } else {
        Some(roots)
    }
}

fn parse_upload_roots(raw: &str) -> Option<Vec<PathBuf>> {
    parse_upload_roots_for_platform(raw, cfg!(windows))
}

/// Return `true` when `canon` points to sensitive application credentials, locks, rules, or SQLite stores.
pub fn is_denied_sensitive_upload_path(canon: &Path) -> bool {
    if let Ok(accounts_root) = crate::account_manager::accounts_dir().canonicalize() {
        if canon.starts_with(&accounts_root) {
            return true;
        }
    }
    for comp in canon.components() {
        if let std::path::Component::Normal(seg) = comp {
            if seg
                .to_str()
                .is_some_and(|s| s.eq_ignore_ascii_case("accounts"))
            {
                return true;
            }
        }
    }
    let Some(name_low) = canon
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_ascii_lowercase)
    else {
        return true;
    };
    if name_low == "session.json"
        || (name_low.starts_with("session_") && name_low.ends_with(".json"))
        || name_low.starts_with("session.json.")
        || name_low == "app_lock.json"
        || name_low.starts_with("app_lock.json.")
        || name_low == "autoreply_rules.json"
        || name_low.ends_with("_autoreply_rules.json")
        || (name_low.starts_with("autoreply_rules") && name_low.ends_with(".json"))
    {
        return true;
    }
    if name_low.ends_with(".sqlite")
        || name_low.ends_with(".sqlite3")
        || name_low.contains(".db-")
        || name_low.contains(".db.")
    {
        return true;
    }
    Path::new(&name_low)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.starts_with("db"))
}

impl McpConfig {
    /// Return `true` when background sync workers are explicitly disabled via CLI or env.
    pub fn background_sync_disabled(args: &[String]) -> bool {
        args.iter().any(|a| a == "--mcp-no-bg-sync")
            || parse_bool_env("CTDOZLITE_MCP_NO_BG_SYNC") == Some(true)
    }

    /// Return `true` when App Lock currently locks access via GUI state or persisted `app_lock.json`
    /// (failing closed on corrupted config files).
    pub fn is_app_locked(&self) -> bool {
        if let Some(ref flag) = self.external_app_locked {
            return flag.load(Ordering::Acquire);
        }
        let path = self
            .app_lock_path
            .as_deref()
            .unwrap_or_else(|| Path::new(crate::app_lock::APP_LOCK_FILE));
        match crate::app_lock::AppLockConfig::load_from_path(path) {
            Ok(Some(cfg)) => cfg.enabled,
            Ok(None) => false,
            Err(_) => true,
        }
    }

    /// Reject requests when App Lock is active or its configuration cannot be parsed.
    ///
    /// # Errors
    /// Returns an `app_locked:` error when PIN lock protection is active.
    pub fn check_app_unlocked(&self) -> Result<(), String> {
        if self.is_app_locked() {
            return Err(
                "app_locked: Ứng dụng đang bị khóa bằng mã PIN (App Lock). Vui lòng mở khóa trước khi truy cập MCP/REST."
                    .into(),
            );
        }
        Ok(())
    }

    /// Construct configuration from CLI flags and `CTDOZLITE_*` environment variables,
    /// failing closed when a security-relevant flag is provided with an empty value.
    ///
    /// # Errors
    /// Returns an error when a flag such as `--mcp-allow-threads`, `--mcp-upload-dir`,
    /// `--mcp-download-dir`, or `--thread` is explicitly supplied with an empty value.
    pub fn from_cli_and_env(args: &[String]) -> Result<Self, String> {
        let mut cfg = Self::default();

        if args.iter().any(|a| a == "--mcp-read-only")
            || parse_bool_env("CTDOZLITE_MCP_READ_ONLY").unwrap_or(false)
        {
            cfg.read_only = true;
        }

        if let Some(raw) = cli_flag_value(args, "--mcp-allow-threads")?
            .or_else(|| std::env::var("CTDOZLITE_MCP_ALLOW_THREADS").ok())
        {
            let parsed = parse_csv_set(&raw).ok_or_else(|| {
                "Giá trị '--mcp-allow-threads' / CTDOZLITE_MCP_ALLOW_THREADS không được để trống"
                    .to_string()
            })?;
            cfg.allowed_threads = Some(parsed);
        }

        if let Some(raw) = cli_flag_value(args, "--mcp-download-dir")?
            .or_else(|| std::env::var("CTDOZLITE_MCP_DOWNLOAD_DIR").ok())
        {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(
                    "Giá trị '--mcp-download-dir' / CTDOZLITE_MCP_DOWNLOAD_DIR không được để trống"
                        .to_string(),
                );
            }
            cfg.download_dir = PathBuf::from(trimmed);
        }

        let cli_upload_dirs = cli_flag_values(args, "--mcp-upload-dir")?;
        if !cli_upload_dirs.is_empty() {
            let mut combined = Vec::new();
            for raw in cli_upload_dirs {
                let parsed = parse_upload_roots(&raw).ok_or_else(|| {
                    "Giá trị '--mcp-upload-dir' / CTDOZLITE_MCP_UPLOAD_DIRS không được để trống"
                        .to_string()
                })?;
                combined.extend(parsed);
            }
            cfg.upload_roots = Some(combined);
        } else if let Ok(raw) = std::env::var("CTDOZLITE_MCP_UPLOAD_DIRS") {
            let parsed = parse_upload_roots(&raw).ok_or_else(|| {
                "Giá trị '--mcp-upload-dir' / CTDOZLITE_MCP_UPLOAD_DIRS không được để trống"
                    .to_string()
            })?;
            cfg.upload_roots = Some(parsed);
        }

        if let Some(raw) = cli_flag_value(args, "--thread")? {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err("Giá trị '--thread' không được để trống".to_string());
            }
            cfg.bound_thread = Some(trimmed.to_string());
        }

        cfg.api_token = std::env::var("CTDOZLITE_API_TOKEN")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        Ok(cfg)
    }

    /// Reject mutating or outbound actions when `read_only` mode is enabled.
    ///
    /// # Errors
    /// Returns a descriptive Vietnamese error message if `self.read_only` is `true`.
    pub fn check_write_allowed(&self, action: &str) -> Result<(), String> {
        if self.read_only {
            return Err(format!(
                "Chế độ chỉ đọc (--mcp-read-only) đang bật: từ chối thao tác '{action}'"
            ));
        }
        Ok(())
    }

    /// Reject a tool call targeting a thread outside `bound_thread` (`--mcp --thread <id>`).
    ///
    /// # Errors
    /// Returns a `wrong_thread:` error when `bound_thread` is set and `got` is missing or differs.
    pub fn check_thread_bound(&self, tool: &str, got: Option<&str>) -> Result<(), String> {
        match (
            &self.bound_thread,
            got.map(str::trim).filter(|s| !s.is_empty()),
        ) {
            (Some(want), Some(got_tid)) => {
                if got_tid != want && normalize_thread_key(got_tid) != normalize_thread_key(want) {
                    Err(format!(
                        "wrong_thread: tool '{tool}' locked to thread '{want}'"
                    ))
                } else {
                    Ok(())
                }
            }
            (Some(want), None) => Err(format!(
                "wrong_thread: tool '{tool}' requires thread '{want}'"
            )),
            _ => Ok(()),
        }
    }

    /// Type-aware variant of [`Self::check_thread_bound`] ensuring direct-vs-group conversation
    /// type matches when `bound_thread` is configured.
    ///
    /// # Errors
    /// Returns a `wrong_thread:` error when the thread key or direct/group conversation type
    /// conflicts with `bound_thread`.
    pub fn check_thread_bound_typed(
        &self,
        tool: &str,
        got: Option<&str>,
        is_group: bool,
    ) -> Result<(), String> {
        self.check_thread_bound_typed_with_hint(tool, got, is_group, None)
    }

    /// Type-aware variant of [`Self::check_thread_bound`] using an optional stored
    /// `bound_is_group_hint` so bare group IDs resolve to the group conversation while still
    /// rejecting direct calls to the same numeric ID.
    ///
    /// # Errors
    /// Returns a `wrong_thread:` error when the thread key or direct/group conversation type
    /// conflicts with `bound_thread`.
    pub fn check_thread_bound_typed_with_hint(
        &self,
        tool: &str,
        got: Option<&str>,
        is_group: bool,
        bound_is_group_hint: Option<bool>,
    ) -> Result<(), String> {
        self.check_thread_bound(tool, got)?;
        if let (Some(want), Some(got_tid)) = (
            &self.bound_thread,
            got.map(str::trim).filter(|s| !s.is_empty()),
        ) {
            let want_is_group = is_group_thread_alias(want) || bound_is_group_hint == Some(true);
            if want_is_group && !is_group {
                return Err(format!(
                    "wrong_thread: tool '{tool}' locked to group thread '{want}' (is_group=true required)"
                ));
            }
            if !want_is_group && (is_group || is_group_thread_alias(got_tid)) {
                if bound_is_group_hint == Some(false) {
                    return Err(format!(
                        "wrong_thread: tool '{tool}' locked to direct thread '{want}'"
                    ));
                }
                return Err(format!(
                    "wrong_thread: tool '{tool}' locked to direct thread '{want}' (use '--thread group_{want}' to bind a group)"
                ));
            }
        }
        Ok(())
    }

    /// Verify `thread_id` against `bound_thread` and `allowed_threads` when configured.
    ///
    /// # Errors
    /// Returns an error when a bound thread or allow-list is active and `thread_id` does not match.
    pub fn check_thread_allowed(&self, thread_id: &str) -> Result<(), String> {
        let raw = thread_id.trim();
        let norm = normalize_thread_key(thread_id);
        if let Some(ref want) = self.bound_thread {
            let want_norm = normalize_thread_key(want);
            if raw != want && norm != want_norm {
                return Err(format!(
                    "wrong_thread: thread '{raw}' is outside bound scope '{want}'"
                ));
            }
        }
        let Some(ref allowed) = self.allowed_threads else {
            return Ok(());
        };
        if allowed.contains(&norm) || allowed.contains(raw) {
            return Ok(());
        }
        Err(format!(
            "Hội thoại '{raw}' không nằm trong danh sách cho phép (--mcp-allow-threads)"
        ))
    }

    /// Return `true` if `thread_id` is permitted under the active bound scope and allow-list.
    pub fn is_thread_allowed(&self, thread_id: &str) -> bool {
        self.check_thread_allowed(thread_id).is_ok()
    }

    /// Return `true` if `(thread_id, is_group)` is permitted under both `is_thread_allowed`
    /// and the typed `--thread` binding (`bound_is_group_hint` when bound).
    pub fn is_thread_allowed_typed(
        &self,
        thread_id: &str,
        is_group: bool,
        bound_is_group_hint: Option<bool>,
    ) -> bool {
        if !self.is_thread_allowed(thread_id) {
            return false;
        }
        if self.bound_thread.is_some() {
            return self
                .check_thread_bound_typed_with_hint(
                    "export",
                    Some(thread_id),
                    is_group,
                    bound_is_group_hint,
                )
                .is_ok();
        }
        true
    }

    /// Return the default path to the auto-reply rules JSON file without an account UIN.
    pub fn autoreply_rules_file_path(&self) -> PathBuf {
        self.autoreply_rules_path
            .clone()
            .unwrap_or_else(|| PathBuf::from(super::runtime::AUTOREPLY_FILE))
    }

    /// Resolve the account-scoped path to the auto-reply rules JSON file for `uin`.
    pub fn autoreply_rules_file_path_for_uin(&self, uin: &str) -> PathBuf {
        let clean_uin = uin.trim();
        let safe_uin = !clean_uin.is_empty()
            && clean_uin
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        match &self.autoreply_rules_path {
            Some(base) => {
                if !safe_uin {
                    return base.clone();
                }
                let file_name = base
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(super::runtime::AUTOREPLY_FILE);
                match base.parent() {
                    Some(parent) => parent.join(format!("{clean_uin}_{file_name}")),
                    None => PathBuf::from(format!("{clean_uin}_{file_name}")),
                }
            }
            None => super::runtime::autoreply_rules_path_for_account(clean_uin),
        }
    }

    fn prepare_download_dir_and_name(
        &self,
        filename: &str,
    ) -> Result<(PathBuf, String, Option<String>, String), String> {
        std::fs::create_dir_all(&self.download_dir)
            .map_err(|e| format!("Không tạo được thư mục tải xuống: {e}"))?;
        let canon_dir = self
            .download_dir
            .canonicalize()
            .map_err(|e| format!("Không xác định được thư mục tải xuống: {e}"))?;

        let raw_base = Path::new(filename)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("tap_tin_zalo");
        let resolved = crate::chat::resolve_attachment_file_name(Some(raw_base), raw_base, "");
        let sanitized: String = resolved
            .replace("..", "_")
            .chars()
            .map(|c| {
                if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
                    || c.is_control()
                {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let clean_name = sanitized.trim().trim_matches('.');
        let clean_name = if clean_name.is_empty() {
            "tap_tin_zalo".to_string()
        } else {
            clean_name.to_string()
        };

        let (stem, ext) = match clean_name.rfind('.') {
            Some(dot_idx) if dot_idx > 0 && dot_idx + 1 < clean_name.len() => (
                clean_name[..dot_idx].to_string(),
                Some(clean_name[dot_idx + 1..].to_string()),
            ),
            _ => (clean_name.clone(), None),
        };
        Ok((canon_dir, stem, ext, clean_name))
    }

    /// Atomically reserve and open a collision-free file exclusively inside `self.download_dir` (`O_CREAT|O_EXCL`).
    ///
    /// # Errors
    /// Returns an error if creating the directory fails or no unique file can be created exclusively.
    pub fn create_unique_download_file(
        &self,
        filename: &str,
    ) -> Result<(PathBuf, std::fs::File), String> {
        let (canon_dir, stem, ext, clean_name) = self.prepare_download_dir_and_name(filename)?;
        for idx in 0_u32..10_000 {
            let next_name = if idx == 0 {
                clean_name.clone()
            } else {
                match ext.as_deref() {
                    Some(e) => format!("{stem} ({idx}).{e}"),
                    None => format!("{stem} ({idx})"),
                }
            };
            let candidate = canon_dir.join(next_name);
            if candidate.parent() != Some(canon_dir.as_path()) {
                return Err("Đường dẫn tệp tải xuống không hợp lệ".into());
            }
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            match opts.open(&candidate) {
                Ok(file) => return Ok((candidate, file)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("Không tạo được tệp tải xuống: {e}")),
            }
        }
        Err("Không tìm được tên tệp tải xuống khả dụng".into())
    }

    /// Atomically allocate a unique file in `self.download_dir`, write `bytes`, and remove on error.
    ///
    /// # Errors
    /// Returns an error if reserving or writing the destination file fails.
    pub fn write_unique_download_bytes(
        &self,
        filename: &str,
        bytes: &[u8],
    ) -> Result<PathBuf, String> {
        use std::io::Write;
        let (path, mut file) = self.create_unique_download_file(filename)?;
        if let Err(e) = file.write_all(bytes).and_then(|()| file.flush()) {
            drop(file);
            let _ = std::fs::remove_file(&path);
            return Err(format!("Không ghi được tệp: {e}"));
        }
        Ok(path)
    }

    /// Sanitize `filename` and allocate a collision-free path strictly inside `self.download_dir`.
    ///
    /// # Errors
    /// Returns an error if the directory cannot be prepared or the resolved path escapes `download_dir`.
    pub fn resolve_safe_download_path(&self, filename: &str) -> Result<PathBuf, String> {
        let (canon_dir, stem, ext, clean_name) = self.prepare_download_dir_and_name(filename)?;
        let mut candidate = canon_dir.join(&clean_name);
        let mut idx = 1_u32;
        while candidate.exists() {
            let next_name = match ext.as_deref() {
                Some(e) => format!("{stem} ({idx}).{e}"),
                None => format!("{stem} ({idx})"),
            };
            candidate = canon_dir.join(next_name);
            idx += 1;
        }

        if candidate.parent() != Some(canon_dir.as_path()) {
            return Err("Đường dẫn tệp tải xuống không hợp lệ".into());
        }
        Ok(candidate)
    }

    /// Validate an existing local file path for upload or virtual media streaming,
    /// enforcing the fail-closed `upload_roots` allow-list and sensitive file denylist.
    ///
    /// # Errors
    /// Returns an error if the path is invalid, missing, exceeds `max_upload_bytes`, targets a
    /// sensitive application file, or falls outside `upload_roots`.
    pub fn validate_upload_path(&self, raw_path: &str) -> Result<PathBuf, String> {
        let trimmed = raw_path.trim();
        if trimmed.is_empty() || trimmed.contains('\0') {
            return Err("Đường dẫn tệp tải lên không hợp lệ".into());
        }
        let path = Path::new(trimmed);
        let canon = path
            .canonicalize()
            .map_err(|e| format!("Không tìm thấy tệp '{trimmed}': {e}"))?;
        if is_denied_sensitive_upload_path(&canon) {
            return Err(format!("Từ chối đọc tệp nhạy cảm của ứng dụng '{trimmed}'"));
        }
        let meta = std::fs::metadata(&canon)
            .map_err(|e| format!("Không đọc được thông tin tệp '{trimmed}': {e}"))?;
        if !meta.is_file() {
            return Err(format!("'{trimmed}' không phải tệp tin hợp lệ"));
        }
        if meta.len() == 0 {
            return Err(format!("Tệp '{trimmed}' rỗng (0 byte)"));
        }
        if meta.len() > self.max_upload_bytes {
            return Err(format!(
                "Tệp '{}' ({} byte) vượt quá giới hạn {} byte",
                trimmed,
                meta.len(),
                self.max_upload_bytes
            ));
        }

        if let Some(ref roots) = self.upload_roots {
            if roots.is_empty() {
                return Err(
                    "Chưa cấu hình thư mục cho phép tải lên (--mcp-upload-dir / CTDOZLITE_MCP_UPLOAD_DIRS)"
                        .into(),
                );
            }
            let allowed = roots.iter().any(|root| {
                root.canonicalize()
                    .map(|cr| canon.starts_with(cr))
                    .unwrap_or(false)
            });
            if !allowed {
                return Err(format!(
                    "Tệp '{trimmed}' nằm ngoài các thư mục được phép (--mcp-upload-dir)"
                ));
            }
        }
        Ok(canon)
    }
}
