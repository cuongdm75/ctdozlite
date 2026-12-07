//! Local message and thread store backed by SQLite (rusqlite bundled).
//!
//! Persists every message seen via polling or group history so chat history accumulates locally.

use anyhow::Result;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

use crate::chat::{ChatMessage, Thread};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredMessage {
    pub msg_id: String,
    pub thread_id: String,
    pub sender_id: String,
    pub sender_name: String,
    pub text: String,
    pub msg_type: String,
    pub ts: i64,
    pub is_outgoing: bool,
    pub raw_json: String,
}

/// Outcome of resolving a caller-supplied thread identifier against persisted thread metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadKeyResolution {
    Matched(String),
    TypeMismatch {
        existing_key: String,
        existing_is_group: bool,
    },
    NotFound,
}

/// Unambiguous stored thread type inferred from local SQLite metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InferredThreadType {
    Direct,
    Group,
    Ambiguous,
    Unknown,
}

/// 1 tin trong hộp "Đã lưu" toàn cục (WaveA2). `due_at` epoch giây, 0 = không hẹn.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct SavedItem {
    pub msg_id: String,
    pub thread_id: String,
    pub note: String,
    pub due_at: i64,
    pub created_at: i64,
    pub text: String,
    pub sender_name: String,
    pub ts: i64,
    pub thread_name: String,
    pub is_group: bool,
}

/// 1 bản cũ của tin đã sửa (WaveA3). `edited_at`: epoch ms lúc sửa.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct MessageEditRecord {
    pub msg_id: String,
    pub thread_id: String,
    pub old_text: String,
    pub edited_at: i64,
}
/// Nháp composer theo hội thoại (WaveA1). `reply_ref`: id tin đang trả lời, "" = không.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct DraftEntry {
    pub thread_id: String,
    pub text: String,
    pub reply_ref: String,
    pub updated_at: i64,
}

/// 1 lần nhắc về tin nhắn (WaveA1). `due_at`/`created_at`: epoch giây.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ReminderItem {
    pub id: i64,
    pub thread_id: String,
    pub msg_id: String,
    pub due_at: i64,
    pub text_preview: String,
    pub created_at: i64,
}
/// Loại `has:` trong search nâng cao (WaveA2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchHas { Link, File, Image, Voice }

/// Kết quả parse query search: operators + từ tự do (WaveA2, thuần, có test).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchQuery {
    pub from: Option<String>,
    pub in_thread: Option<String>,
    pub has: Vec<SearchHas>,
    pub before_ms: Option<i64>,
    pub after_ms: Option<i64>,
    pub is_starred: bool,
    pub is_pinned: bool,
    pub phrases: Vec<String>,
    pub hashtags: Vec<String>,
    pub words: Vec<String>,
}

/// Ngày `YYYY-MM-DD` → epoch ms biên ngày (local). `end` = cuối ngày, else đầu ngày.
fn search_day_bound_ms(day: &str, end: bool) -> Option<i64> {
    use chrono::TimeZone;
    let mut it = day.split('-');
    let (y, mo, d): (i32, u32, u32) = (it.next()?.parse().ok()?, it.next()?.parse().ok()?, it.next()?.parse().ok()?);
    if it.next().is_some() { return None; }
    let date = chrono::NaiveDate::from_ymd_opt(y, mo, d)?;
    let dt = if end { date.and_hms_opt(23, 59, 59)? } else { date.and_hms_opt(0, 0, 0)? };
    let local = chrono::Local.from_local_datetime(&dt).single()?;
    Some(local.timestamp_millis())
}

/// Parser operator search.
pub fn parse_search_query(raw: &str) -> SearchQuery {
    let mut q = SearchQuery::default();
    let mut tokens: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut in_q = false;
    for ch in raw.chars() {
        if ch == '"' { in_q = !in_q; cur.push(ch); }
        else if ch.is_whitespace() && !in_q {
            if !cur.is_empty() { tokens.push(std::mem::take(&mut cur)); }
        } else { cur.push(ch); }
    }
    if !cur.is_empty() { tokens.push(cur); }
    for tok in tokens {
        if tok.len() >= 2 && tok.starts_with('"') && tok.ends_with('"') {
            let p = tok[1..tok.len()-1].trim();
            if !p.is_empty() { q.phrases.push(p.to_string()); }
            continue;
        }
        if let Some(v) = tok.strip_prefix("from:") {
            let v = v.trim(); if !v.is_empty() { q.from = Some(v.to_string()); }
            continue;
        }
        if let Some(v) = tok.strip_prefix("in:") {
            let v = v.trim(); if !v.is_empty() { q.in_thread = Some(v.to_string()); }
            continue;
        }
        if let Some(v) = tok.strip_prefix("has:") {
            match v.trim().to_lowercase().as_str() {
                "link" => q.has.push(SearchHas::Link),
                "file" => q.has.push(SearchHas::File),
                "image" | "img" | "photo" => q.has.push(SearchHas::Image),
                "voice" | "audio" => q.has.push(SearchHas::Voice),
                _ => q.words.push(tok.clone()),
            }
            continue;
        }
        if let Some(v) = tok.strip_prefix("before:") {
            if let Some(ms) = search_day_bound_ms(v.trim(), true) { q.before_ms = Some(ms); }
            else { q.words.push(tok.clone()); }
            continue;
        }
        if let Some(v) = tok.strip_prefix("after:") {
            if let Some(ms) = search_day_bound_ms(v.trim(), false) { q.after_ms = Some(ms); }
            else { q.words.push(tok.clone()); }
            continue;
        }
        if let Some(v) = tok.strip_prefix("is:") {
            match v.trim().to_lowercase().as_str() {
                "starred" | "star" | "saved" => q.is_starred = true,
                "pinned" | "pin" | "ghim" => q.is_pinned = true,
                _ => q.words.push(tok.clone()),
            }
            continue;
        }
        if let Some(tag) = tok.strip_prefix('#') {
            let t = tag.trim_matches(|c: char| ".,;:!?()[]".contains(c));
            if !t.is_empty() && t.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-') {
                q.hashtags.push(t.to_string());
            } else { q.words.push(tok.clone()); }
            continue;
        }
        q.words.push(tok);
    }
    q
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct StoredThread {
    pub thread_id: String,
    pub name: String,
    pub is_group: bool,
    pub last_ts: i64,
    #[serde(default)]
    pub vanish_duration_sec: i64,
    #[serde(default)]
    pub vanish_started_at_sec: i64,
    #[serde(default)]
    pub last_read_msg_id: String,
}
/// Non-empty raw_json marker for vanish-expiry tombstones. The hydrate path
/// treats `vanished: true` as authoritative: it never restores link/sticker
/// metadata or original text from this row (gui.rs:1908).
pub const VANISH_TOMBSTONE_JSON: &str = r#"{"vanished":true}"#;


const SCHEMA_VERSION: i64 = 7;

pub struct MessageStore {
    pub conn: Connection,
    pub(crate) backup_account: Option<String>,
}
/// Returns the database path scoped to the active account UIN.
/// If `uin` is a safe UIN: `accounts/<uin>_history.db`.
/// Otherwise falls back to `zalo_history.db`.
pub fn db_path_for_account(uin: &str) -> String {
    if !crate::account_manager::is_safe_uin(uin) {
        "zalo_history.db".to_string()
    } else {
        let _ = std::fs::create_dir_all("accounts");
        format!("accounts/{uin}_history.db")
    }
}

pub(crate) fn restored_message_id(thread_id: &str, original_id: &str) -> String {
    use sha2::{Digest, Sha256};

    let mut hasher = Sha256::new();
    hasher.update((thread_id.len() as u64).to_be_bytes());
    hasher.update(thread_id.as_bytes());
    hasher.update(original_id.as_bytes());
    format!("backup:{:x}", hasher.finalize())
}

impl MessageStore {
    /// Messages per thread loaded at startup / on refresh. The list only needs the newest one
    /// for ordering and preview; opening a thread reads deeper (`LoadGroupHistory`).
    pub const PRELOAD_MSGS: usize = 20;

    /// Mở SQLite mà KHÔNG chạy migration/khởi tạo schema (đọc đường nhanh).
    /// Dùng cho lookup nền (vd. watch keyword khi match tin mới): DB cũ thiếu
    /// bảng → các hàm đọc trả rỗng thay vì chờ `ALTER TABLE`.
    pub fn open_no_migrate(path: &str) -> Result<Self> {
        Self::open_no_migrate_checked(path, |_| Ok(()))
    }

    /// Open and authorize the same connection before applying journal settings.
    ///
    /// # Errors
    /// Returns the connection, authorization, or schema version error.
    pub(crate) fn open_no_migrate_checked(
        path: &str,
        check: impl FnOnce(&Connection) -> Result<()>,
    ) -> Result<Self> {
        let conn = if path == ":memory:" {
            Connection::open_in_memory()?
        } else {
            Connection::open(path)?
        };
        conn.busy_timeout(std::time::Duration::from_millis(5000))?;
        check(&conn)?;
        Self::supported_schema_version(&conn)?;
        Self::configure_connection(&conn);
        Ok(Self {
            conn,
            backup_account: None,
        })
    }

    /// Apply the per-connection settings from `docs/standards/database-and-migrations.md`.
    ///
    /// WAL lets the UI read while the worker commits a large history batch; in
    /// rollback-journal mode those reads waited out the full busy timeout and froze
    /// the window for seconds at a time during a first sync.
    fn configure_connection(conn: &Connection) {
        // Best effort: switching the journal needs a lock another writer may hold, and
        // the mode is persistent, so a later open applies it. `:memory:` stays "memory".
        let _ = conn.execute_batch(
            "PRAGMA foreign_keys = ON; PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;",
        );
    }

    /// Open SQLite database at `path` and initialize table schemas and indices if absent.
    ///
    /// # Errors
    /// Returns an error if the database is unavailable or has an unsupported schema.
    pub fn open(path: &str) -> Result<Self> {
        let store = Self::open_no_migrate(path)?;
        store.ensure_schema()?;
        Ok(store)
    }

    fn supported_schema_version(conn: &Connection) -> Result<i64> {
        let version = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        if version > SCHEMA_VERSION {
            anyhow::bail!("Phiên bản dữ liệu mới hơn ứng dụng");
        }
        Ok(version)
    }

    pub(crate) fn ensure_schema(&self) -> Result<()> {
        let conn = &self.conn;
        let user_ver = Self::supported_schema_version(conn)?;

        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS messages (
                msg_id TEXT PRIMARY KEY,
                thread_id TEXT NOT NULL,
                sender_id TEXT,
                sender_name TEXT,
                text TEXT,
                msg_type TEXT,
                ts INTEGER,
                is_outgoing INTEGER,
                raw_json TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_thread_ts ON messages(thread_id, ts);
            -- Required by global keyset pagination ordered by (ts DESC, rowid DESC) in search_messages_filtered_scoped and list_attachments_scoped.
            CREATE INDEX IF NOT EXISTS idx_messages_ts ON messages(ts);
            CREATE TABLE IF NOT EXISTS threads (
                thread_id TEXT PRIMARY KEY,
                name TEXT,
                is_group INTEGER,
                last_ts INTEGER,
                vanish_duration_sec INTEGER NOT NULL DEFAULT 0,
                vanish_started_at_sec INTEGER NOT NULL DEFAULT 0,
                last_read_msg_id TEXT NOT NULL DEFAULT '',
                contact_name INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS thread_vanish (
                thread_id TEXT PRIMARY KEY,
                duration_sec INTEGER NOT NULL,
                started_at_sec INTEGER NOT NULL
            );",
        )?;
        // Migration: vanish columns / side table on DBs created before vanish slice.
        Self::ensure_vanish_schema(conn)?;
        // Group workspace tables (notes + keyword watch): safe re-run on old DBs.
        Self::ensure_group_workspace_schema(conn)?;
        // Saved items (WaveA2) → draft/reminder (WaveA1) → edit history (WaveA3).
        Self::ensure_saved_schema(conn)?;
        // Nháp theo hội thoại + nhắc tin (WaveA1): bảng drafts, message_reminders.
        Self::ensure_draft_reminder_schema(conn)?;
        // Lịch sử bản cũ của tin đã sửa (WaveA3): bảng message_edits.
        Self::ensure_edit_history_schema(conn)?;
        // Per-thread mini script workspace: bảng thread_scripts + thread_data + logs.
        Self::ensure_script_schema(conn)?;
        if user_ver < SCHEMA_VERSION {
            Self::migrate_backup_schema(conn)?;
        }

        Ok(())
    }

    pub(crate) fn open_for_backup_account(uin: &str) -> Result<Self> {
        if !crate::account_manager::is_safe_uin(uin) {
            anyhow::bail!("Thiếu mã tài khoản hiện tại");
        }
        let mut store = Self::open(&db_path_for_account(uin))?;
        store.backup_account = Some(uin.to_string());
        Ok(store)
    }

    fn migrate_backup_schema(conn: &Connection) -> Result<()> {
        conn.execute_batch("BEGIN IMMEDIATE")?;
        let migration = (|| -> Result<()> {
            let version = Self::supported_schema_version(conn)?;
            if version < 1 {
                conn.execute_batch("DELETE FROM messages WHERE text = 'sendBubbleMessage';")?;
            }
            if version < 2 || matches!(version, 3 | 4) {
                // Versions 3 and 4 came from older Desktop backup preview builds.
                Self::heal_sync_v2_misdecoded_rows(conn)?;
            }
            if version < 5 {
                conn.execute_batch(
                    "CREATE TABLE IF NOT EXISTS backup_media (
                        msg_id TEXT PRIMARY KEY REFERENCES messages(msg_id) ON DELETE CASCADE,
                        data BLOB NOT NULL,
                        extension TEXT NOT NULL
                    );
                    CREATE TABLE IF NOT EXISTS backup_unknown_records (
                        msg_id TEXT PRIMARY KEY REFERENCES messages(msg_id) ON DELETE CASCADE,
                        payload TEXT NOT NULL
                    );
                    CREATE TABLE IF NOT EXISTS profile_owner (
                        id INTEGER PRIMARY KEY CHECK(id=1),
                        account_id TEXT NOT NULL
                    );",
                )?;
            }
            if version < 6 {
                conn.execute_batch("ALTER TABLE backup_media ADD COLUMN preview_data BLOB;")?;
            }
            if version < 7 {
                conn.execute_batch(
                    r#"DROP TRIGGER IF EXISTS clear_inactive_backup_media;
                     CREATE TRIGGER clear_inactive_backup_media
                     AFTER UPDATE OF raw_json, msg_type, text ON messages
                     WHEN NEW.raw_json = '{"vanished":true}'
                        OR (NEW.is_outgoing = 1 AND (NEW.msg_type IN ('chat.undo', 'undo')
                            OR TRIM(NEW.text) = '[Tin nhắn đã thu hồi]'))
                     BEGIN
                         DELETE FROM backup_media WHERE msg_id = NEW.msg_id;
                     END;"#,
                )?;
                conn.execute(
                    "DELETE FROM backup_media WHERE msg_id IN
                         (SELECT msg_id FROM messages WHERE raw_json = ?1
                             OR (is_outgoing = 1 AND (msg_type IN ('chat.undo', 'undo')
                                 OR TRIM(text) = '[Tin nhắn đã thu hồi]')))",
                    [VANISH_TOMBSTONE_JSON],
                )?;
                conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            }
            Ok(())
        })();
        match migration {
            Ok(()) => conn.execute_batch("COMMIT")?,
            Err(error) => {
                let _ = conn.execute_batch("ROLLBACK");
                return Err(error);
            }
        }
        Ok(())
    }

    /// Persist an enriched [`crate::chat::OaRichCard`] into `messages.raw_json` for `msg_id`.
    pub fn update_message_oa_card(
        &self,
        msg_id: &str,
        card: &crate::chat::OaRichCard,
    ) -> Result<bool> {
        let mut stmt = self
            .conn
            .prepare("SELECT raw_json FROM messages WHERE msg_id = ?1 LIMIT 1")?;
        let mut rows = stmt.query_map(params![msg_id], |r| r.get::<_, Option<String>>(0))?;
        let Some(first_row) = rows.next() else {
            return Ok(false);
        };
        let existing_raw = first_row?.unwrap_or_default();
        let mut meta = serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(
            existing_raw.trim(),
        )
        .unwrap_or_default();
        meta.insert("oa_card".into(), serde_json::to_value(card)?);
        let updated_raw = serde_json::Value::Object(meta).to_string();
        let changed = self.conn.execute(
            "UPDATE messages SET raw_json = ?1 WHERE msg_id = ?2",
            params![updated_raw, msg_id],
        )?;
        Ok(changed > 0)
    }

    /// One-time migration (`user_version = 2`): repairs Sync V2 messages that were previously
    /// imported with bare call durations (`"0:18"`, `""` + `sendBubbleMessage`), photos mislabeled
    /// as `[Tin nhắn thoại]`, empty-text link/photo rows, or `ChatInfo` pin notices marked `chat.undo`.
    fn heal_sync_v2_misdecoded_rows(conn: &Connection) -> Result<()> {
        let mut updates: Vec<(String, String, String, String)> = Vec::new();
        {
            let mut stmt = conn.prepare(
                "SELECT msg_id, text, msg_type, is_outgoing, raw_json
                 FROM messages
                 WHERE raw_json LIKE '%sendBubbleMessage%'
                    OR (text = '[Tin nhắn thoại]' AND raw_json LIKE '%link_url%')
                    OR (TRIM(text) = '' AND raw_json LIKE '%link_url%')
                    OR (msg_type = 'chat.undo' AND text LIKE '[Đã thu hồi] %' AND raw_json LIKE '%link_title%')",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let msg_id: String = row.get(0)?;
                let text: String = row.get::<_, String>(1).unwrap_or_default();
                let msg_type: String = row.get::<_, String>(2).unwrap_or_default();
                let is_out: i64 = row.get::<_, i64>(3).unwrap_or(0);
                let raw_json: String = row.get::<_, String>(4).unwrap_or_default();
                let is_outgoing = is_out != 0;

                let Ok(serde_json::Value::Object(mut map)) =
                    serde_json::from_str::<serde_json::Value>(&raw_json)
                else {
                    continue;
                };

                let link_title = map
                    .get("link_title")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                let link_desc = map
                    .get("link_desc")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                let link_url = map
                    .get("link_url")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);

                if link_title.as_deref() == Some("sendBubbleMessage") {
                    let (call_txt, is_video, dur_opt) =
                        crate::history_sync::format_sync_v2_call_text(
                            &text,
                            None,
                            None,
                            link_desc.as_deref(),
                            is_outgoing,
                        );
                    map.remove("link_title");
                    map.remove("link_desc");
                    map.insert("call_bubble".into(), serde_json::json!(true));
                    map.insert("is_video".into(), serde_json::json!(is_video));
                    if let Some(dur) = dur_opt {
                        map.insert("duration".into(), serde_json::json!(dur));
                    }
                    updates.push((
                        msg_id,
                        call_txt,
                        "chat.ecall".to_string(),
                        serde_json::Value::Object(map).to_string(),
                    ));
                    continue;
                }

                if let Some(url) = link_url.as_deref().filter(|u| !u.is_empty()) {
                    let lower_u = url.to_ascii_lowercase();
                    let is_photo_url = crate::chat::is_zalo_photo_cdn_url(url)
                        || ((lower_u.contains("photo-stal")
                            || lower_u.contains("photo-zmp")
                            || lower_u.contains("zpc.zdn.vn"))
                            && (lower_u.ends_with(".jpg")
                                || lower_u.ends_with(".jpeg")
                                || lower_u.ends_with(".png")
                                || lower_u.ends_with(".webp")
                                || lower_u.ends_with(".gif")));
                    if text == "[Tin nhắn thoại]" && is_photo_url {
                        map.insert("link_src".into(), serde_json::json!("Hình ảnh Zalo"));
                        updates.push((
                            msg_id,
                            "[Hình ảnh]".to_string(),
                            "chat.photo".to_string(),
                            serde_json::Value::Object(map).to_string(),
                        ));
                        continue;
                    }
                    if text.trim().is_empty() {
                        if is_photo_url {
                            map.insert("link_src".into(), serde_json::json!("Hình ảnh Zalo"));
                            updates.push((
                                msg_id,
                                "[Hình ảnh]".to_string(),
                                "chat.photo".to_string(),
                                serde_json::Value::Object(map).to_string(),
                            ));
                        } else if lower_u.starts_with("http://") || lower_u.starts_with("https://")
                        {
                            updates.push((
                                msg_id,
                                url.to_string(),
                                "chat.recommended".to_string(),
                                serde_json::Value::Object(map).to_string(),
                            ));
                        }
                        continue;
                    }
                }

                if msg_type == "chat.undo" {
                    if let (Some(stripped), Some(lt)) =
                        (text.strip_prefix("[Đã thu hồi] "), link_title.as_deref())
                    {
                        if stripped.trim() == lt.trim()
                            && (lt.contains("đã ghim tin nhắn")
                                || lt.contains("đã bỏ ghim")
                                || lt.contains("đã tham gia nhóm")
                                || lt.contains("đã thêm ")
                                || lt.contains("đã đổi tên nhóm"))
                        {
                            map.remove("link_title");
                            let new_raw = if map.is_empty() {
                                String::new()
                            } else {
                                serde_json::Value::Object(map).to_string()
                            };
                            updates.push((
                                msg_id,
                                lt.trim().to_string(),
                                "chat.system".to_string(),
                                new_raw,
                            ));
                        }
                    }
                }
            }
        }

        if !updates.is_empty() {
            let mut statement = conn.prepare(
                "UPDATE messages SET text = ?2, msg_type = ?3, raw_json = ?4 WHERE msg_id = ?1",
            )?;
            for (msg_id, text, msg_type, raw_json) in updates {
                statement.execute(params![msg_id, text, msg_type, raw_json])?;
            }
        }
        Ok(())
    }

    /// Thêm cột vanish / bảng `thread_vanish` cho DB cũ (pre-vanish slice).
    /// Chạy an toàn nhiều lần: dò `PRAGMA table_info` rồi mới `ALTER TABLE`.
    fn ensure_vanish_schema(conn: &Connection) -> Result<()> {
    let mut cols: Vec<String> = Vec::new();
    if let Ok(mut stmt) = conn.prepare("PRAGMA table_info(threads)") {
        if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(1)) {
            for c in rows.flatten() {
                cols.push(c);
            }
        }
    }
    if !cols.iter().any(|c| c == "vanish_duration_sec") {
        let _ = conn.execute(
            "ALTER TABLE threads ADD COLUMN vanish_duration_sec INTEGER NOT NULL DEFAULT 0",
            [],
        );
    }
    if !cols.iter().any(|c| c == "vanish_started_at_sec") {
        let _ = conn.execute(
            "ALTER TABLE threads ADD COLUMN vanish_started_at_sec INTEGER NOT NULL DEFAULT 0",
            [],
        );
    }
    if !cols.iter().any(|c| c == "last_read_msg_id") {
        let _ = conn.execute(
            "ALTER TABLE threads ADD COLUMN last_read_msg_id TEXT NOT NULL DEFAULT ''",
            [],
        );
    }
    if !cols.iter().any(|c| c == "contact_name") {
        let _ = conn.execute(
            "ALTER TABLE threads ADD COLUMN contact_name INTEGER NOT NULL DEFAULT 0",
            [],
        );
    }
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS thread_vanish (
            thread_id TEXT PRIMARY KEY,
            duration_sec INTEGER NOT NULL,
            started_at_sec INTEGER NOT NULL
        );",
    )?;
    Ok(())
}

    /// Tạo bảng workspace nhóm nếu DB cũ chưa có (group notes + keyword watch).
    /// Chạy an toàn nhiều lần: chỉ `CREATE TABLE IF NOT EXISTS`.
    fn ensure_group_workspace_schema(conn: &Connection) -> Result<()> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS group_notes (
                thread_id TEXT PRIMARY KEY,
                note TEXT NOT NULL DEFAULT '',
                updated_at INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS group_watch (
                thread_id TEXT NOT NULL,
                keyword TEXT NOT NULL,
                PRIMARY KEY (thread_id, keyword)
            );
            CREATE INDEX IF NOT EXISTS idx_group_watch_thread ON group_watch(thread_id);",
        )?;
        Ok(())
    }

    /// Tạo bảng tin đã lưu toàn cục (#saved). `msg_id` PK; `due_at` epoch giây, 0 = không hẹn.
    /// Chạy an toàn nhiều lần. Bảng `saved_items` sở hữu bởi WaveA2.
    fn ensure_saved_schema(conn: &Connection) -> Result<()> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS saved_items (
                msg_id TEXT PRIMARY KEY,
                thread_id TEXT NOT NULL DEFAULT '',
                note TEXT NOT NULL DEFAULT '',
                due_at INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_saved_thread ON saved_items(thread_id);
            CREATE INDEX IF NOT EXISTS idx_saved_due ON saved_items(due_at);",
         )?;
         Ok(())
     }
    /// Tạo bảng nháp + nhắc tin (WaveA1). `drafts`: 1 row/thread; `message_reminders`:
    /// 1 row/lần nhắc, `due_at` epoch giây. Chạy an toàn nhiều lần.
    fn ensure_draft_reminder_schema(conn: &Connection) -> Result<()> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS drafts (
                thread_id TEXT PRIMARY KEY,
                text TEXT NOT NULL DEFAULT '',
                reply_ref TEXT NOT NULL DEFAULT '',
                updated_at INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS message_reminders (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                thread_id TEXT NOT NULL DEFAULT '',
                msg_id TEXT NOT NULL DEFAULT '',
                due_at INTEGER NOT NULL DEFAULT 0,
                text_preview TEXT NOT NULL DEFAULT '',
                created_at INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_reminders_due ON message_reminders(due_at);",
        )?;
        Ok(())
    }


    /// Tạo bảng lịch sử bản cũ của tin đã sửa (WaveA3). Mỗi lần sửa append 1 row
    /// `(msg_id, thread_id, old_text, edited_at)`. Chạy an toàn nhiều lần.
    fn ensure_edit_history_schema(conn: &Connection) -> Result<()> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS message_edits (
                msg_id TEXT NOT NULL,
                thread_id TEXT NOT NULL DEFAULT '',
                old_text TEXT NOT NULL DEFAULT '',
                edited_at INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (msg_id, edited_at)
            );
            CREATE INDEX IF NOT EXISTS idx_message_edits_msg ON message_edits(msg_id);",
        )?;
        Ok(())
    }
    /// Tạo bảng script per-thread + KV riêng + log chạy. Chạy an toàn nhiều lần.
    fn ensure_script_schema(conn: &Connection) -> Result<()> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS thread_scripts (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                thread_id TEXT NOT NULL DEFAULT '',
                name TEXT NOT NULL DEFAULT '',
                code TEXT NOT NULL DEFAULT '',
                trigger TEXT NOT NULL DEFAULT 'manual',
                trigger_arg TEXT NOT NULL DEFAULT '',
                enabled INTEGER NOT NULL DEFAULT 1,
                created_at INTEGER NOT NULL DEFAULT 0,
                updated_at INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_thread_scripts_thread ON thread_scripts(thread_id);
            CREATE TABLE IF NOT EXISTS thread_data (
                thread_id TEXT NOT NULL DEFAULT '',
                key TEXT NOT NULL DEFAULT '',
                value_json TEXT NOT NULL DEFAULT '',
                updated_at INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (thread_id, key)
            );
            CREATE INDEX IF NOT EXISTS idx_thread_data_thread ON thread_data(thread_id);
            CREATE TABLE IF NOT EXISTS thread_script_logs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                thread_id TEXT NOT NULL DEFAULT '',
                name TEXT NOT NULL DEFAULT '',
                level TEXT NOT NULL DEFAULT 'info',
                msg TEXT NOT NULL DEFAULT '',
                ts INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS bridge_files (
                msg_id TEXT PRIMARY KEY,
                thread_id TEXT NOT NULL DEFAULT '',
                path TEXT NOT NULL DEFAULT '',
                tg_file_id TEXT NOT NULL DEFAULT '',
                zalo_url TEXT NOT NULL DEFAULT '',
                bytes INTEGER NOT NULL DEFAULT 0,
                offset INTEGER NOT NULL DEFAULT 0,
                done INTEGER NOT NULL DEFAULT 0,
                last_access INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_bridge_files_thread ON bridge_files(thread_id);
            CREATE TABLE IF NOT EXISTS bridge_sent (
                tg_key TEXT PRIMARY KEY,
                zalo_msg_id TEXT NOT NULL DEFAULT '',
                ts INTEGER NOT NULL DEFAULT 0
            );",
        )?;
        Ok(())
    }


    /// Lưu 1 bản cũ trước khi thay text mới. `edited_at`: epoch ms.
    pub fn save_message_edit(
        &mut self,
        msg_id: &str,
        thread_id: &str,
        old_text: &str,
        edited_at: i64,
    ) -> Result<()> {
        if msg_id.is_empty() {
            return Ok(());
        }
        let _ = Self::ensure_edit_history_schema(&self.conn);
        self.conn.execute(
            "INSERT OR IGNORE INTO message_edits (msg_id, thread_id, old_text, edited_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![msg_id, thread_id, old_text, edited_at],
        )?;
        Ok(())
    }

    /// Liệt kê các bản cũ của 1 tin, cũ → mới. DB thiếu bảng → vec rỗng.
    pub fn list_message_edits(&self, msg_id: &str) -> Vec<MessageEditRecord> {
        if msg_id.is_empty() {
            return Vec::new();
        }
        let mut stmt = match self.conn.prepare(
            "SELECT msg_id, thread_id, old_text, edited_at FROM message_edits
             WHERE msg_id = ?1 ORDER BY edited_at ASC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        stmt.query_map(params![msg_id], |r| {
            Ok(MessageEditRecord {
                msg_id: r.get(0).unwrap_or_default(),
                thread_id: r.get(1).unwrap_or_default(),
                old_text: r.get(2).unwrap_or_default(),
                edited_at: r.get(3).unwrap_or(0),
            })
        })
        .ok()
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
    }
    /// Lưu 1 script per-thread. `trigger`: manual|on_message|on_interval_N|on_keyword:kw.
    /// Trả id row mới.
    pub fn save_thread_script(
        &mut self,
        thread_id: &str,
        name: &str,
        code: &str,
        trigger: &str,
        trigger_arg: &str,
        enabled: bool,
    ) -> Result<i64> {
        if thread_id.is_empty() || name.trim().is_empty() { return Ok(0); }
        let _ = Self::ensure_script_schema(&self.conn);
        let now = crate::login::unix_now();
        self.conn.execute(
            "INSERT INTO thread_scripts (thread_id, name, code, trigger, trigger_arg, enabled, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
            params![thread_id, name.trim(), code, trigger, trigger_arg, i64::from(enabled), now],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Cập nhật 1 script đã có (thuộc đúng thread). Không match → Ok(false).
    pub fn update_thread_script(
        &mut self,
        id: i64,
        thread_id: &str,
        name: &str,
        code: &str,
        trigger: &str,
        trigger_arg: &str,
        enabled: bool,
    ) -> Result<bool> {
        let _ = Self::ensure_script_schema(&self.conn);
        let now = crate::login::unix_now();
        let rows = self.conn.execute(
            "UPDATE thread_scripts SET name = ?2, code = ?3, trigger = ?4, trigger_arg = ?5,
                enabled = ?6, updated_at = ?7 WHERE id = ?1 AND thread_id = ?8",
            params![id, name.trim(), code, trigger, trigger_arg, i64::from(enabled), now, thread_id],
        )?;
        Ok(rows > 0)
    }

    /// Bật/tắt 1 script.
    pub fn set_thread_script_enabled(&mut self, id: i64, enabled: bool) -> Result<()> {
        let _ = Self::ensure_script_schema(&self.conn);
        let now = crate::login::unix_now();
        self.conn.execute(
            "UPDATE thread_scripts SET enabled = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, i64::from(enabled), now],
        )?;
        Ok(())
    }

    /// Xoá 1 script (đúng thread).
    pub fn delete_thread_script(&mut self, id: i64, thread_id: &str) -> Result<()> {
        let _ = Self::ensure_script_schema(&self.conn);
        self.conn.execute(
            "DELETE FROM thread_scripts WHERE id = ?1 AND thread_id = ?2",
            params![id, thread_id],
        )?;
        Ok(())
    }

    /// Liệt kê script của 1 thread (mới → cũ theo id DESC).
    pub fn list_thread_scripts(&self, thread_id: &str) -> Vec<crate::thread_script::ThreadScript> {
        if thread_id.is_empty() { return Vec::new(); }
        let mut stmt = match self.conn.prepare(
            "SELECT id, thread_id, name, code, trigger, trigger_arg, enabled, created_at, updated_at
             FROM thread_scripts WHERE thread_id = ?1 ORDER BY id DESC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        stmt.query_map(params![thread_id], |r| {
            let enabled: i64 = r.get(6).unwrap_or(1);
            Ok(crate::thread_script::ThreadScript {
                id: r.get(0).unwrap_or(0),
                thread_id: r.get(1).unwrap_or_default(),
                name: r.get(2).unwrap_or_default(),
                code: r.get(3).unwrap_or_default(),
                trigger: r.get(4).unwrap_or_default(),
                trigger_arg: r.get(5).unwrap_or_default(),
                enabled: enabled != 0,
                created_at: r.get(7).unwrap_or(0),
                updated_at: r.get(8).unwrap_or(0),
            })
        })
        .ok()
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
    }

    /// Liệt kê script đang bật của các thread cho trước (worker tick: chỉ thread có script mới chạy).
    pub fn list_enabled_scripts_for(&self, thread_ids: &[String]) -> Vec<crate::thread_script::ThreadScript> {
        if thread_ids.is_empty() { return Vec::new(); }
        let placeholders = thread_ids.iter().map(|_| "?").collect::<Vec<_>>().join(",");
        let sql = format!(
            "SELECT id, thread_id, name, code, trigger, trigger_arg, enabled, created_at, updated_at
             FROM thread_scripts WHERE enabled != 0 AND thread_id IN ({placeholders}) ORDER BY id ASC"
        );
        let mut stmt = match self.conn.prepare(&sql) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let params_vec: Vec<&dyn rusqlite::ToSql> =
            thread_ids.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
        stmt.query_map(params_vec.as_slice(), |r| {
            let enabled: i64 = r.get(6).unwrap_or(1);
            Ok(crate::thread_script::ThreadScript {
                id: r.get(0).unwrap_or(0),
                thread_id: r.get(1).unwrap_or_default(),
                name: r.get(2).unwrap_or_default(),
                code: r.get(3).unwrap_or_default(),
                trigger: r.get(4).unwrap_or_default(),
                trigger_arg: r.get(5).unwrap_or_default(),
                enabled: enabled != 0,
                created_at: r.get(7).unwrap_or(0),
                updated_at: r.get(8).unwrap_or(0),
            })
        })
        .ok()
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
    }
    /// Liệt kê mọi script đang bật trong DB (worker tick interval: DB per-acc nên không lẫn acc).
    pub fn all_enabled_scripts(&self) -> Vec<crate::thread_script::ThreadScript> {
        let mut stmt = match self.conn.prepare(
            "SELECT id, thread_id, name, code, trigger, trigger_arg, enabled, created_at, updated_at
             FROM thread_scripts WHERE enabled != 0 ORDER BY thread_id ASC, id ASC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        stmt.query_map([], |r| {
            let enabled: i64 = r.get(6).unwrap_or(1);
            Ok(crate::thread_script::ThreadScript {
                id: r.get(0).unwrap_or(0),
                thread_id: r.get(1).unwrap_or_default(),
                name: r.get(2).unwrap_or_default(),
                code: r.get(3).unwrap_or_default(),
                trigger: r.get(4).unwrap_or_default(),
                trigger_arg: r.get(5).unwrap_or_default(),
                enabled: enabled != 0,
                created_at: r.get(7).unwrap_or(0),
                updated_at: r.get(8).unwrap_or(0),
            })
        })
        .ok()
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
    }

    /// Thread có script enabled nào khớp event tin nhắn không (gate rẻ cho on_message).
    pub fn thread_has_message_scripts(&self, thread_id: &str) -> bool {
        if thread_id.is_empty() { return false; }
        let mut stmt = match self.conn.prepare(
            "SELECT trigger, trigger_arg FROM thread_scripts
             WHERE thread_id = ?1 AND enabled != 0",
        ) {
            Ok(s) => s,
            Err(_) => return false,
        };
        let rows: Vec<(String, String)> = stmt
            .query_map(params![thread_id], |r| {
                Ok((r.get(0).unwrap_or_default(), r.get(1).unwrap_or_default()))
            })
            .ok()
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default();
        rows.iter().any(|(t, a)| {
            matches!(
                crate::thread_script::parse_trigger(t, a),
                crate::thread_script::TriggerKind::OnMessage
                    | crate::thread_script::TriggerKind::OnKeyword(_)
            )
        })
    }


    /// Đọc 1 KV riêng của thread. Chưa có → `None`.
    pub fn thread_kv_get(&self, thread_id: &str, key: &str) -> Option<String> {
        if thread_id.is_empty() || key.is_empty() { return None; }
        self.conn
            .query_row(
                "SELECT value_json FROM thread_data WHERE thread_id = ?1 AND key = ?2",
                params![thread_id, key],
                |r| r.get::<_, String>(0),
            )
            .ok()
    }

    /// Ghi 1 KV riêng của thread (upsert).
    pub fn thread_kv_set(&mut self, thread_id: &str, key: &str, value_json: &str) -> Result<()> {
        if thread_id.is_empty() || key.is_empty() { return Ok(()); }
        let _ = Self::ensure_script_schema(&self.conn);
        let now = crate::login::unix_now();
        self.conn.execute(
            "INSERT INTO thread_data (thread_id, key, value_json, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(thread_id, key) DO UPDATE SET value_json = excluded.value_json,
                 updated_at = excluded.updated_at",
            params![thread_id, key, value_json, now],
        )?;
        Ok(())
    }

    /// Liệt kê key KV của 1 thread (A–Z).
    /// Bridge file mapping upsert.
    pub fn bridge_file_put(&mut self, f: &crate::tg_bridge::BridgeFile) -> Result<()> {
        let _ = Self::ensure_script_schema(&self.conn);
        self.conn.execute(
            "INSERT INTO bridge_files (msg_id, thread_id, path, tg_file_id, zalo_url, bytes, offset, done, last_access)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(msg_id) DO UPDATE SET path = excluded.path, tg_file_id = excluded.tg_file_id,
                 zalo_url = excluded.zalo_url, bytes = excluded.bytes, offset = excluded.offset,
                 done = excluded.done, last_access = excluded.last_access",
            rusqlite::params![f.msg_id, f.thread_id, f.path, f.tg_file_id, f.zalo_url, f.bytes as i64, f.offset as i64, if f.done {1} else {0}, f.last_access],
        )?;
        Ok(())
    }

    /// All bridge files (for quota LRU).
    pub fn bridge_files_all(&self) -> Result<Vec<crate::tg_bridge::BridgeFile>> {
        let _ = Self::ensure_script_schema(&self.conn);
        let mut stmt = self.conn.prepare(
            "SELECT msg_id, thread_id, path, tg_file_id, zalo_url, bytes, offset, done, last_access FROM bridge_files",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(crate::tg_bridge::BridgeFile {
                msg_id: row.get(0)?,
                thread_id: row.get(1)?,
                path: row.get(2)?,
                tg_file_id: row.get(3)?,
                zalo_url: row.get(4)?,
                bytes: row.get::<_, i64>(5).unwrap_or(0) as u64,
                offset: row.get::<_, i64>(6).unwrap_or(0) as u64,
                done: row.get::<_, i64>(7).unwrap_or(0) != 0,
                last_access: row.get(8)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(anyhow::Error::from)
    }

    /// Mark a TG message as bridge-originated (echo-guard).
    pub fn bridge_sent_put(&mut self, tg_key: &str, zalo_msg_id: &str) -> Result<()> {
        let _ = Self::ensure_script_schema(&self.conn);
        self.conn.execute(
            "INSERT OR REPLACE INTO bridge_sent (tg_key, zalo_msg_id, ts) VALUES (?1, ?2, ?3)",
            rusqlite::params![tg_key, zalo_msg_id, crate::login::unix_now()],
        )?;
        Ok(())
    }

    pub fn bridge_sent_has(&self, tg_key: &str) -> bool {
        let _ = Self::ensure_script_schema(&self.conn);
        self.conn
            .query_row(
                "SELECT 1 FROM bridge_sent WHERE tg_key = ?1",
                rusqlite::params![tg_key],
                |_| Ok(()),
            )
            .is_ok()
    }

    /// Delete one bridge mapping (file itself removed by caller).
    pub fn bridge_file_delete(&mut self, msg_id: &str) -> Result<()> {
        let _ = Self::ensure_script_schema(&self.conn);
        self.conn.execute("DELETE FROM bridge_files WHERE msg_id = ?1", rusqlite::params![msg_id])?;
        Ok(())
    }

    pub fn thread_kv_list(&self, thread_id: &str) -> Vec<String> {
        if thread_id.is_empty() { return Vec::new(); }
        let mut stmt = match self.conn.prepare(
            "SELECT key FROM thread_data WHERE thread_id = ?1 ORDER BY key ASC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        stmt.query_map(params![thread_id], |r| r.get::<_, String>(0))
            .ok()
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    /// Ghi 1 dòng log chạy script; giữ tối đa 200 dòng/thread (xoá cũ nhất).
    pub fn push_script_log(&mut self, thread_id: &str, name: &str, level: &str, msg: &str) -> Result<()> {
        if thread_id.is_empty() { return Ok(()); }
        let _ = Self::ensure_script_schema(&self.conn);
        let now = crate::login::unix_now();
        let short: String = msg.chars().take(2000).collect();
        self.conn.execute(
            "INSERT INTO thread_script_logs (thread_id, name, level, msg, ts)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![thread_id, name, level, short, now],
        )?;
        self.conn.execute(
            "DELETE FROM thread_script_logs WHERE id NOT IN (
                 SELECT id FROM thread_script_logs WHERE thread_id = ?1 ORDER BY id DESC LIMIT 200
             ) AND thread_id = ?1",
            params![thread_id],
        )?;
        Ok(())
    }

    /// Đọc log chạy script của 1 thread (mới nhất trước, tối đa `limit`).
    pub fn list_script_logs(&self, thread_id: &str, limit: usize) -> Vec<crate::thread_script::ScriptLog> {
        if thread_id.is_empty() { return Vec::new(); }
        let lim = limit.clamp(1, 200) as i64;
        let mut stmt = match self.conn.prepare(
            "SELECT thread_id, name, level, msg, ts FROM thread_script_logs
             WHERE thread_id = ?1 ORDER BY id DESC LIMIT ?2",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        stmt.query_map(params![thread_id, lim], |r| {
            Ok(crate::thread_script::ScriptLog {
                thread_id: r.get(0).unwrap_or_default(),
                name: r.get(1).unwrap_or_default(),
                level: r.get(2).unwrap_or_default(),
                msg: r.get(3).unwrap_or_default(),
                ts: r.get(4).unwrap_or(0),
            })
        })
        .ok()
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
    }

    /// Xoá log của 1 thread (nút Xoá trong UI).
    pub fn clear_script_logs(&mut self, thread_id: &str) -> Result<()> {
        if thread_id.is_empty() { return Ok(()); }
        let _ = Self::ensure_script_schema(&self.conn);
        self.conn.execute(
            "DELETE FROM thread_script_logs WHERE thread_id = ?1",
            params![thread_id],
        )?;
        Ok(())
    }

    /// Đọc ghi chú của 1 nhóm. Chưa có → `""`.
    pub fn get_group_note(&self, thread_id: &str) -> String {
        if thread_id.is_empty() {
            return String::new();
        }
        self.conn
            .query_row(
                "SELECT note FROM group_notes WHERE thread_id = ?1",
                params![thread_id],
                |r| r.get::<_, String>(0),
            )
            .unwrap_or_default()
    }

    /// Lưu ghi chú của 1 nhóm (upsert, kèm mốc cập nhật giây).
    pub fn set_group_note(&mut self, thread_id: &str, note: &str, updated_at: i64) -> Result<()> {
        if thread_id.is_empty() {
            return Ok(());
        }
        self.conn.execute(
            "INSERT INTO group_notes (thread_id, note, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(thread_id) DO UPDATE SET note = excluded.note,
                 updated_at = excluded.updated_at",
            params![thread_id, note, updated_at],
        )?;
        Ok(())
    }

    // ── Saved items toàn cục (WaveA2) ─────────────────────────────
    /// Lưu tin (star = saved, không note). Trả `true` nếu thêm mới.
    pub fn save_message_item(&mut self, msg_id: &str, thread_id: &str, created_at: i64) -> Result<bool> {
        if msg_id.is_empty() { return Ok(false); }
        let rows = self.conn.execute(
            "INSERT OR IGNORE INTO saved_items (msg_id, thread_id, note, due_at, created_at)
             VALUES (?1, ?2, '', 0, ?3)",
            params![msg_id, thread_id, created_at],
        )?;
        Ok(rows > 0)
    }

    /// Bỏ lưu tin. Trả `true` nếu đã xoá.
    pub fn unsave_message_item(&mut self, msg_id: &str) -> Result<bool> {
        if msg_id.is_empty() { return Ok(false); }
        let rows = self.conn.execute("DELETE FROM saved_items WHERE msg_id = ?1", params![msg_id])?;
        Ok(rows > 0)
    }

    /// Tin có đang lưu không?
    pub fn is_message_saved(&self, msg_id: &str) -> bool {
        if msg_id.is_empty() { return false; }
        self.conn.query_row(
            "SELECT 1 FROM saved_items WHERE msg_id = ?1",
            params![msg_id],
            |_| Ok(()),
        ).is_ok()
    }

    /// Ghi chú / hạn cho tin đã lưu. Tin chưa lưu → upsert luôn.
    pub fn set_saved_note_due(&mut self, msg_id: &str, thread_id: &str, note: &str, due_at: i64) -> Result<()> {
        if msg_id.is_empty() { return Ok(()); }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        self.conn.execute(
            "INSERT INTO saved_items (msg_id, thread_id, note, due_at, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(msg_id) DO UPDATE SET note = excluded.note, due_at = excluded.due_at,
                 thread_id = CASE WHEN excluded.thread_id != '' THEN excluded.thread_id ELSE saved_items.thread_id END",
            params![msg_id, thread_id, note, due_at, now],
        )?;
        Ok(())
    }

    /// Liệt kê tin đã lưu (mới lưu trước), kèm text/tên thread qua JOIN messages/threads.
    pub fn list_saved_items(&self) -> Vec<SavedItem> {
        let mut stmt = match self.conn.prepare(
            "SELECT s.msg_id, s.thread_id, s.note, s.due_at, s.created_at,
                    COALESCE(m.text, ''), COALESCE(m.sender_name, ''), COALESCE(m.ts, 0),
                    COALESCE(t.name, ''), COALESCE(t.is_group, 0)
             FROM saved_items s
             LEFT JOIN messages m ON m.msg_id = s.msg_id
             LEFT JOIN threads t ON t.thread_id = s.thread_id
             ORDER BY s.created_at DESC, s.msg_id DESC",
        ) { Ok(s) => s, Err(_) => return Vec::new() };
        stmt.query_map([], |r| {
            let is_group: i64 = r.get(9).unwrap_or(0);
            Ok(SavedItem {
                msg_id: r.get(0)?, thread_id: r.get(1)?, note: r.get(2)?,
                due_at: r.get(3)?, created_at: r.get(4)?,
                text: r.get(5)?, sender_name: r.get(6)?, ts: r.get(7)?,
                thread_name: r.get(8)?, is_group: is_group != 0,
            })
        }).ok().map(|rows| rows.flatten().collect()).unwrap_or_default()
    }

    /// Tin đã lưu tới hạn (`due_at > 0 && due_at <= now`).
    pub fn due_saved_items(&self, now_sec: i64) -> Vec<SavedItem> {
        self.list_saved_items().into_iter().filter(|s| s.due_at > 0 && s.due_at <= now_sec).collect()
    }
    // ── Drafts + message reminders (WaveA1) ─────────────────────────
    /// Lấy nháp composer của 1 thread. DB thiếu bảng → `None` (không crash tick nền).
    pub fn get_draft(&self, thread_id: &str) -> Option<DraftEntry> {
        if thread_id.is_empty() {
            return None;
        }
        let mut stmt = self
            .conn
            .prepare("SELECT thread_id, text, reply_ref, updated_at FROM drafts WHERE thread_id = ?1")
            .ok()?;
        stmt.query_row(params![thread_id], |r| {
            Ok(DraftEntry {
                thread_id: r.get(0).unwrap_or_default(),
                text: r.get(1).unwrap_or_default(),
                reply_ref: r.get(2).unwrap_or_default(),
                updated_at: r.get(3).unwrap_or(0),
            })
        })
        .ok()
    }

    /// Lưu/đè nháp composer của 1 thread (text rỗng + không reply → xoá row).
    pub fn set_draft(&mut self, thread_id: &str, text: &str, reply_ref: &str, updated_at: i64) -> Result<()> {
        if thread_id.is_empty() {
            return Ok(());
        }
        let _ = Self::ensure_draft_reminder_schema(&self.conn);
        if text.trim().is_empty() && reply_ref.trim().is_empty() {
            let _ = self
                .conn
                .execute("DELETE FROM drafts WHERE thread_id = ?1", params![thread_id]);
            return Ok(());
        }
        self.conn.execute(
            "INSERT INTO drafts (thread_id, text, reply_ref, updated_at)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(thread_id) DO UPDATE SET text = excluded.text,
                 reply_ref = excluded.reply_ref, updated_at = excluded.updated_at",
            params![thread_id, text, reply_ref, updated_at],
        )?;
        Ok(())
    }

    /// Xoá nháp của 1 thread (gửi xong).
    pub fn delete_draft(&mut self, thread_id: &str) -> Result<()> {
        if thread_id.is_empty() {
            return Ok(());
        }
        let _ = Self::ensure_draft_reminder_schema(&self.conn);
        let _ = self
            .conn
            .execute("DELETE FROM drafts WHERE thread_id = ?1", params![thread_id]);
        Ok(())
    }

    /// Liệt kê mọi thread đang có nháp (để vẽ badge "nháp" ở sidebar).
    pub fn list_draft_threads(&self) -> Vec<String> {
        let mut stmt = match self.conn.prepare(
            "SELECT thread_id FROM drafts WHERE TRIM(text) != '' OR TRIM(reply_ref) != ''",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        stmt.query_map([], |r| r.get::<_, String>(0))
            .ok()
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    /// Tạo 1 lần nhắc về tin nhắn. `due_at` phải > `now_sec`.
    pub fn add_reminder(
        &mut self,
        thread_id: &str,
        msg_id: &str,
        due_at: i64,
        text_preview: &str,
        now_sec: i64,
    ) -> Result<ReminderItem> {
        if thread_id.is_empty() || msg_id.is_empty() {
            anyhow::bail!("Thiếu thread_id/msg_id");
        }
        if due_at <= now_sec {
            anyhow::bail!("Thời điểm nhắc phải nằm trong tương lai");
        }
        let _ = Self::ensure_draft_reminder_schema(&self.conn);
        let preview: String = text_preview.chars().take(140).collect();
        self.conn.execute(
            "INSERT INTO message_reminders (thread_id, msg_id, due_at, text_preview, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![thread_id, msg_id, due_at, preview, now_sec],
        )?;
        Ok(ReminderItem {
            id: self.conn.last_insert_rowid(),
            thread_id: thread_id.to_string(),
            msg_id: msg_id.to_string(),
            due_at,
            text_preview: preview,
            created_at: now_sec,
        })
    }

    /// Liệt kê mọi reminder, tới hạn trước (QL list).
    pub fn list_reminders(&self) -> Vec<ReminderItem> {
        let mut stmt = match self.conn.prepare(
            "SELECT id, thread_id, msg_id, due_at, text_preview, created_at
             FROM message_reminders ORDER BY due_at ASC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        stmt.query_map([], |r| {
            Ok(ReminderItem {
                id: r.get(0).unwrap_or(0),
                thread_id: r.get(1).unwrap_or_default(),
                msg_id: r.get(2).unwrap_or_default(),
                due_at: r.get(3).unwrap_or(0),
                text_preview: r.get(4).unwrap_or_default(),
                created_at: r.get(5).unwrap_or(0),
            })
        })
        .ok()
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
    }

    /// Claim + xoá atomically các reminder tới hạn (`due_at <= now`) để worker bắn toast đúng 1 lần.
    pub fn claim_due_reminders(&mut self, now_sec: i64) -> Vec<ReminderItem> {
        let mut stmt = match self.conn.prepare(
            "SELECT id, thread_id, msg_id, due_at, text_preview, created_at
             FROM message_reminders WHERE due_at > 0 AND due_at <= ?1 ORDER BY due_at ASC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let due: Vec<ReminderItem> = stmt
            .query_map(params![now_sec], |r| {
                Ok(ReminderItem {
                    id: r.get(0).unwrap_or(0),
                    thread_id: r.get(1).unwrap_or_default(),
                    msg_id: r.get(2).unwrap_or_default(),
                    due_at: r.get(3).unwrap_or(0),
                    text_preview: r.get(4).unwrap_or_default(),
                    created_at: r.get(5).unwrap_or(0),
                })
            })
            .ok()
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default();
        if due.is_empty() {
            return due;
        }
        let ids: Vec<i64> = due.iter().map(|r| r.id).collect();
        let placeholders = ids.iter().map(|_| "?").collect::<Vec<_>>().join(",");
        let sql = format!("DELETE FROM message_reminders WHERE id IN ({placeholders})");
        let _ = self.conn.execute(
            &sql,
            rusqlite::params_from_iter(ids.iter()),
        );
        due
    }

    /// Xoá 1 reminder theo id. Trả `true` nếu có row bị xoá.
    pub fn delete_reminder(&mut self, id: i64) -> Result<bool> {
        let _ = Self::ensure_draft_reminder_schema(&self.conn);
        let rows = self
            .conn
            .execute("DELETE FROM message_reminders WHERE id = ?1", params![id])?;
        Ok(rows > 0)
    }

    // ── Search operators (WaveA2) ─────────────────────────────────
    /// Query SQLite messages với operators: from:, in:, has:link|file|image|voice,
    /// before:/after: (YYYY-MM-DD), is:starred|pinned, "cụm chính xác", #hashtag.
    pub fn search_messages_advanced(&self, query: &crate::store::SearchQuery, limit: usize) -> Result<Vec<StoredMessage>> {
        let mut sql = String::from(
            "SELECT msg_id, thread_id, sender_id, sender_name, text, msg_type, ts, is_outgoing, raw_json FROM messages WHERE 1 = 1",
        );
        /// Mỗi điều kiện thêm 1 placeholder `?` để rusqlite bind đúng thứ tự.
        enum P { S(String), I(i64) }
        let mut args: Vec<P> = Vec::new();
        let like = |s: &str| format!("%{}%", s.replace('%', "\\%").replace('_', "\\_"));
        if let Some(f) = &query.from {
            sql.push_str(" AND (LOWER(sender_name) LIKE LOWER(?) ESCAPE '\\')");
            args.push(P::S(like(f)));
        }
        if let Some(t) = &query.in_thread {
            sql.push_str(" AND thread_id = ?");
            args.push(P::S(t.clone()));
        }
        for h in &query.has {
            match h {
                crate::store::SearchHas::Link => sql.push_str(" AND (LOWER(text) LIKE 'http://%' ESCAPE '\\' OR LOWER(text) LIKE 'https://%' ESCAPE '\\' OR INSTR(LOWER(COALESCE(raw_json,'')), 'link_url') > 0)"),
                crate::store::SearchHas::File => sql.push_str(" AND (LOWER(text) LIKE '[tập tin%' ESCAPE '\\' OR LOWER(text) LIKE '[tep tin%' ESCAPE '\\' OR LOWER(COALESCE(msg_type,'')) LIKE '%file%')"),
                crate::store::SearchHas::Image => sql.push_str(" AND (LOWER(text) LIKE '[hình ảnh%' ESCAPE '\\' OR LOWER(text) LIKE '[hinh anh%' ESCAPE '\\' OR LOWER(COALESCE(msg_type,'')) LIKE '%photo%')"),
                crate::store::SearchHas::Voice => sql.push_str(" AND (LOWER(text) LIKE '[tin nhắn thoại%' ESCAPE '\\' OR LOWER(text) LIKE '%thoai%' ESCAPE '\\' OR LOWER(COALESCE(msg_type,'')) LIKE '%voice%')"),
            }
        }
        if let Some(b) = query.before_ms {
            sql.push_str(" AND ts < ?");
            args.push(P::I(b));
        }
        if let Some(a) = query.after_ms {
            sql.push_str(" AND ts > ?");
            args.push(P::I(a));
        }
        if query.is_starred {
            sql.push_str(" AND INSTR(COALESCE(raw_json,''), '\"is_starred\"') > 0");
        }
        if query.is_pinned {
            sql.push_str(" AND INSTR(COALESCE(raw_json,''), '\"is_pinned\"') > 0");
        }
        for ph in &query.phrases {
            sql.push_str(" AND LOWER(text) LIKE LOWER(?) ESCAPE '\\'");
            args.push(P::S(like(ph)));
        }
        for tag in &query.hashtags {
            sql.push_str(" AND LOWER(text) LIKE LOWER(?) ESCAPE '\\'");
            args.push(P::S(like(&format!("#{tag}"))));
        }
        for w in &query.words {
            sql.push_str(" AND LOWER(text) LIKE LOWER(?) ESCAPE '\\'");
            args.push(P::S(like(w)));
        }
        sql.push_str(" ORDER BY ts DESC LIMIT ?");
        args.push(P::I(limit as i64));
        let mut stmt = self.conn.prepare(&sql)?;
        let mut rows = stmt.query(rusqlite::params_from_iter(args.iter().map(|a| match a {
            P::S(s) => s as &dyn rusqlite::ToSql,
            P::I(i) => i as &dyn rusqlite::ToSql,
        })))?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let is_outgoing_num: i64 = row.get(7)?;
            out.push(StoredMessage {
                msg_id: row.get(0)?, thread_id: row.get(1)?,
                sender_id: row.get(2).unwrap_or_default(),
                sender_name: row.get(3).unwrap_or_default(),
                text: row.get(4).unwrap_or_default(),
                msg_type: row.get(5).unwrap_or_default(),
                ts: row.get(6)?, is_outgoing: is_outgoing_num != 0,
                raw_json: row.get(8).unwrap_or_default(),
            });
        }
        Ok(out)
    }

    /// Thêm từ khóa theo dõi cho 1 nhóm (chuẩn hoá trim + lowercase, bỏ trống).
    pub fn add_group_watch(&mut self, thread_id: &str, keyword: &str) -> Result<bool> {
        let kw = keyword.trim().to_lowercase();
        if thread_id.is_empty() || kw.is_empty() {
            return Ok(false);
        }
        let rows = self.conn.execute(
            "INSERT OR IGNORE INTO group_watch (thread_id, keyword) VALUES (?1, ?2)",
            params![thread_id, kw],
        )?;
        Ok(rows > 0)
    }

    /// Xoá 1 từ khóa theo dõi của nhóm (chuẩn hoá trim/lowercase như lúc thêm).
    pub fn remove_group_watch(&mut self, thread_id: &str, keyword: &str) -> Result<()> {
        if thread_id.is_empty() {
            return Ok(());
        }
        let kw = keyword.trim();
        if kw.is_empty() {
            return Ok(());
        }
        let norm = kw.to_lowercase();
        // Xoá khớp chính xác trước; sau đó xoá nốt biến thể chỉ khác chữ hoa/thường
        // hoặc khoảng trắng (DB cũ lưu trước khi chuẩn hoá).
        let _ = self.conn.execute(
            "DELETE FROM group_watch WHERE thread_id = ?1 AND (keyword = ?2 OR LOWER(TRIM(keyword)) = ?3)",
            params![thread_id, kw, norm],
        )?;
        Ok(())
    }

    /// Liệt kê từ khóa theo dõi của 1 nhóm (sắp xếp A–Z).
    pub fn list_group_watch(&self, thread_id: &str) -> Vec<String> {
        if thread_id.is_empty() {
            return Vec::new();
        }
        let mut stmt = match self
            .conn
            .prepare("SELECT keyword FROM group_watch WHERE thread_id = ?1 ORDER BY keyword ASC")
        {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        stmt.query_map(params![thread_id], |r| r.get::<_, String>(0))
            .ok()
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    /// Return whether a local profile has an explicit account owner.
    ///
    /// # Errors
    /// Returns an error if the ownership record cannot be read.
    pub fn profile_is_bound(&self) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM profile_owner WHERE id=1)",
            [],
            |r| r.get(0),
        )?)
    }

    /// Check a bound profile against an account; an unbound profile returns true.
    ///
    /// # Errors
    /// Returns an error if the ownership record cannot be read.
    pub fn profile_allows_account(&self, account_id: &str) -> Result<bool> {
        use rusqlite::OptionalExtension;
        if account_id.is_empty() {
            return Ok(false);
        }
        let owner: Option<String> = self
            .conn
            .query_row("SELECT account_id FROM profile_owner WHERE id=1", [], |r| {
                r.get(0)
            })
            .optional()?;
        Ok(owner.as_deref().map_or(true, |id| id == account_id))
    }

    /// Bind an empty profile to an account, or verify its existing binding.
    ///
    /// # Errors
    /// Rejects a different account and refuses to claim an unbound nonempty history.
    pub fn ensure_profile_owner(&mut self, account_id: &str) -> Result<()> {
        use rusqlite::OptionalExtension;
        if account_id.is_empty() {
            anyhow::bail!("Thiếu mã tài khoản hiện tại");
        }
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let owner: Option<String> = tx
            .query_row("SELECT account_id FROM profile_owner WHERE id=1", [], |r| {
                r.get(0)
            })
            .optional()?;
        match owner {
            Some(owner) if owner != account_id => {
                anyhow::bail!("Hồ sơ dữ liệu thuộc tài khoản khác")
            }
            Some(_) => {}
            None => {
                let occupied: bool =
                    tx.query_row("SELECT EXISTS(SELECT 1 FROM messages LIMIT 1)", [], |r| {
                        r.get(0)
                    })?;
                if occupied {
                    anyhow::bail!("Lịch sử hiện có chưa xác minh chủ sở hữu; hãy dùng hồ sơ mới");
                }
                tx.execute(
                    "INSERT INTO profile_owner(id,account_id) VALUES(1,?1)",
                    [account_id],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Insert a message. Returns `true` if a new row was inserted, `false` if already existed.
    /// Expiry tombstones (`[Tin nhắn đã biến mất]`, empty raw_json) MUST overwrite the
    /// original row — otherwise the sweep re-persists expiry every 2s tick and a
    /// restart restores the original content from the stale row (gui.rs:1908).
    pub fn upsert_message(&mut self, msg: &StoredMessage) -> Result<bool> {
        let trimmed = msg.text.trim();
        let is_tombstone =
            msg.raw_json.is_empty() && trimmed == crate::chat::VANISH_EXPIRED_TEXT;
        let insert_raw_json = if is_tombstone {
            VANISH_TOMBSTONE_JSON
        } else {
            msg.raw_json.as_str()
        };
        let rows = self.conn.execute(
            "INSERT OR IGNORE INTO messages (msg_id, thread_id, sender_id, sender_name, text, msg_type, ts, is_outgoing, raw_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                msg.msg_id,
                msg.thread_id,
                msg.sender_id,
                msg.sender_name,
                msg.text,
                msg.msg_type,
                msg.ts,
                if msg.is_outgoing { 1 } else { 0 },
                insert_raw_json,
            ],
        )?;
        let is_incoming_undo = !is_tombstone
            && (trimmed == "[Tin nhắn đã thu hồi]"
                || msg.msg_type == "chat.undo"
                || msg.msg_type == "undo");
        if rows == 0 {
            if is_tombstone {
                self.conn.execute(
                    "UPDATE messages SET raw_json = ?1, msg_type = ?2, text = ?4 WHERE msg_id = ?3 AND thread_id = ?5",
                    params![
                        VANISH_TOMBSTONE_JSON,
                        msg.msg_type,
                        msg.msg_id,
                        msg.text,
                        msg.thread_id,
                    ],
                )?;
            } else if is_incoming_undo {
                let _ = self.conn.execute(
                    "UPDATE messages
                     SET text = '[Tin nhắn đã thu hồi]', msg_type = 'chat.undo', raw_json = '{}'
                     WHERE msg_id = ?1
                       AND thread_id = ?2
                       AND is_outgoing = 1
                       AND raw_json NOT LIKE '%\"vanished\":true%'",
                    params![msg.msg_id, msg.thread_id],
                );
                // Anti-recall: never overwrite saved original text, raw_json, or msg_type
                // with a `[Tin nhắn đã thu hồi]` / `chat.undo` payload; mark existing content.
                let _ = self.conn.execute(
                    "UPDATE messages
                     SET text = '[Đã thu hồi] ' || text
                     WHERE msg_id = ?1
                       AND thread_id = ?2
                       AND is_outgoing = 0
                       AND TRIM(text) != ''
                       AND TRIM(text) != '[Tin nhắn đã thu hồi]'
                       AND TRIM(text) NOT LIKE '[Đã thu hồi]%'
                       AND raw_json NOT LIKE '%\"vanished\":true%'",
                    params![msg.msg_id, msg.thread_id],
                );
            } else if !msg.raw_json.is_empty() {
                let _ = self.conn.execute(
                    "UPDATE messages
                     SET raw_json = CASE
                             WHEN json_valid(raw_json) AND json_valid(?1) THEN
                                 CASE WHEN json_type(raw_json, '$.backup_wire') = 'object'
                                            AND json_type(?1) = 'object'
                                      THEN json_set(?1, '$.backup_wire', json_extract(raw_json, '$.backup_wire'))
                                      ELSE ?1 END
                             ELSE ?1
                         END,
                         msg_type = CASE
                             WHEN ?2 = 'chat.text' AND json_valid(raw_json) THEN
                                 CASE WHEN json_type(raw_json, '$.backup_wire') = 'object'
                                      THEN msg_type ELSE ?2 END
                             ELSE ?2
                         END,
                         text = CASE
                             WHEN TRIM(?4) LIKE '[Đã thu hồi]%' THEN
                                 CASE
                                     WHEN LENGTH(TRIM(?4)) > 14 THEN ?4
                                     WHEN TRIM(text) != '' AND TRIM(text) != '[Tin nhắn đã thu hồi]' AND TRIM(text) NOT LIKE '[Đã thu hồi]%'
                                         THEN '[Đã thu hồi] ' || text
                                     ELSE text
                                 END
                             WHEN TRIM(text) = '[Tin nhắn đã thu hồi]' AND TRIM(?4) != ''
                                 THEN '[Đã thu hồi] ' || ?4
                             WHEN TRIM(text) LIKE '[Đã thu hồi]%' AND LENGTH(TRIM(text)) > 14
                                 THEN text
                             WHEN TRIM(text) LIKE '[Đã thu hồi]%' AND TRIM(?4) != ''
                                 THEN '[Đã thu hồi] ' || ?4
                             WHEN TRIM(?4) != '' THEN ?4
                             ELSE text
                         END
                     WHERE msg_id = ?3 AND thread_id = ?5
                       AND raw_json NOT LIKE '%\"vanished\":true%'",
                    params![msg.raw_json, msg.msg_type, msg.msg_id, msg.text, msg.thread_id],
                );
            } else if trimmed.starts_with("[Đã thu hồi]") {
                let _ = self.conn.execute(
                    "UPDATE messages
                     SET text = CASE
                         WHEN LENGTH(TRIM(?2)) > 14 THEN ?2
                         WHEN TRIM(text) != '' AND TRIM(text) != '[Tin nhắn đã thu hồi]' AND TRIM(text) NOT LIKE '[Đã thu hồi]%'
                             THEN '[Đã thu hồi] ' || text
                         ELSE text
                     END
                     WHERE msg_id = ?1 AND thread_id = ?3
                       AND raw_json NOT LIKE '%\"vanished\":true%'",
                    params![msg.msg_id, msg.text, msg.thread_id],
                );
            }
        }
        Ok(rows > 0)
    }

    /// Delete a message from local SQLite when the user chooses to delete it for themselves.
    ///
    /// # Errors
    /// Returns an error if SQLite cannot perform the deletion.
    pub fn delete_message(&mut self, thread_id: &str, msg_id: &str, ts: i64) -> Result<()> {
        if thread_id.is_empty() {
            return Ok(());
        }
        if !msg_id.trim().is_empty() {
            // A pending action can name the original ID while SQLite stores its restored alias.
            self.conn.execute(
                "DELETE FROM messages WHERE thread_id = ?1 AND msg_id IN (?2, ?3)",
                params![thread_id, msg_id, restored_message_id(thread_id, msg_id)],
            )?;
        } else if ts > 0 {
            self.conn.execute(
                "DELETE FROM messages WHERE thread_id = ?1 AND ts = ?2",
                params![thread_id, ts],
            )?;
        }
        Ok(())
    }

    /// Delete a single persisted message matching both `thread_id` and `msg_id` exactly.
    ///
    /// # Errors
    /// Returns an error if `thread_id`/`msg_id` is empty or the SQLite delete fails.
    pub fn delete_message_exact(&mut self, thread_id: &str, msg_id: &str) -> Result<usize> {
        let tid = thread_id.trim();
        let mid = msg_id.trim();
        if tid.is_empty() || mid.is_empty() {
            anyhow::bail!("Thiếu thread_id hoặc msg_id khi xóa tin nhắn cục bộ");
        }
        let changed = self.conn.execute(
            "DELETE FROM messages WHERE thread_id = ?1 AND msg_id = ?2",
            params![tid, mid],
        )?;
        Ok(changed)
    }

    pub fn mark_outgoing_recalled(&mut self, thread_id: &str, msg_id: &str, ts: i64) -> Result<()> {
        if !msg_id.is_empty() {
            self.conn.execute(
                "UPDATE messages SET text = '[Tin nhắn đã thu hồi]', msg_type = 'chat.undo', raw_json = '{}'
                 WHERE thread_id = ?1 AND msg_id IN (?2, ?3) AND is_outgoing = 1",
                params![thread_id, msg_id, restored_message_id(thread_id, msg_id)],
            )?;
        } else if ts > 0 && !thread_id.is_empty() {
            self.conn.execute(
                "UPDATE messages SET text = '[Tin nhắn đã thu hồi]', msg_type = 'chat.undo', raw_json = '{}'
                 WHERE thread_id = ?1 AND ts = ?2 AND is_outgoing = 1",
                params![thread_id, ts],
            )?;
        }
        Ok(())
    }

    /// Delete an entire conversation and all its messages from local SQLite store (#24).
    pub fn delete_thread(&mut self, thread_id: &str) -> Result<()> {
        if thread_id.is_empty() {
            return Ok(());
        }
        self.conn.execute(
            "DELETE FROM messages WHERE thread_id = ?1",
            params![thread_id],
        )?;
        self.conn.execute(
            "DELETE FROM threads WHERE thread_id = ?1",
            params![thread_id],
        )?;
        // Group Workspace: thread mất thì ghi chú + từ khóa theo dõi cũng mất.
        let _ = self.conn.execute(
            "DELETE FROM group_notes WHERE thread_id = ?1",
            params![thread_id],
        );
        let _ = self.conn.execute(
            "DELETE FROM group_watch WHERE thread_id = ?1",
            params![thread_id],
        );
        Ok(())
    }

    /// Search messages across all threads by keyword (case-insensitive substring match) (#35).
    pub fn search_messages(&self, query: &str, limit: usize) -> Result<Vec<StoredMessage>> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let pattern = format!("%{}%", q.replace('%', "\\%").replace('_', "\\_"));
        let mut stmt = self.conn.prepare(
            "SELECT msg_id, thread_id, sender_id, sender_name, text, msg_type, ts, is_outgoing, raw_json
             FROM messages
             WHERE LOWER(text) LIKE LOWER(?1) ESCAPE '\\'
                OR LOWER(sender_name) LIKE LOWER(?1) ESCAPE '\\'
             ORDER BY ts DESC
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![pattern, limit as i64], |row| {
            let is_outgoing_num: i64 = row.get(7)?;
            Ok(StoredMessage {
                msg_id: row.get(0)?,
                thread_id: row.get(1)?,
                sender_id: row.get(2).unwrap_or_default(),
                sender_name: row.get(3).unwrap_or_default(),
                text: row.get(4).unwrap_or_default(),
                msg_type: row.get(5).unwrap_or_default(),
                ts: row.get(6)?,
                is_outgoing: is_outgoing_num != 0,
                raw_json: row.get(8).unwrap_or_default(),
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Insert or update thread metadata. History-sync pages carry no vanish
    /// setting (`0/0`, like the existing read-point CASE below): preserve the
    /// stored vanish instead of clearing it, so the sweep keeps expiring
    /// messages. An explicit disable still clears via `upsert_thread_vanish`
    /// when the thread carries vanish columns from a user action (#376).
    /// Callers that only carry messages (history_sync, import) MUST pass
    /// `vanish_duration_sec = 0` + `vanish_from_user = false`.
    pub fn upsert_thread(&mut self, t: &StoredThread) -> Result<()> {
        self.upsert_thread_inner(t, false, false)
    }

    /// `upsert_thread` with an explicit-disable flag. Pass `true` only when
    /// the caller knows the user's vanish intent (RAM `Thread.vanish` snapshot
    /// from `persist_threads`, or the SetThreadVanish worker lane).
    pub fn upsert_thread_with_vanish_intent(
        &mut self,
        t: &StoredThread,
        vanish_from_user: bool,
    ) -> Result<()> {
        self.upsert_thread_inner(t, vanish_from_user, false)
    }

    fn upsert_thread_inner(
        &mut self,
        t: &StoredThread,
        vanish_from_user: bool,
        contact_name: bool,
    ) -> Result<()> {
        // History-only upsert: keep stored vanish columns (CASE mirrors the
        // read-point CASE). User-intent upsert: overwrite (incl. explicit 0/0 disable).
        let (vanish_dur, vanish_start) = if vanish_from_user {
            (t.vanish_duration_sec, t.vanish_started_at_sec)
        } else {
            // Sentinel: negative keeps the CASE on the stored value.
            (-1, -1)
        };
        self.conn.execute(
            "INSERT INTO threads (thread_id, name, is_group, last_ts, vanish_duration_sec, vanish_started_at_sec, last_read_msg_id, contact_name)
             VALUES (?1, ?2, ?3, ?4, CASE WHEN ?5 < 0 THEN 0 ELSE ?5 END, CASE WHEN ?6 < 0 THEN 0 ELSE ?6 END, ?7, ?8)
             ON CONFLICT(thread_id) DO UPDATE SET
                 name = CASE
                     WHEN excluded.contact_name != 0
                          AND excluded.name IS NOT NULL AND TRIM(excluded.name) != ''
                     THEN excluded.name
                     WHEN threads.contact_name != 0
                          AND threads.name IS NOT NULL AND TRIM(threads.name) != ''
                     THEN threads.name
                     WHEN excluded.name IS NOT NULL AND TRIM(excluded.name) != ''
                          AND TRIM(excluded.name) != excluded.thread_id
                          AND TRIM(excluded.name) != ('Người dùng ' || excluded.thread_id)
                          AND TRIM(excluded.name) != ('Nhóm ' || excluded.thread_id)
                          AND TRIM(excluded.name) != ('Nhóm ' || LTRIM(excluded.thread_id, 'gG_'))
                          AND NOT (excluded.name LIKE 'Người dùng %' AND TRIM(SUBSTR(excluded.name, length('Người dùng ') + 1)) GLOB '[0-9]*')
                          AND NOT (excluded.name LIKE 'Nhóm %' AND TRIM(SUBSTR(excluded.name, length('Nhóm ') + 1)) GLOB '[0-9]*')
                          AND NOT (excluded.name LIKE 'Hội thoại %' AND TRIM(SUBSTR(excluded.name, length('Hội thoại ') + 1)) GLOB '[0-9]*')
                          AND (
                              threads.name IS NULL OR TRIM(threads.name) = ''
                              OR TRIM(threads.name) = threads.thread_id
                              OR TRIM(threads.name) = ('Người dùng ' || threads.thread_id)
                              OR TRIM(threads.name) = ('Nhóm ' || threads.thread_id)
                              OR TRIM(threads.name) = ('Nhóm ' || LTRIM(threads.thread_id, 'gG_'))
                              OR (threads.name LIKE 'Người dùng %' AND TRIM(SUBSTR(threads.name, length('Người dùng ') + 1)) GLOB '[0-9]*')
                              OR (threads.name LIKE 'Nhóm %' AND TRIM(SUBSTR(threads.name, length('Nhóm ') + 1)) GLOB '[0-9]*')
                              OR (threads.name LIKE 'Hội thoại %' AND TRIM(SUBSTR(threads.name, length('Hội thoại ') + 1)) GLOB '[0-9]*')
                          )
                     THEN excluded.name
                     ELSE COALESCE(NULLIF(threads.name, ''), excluded.name)
                 END,
                 contact_name = CASE
                     WHEN excluded.contact_name != 0
                          AND excluded.name IS NOT NULL AND TRIM(excluded.name) != ''
                     THEN 1
                     ELSE threads.contact_name
                 END,
                 is_group = excluded.is_group,
                 last_ts = MAX(COALESCE(last_ts, 0), excluded.last_ts),
                 vanish_duration_sec = CASE
                     WHEN ?5 < 0 THEN threads.vanish_duration_sec
                     ELSE excluded.vanish_duration_sec
                 END,
                 vanish_started_at_sec = CASE
                     WHEN ?6 < 0 THEN threads.vanish_started_at_sec
                     ELSE excluded.vanish_started_at_sec
                 END,
                 last_read_msg_id = CASE
                     WHEN excluded.last_read_msg_id IS NOT NULL AND excluded.last_read_msg_id != ''
                     THEN excluded.last_read_msg_id
                     ELSE threads.last_read_msg_id
                 END",
            params![
                t.thread_id,
                t.name,
                if t.is_group { 1 } else { 0 },
                t.last_ts,
                vanish_dur,
                vanish_start,
                t.last_read_msg_id,
                if contact_name { 1i64 } else { 0i64 },
            ],
        )?;
        if vanish_from_user {
            self.upsert_thread_vanish(&t.thread_id, t.vanish_duration_sec, t.vanish_started_at_sec)?;
        }
        Ok(())
    }

    /// Lưu read-point (id tin cuối đã đọc) của 1 thread (#119). Upsert an toàn
    /// kể cả khi thread chưa có row.
    pub fn set_thread_read(&mut self, thread_id: &str, last_msg_id: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO threads (thread_id, last_read_msg_id)
             VALUES (?1, ?2)
             ON CONFLICT(thread_id) DO UPDATE SET last_read_msg_id = excluded.last_read_msg_id",
            params![thread_id, last_msg_id],
        )?;
        Ok(())
    }

    /// Lưu cấu hình vanish 1 thread vào bảng phụ `thread_vanish` (persist + load restart).
    pub fn upsert_thread_vanish(
        &mut self,
        thread_id: &str,
        duration_sec: i64,
        started_at_sec: i64,
    ) -> Result<()> {
        if thread_id.is_empty() {
            return Ok(());
        }
        if duration_sec > 0 {
            self.conn.execute(
                "INSERT INTO thread_vanish (thread_id, duration_sec, started_at_sec)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(thread_id) DO UPDATE SET duration_sec = excluded.duration_sec,
                     started_at_sec = excluded.started_at_sec",
                params![thread_id, duration_sec, started_at_sec],
            )?;
        } else {
            let _ = self.conn.execute(
                "DELETE FROM thread_vanish WHERE thread_id = ?1",
                params![thread_id],
            );
        }
        Ok(())
    }

    /// Đọc cấu hình vanish 1 thread. `None` = tắt.
    pub fn load_thread_vanish(&self, thread_id: &str) -> Option<(i64, i64)> {
        self.conn
            .query_row(
                "SELECT duration_sec, started_at_sec FROM thread_vanish WHERE thread_id = ?1",
                params![thread_id],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )
            .ok()
            .filter(|(d, _)| *d > 0)
    }
    /// Id of the oldest stored server message in a thread, where a history sync resumes from.
    /// Local ids (`out_*`, `{thread}_{ts}`) and `"0"` are skipped: the server rejects them as cursors.
    pub fn oldest_msg_id(&self, thread_id: &str) -> Option<String> {
        self.conn
            .query_row(
                "SELECT msg_id FROM messages
                 WHERE thread_id = ?1 AND msg_id <> '' AND msg_id <> '0' AND msg_id NOT GLOB '*[^0-9]*'
                 ORDER BY ts ASC LIMIT 1",
                params![thread_id],
                |row| row.get::<_, String>(0),
            )
            .ok()
            .filter(|id| crate::history_sync::is_server_msg_id(id))
    }

    /// Retrieve a single persisted message by `msg_id`.
    ///
    /// # Errors
    /// Returns an error if the SQLite query fails.
    pub fn get_message_by_id(&self, msg_id: &str) -> Result<Option<StoredMessage>> {
        let trimmed = msg_id.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let mut stmt = self.conn.prepare(
            "SELECT msg_id, thread_id, sender_id, sender_name, text, msg_type, ts, is_outgoing, raw_json
             FROM messages
             WHERE msg_id = ?1
             LIMIT 1",
        )?;
        let mut rows = stmt.query_map(params![trimmed], map_stored_message_row)?;
        match rows.next() {
            Some(Ok(msg)) => Ok(Some(msg)),
            Some(Err(e)) => Err(e.into()),
            None => Ok(None),
        }
    }

    fn group_thread_key_candidates(raw: &str) -> Vec<String> {
        let norm = normalize_store_thread_digits(raw);
        let mut candidates = Vec::with_capacity(5);
        for c in [
            raw.to_string(),
            format!("group_{norm}"),
            norm.to_string(),
            format!("g{norm}"),
            format!("G{norm}"),
        ] {
            if !candidates.contains(&c) {
                candidates.push(c);
            }
        }
        candidates
    }

    /// Look up whether a stored thread is a group, checking `group_`/`g`/`G`/bare numeric aliases.
    ///
    /// # Errors
    /// Returns an error if the SQLite query fails.
    pub fn get_thread_is_group(&self, thread_id: &str) -> Result<Option<bool>> {
        let raw = thread_id.trim();
        if raw.is_empty() {
            return Ok(None);
        }
        let norm = normalize_store_thread_digits(raw);
        let explicit_group = norm != raw;
        let mut stmt = self
            .conn
            .prepare("SELECT is_group FROM threads WHERE thread_id = ?1 LIMIT 1")?;
        for cand in Self::group_thread_key_candidates(raw) {
            let mut rows = stmt.query_map(params![cand], |r| r.get::<_, Option<i64>>(0))?;
            if let Some(res) = rows.next() {
                if let Some(flag) = res? {
                    let is_grp = flag != 0;
                    if explicit_group && cand != raw && !is_grp {
                        continue;
                    }
                    return Ok(Some(is_grp));
                }
            }
        }
        Ok(None)
    }

    /// Infer an unambiguous conversation type for `raw_tid` from stored SQLite metadata.
    ///
    /// # Errors
    /// Returns an error if any SQLite query fails.
    pub fn infer_unambiguous_thread_type(&self, raw_tid: &str) -> Result<InferredThreadType> {
        let raw = raw_tid.trim();
        if raw.is_empty() {
            return Ok(InferredThreadType::Unknown);
        }
        let norm = normalize_store_thread_digits(raw);
        let explicit_group_input = norm != raw;
        let mut thread_stmt = self
            .conn
            .prepare("SELECT is_group FROM threads WHERE thread_id = ?1 LIMIT 1")?;
        let mut msg_stmt = self
            .conn
            .prepare("SELECT 1 FROM messages WHERE thread_id = ?1 LIMIT 1")?;
        let mut seen_direct = false;
        let mut seen_group = false;
        let mut seen_bare_msgs = false;
        for cand in Self::group_thread_key_candidates(raw) {
            let cand_explicit_group = normalize_store_thread_digits(&cand) != cand;
            let mut rows = thread_stmt.query_map(params![&cand], |r| r.get::<_, Option<i64>>(0))?;
            if let Some(res) = rows.next() {
                match res? {
                    Some(flag) => {
                        if flag != 0 {
                            seen_group = true;
                        } else if !(explicit_group_input && cand != raw) {
                            seen_direct = true;
                        }
                        continue;
                    }
                    None if cand_explicit_group => {
                        seen_group = true;
                        continue;
                    }
                    None => {}
                }
            }
            let has_msgs = msg_stmt
                .query_map(params![&cand], |r| r.get::<_, i64>(0))?
                .next()
                .transpose()?
                .is_some();
            if has_msgs {
                if cand_explicit_group {
                    seen_group = true;
                } else if !explicit_group_input {
                    seen_bare_msgs = true;
                }
            }
        }
        Ok(match (seen_direct, seen_group, seen_bare_msgs) {
            (true, true, _) | (false, true, true) => InferredThreadType::Ambiguous,
            (true, false, _) => InferredThreadType::Direct,
            (false, true, false) => InferredThreadType::Group,
            (false, false, _) => InferredThreadType::Unknown,
        })
    }

    /// Resolve a caller-supplied thread identifier (`raw_tid`) against stored `threads` and
    /// `messages`, distinguishing a conflicting conversation type from missing local history.
    ///
    /// # Errors
    /// Returns an error if any SQLite query fails.
    pub fn resolve_thread_id_typed(
        &self,
        raw_tid: &str,
        expected_is_group: Option<bool>,
    ) -> Result<ThreadKeyResolution> {
        let raw = raw_tid.trim();
        if raw.is_empty() {
            return Ok(ThreadKeyResolution::NotFound);
        }
        let norm = normalize_store_thread_digits(raw);
        let candidates = match expected_is_group {
            Some(false) => {
                let mut list = vec![raw.to_string()];
                if norm != raw
                    && !raw.starts_with("group_")
                    && !(raw.starts_with('g') || raw.starts_with('G'))
                {
                    list.push(norm.to_string());
                }
                list
            }
            Some(true) | None => Self::group_thread_key_candidates(raw),
        };

        let mut conflicting_keys: Vec<String> = Vec::new();
        let mut first_conflict: Option<(String, bool)> = None;
        let mut thread_stmt = self
            .conn
            .prepare("SELECT thread_id, is_group FROM threads WHERE thread_id = ?1 LIMIT 1")?;
        for cand in &candidates {
            let mut rows = thread_stmt.query_map(params![cand], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?))
            })?;
            if let Some(res) = rows.next() {
                let (tid, is_group_opt) = res?;
                if let Some(flag) = is_group_opt {
                    let row_is_group = flag != 0;
                    if expected_is_group.is_none_or(|exp| exp == row_is_group) {
                        return Ok(ThreadKeyResolution::Matched(tid));
                    }
                    if first_conflict.is_none() {
                        first_conflict = Some((tid.clone(), row_is_group));
                    }
                    if !conflicting_keys.contains(cand) {
                        conflicting_keys.push(cand.clone());
                    }
                    if !conflicting_keys.contains(&tid) {
                        conflicting_keys.push(tid);
                    }
                }
            }
        }

        let mut msg_stmt = self
            .conn
            .prepare("SELECT thread_id FROM messages WHERE thread_id = ?1 LIMIT 1")?;
        for cand in &candidates {
            if conflicting_keys.iter().any(|k| k == cand) {
                continue;
            }
            let mut rows = msg_stmt.query_map(params![cand], |r| r.get::<_, String>(0))?;
            if let Some(res) = rows.next() {
                return Ok(ThreadKeyResolution::Matched(res?));
            }
        }

        if let Some((existing_key, existing_is_group)) = first_conflict {
            Ok(ThreadKeyResolution::TypeMismatch {
                existing_key,
                existing_is_group,
            })
        } else {
            Ok(ThreadKeyResolution::NotFound)
        }
    }

    /// Resolve a caller-supplied thread identifier (`raw_tid`) to the canonical `thread_id` key
    /// stored in SQLite, returning `None` when absent or when stored metadata conflicts.
    ///
    /// # Errors
    /// Returns an error if the SQLite query fails.
    pub fn resolve_thread_id_by_key(
        &self,
        raw_tid: &str,
        expected_is_group: Option<bool>,
    ) -> Result<Option<String>> {
        match self.resolve_thread_id_typed(raw_tid, expected_is_group)? {
            ThreadKeyResolution::Matched(key) => Ok(Some(key)),
            ThreadKeyResolution::TypeMismatch { .. } | ThreadKeyResolution::NotFound => Ok(None),
        }
    }

    /// Resolve the canonical local SQLite storage key for persisting a thread of known type.
    /// Groups default to `group_<digits>` when no existing group row matches so they never
    /// collide with a direct conversation sharing the same numeric ID.
    ///
    /// # Errors
    /// Returns an error if the SQLite lookup fails.
    pub fn canonical_storage_thread_id(&self, raw_tid: &str, is_group: bool) -> Result<String> {
        let raw = raw_tid.trim();
        let proposed = if is_group {
            format!("group_{}", normalize_store_thread_digits(raw))
        } else {
            raw.to_string()
        };
        match self.resolve_thread_id_typed(raw, Some(is_group))? {
            ThreadKeyResolution::Matched(existing) => Ok(existing),
            ThreadKeyResolution::TypeMismatch {
                existing_key,
                existing_is_group,
            } => {
                if existing_key == proposed {
                    anyhow::bail!(
                        "Xung đột loại hội thoại trong SQLite cho khóa '{}': đang thuộc {} (yêu cầu {})",
                        existing_key,
                        if existing_is_group { "nhóm" } else { "cá nhân" },
                        if is_group { "nhóm" } else { "cá nhân" }
                    );
                }
                Ok(proposed)
            }
            ThreadKeyResolution::NotFound => Ok(proposed),
        }
    }

    fn build_global_history_batch_sql(
        where_clause: &str,
        base_params: &[rusqlite::types::Value],
        cursor: Option<(i64, i64)>,
        batch_limit: i64,
    ) -> (String, Vec<rusqlite::types::Value>) {
        let mut batch_sql = format!(
            "SELECT rowid, msg_id, thread_id, sender_id, sender_name, text, msg_type, ts, is_outgoing, raw_json
             FROM messages
             WHERE 1 = 1{where_clause}"
        );
        let mut sql_params = base_params.to_vec();
        if let Some((cur_ts, cur_rowid)) = cursor {
            sql_params.push(rusqlite::types::Value::Integer(cur_ts));
            let p_ts = sql_params.len();
            sql_params.push(rusqlite::types::Value::Integer(cur_rowid));
            let p_rid = sql_params.len();
            batch_sql.push_str(&format!(" AND (ts, rowid) < (?{p_ts}, ?{p_rid})"));
        }
        sql_params.push(rusqlite::types::Value::Integer(batch_limit));
        batch_sql.push_str(&format!(
            " ORDER BY ts DESC, rowid DESC LIMIT ?{}",
            sql_params.len()
        ));
        (batch_sql, sql_params)
    }

    fn build_search_messages_batch_query(
        filter: &SearchFilter,
        cursor: Option<(i64, i64)>,
        batch_limit: i64,
    ) -> (String, Vec<rusqlite::types::Value>) {
        let mut where_clause = String::new();
        let mut base_params: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(tid) = filter
            .thread_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            base_params.push(rusqlite::types::Value::Text(tid.to_string()));
            where_clause.push_str(&format!(" AND thread_id = ?{}", base_params.len()));
        }
        if let Some(from_ts) = filter.from_ts {
            base_params.push(rusqlite::types::Value::Integer(from_ts));
            where_clause.push_str(&format!(" AND ts >= ?{}", base_params.len()));
        }
        if let Some(to_ts) = filter.to_ts {
            base_params.push(rusqlite::types::Value::Integer(to_ts));
            where_clause.push_str(&format!(" AND ts <= ?{}", base_params.len()));
        }
        if let Some(out_flag) = filter.is_outgoing {
            base_params.push(rusqlite::types::Value::Integer(if out_flag {
                1
            } else {
                0
            }));
            where_clause.push_str(&format!(" AND is_outgoing = ?{}", base_params.len()));
        }
        Self::build_global_history_batch_sql(&where_clause, &base_params, cursor, batch_limit)
    }

    fn build_list_attachments_batch_query(
        thread_id: Option<&str>,
        cursor: Option<(i64, i64)>,
        batch_limit: i64,
    ) -> (String, Vec<rusqlite::types::Value>) {
        let mut where_clause = String::new();
        let mut base_params: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(tid) = thread_id.map(str::trim).filter(|s| !s.is_empty()) {
            base_params.push(rusqlite::types::Value::Text(tid.to_string()));
            where_clause.push_str(&format!(" AND thread_id = ?{}", base_params.len()));
        }
        Self::build_global_history_batch_sql(&where_clause, &base_params, cursor, batch_limit)
    }

    fn explain_batch_query(
        &self,
        sql: &str,
        params: &[rusqlite::types::Value],
    ) -> Result<Vec<String>> {
        let explain_sql = format!("EXPLAIN QUERY PLAN {sql}");
        let mut stmt = self.conn.prepare(&explain_sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(params.iter()), |r| {
            r.get::<_, String>(3)
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Return the SQLite `EXPLAIN QUERY PLAN` lines for the production global message search query.
    ///
    /// # Errors
    /// Returns an error if preparing or running `EXPLAIN QUERY PLAN` fails.
    pub fn explain_search_messages_plan(
        &self,
        filter: &SearchFilter,
        cursor: Option<(i64, i64)>,
    ) -> Result<Vec<String>> {
        let (sql, params) = Self::build_search_messages_batch_query(filter, cursor, 1000);
        self.explain_batch_query(&sql, &params)
    }

    /// Return the SQLite `EXPLAIN QUERY PLAN` lines for the production attachment pagination query.
    ///
    /// # Errors
    /// Returns an error if preparing or running `EXPLAIN QUERY PLAN` fails.
    pub fn explain_list_attachments_plan(
        &self,
        thread_id: Option<&str>,
        cursor: Option<(i64, i64)>,
    ) -> Result<Vec<String>> {
        let (sql, params) = Self::build_list_attachments_batch_query(thread_id, cursor, 1000);
        self.explain_batch_query(&sql, &params)
    }

    /// Return the SQLite `EXPLAIN QUERY PLAN` lines for global history pagination queries.
    ///
    /// # Errors
    /// Returns an error if preparing or running `EXPLAIN QUERY PLAN` fails.
    pub fn explain_global_history_plan(&self, with_cursor: bool) -> Result<Vec<String>> {
        self.explain_search_messages_plan(
            &SearchFilter::default(),
            with_cursor.then_some((1000, 50)),
        )
    }

    /// Retrieve up to `limit` messages for a thread within an optional `(after_ts, before_ts)` window,
    /// returned in ascending chronological order.
    ///
    /// # Errors
    /// Returns an error if the SQLite query fails.
    pub fn messages_for_window(
        &self,
        thread_id: &str,
        before_ts: Option<i64>,
        after_ts: Option<i64>,
        limit: usize,
    ) -> Result<Vec<StoredMessage>> {
        self.messages_for_window_with_cap(thread_id, before_ts, after_ts, limit, 500)
    }

    /// Retrieve up to `limit` (bounded to `5000`) newest messages for a thread for export endpoints,
    /// normalizing mixed second/millisecond timestamps before applying the cap.
    ///
    /// # Errors
    /// Returns an error if the SQLite query fails.
    pub fn messages_for_export(&self, thread_id: &str, limit: usize) -> Result<Vec<StoredMessage>> {
        self.messages_for_normalized(thread_id, limit.clamp(1, 5000))
    }

    fn messages_for_window_with_cap(
        &self,
        thread_id: &str,
        before_ts: Option<i64>,
        after_ts: Option<i64>,
        limit: usize,
        max_limit: usize,
    ) -> Result<Vec<StoredMessage>> {
        let clamped_limit = limit.clamp(1, max_limit.max(1)) as i64;
        let mut sql = String::from(
            "SELECT msg_id, thread_id, sender_id, sender_name, text, msg_type, ts, is_outgoing, raw_json
             FROM (
                 SELECT msg_id, thread_id, sender_id, sender_name, text, msg_type, ts, is_outgoing, raw_json
                 FROM messages
                 WHERE thread_id = ?1",
        );
        let mut sql_params: Vec<rusqlite::types::Value> =
            vec![rusqlite::types::Value::Text(thread_id.to_string())];
        if let Some(before) = before_ts {
            sql_params.push(rusqlite::types::Value::Integer(before));
            sql.push_str(&format!(" AND ts < ?{}", sql_params.len()));
        }
        if let Some(after) = after_ts {
            sql_params.push(rusqlite::types::Value::Integer(after));
            sql.push_str(&format!(" AND ts > ?{}", sql_params.len()));
        }
        sql_params.push(rusqlite::types::Value::Integer(clamped_limit));
        sql.push_str(&format!(
            " ORDER BY ts DESC LIMIT ?{}) ORDER BY ts ASC",
            sql_params.len()
        ));

        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(
            rusqlite::params_from_iter(sql_params.iter()),
            map_stored_message_row,
        )?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Search messages using Vietnamese diacritic-insensitive matching, structured filters,
    /// attachment metadata inspection, pagination, and optional surrounding thread context.
    ///
    /// # Errors
    /// Returns an error if any SQLite query fails.
    pub fn search_messages_filtered(&self, filter: &SearchFilter) -> Result<Vec<SearchHit>> {
        self.search_messages_filtered_scoped(filter, |_| true)
    }

    fn load_thread_is_group_map(&self) -> Result<std::collections::HashMap<String, bool>> {
        let mut map = std::collections::HashMap::new();
        let mut stmt = self
            .conn
            .prepare("SELECT thread_id, is_group FROM threads")?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?))
        })?;
        for r in rows {
            if let Ok((tid, Some(flag))) = r {
                map.insert(tid, flag != 0);
            }
        }
        Ok(map)
    }

    /// Search messages while applying `allow_thread` before `offset` and `limit` pagination
    /// across deterministic keyset batches.
    ///
    /// # Errors
    /// Returns an error if any SQLite query fails.
    pub fn search_messages_filtered_scoped<F>(
        &self,
        filter: &SearchFilter,
        mut allow_thread: F,
    ) -> Result<Vec<SearchHit>>
    where
        F: FnMut(&str) -> bool,
    {
        self.search_messages_filtered_scoped_typed(filter, None, |tid, _| allow_thread(tid))
    }

    /// Search messages while applying type-aware `(thread_id, is_group)` scoping before
    /// `offset` and `limit` pagination across deterministic keyset batches.
    ///
    /// # Errors
    /// Returns an error if any SQLite query fails.
    pub fn search_messages_filtered_scoped_typed<F>(
        &self,
        filter: &SearchFilter,
        expected_is_group: Option<bool>,
        mut allow_thread: F,
    ) -> Result<Vec<SearchHit>>
    where
        F: FnMut(&str, bool) -> bool,
    {
        const SCAN_BATCH: i64 = 1000;

        let resolved_filter;
        let effective_filter = if let (Some(raw_tid), Some(exp_group)) = (
            filter
                .thread_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
            expected_is_group,
        ) {
            match self.resolve_thread_id_typed(raw_tid, Some(exp_group))? {
                ThreadKeyResolution::Matched(exact_key) => {
                    resolved_filter = SearchFilter {
                        thread_id: Some(exact_key),
                        ..filter.clone()
                    };
                    &resolved_filter
                }
                ThreadKeyResolution::TypeMismatch { .. } | ThreadKeyResolution::NotFound => {
                    return Ok(Vec::new());
                }
            }
        } else {
            filter
        };

        let thread_types = self.load_thread_is_group_map()?;
        let query_norm = normalize_search_text(
            &effective_filter.query,
            effective_filter.diacritic_insensitive,
        );
        let sender_norm = effective_filter
            .sender
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| normalize_search_text(s, effective_filter.diacritic_insensitive));
        let kind_filter = effective_filter
            .msg_type
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(normalize_msg_kind_token);

        let limit = effective_filter.limit.clamp(1, 200);
        let offset = effective_filter.offset;
        let ctx_before = effective_filter.context_before.min(10);
        let ctx_after = effective_filter.context_after.min(10);

        let mut matched: Vec<(StoredMessage, Option<AttachmentInfo>)> = Vec::new();
        let mut skipped = 0usize;
        let mut cursor: Option<(i64, i64)> = None;

        loop {
            let (batch_sql, sql_params) =
                Self::build_search_messages_batch_query(effective_filter, cursor, SCAN_BATCH);

            let mut stmt = self.conn.prepare(&batch_sql)?;
            let rows = stmt.query_map(
                rusqlite::params_from_iter(sql_params.iter()),
                map_stored_message_with_rowid,
            )?;
            let mut batch_rows = Vec::new();
            for r in rows {
                batch_rows.push(r?);
            }
            let batch_len = batch_rows.len();
            if batch_len == 0 {
                break;
            }
            cursor = batch_rows.last().map(|(rid, msg)| (msg.ts, *rid));

            for (_, msg) in batch_rows {
                let msg_is_group = thread_types
                    .get(&msg.thread_id)
                    .copied()
                    .unwrap_or_else(|| {
                        normalize_store_thread_digits(&msg.thread_id) != msg.thread_id
                    });
                if !allow_thread(&msg.thread_id, msg_is_group) {
                    continue;
                }
                if let Some(expected_kind) = kind_filter {
                    if message_logical_kind(&msg) != expected_kind {
                        continue;
                    }
                }
                if let Some(ref s_q) = sender_norm {
                    let s_name_n = normalize_search_text(
                        &msg.sender_name,
                        effective_filter.diacritic_insensitive,
                    );
                    let s_id_n = normalize_search_text(
                        &msg.sender_id,
                        effective_filter.diacritic_insensitive,
                    );
                    if !s_name_n.contains(s_q) && !s_id_n.contains(s_q) {
                        continue;
                    }
                }
                let att = extract_attachment_info(&msg);
                if !query_norm.is_empty() {
                    let text_n =
                        normalize_search_text(&msg.text, effective_filter.diacritic_insensitive);
                    let sender_n = normalize_search_text(
                        &msg.sender_name,
                        effective_filter.diacritic_insensitive,
                    );
                    let att_hit = att.as_ref().is_some_and(|a| {
                        let fn_n = normalize_search_text(
                            &a.file_name,
                            effective_filter.diacritic_insensitive,
                        );
                        let cap_n = a
                            .caption
                            .as_deref()
                            .map(|c| {
                                normalize_search_text(c, effective_filter.diacritic_insensitive)
                            })
                            .unwrap_or_default();
                        let url_low = a.url.to_ascii_lowercase();
                        fn_n.contains(&query_norm)
                            || cap_n.contains(&query_norm)
                            || url_low.contains(&effective_filter.query.trim().to_ascii_lowercase())
                    });
                    if !text_n.contains(&query_norm) && !sender_n.contains(&query_norm) && !att_hit
                    {
                        continue;
                    }
                }
                if skipped < offset {
                    skipped += 1;
                    continue;
                }
                matched.push((msg, att));
                if matched.len() >= limit {
                    break;
                }
            }

            if matched.len() >= limit || batch_len < SCAN_BATCH as usize {
                break;
            }
        }

        let mut hits = Vec::with_capacity(matched.len());
        for (msg, att) in matched {
            let before = if ctx_before > 0 {
                self.messages_for_window(&msg.thread_id, Some(msg.ts), None, ctx_before)?
            } else {
                Vec::new()
            };
            let after = if ctx_after > 0 {
                let mut stmt_after = self.conn.prepare(
                    "SELECT msg_id, thread_id, sender_id, sender_name, text, msg_type, ts, is_outgoing, raw_json
                     FROM messages
                     WHERE thread_id = ?1 AND ts > ?2
                     ORDER BY ts ASC
                     LIMIT ?3",
                )?;
                let after_rows = stmt_after.query_map(
                    params![msg.thread_id, msg.ts, ctx_after as i64],
                    map_stored_message_row,
                )?;
                let mut vec_after = Vec::new();
                for r in after_rows {
                    vec_after.push(r?);
                }
                vec_after
            } else {
                Vec::new()
            };
            hits.push(SearchHit {
                message: msg,
                attachment: att,
                context_before: before,
                context_after: after,
            });
        }

        Ok(hits)
    }

    /// List attachments (images, files, videos, voice notes, links) from persisted history.
    ///
    /// # Errors
    /// Returns an error if the SQLite query fails.
    pub fn list_attachments(
        &self,
        thread_id: Option<&str>,
        kind: Option<&str>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<AttachmentRecord>> {
        self.list_attachments_scoped(thread_id, kind, limit, offset, |_| true)
    }

    /// List attachments across bounded keyset batches while enforcing `allow_thread` before
    /// `offset` and `limit` pagination.
    ///
    /// # Errors
    /// Returns an error if the SQLite query fails.
    pub fn list_attachments_scoped<F>(
        &self,
        thread_id: Option<&str>,
        kind: Option<&str>,
        limit: usize,
        offset: usize,
        mut allow_thread: F,
    ) -> Result<Vec<AttachmentRecord>>
    where
        F: FnMut(&str) -> bool,
    {
        self.list_attachments_scoped_typed(thread_id, None, kind, limit, offset, |tid, _| {
            allow_thread(tid)
        })
    }

    /// List attachments across bounded keyset batches while enforcing type-aware
    /// `(thread_id, is_group)` scoping before `offset` and `limit` pagination.
    ///
    /// # Errors
    /// Returns an error if the SQLite query fails.
    pub fn list_attachments_scoped_typed<F>(
        &self,
        thread_id: Option<&str>,
        expected_is_group: Option<bool>,
        kind: Option<&str>,
        limit: usize,
        offset: usize,
        mut allow_thread: F,
    ) -> Result<Vec<AttachmentRecord>>
    where
        F: FnMut(&str, bool) -> bool,
    {
        const SCAN_BATCH: i64 = 1000;

        let resolved_tid = if let (Some(raw_tid), Some(exp_group)) = (
            thread_id.map(str::trim).filter(|s| !s.is_empty()),
            expected_is_group,
        ) {
            match self.resolve_thread_id_typed(raw_tid, Some(exp_group))? {
                ThreadKeyResolution::Matched(exact_key) => Some(exact_key),
                ThreadKeyResolution::TypeMismatch { .. } | ThreadKeyResolution::NotFound => {
                    return Ok(Vec::new());
                }
            }
        } else {
            thread_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };

        let thread_types = self.load_thread_is_group_map()?;
        let kind_filter = kind
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
            .map(normalize_msg_kind_token);
        let clamped_limit = limit.clamp(1, 200);

        let mut out = Vec::new();
        let mut skipped = 0usize;
        let mut cursor: Option<(i64, i64)> = None;

        loop {
            let (batch_sql, sql_params) = Self::build_list_attachments_batch_query(
                resolved_tid.as_deref(),
                cursor,
                SCAN_BATCH,
            );

            let mut stmt = self.conn.prepare(&batch_sql)?;
            let rows = stmt.query_map(
                rusqlite::params_from_iter(sql_params.iter()),
                map_stored_message_with_rowid,
            )?;
            let mut batch_rows = Vec::new();
            for r in rows {
                batch_rows.push(r?);
            }
            let batch_len = batch_rows.len();
            if batch_len == 0 {
                break;
            }
            cursor = batch_rows.last().map(|(rid, msg)| (msg.ts, *rid));

            for (_, msg) in batch_rows {
                let msg_is_group = thread_types
                    .get(&msg.thread_id)
                    .copied()
                    .unwrap_or_else(|| {
                        normalize_store_thread_digits(&msg.thread_id) != msg.thread_id
                    });
                if !allow_thread(&msg.thread_id, msg_is_group) {
                    continue;
                }
                let Some(att) = extract_attachment_info(&msg) else {
                    continue;
                };
                if let Some(expected_kind) = kind_filter {
                    if att.kind != expected_kind {
                        continue;
                    }
                }
                if skipped < offset {
                    skipped += 1;
                    continue;
                }
                out.push(AttachmentRecord {
                    msg_id: msg.msg_id,
                    thread_id: msg.thread_id,
                    sender_id: msg.sender_id,
                    sender_name: msg.sender_name,
                    ts: msg.ts,
                    is_outgoing: msg.is_outgoing,
                    text: msg.text,
                    attachment: att,
                });
                if out.len() >= clamped_limit {
                    break;
                }
            }

            if out.len() >= clamped_limit || batch_len < SCAN_BATCH as usize {
                break;
            }
        }
        Ok(out)
    }

    /// Retrieve the newest `limit` messages for a thread, ordered by timestamp ascending.
    pub fn messages_for(&self, thread_id: &str, limit: usize) -> Result<Vec<StoredMessage>> {
        let mut stmt = self.conn.prepare(
            // Newest `limit` rows, returned oldest-first. `ORDER BY ts ASC LIMIT` handed back the
            // *oldest* rows, so a thread longer than the limit reopened on stale messages.
            "SELECT msg_id, thread_id, sender_id, sender_name, text, msg_type, ts, is_outgoing, raw_json
             FROM (
                 SELECT msg_id, thread_id, sender_id, sender_name, text, msg_type, ts, is_outgoing, raw_json
                 FROM messages
                 WHERE thread_id = ?1
                 ORDER BY ts DESC
                 LIMIT ?2
             ) ORDER BY ts ASC",
        )?;

        let rows = stmt.query_map(params![thread_id, limit as i64], |row| {
            let is_outgoing_num: i64 = row.get(7)?;
            Ok(StoredMessage {
                msg_id: row.get(0)?,
                thread_id: row.get(1)?,
                sender_id: row.get(2).unwrap_or_default(),
                sender_name: row.get(3).unwrap_or_default(),
                text: row.get(4).unwrap_or_default(),
                msg_type: row.get(5).unwrap_or_default(),
                ts: row.get(6)?,
                is_outgoing: is_outgoing_num != 0,
                raw_json: row.get(8).unwrap_or_default(),
            })
        })?;

        let mut list = Vec::new();
        for r in rows {
            list.push(r?);
        }
        Ok(list)
    }

    /// Retrieve the newest `limit` messages for a thread ordered chronologically after
    /// normalizing second-based epochs (`< 10_000_000_000`) to milliseconds before `LIMIT`.
    ///
    /// # Errors
    /// Returns an error if the SQLite query fails.
    pub fn messages_for_normalized(
        &self,
        thread_id: &str,
        limit: usize,
    ) -> Result<Vec<StoredMessage>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let lim = limit as i64;
        let collect_range = |sql: &str, out: &mut Vec<(i64, i64, StoredMessage)>| -> Result<()> {
            let mut stmt = self.conn.prepare(sql)?;
            let rows = stmt.query_map(params![thread_id, lim], |row| {
                let rowid: i64 = row.get(0)?;
                let ts: i64 = row.get(7)?;
                let is_outgoing_num: i64 = row.get(8)?;
                Ok((
                    crate::clock::normalize_ts_ms(ts),
                    rowid,
                    StoredMessage {
                        msg_id: row.get(1)?,
                        thread_id: row.get(2)?,
                        sender_id: row.get(3).unwrap_or_default(),
                        sender_name: row.get(4).unwrap_or_default(),
                        text: row.get(5).unwrap_or_default(),
                        msg_type: row.get(6).unwrap_or_default(),
                        ts,
                        is_outgoing: is_outgoing_num != 0,
                        raw_json: row.get(9).unwrap_or_default(),
                    },
                ))
            })?;
            for r in rows {
                out.push(r?);
            }
            Ok(())
        };

        let mut combined = Vec::new();
        collect_range(
            "SELECT rowid, msg_id, thread_id, sender_id, sender_name, text, msg_type, ts, is_outgoing, raw_json
             FROM messages
             WHERE thread_id = ?1 AND ts >= 10000000000
             ORDER BY ts DESC, rowid DESC
             LIMIT ?2",
            &mut combined,
        )?;
        collect_range(
            "SELECT rowid, msg_id, thread_id, sender_id, sender_name, text, msg_type, ts, is_outgoing, raw_json
             FROM messages
             WHERE thread_id = ?1 AND ts > 0 AND ts < 10000000000
             ORDER BY ts DESC, rowid DESC
             LIMIT ?2",
            &mut combined,
        )?;
        if combined.len() < limit {
            collect_range(
                "SELECT rowid, msg_id, thread_id, sender_id, sender_name, text, msg_type, ts, is_outgoing, raw_json
                 FROM messages
                 WHERE thread_id = ?1 AND ts <= 0
                 ORDER BY ts DESC, rowid DESC
                 LIMIT ?2",
                &mut combined,
            )?;
        }
        combined.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
        combined.truncate(limit);
        combined.reverse();
        Ok(combined.into_iter().map(|(_, _, m)| m).collect())
    }

    /// Đếm toàn bộ tin đã lưu của 1 thread (không cap) — dùng cho thống kê nhóm.
    /// Bảng `messages` thiếu (DB cũ) → `Ok(0)` thay vì lỗi.
    pub fn count_messages(&self, thread_id: &str) -> Result<usize> {
        if thread_id.is_empty() {
            return Ok(0);
        }
        let n: i64 = match self.conn.query_row(
            "SELECT COUNT(*) FROM messages WHERE thread_id = ?1",
            params![thread_id],
            |r| r.get(0),
        ) {
            Ok(n) => n,
            Err(_) => return Ok(0),
        };
        Ok(n.max(0) as usize)
    }

    /// Đọc toàn bộ lịch sử đã lưu của 1 thread (cũ → mới, không cap).
    /// Thread rất dài có thể nặng RAM — caller (stats) chỉ gọi khi cần số toàn DB.
    pub fn messages_for_all(&self, thread_id: &str) -> Result<Vec<StoredMessage>> {
        if thread_id.is_empty() {
            return Ok(Vec::new());
        }
        let mut stmt = match self.conn.prepare(
            "SELECT msg_id, thread_id, sender_id, sender_name, text, msg_type, ts, is_outgoing, raw_json
             FROM messages
             WHERE thread_id = ?1
             ORDER BY ts ASC",
        ) {
            Ok(s) => s,
            Err(_) => return Ok(Vec::new()),
        };
        let rows = stmt.query_map(params![thread_id], |row| {
            let is_outgoing_num: i64 = row.get(7)?;
            Ok(StoredMessage {
                msg_id: row.get(0)?,
                thread_id: row.get(1)?,
                sender_id: row.get(2).unwrap_or_default(),
                sender_name: row.get(3).unwrap_or_default(),
                text: row.get(4).unwrap_or_default(),
                msg_type: row.get(5).unwrap_or_default(),
                ts: row.get(6)?,
                is_outgoing: is_outgoing_num != 0,
                raw_json: row.get(8).unwrap_or_default(),
            })
        })?;
        let mut list = Vec::new();
        for r in rows {
            list.push(r?);
        }
        Ok(list)
    }

    /// Retrieve all persisted thread metadata ordered by `last_ts` descending.
    pub fn all_threads(&self) -> Result<Vec<StoredThread>> {
        Ok(self
            .all_threads_with_contact_flag()?
            .into_iter()
            .map(|(st, _)| st)
            .collect())
    }

    fn thread_select_columns(&self) -> (&'static str, &'static str, &'static str) {
        // Vanish, read-point, and contact-name columns were added in later migrations;
        // check `PRAGMA table_info(threads)` so pre-migration DBs remain readable.
        let cols: Vec<String> = self
            .conn
            .prepare("PRAGMA table_info(threads)")
            .ok()
            .and_then(|mut s| {
                s.query_map([], |r| r.get::<_, String>(1))
                    .ok()
                    .map(|rows| rows.flatten().collect::<Vec<_>>())
            })
            .unwrap_or_default();
        let has_vcols = cols.iter().any(|c| c == "vanish_duration_sec")
            && cols.iter().any(|c| c == "vanish_started_at_sec");
        let has_read_col = cols.iter().any(|c| c == "last_read_msg_id");
        let has_contact_col = cols.iter().any(|c| c == "contact_name");
        let v_select = if has_vcols {
            "vanish_duration_sec, vanish_started_at_sec"
        } else {
            "0, 0"
        };
        let r_select = if has_read_col {
            "last_read_msg_id"
        } else {
            "''"
        };
        let c_select = if has_contact_col { "contact_name" } else { "0" };
        (v_select, r_select, c_select)
    }

    fn row_to_stored_thread(row: &rusqlite::Row<'_>) -> rusqlite::Result<(StoredThread, bool)> {
        let is_group_num: i64 = row.get(2).unwrap_or(0);
        let contact_num: i64 = row.get(7).unwrap_or(0);
        Ok((
            StoredThread {
                thread_id: row.get(0)?,
                name: row.get(1).unwrap_or_default(),
                is_group: is_group_num != 0,
                last_ts: row.get(3).unwrap_or(0),
                vanish_duration_sec: row.get(4).unwrap_or(0),
                vanish_started_at_sec: row.get(5).unwrap_or(0),
                last_read_msg_id: row.get(6).unwrap_or_default(),
            },
            contact_num != 0,
        ))
    }

    fn all_threads_with_contact_flag(&self) -> Result<Vec<(StoredThread, bool)>> {
        let (v_select, r_select, c_select) = self.thread_select_columns();
        let sql = format!(
            "SELECT thread_id, name, is_group, last_ts, {v_select}, {r_select}, {c_select}
             FROM threads
             ORDER BY last_ts DESC"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map([], Self::row_to_stored_thread)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    fn thread_with_contact_flag(&self, thread_id: &str) -> Result<Option<(StoredThread, bool)>> {
        if thread_id.is_empty() || thread_id == "0" {
            return Ok(None);
        }
        let (v_select, r_select, c_select) = self.thread_select_columns();
        let sql = format!(
            "SELECT thread_id, name, is_group, last_ts, {v_select}, {r_select}, {c_select}
             FROM threads
             WHERE thread_id = ?1
             LIMIT 1"
        );
        match self
            .conn
            .query_row(&sql, params![thread_id], Self::row_to_stored_thread)
        {
            Ok(row) => Ok(Some(row)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Hydrate `threads` with persisted threads and message history from SQLite.
    /// Returns the total number of messages loaded into `threads`.
    pub fn hydrate_threads(
        &self,
        threads: &mut Vec<Thread>,
        limit_per_thread: usize,
    ) -> Result<usize> {
        self.hydrate_threads_inner(threads, limit_per_thread, false)
    }

    /// Hydrate `threads` using unit-normalized (`ms`) SQLite message selection and ordering so
    /// mixed second/millisecond timestamps never drop newer messages during account export.
    ///
    /// # Errors
    /// Returns an error if SQLite queries or transaction execution fail.
    pub fn hydrate_threads_normalized(
        &self,
        threads: &mut Vec<Thread>,
        limit_per_thread: usize,
    ) -> Result<usize> {
        self.hydrate_threads_inner(threads, limit_per_thread, true)
    }

    fn hydrate_threads_inner(
        &self,
        threads: &mut Vec<Thread>,
        limit_per_thread: usize,
        normalize_ts: bool,
    ) -> Result<usize> {
        crate::chat::deduplicate_threads(threads, None);

        let stored_threads = self.all_threads_with_contact_flag().unwrap_or_default();
        for (st, st_contact_name) in stored_threads {
            if st.thread_id.is_empty() || st.thread_id == "0" {
                continue;
            }
            if let Some(existing) = threads.iter_mut().find(|t| t.id == st.thread_id) {
                if !st.name.trim().is_empty() {
                    if st_contact_name {
                        crate::chat::adopt_thread_name(existing, st.name.clone(), true);
                    } else if !existing.presentation.contact_name
                        && !crate::chat::is_placeholder_thread_name(&st.name, &st.thread_id)
                        && (existing.name.trim().is_empty()
                            || crate::chat::is_placeholder_thread_name(&existing.name, &existing.id)
                            || crate::chat::is_generic_thread_name(&existing.name))
                    {
                        existing.name = st.name.clone();
                    }
                }
                existing.is_group = existing.is_group || st.is_group;
                if normalize_ts {
                    existing.presentation.last_message_ts =
                        crate::clock::normalize_ts_ms(existing.presentation.last_message_ts)
                            .max(crate::clock::normalize_ts_ms(st.last_ts));
                }
                apply_stored_vanish(existing, &st, self);
                // Khôi phục read-point đã lưu (#119, #565): chỉ tiến, không lùi.
                // SQLite có thể giữ 100 trong khi RAM đã 200 (đọc tiếp sau hydrate):
                // gán thẳng sẽ đếm lại tin 150 thành unread.
                merge_stored_read_point(&mut existing.unread, &st.last_read_msg_id);
            } else if !st.is_group
                && st.name.contains("Cloud của tôi")
                && threads
                    .iter()
                    .any(|t| !t.is_group && t.name.contains("Cloud của tôi"))
            {
                // Migrate stale session-scoped `send2me_id` ("Cloud của tôi") in SQLite to the active session's `id`.
                // Normal contacts/groups must NEVER be merged by display name alone (#63).
                if let Some(live_id) = threads
                    .iter()
                    .find(|t| !t.is_group && t.name.contains("Cloud của tôi"))
                    .map(|t| t.id.clone())
                {
                    let _ = self.conn.execute(
                        "UPDATE messages SET thread_id = ?1 WHERE thread_id = ?2",
                        params![live_id, st.thread_id],
                    );
                    let _ = self.conn.execute(
                        "DELETE FROM threads WHERE thread_id = ?1",
                        params![st.thread_id],
                    );
                }
            } else {
                let mut unread = crate::unread::UnreadState::default();
                if !st.last_read_msg_id.is_empty() {
                    unread.last_seen_id = Some(st.last_read_msg_id.clone());
                }
                let is_placeholder =
                    crate::chat::is_placeholder_thread_name(&st.name, &st.thread_id);
                let last_message_ts = if normalize_ts {
                    crate::clock::normalize_ts_ms(st.last_ts)
                } else {
                    0
                };
                threads.push(Thread {
                    presentation: crate::chat::SidebarPresentation {
                        contact_name: st_contact_name,
                        last_message_ts,
                        ..Default::default()
                    },
                    unread,
                    id: st.thread_id.clone(),
                    name: if st.name.trim().is_empty() || (!st_contact_name && is_placeholder) {
                        if st.is_group {
                            format!("Nhóm {}", st.thread_id)
                        } else {
                            format!("Người dùng {}", st.thread_id)
                        }
                    } else {
                        st.name.clone()
                    },
                    preview: String::new(),
                    time: String::new(),
                    avatar: None,
                    is_group: st.is_group,
                    messages: Vec::new(),
                    vanish: vanish_from_stored(&st, self),
                });
            }
        }

        // Primary-key lookups for the messages actually in memory. This used to load every
        // (msg_id, thread_id) row in the database into a HashMap on each call. One transaction
        // around them: in autocommit every SELECT takes and drops the file lock, ~50 µs on
        // Windows, which made 62k lookups cost 3 s.
        let tx = self
            .conn
            .is_autocommit()
            .then(|| self.conn.unchecked_transaction())
            .transpose()?;
        let mut owner_of = self
            .conn
            .prepare("SELECT thread_id FROM messages WHERE msg_id = ?1")?;

        let mut loaded_count = 0;
        for t in threads.iter_mut() {
            let (_, added) =
                self.hydrate_thread_messages_inner(t, limit_per_thread, &mut owner_of, normalize_ts)?;
            loaded_count += added;
        }
        drop(owner_of);
        if let Some(tx) = tx {
            tx.commit()?;
        }
        crate::chat::deduplicate_threads(threads, None);
        Ok(loaded_count)
    }

    /// Hydrate a single thread from SQLite without scanning other threads in the database.
    ///
    /// Restores persisted thread metadata (name, group flag, vanish timer, read-point) and loads
    /// up to `limit` newest messages into `thread`. Returns the raw number of SQLite message rows
    /// returned by the query before in-memory deduplication, so callers can detect local exhaustion
    /// via `raw_rows < limit` even when RAM dedup merges near-duplicate entries.
    ///
    /// # Errors
    /// Returns an error if SQLite queries or the read transaction fail.
    pub fn hydrate_single_thread(&self, thread: &mut Thread, limit: usize) -> Result<usize> {
        if let Some((st, st_contact_name)) = self.thread_with_contact_flag(&thread.id)? {
            if !st.name.trim().is_empty() {
                if st_contact_name {
                    crate::chat::adopt_thread_name(thread, st.name.clone(), true);
                } else if !thread.presentation.contact_name
                    && !crate::chat::is_placeholder_thread_name(&st.name, &st.thread_id)
                    && (thread.name.trim().is_empty()
                        || crate::chat::is_placeholder_thread_name(&thread.name, &thread.id)
                        || crate::chat::is_generic_thread_name(&thread.name))
                {
                    thread.name = st.name.clone();
                }
            }
            thread.is_group = thread.is_group || st.is_group;
            apply_stored_vanish(thread, &st, self);
            merge_stored_read_point(&mut thread.unread, &st.last_read_msg_id);
        }

        let tx = self
            .conn
            .is_autocommit()
            .then(|| self.conn.unchecked_transaction())
            .transpose()?;
        let mut owner_of = self
            .conn
            .prepare("SELECT thread_id FROM messages WHERE msg_id = ?1")?;
        let (raw_rows, _) =
            self.hydrate_thread_messages_inner(thread, limit, &mut owner_of, false)?;
        drop(owner_of);
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(raw_rows)
    }

    /// Hydrate a GUI conversation by resolving its canonical SQLite storage key (`group_<id>`
    /// for groups, bare `<id>` for direct chats), querying messages and oldest cursor under that
    /// storage key, and restoring `gui_thread_id` on the returned [`Thread`].
    ///
    /// # Errors
    /// Returns an error if resolving the canonical storage key or hydrating SQLite fails.
    pub fn hydrate_gui_thread_by_key(
        &self,
        gui_thread_id: &str,
        is_group: bool,
        load_limit: usize,
    ) -> Result<(Thread, usize, Option<String>)> {
        let storage_key = self.canonical_storage_thread_id(gui_thread_id, is_group)?;
        let mut thread = Thread {
            id: storage_key.clone(),
            is_group,
            ..Default::default()
        };
        let raw_rows = self.hydrate_single_thread(&mut thread, load_limit)?;
        let oldest = self.oldest_msg_id(&storage_key);
        thread.id = gui_thread_id.to_string();
        Ok((thread, raw_rows, oldest))
    }

    fn is_hydration_duplicate(
        existing: &ChatMessage,
        cm: &ChatMessage,
        normalize_ts: bool,
    ) -> bool {
        if !existing.id.is_empty() && !cm.id.is_empty() {
            if existing.id == cm.id {
                return true;
            }
            if normalize_ts {
                let existing_local =
                    existing.id.starts_with("out_") || existing.id.starts_with("local_");
                let cm_local = cm.id.starts_with("out_") || cm.id.starts_with("local_");
                if !existing_local && !cm_local {
                    return false;
                }
            }
        }
        let (existing_ts, cm_ts) = if normalize_ts {
            (
                crate::clock::normalize_ts_ms(existing.ts),
                crate::clock::normalize_ts_ms(cm.ts),
            )
        } else {
            (existing.ts, cm.ts)
        };
        existing.text == cm.text
            && existing.is_outgoing == cm.is_outgoing
            && (existing_ts == cm_ts
                || (existing_ts != 0 && cm_ts != 0 && (existing_ts - cm_ts).abs() < 5000))
    }

    fn hydrate_thread_messages_inner(
        &self,
        t: &mut Thread,
        limit_per_thread: usize,
        owner_of: &mut rusqlite::Statement<'_>,
        normalize_ts: bool,
    ) -> Result<(usize, usize)> {
        let mut loaded_count = 0;
        let before = t.messages.len();
        let tid = t.id.clone();
        t.messages.retain(|m| {
            owner_of
                .query_row(params![m.storage_message_id()], |r| r.get::<_, String>(0))
                .map_or(true, |owner| owner == tid)
        });
        if t.messages.len() != before && t.messages.is_empty() {
            t.preview.clear();
            t.time.clear();
            let _ = self.conn.execute(
                "UPDATE threads SET last_ts = 0 WHERE thread_id = ?1",
                params![t.id],
            );
        }
        let saved_msgs = if normalize_ts {
            self.messages_for_normalized(&t.id, limit_per_thread)?
        } else {
            self.messages_for(&t.id, limit_per_thread)?
        };
        let raw_rows = saved_msgs.len();
        for sm in saved_msgs {
            let time = if sm.ts > 0 {
                crate::clock::message_time(sm.ts)
            } else {
                crate::ui::clock()
            };
            let mut backup_wire = None;
            let mut sticker_id = None;
            let mut sticker_cate_id = None;
            let mut sticker_type = None;
            let mut reply_to_id = None;
            let mut reply_to_sender = None;
            let mut reply_to_text = None;
            let mut reply_to_thumb = None;
            let mut reactions = Vec::new();
            let mut reaction_summaries = Vec::new();
            let mut is_pinned = false;
            let mut is_starred = false;
            let mut is_edited = false;
            let mut link_url = None;
            let mut link_title = None;
            let mut link_desc = None;
            let mut link_thumb = None;
            let mut photo_original_url = None;
            let mut link_src = None;
            let mut location: Option<crate::location::LocationData> = None;
            let mut oa_card: Option<crate::chat::OaRichCard> = None;
            let mut media_group: Option<crate::chat::MediaGroupLayout> = None;
            let mut media_size: Option<[u32; 2]> = None;
            if !sm.raw_json.is_empty() {
                // Expiry tombstone (`{"vanished":true}`): authoritative —
                // keep the tombstone text, restore NO metadata, and never
                // let stored links resurrect expired content (#1908).
                let is_tombstone = sm.raw_json.trim() == VANISH_TOMBSTONE_JSON
                    || serde_json::from_str::<serde_json::Value>(&sm.raw_json)
                        .ok()
                        .and_then(|v| v.get("vanished").and_then(|b| b.as_bool()))
                        .unwrap_or(false);
                if is_tombstone {
                    let cm = ChatMessage {
                        id: sm.msg_id,
                        sender: if !sm.sender_name.is_empty() {
                            sm.sender_name
                        } else {
                            sm.sender_id
                        },
                        text: sm.text,
                        time: if sm.ts > 0 {
                            crate::clock::message_time(sm.ts)
                        } else {
                            crate::ui::clock()
                        },
                        is_outgoing: sm.is_outgoing,
                        ts: sm.ts,
                        ..Default::default()
                    };
                    if let Some(existing) = t.messages.iter_mut().find(|existing| {
                        (!cm.id.is_empty() && existing.storage_message_id() == cm.id)
                            || Self::is_hydration_duplicate(existing, &cm, normalize_ts)
                    }) {
                        existing.text = cm.text.clone();
                        existing.translation = None;
                        existing.link_url = None;
                        existing.link_title = None;
                        existing.link_desc = None;
                        existing.link_thumb = None;
                        existing.photo_original_url = None;
                        existing.backup_media_ref = None;
                        existing.link_src = None;
                        existing.oa_card = None;
                        existing.location = None;
                        existing.media_group = None;
                        existing.media_size = None;
                        existing.sticker_id = None;
                        existing.sticker_cate_id = None;
                        existing.sticker_type = None;
                    } else {
                        t.messages.push(cm);
                        loaded_count += 1;
                    }
                    continue;
                }
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&sm.raw_json) {
                    backup_wire = val.get("backup_wire").cloned();
                    sticker_id = val
                        .get("stickerId")
                        .or_else(|| val.get("id"))
                        .and_then(|v| v.as_u64());
                    sticker_cate_id = val
                        .get("cateId")
                        .or_else(|| val.get("catId"))
                        .and_then(|v| v.as_u64());
                    sticker_type = val.get("type").and_then(|v| v.as_u64()).map(|n| n as u32);
                    reply_to_id = val
                        .get("reply_to_id")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    reply_to_sender = val
                        .get("reply_to_sender")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    reply_to_text = val
                        .get("reply_to_text")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    reply_to_thumb = val
                        .get("reply_to_thumb")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    if let Some(arr) = val.get("reactions").and_then(|v| v.as_array()) {
                        reactions = arr
                            .iter()
                            .filter_map(|v| v.as_str().map(str::to_string))
                            .collect();
                    }
                    if let Some(sums) = val.get("reaction_summaries") {
                        if let Ok(parsed_sums) = serde_json::from_value::<
                            Vec<crate::reactions::ReactionSummary>,
                        >(sums.clone())
                        {
                            reaction_summaries = parsed_sums;
                        }
                    }
                    if reaction_summaries.is_empty() && !reactions.is_empty() {
                        reaction_summaries = reactions
                            .iter()
                            .map(|e| crate::reactions::ReactionSummary {
                                emoji: e.clone(),
                                count: 1,
                                ..Default::default()
                            })
                            .collect();
                    }
                    is_pinned = val
                        .get("is_pinned")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    is_starred = val
                        .get("is_starred")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    is_edited = val
                        .get("is_edited")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    link_url = val
                        .get("link_url")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    link_title = val
                        .get("link_title")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    link_desc = val
                        .get("link_desc")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    link_thumb = val
                        .get("link_thumb")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    photo_original_url = val
                        .get("photo_original_url")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    link_src = val
                        .get("link_src")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    oa_card = val
                        .get("oa_card")
                        .and_then(|v| serde_json::from_value(v.clone()).ok());
                    media_group = val
                        .get("media_group")
                        .and_then(|v| serde_json::from_value(v.clone()).ok());
                    media_size = val
                        .get("media_size")
                        .and_then(|v| serde_json::from_value(v.clone()).ok());
                    let is_location_tombstone = crate::chat::is_location_tombstone_text(&sm.text);
                    if !is_location_tombstone {
                        if let Some(loc_val) = val.get("location") {
                            if let Ok(parsed_loc) = serde_json::from_value::<
                                crate::location::LocationData,
                            >(loc_val.clone())
                            {
                                if crate::location::is_valid_coords(parsed_loc.lat, parsed_loc.lon)
                                {
                                    location = Some(parsed_loc);
                                }
                            }
                        }
                    }
                }
            }
            let is_video_url = link_url.as_deref().is_some_and(|u| {
                let l = u.to_ascii_lowercase();
                l.contains("video-")
                    || l.contains(".dlmd.me")
                    || l.contains("/video/")
                    || l.ends_with(".mp4")
            });
            let mut final_text = sm.text;
            let is_tombstone = crate::chat::is_location_tombstone_text(&final_text);
            if !is_tombstone && location.is_none() {
                location = crate::location::extract_location_from_text(&final_text).or_else(|| {
                    link_url
                        .as_deref()
                        .and_then(crate::location::extract_location_from_text)
                });
            }
            let parsed_kind = crate::message_model::MessageKind::from_wire_name(&sm.msg_type);
            let mut final_kind = if is_tombstone {
                crate::message_model::MessageKind::Text
            } else if location.is_some() || crate::location::is_location_msg_type(&sm.msg_type) {
                crate::message_model::MessageKind::Location
            } else if parsed_kind == crate::message_model::MessageKind::Unknown {
                crate::message_model::MessageKind::Text
            } else {
                parsed_kind
            };
            if sm.msg_type == "chat.ecall" || link_title.as_deref() == Some("sendBubbleMessage") {
                if !final_text.trim_start().starts_with("📞")
                    && !final_text.trim_start().starts_with("📹")
                    && !final_text.trim_start().starts_with("Cuộc gọi")
                {
                    let (call_txt, _, _) = crate::history_sync::format_sync_v2_call_text(
                        &final_text,
                        None,
                        None,
                        link_desc.as_deref(),
                        sm.is_outgoing,
                    );
                    final_text = call_txt;
                }
                if link_title.as_deref() == Some("sendBubbleMessage") {
                    link_title = None;
                    link_desc = None;
                }
            } else if is_video_url || link_src.as_deref() == Some("Video Zalo") {
                link_src = Some("Video Zalo".to_string());
                link_title = Some("Video".to_string());
                final_kind = crate::message_model::MessageKind::Video;
                if final_text.starts_with("[Tập tin]")
                    || (final_text.len() > 20 && !final_text.contains(' '))
                {
                    final_text = "[Video]".to_string();
                }
            }
            let mut cm = ChatMessage {
                id: sm.msg_id,
                sender: if !sm.sender_name.is_empty() {
                    sm.sender_name
                } else {
                    sm.sender_id
                },
                text: final_text,
                time,
                is_outgoing: sm.is_outgoing,
                ts: sm.ts,
                delivery: if sm.is_outgoing {
                    crate::message_model::DeliveryState::ServerAccepted
                } else {
                    crate::message_model::DeliveryState::Unknown
                },
                kind: final_kind,
                sticker_id,
                sticker_cate_id,
                sticker_type,
                reply_to_id,
                reply_to_sender,
                reply_to_text,
                reply_to_thumb,
                reactions,
                reaction_summaries,
                is_pinned,
                is_starred,
                edited: is_edited,
                link_url,
                link_title,
                link_desc,
                link_thumb,
                photo_original_url,
                link_src,
                location,
                oa_card,
                media_group,
                media_size,

                ..Default::default()
            };
            if let Some(wire) = backup_wire {
                cm.wire_ref = crate::message_model::WireMessageRef::from_raw(&wire);
                cm.backup_local_id = Some(cm.id.clone());
            }
            let outgoing_recalled = cm.is_outgoing
                && (matches!(sm.msg_type.as_str(), "chat.undo" | "undo")
                    || cm.text.trim() == "[Tin nhắn đã thu hồi]");
            if outgoing_recalled {
                crate::chat::apply_recall_merge(&mut cm, "[Tin nhắn đã thu hồi]");
            } else if self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM backup_media WHERE msg_id = ?1)",
                [&cm.id],
                |r| r.get::<_, bool>(0),
            )? {
                cm.backup_media_ref = Some(format!("backup-media:{}", cm.id));
            }
            if let Some(existing) = t.messages.iter_mut().find(|existing| {
                // Preserve the legacy cache heuristic without conflating restored IDs.
                let can_match_by_content = existing.id.is_empty()
                    || cm.id.is_empty()
                    || (!existing.is_restored()
                        && !cm.is_restored()
                        && existing.backup_media_ref.is_none()
                        && cm.backup_media_ref.is_none());
                (!cm.id.is_empty() && existing.storage_message_id() == cm.id)
                    || (can_match_by_content
                        && Self::is_hydration_duplicate(existing, &cm, normalize_ts))
            }) {
                if existing.link_title.as_deref() == Some("sendBubbleMessage") {
                    existing.link_title = None;
                    existing.link_desc = None;
                }
                let stale_sync_v2_cache = !cm.text.is_empty()
                    && (existing.text.trim().is_empty()
                        || (crate::history_sync::is_raw_call_duration_text(&existing.text)
                            && (cm.text.starts_with("📞") || cm.text.starts_with("📹")))
                        || (existing.text == "[Tin nhắn thoại]" && cm.text == "[Hình ảnh]")
                        || (existing.text.starts_with("[Đã thu hồi] ")
                            && cm.kind == crate::message_model::MessageKind::System));
                if stale_sync_v2_cache {
                    existing.text = cm.text.clone();
                    existing.kind = cm.kind;
                    existing.link_src = cm.link_src.clone();
                    existing.link_title = cm.link_title.clone();
                    existing.link_desc = cm.link_desc.clone();
                } else {
                    crate::chat::apply_recall_merge(existing, &cm.text);
                }
                if existing.kind == crate::message_model::MessageKind::Text
                    && cm.kind != crate::message_model::MessageKind::Text
                    && cm.kind != crate::message_model::MessageKind::Recall
                {
                    existing.kind = cm.kind;
                }
                let exact_storage_id = !cm.id.is_empty() && existing.storage_message_id() == cm.id;
                if exact_storage_id {
                    if existing.wire_ref == Default::default() {
                        existing.wire_ref = cm.wire_ref.clone();
                    }
                    if existing.backup_local_id.is_none() {
                        existing.backup_local_id = cm.backup_local_id.clone();
                    }
                }
                if exact_storage_id
                    && existing.backup_media_ref.is_none()
                    && existing.allows_media_restore()
                {
                    existing.backup_media_ref = cm.backup_media_ref.clone();
                }
                if existing.sticker_id.is_none() && cm.sticker_id.is_some() {
                    existing.sticker_id = cm.sticker_id;
                    existing.sticker_cate_id = cm.sticker_cate_id;
                    existing.sticker_type = cm.sticker_type;
                }
                if existing.reply_to_thumb.is_none() && cm.reply_to_thumb.is_some() {
                    existing.reply_to_thumb = cm.reply_to_thumb.clone();
                }
                if existing.reply_to_text.is_none() && cm.reply_to_text.is_some() {
                    existing.reply_to_id = cm.reply_to_id;
                    existing.reply_to_sender = cm.reply_to_sender;
                    existing.reply_to_text = cm.reply_to_text;
                }
                if existing.link_url.is_none() && cm.link_url.is_some() {
                    existing.link_url = cm.link_url;
                    existing.link_title = cm.link_title;
                    existing.link_desc = cm.link_desc;
                    existing.link_thumb = cm.link_thumb;
                    existing.link_src = cm.link_src;
                    if !cm.text.is_empty()
                        && !existing.text.starts_with("[Đã thu hồi]")
                        && existing.text.trim() != "[Tin nhắn đã thu hồi]"
                    {
                        existing.text = cm.text;
                    }
                } else if existing.link_thumb.is_none() && cm.link_thumb.is_some() {
                    existing.link_thumb = cm.link_thumb;
                    if existing.link_title.is_none() {
                        existing.link_title = cm.link_title;
                    }
                    if existing.link_desc.is_none() {
                        existing.link_desc = cm.link_desc;
                    }
                }
                if !crate::chat::is_location_tombstone_text(&existing.text)
                    && existing.location.is_none()
                    && cm.location.is_some()
                {
                    existing.location = cm.location;
                    existing.kind = crate::message_model::MessageKind::Location;
                }
                if existing.id == cm.id && cm.photo_original_url.is_some() {
                    existing.photo_original_url = cm.photo_original_url;
                }
                let cur_oa_richness = existing
                    .oa_card
                    .as_ref()
                    .map_or(0, crate::chat::OaRichCard::richness);
                if cm
                    .oa_card
                    .as_ref()
                    .is_some_and(|c| c.richness() > cur_oa_richness)
                {
                    existing.oa_card = cm.oa_card;
                }
                if existing.reactions.is_empty() && !cm.reactions.is_empty() {
                    existing.reactions = cm.reactions;
                }
                if existing.reaction_summaries.is_empty() && !cm.reaction_summaries.is_empty() {
                    crate::reactions::trace_count_change(
                        "store:load_from_db",
                        &existing.id,
                        0,
                        crate::reactions::total_count(&cm.reaction_summaries),
                    );
                    existing.reaction_summaries = cm.reaction_summaries;
                }
                existing.is_pinned = existing.is_pinned || cm.is_pinned;
                existing.is_starred = existing.is_starred || cm.is_starred;
                existing.edited = existing.edited || cm.edited;
                if existing.media_size.is_none() {
                    existing.media_size = cm.media_size;
                }
            } else {
                t.messages.push(cm);
                loaded_count += 1;
            }
        }
        if !t.messages.is_empty() {
            if normalize_ts {
                t.messages
                    .sort_by_key(|m| crate::clock::normalize_ts_ms(m.ts));
            } else {
                t.messages.sort_by_key(|m| m.ts);
            }
            if let Some(newest) = t.messages.last() {
                if normalize_ts {
                    let newest_norm = crate::clock::normalize_ts_ms(newest.ts);
                    if newest_norm > crate::clock::normalize_ts_ms(t.presentation.last_message_ts) {
                        t.presentation.last_message_ts = newest_norm;
                    }
                }
                if !newest.text.is_empty() {
                    t.preview = newest.text.replace('\n', " ");
                    t.time = newest.time.clone();
                }
            }
        }
        Ok((raw_rows, loaded_count))
    }
}

/// Normalized attachment or rich link metadata extracted from a stored message.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AttachmentInfo {
    pub kind: String,
    pub file_name: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
}

/// Structured filter parameters for [`MessageStore::search_messages_filtered`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchFilter {
    pub query: String,
    pub thread_id: Option<String>,
    pub sender: Option<String>,
    pub msg_type: Option<String>,
    pub is_outgoing: Option<bool>,
    pub from_ts: Option<i64>,
    pub to_ts: Option<i64>,
    pub diacritic_insensitive: bool,
    pub context_before: usize,
    pub context_after: usize,
    pub limit: usize,
    pub offset: usize,
}

impl Default for SearchFilter {
    fn default() -> Self {
        Self {
            query: String::new(),
            thread_id: None,
            sender: None,
            msg_type: None,
            is_outgoing: None,
            from_ts: None,
            to_ts: None,
            diacritic_insensitive: true,
            context_before: 0,
            context_after: 0,
            limit: 50,
            offset: 0,
        }
    }
}

/// Single hit returned by [`MessageStore::search_messages_filtered`] with optional thread context.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SearchHit {
    pub message: StoredMessage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachment: Option<AttachmentInfo>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_before: Vec<StoredMessage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_after: Vec<StoredMessage>,
}

/// Attachment metadata paired with owning message metadata from [`MessageStore::list_attachments`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AttachmentRecord {
    pub msg_id: String,
    pub thread_id: String,
    pub sender_id: String,
    pub sender_name: String,
    pub ts: i64,
    pub is_outgoing: bool,
    pub text: String,
    pub attachment: AttachmentInfo,
}

/// Extract normalized attachment or link metadata from a persisted message, if present.
pub fn extract_attachment_info(msg: &StoredMessage) -> Option<AttachmentInfo> {
    let mt_low = msg.msg_type.trim().to_ascii_lowercase();
    if mt_low.contains("sticker") || mt_low == "5" || msg.text == "[Nhãn dán]" {
        return None;
    }

    let mut url = String::new();
    let mut title: Option<String> = None;
    let mut thumb_url: Option<String> = None;
    let mut source: Option<String> = None;
    let mut caption: Option<String> = None;

    if !msg.raw_json.trim().is_empty() {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&msg.raw_json) {
            url = ["link_url", "href", "url", "fileUrl", "photo_original_url"]
                .iter()
                .find_map(|key| {
                    val.get(*key)
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                })
                .unwrap_or_default()
                .to_string();
            title = val
                .get("link_title")
                .or_else(|| val.get("fileName"))
                .or_else(|| val.get("name"))
                .or_else(|| val.get("title"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            thumb_url = val
                .get("link_thumb")
                .or_else(|| val.get("thumb"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            source = val
                .get("link_src")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            caption = val
                .get("link_desc")
                .or_else(|| val.get("description"))
                .or_else(|| val.get("caption"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }
    }

    let is_image = matches!(mt_low.as_str(), "chat.photo" | "photo" | "image" | "2")
        || source.as_deref() == Some("Hình ảnh Zalo")
        || msg.text.starts_with("[Hình ảnh]")
        || (!url.is_empty() && crate::chat::is_zalo_photo_cdn_url(&url));
    let is_video = matches!(mt_low.as_str(), "chat.video" | "video" | "4")
        || source.as_deref() == Some("Video Zalo")
        || msg.text.starts_with("[Video]");
    let is_voice = matches!(mt_low.as_str(), "chat.voice" | "voice" | "3")
        || source.as_deref() == Some("Thoại Zalo")
        || msg.text.starts_with("[Tin nhắn thoại]");
    let is_file = matches!(mt_low.as_str(), "chat.file" | "file" | "19" | "share.file")
        || source.as_deref() == Some("Tập tin Zalo")
        || msg.text.starts_with("[Tập tin]")
        || url.to_ascii_lowercase().contains("/renewmedia");

    let kind = if is_image && !is_file {
        "image"
    } else if is_video {
        "video"
    } else if is_voice {
        "voice"
    } else if is_file {
        "file"
    } else if !url.is_empty() {
        "link"
    } else {
        return None;
    };

    let file_name = crate::chat::resolve_attachment_file_name(title.as_deref(), &msg.text, &url);
    Some(AttachmentInfo {
        kind: kind.to_string(),
        file_name,
        url,
        thumb_url,
        source,
        caption,
    })
}

fn map_stored_message_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredMessage> {
    let is_outgoing_num: i64 = row.get(7)?;
    Ok(StoredMessage {
        msg_id: row.get(0)?,
        thread_id: row.get(1)?,
        sender_id: row.get(2).unwrap_or_default(),
        sender_name: row.get(3).unwrap_or_default(),
        text: row.get(4).unwrap_or_default(),
        msg_type: row.get(5).unwrap_or_default(),
        ts: row.get(6)?,
        is_outgoing: is_outgoing_num != 0,
        raw_json: row.get(8).unwrap_or_default(),
    })
}

fn map_stored_message_with_rowid(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<(i64, StoredMessage)> {
    let rowid: i64 = row.get(0)?;
    let is_outgoing_num: i64 = row.get(8)?;
    Ok((
        rowid,
        StoredMessage {
            msg_id: row.get(1)?,
            thread_id: row.get(2)?,
            sender_id: row.get(3).unwrap_or_default(),
            sender_name: row.get(4).unwrap_or_default(),
            text: row.get(5).unwrap_or_default(),
            msg_type: row.get(6).unwrap_or_default(),
            ts: row.get(7)?,
            is_outgoing: is_outgoing_num != 0,
            raw_json: row.get(9).unwrap_or_default(),
        },
    ))
}

/// Reconstruct a [`ChatMessage`] from a persisted [`StoredMessage`], restoring sticker,
/// link, photo, voice, and reply metadata encoded in `raw_json`.
pub fn stored_message_to_chat_message(sm: &StoredMessage) -> ChatMessage {
    let mt_low = sm.msg_type.trim().to_ascii_lowercase();
    let is_sticker_msg = mt_low.contains("sticker") || mt_low == "5" || sm.text == "[Nhãn dán]";

    let mut sticker_id = None;
    let mut sticker_cate_id = None;
    let mut sticker_type = None;
    let mut reply_to_id = None;
    let mut reply_to_sender = None;
    let mut reply_to_text = None;
    let mut reply_to_thumb = None;
    let mut link_url = None;
    let mut link_title = None;
    let mut link_desc = None;
    let mut link_thumb = None;
    let mut photo_original_url = None;
    let mut link_src = None;

    if !sm.raw_json.trim().is_empty() {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&sm.raw_json) {
            sticker_id = val.get("stickerId").and_then(|v| v.as_u64()).or_else(|| {
                if is_sticker_msg {
                    val.get("id").and_then(|v| v.as_u64())
                } else {
                    None
                }
            });
            if sticker_id.is_some() || is_sticker_msg {
                sticker_cate_id = val
                    .get("cateId")
                    .or_else(|| val.get("catId"))
                    .and_then(|v| v.as_u64());
                sticker_type = val.get("type").and_then(|v| v.as_u64()).map(|n| n as u32);
            }
            reply_to_id = val
                .get("reply_to_id")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            reply_to_sender = val
                .get("reply_to_sender")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            reply_to_text = val
                .get("reply_to_text")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            reply_to_thumb = val
                .get("reply_to_thumb")
                .and_then(|v| v.as_str())
                .map(str::to_string);
            link_url = ["link_url", "href", "url", "fileUrl"].iter().find_map(|k| {
                val.get(*k)
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
            });
            link_title = ["link_title", "fileName", "name", "title"]
                .iter()
                .find_map(|k| {
                    val.get(*k)
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                });
            link_desc = ["link_desc", "description", "caption"]
                .iter()
                .find_map(|k| {
                    val.get(*k)
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                });
            link_thumb = val
                .get("link_thumb")
                .or_else(|| val.get("thumb"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            photo_original_url = val
                .get("photo_original_url")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            link_src = val
                .get("link_src")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
        }
    }

    let parsed_kind = crate::message_model::MessageKind::from_wire_name(&sm.msg_type);
    let kind = if sticker_id.is_some() || is_sticker_msg {
        crate::message_model::MessageKind::Sticker
    } else if parsed_kind != crate::message_model::MessageKind::Unknown {
        parsed_kind
    } else {
        crate::message_model::MessageKind::Text
    };

    ChatMessage {
        id: sm.msg_id.clone(),
        sender: if !sm.sender_name.is_empty() {
            sm.sender_name.clone()
        } else {
            sm.sender_id.clone()
        },
        text: sm.text.clone(),
        time: crate::clock::message_time(sm.ts),
        is_outgoing: sm.is_outgoing,
        ts: sm.ts,
        kind,
        sticker_id,
        sticker_cate_id,
        sticker_type,
        reply_to_id,
        reply_to_sender,
        reply_to_text,
        reply_to_thumb,
        link_url,
        link_title,
        link_desc,
        link_thumb,
        photo_original_url,
        link_src,
        ..Default::default()
    }
}

fn normalize_search_text(input: &str, diacritic_insensitive: bool) -> String {
    if diacritic_insensitive {
        crate::chat::strip_vn_for_sticker_kw(input)
    } else {
        input
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    }
}

fn normalize_msg_kind_token(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "image" | "photo" | "chat.photo" | "2" => "image",
        "file" | "chat.file" | "share.file" | "19" => "file",
        "video" | "chat.video" | "4" => "video",
        "voice" | "audio" | "chat.voice" | "3" => "voice",
        "sticker" | "chat.sticker" | "5" => "sticker",
        "link" | "chat.link" => "link",
        _ => "text",
    }
}

fn message_logical_kind(msg: &StoredMessage) -> &'static str {
    let mt = msg.msg_type.trim().to_ascii_lowercase();
    if mt.contains("sticker") || mt == "5" || msg.text == "[Nhãn dán]" {
        return "sticker";
    }
    if let Some(att) = extract_attachment_info(msg) {
        return match att.kind.as_str() {
            "image" => "image",
            "file" => "file",
            "video" => "video",
            "voice" => "voice",
            "link" => "link",
            _ => "text",
        };
    }
    "text"
}

impl From<&ChatMessage> for StoredMessage {
    fn from(m: &ChatMessage) -> Self {
        let mut meta = serde_json::Map::new();
        if (m.backup_local_id.is_some() || m.id.starts_with("backup:"))
            && !m.wire_ref.fields.is_empty()
        {
            meta.insert(
                "backup_wire".into(),
                serde_json::Value::Object(m.wire_ref.fields.clone().into_iter().collect()),
            );
            if m.storage_message_id().starts_with("backup:") {
                if let Some(original) = &m.wire_ref.server_id {
                    meta.insert("backup_original_msg_id".into(), original.clone());
                }
            }
        }
        let msg_type = if let Some(sid) = m.sticker_id {
            let cid = m.sticker_cate_id.unwrap_or(0);
            let st = m.sticker_type.unwrap_or(7);
            meta.insert("stickerId".into(), serde_json::json!(sid));
            meta.insert("cateId".into(), serde_json::json!(cid));
            meta.insert("type".into(), serde_json::json!(st));
            "chat.sticker".to_string()
        } else if let Some(ref loc) = m.location {
            if let Ok(loc_val) = serde_json::to_value(loc) {
                meta.insert("location".into(), loc_val);
            }
            "chat.location".to_string()
        } else {
            match m.kind {
                crate::message_model::MessageKind::Action => "chat.list.action".to_string(),
                crate::message_model::MessageKind::WebContent => "chat.webcontent".to_string(),
                kind if m.is_restored() => {
                    use crate::message_model::MessageKind;
                    match kind {
                        MessageKind::Photo => "chat.photo",
                        MessageKind::Video => "chat.video",
                        MessageKind::Voice => "chat.voice",
                        MessageKind::Sticker => "chat.sticker",
                        MessageKind::File => "chat.file",
                        MessageKind::Link => "chat.recommended",
                        MessageKind::Location => "chat.location",
                        MessageKind::Contact => "chat.contact",
                        MessageKind::Gif => "chat.gif",
                        MessageKind::Recall => "chat.undo",
                        MessageKind::System => "chat.system",
                        MessageKind::Delete => "chat.delete",
                        _ => "chat.text",
                    }
                    .to_string()
                }
                crate::message_model::MessageKind::Voice => "chat.voice".to_string(),
                _ if m.link_src.as_deref() == Some("Thoại Zalo")
                    || m.text.starts_with("[Tin nhắn thoại]") =>
                {
                    "chat.voice".to_string()
                }
                _ if m.photo_original_url.is_some()
                    || m.link_src.as_deref() == Some("Hình ảnh Zalo")
                    || m.text.starts_with("[Hình ảnh]") =>
                {
                    "chat.photo".to_string()
                }
                _ if m.link_src.as_deref() == Some("Tập tin Zalo")
                    || m.text.starts_with("[Tập tin]") =>
                {
                    "chat.file".to_string()
                }
                _ if m.link_src.as_deref() == Some("Video Zalo")
                    || m.text.starts_with("[Video]") =>
                {
                    "chat.video".to_string()
                }
                _ if m.link_url.is_some() => "chat.recommended".to_string(),
                _ => "chat.text".to_string(),
            }
        };
        if let Some(ref rid) = m.reply_to_id {
            meta.insert("reply_to_id".into(), serde_json::json!(rid));
        }
        if let Some(ref rsender) = m.reply_to_sender {
            meta.insert("reply_to_sender".into(), serde_json::json!(rsender));
        }
        if let Some(ref rtext) = m.reply_to_text {
            meta.insert("reply_to_text".into(), serde_json::json!(rtext));
        }
        if let Some(ref rthumb) = m.reply_to_thumb {
            meta.insert("reply_to_thumb".into(), serde_json::json!(rthumb));
        }
        if !m.reactions.is_empty() {
            meta.insert("reactions".into(), serde_json::json!(m.reactions));
        }
        if !m.reaction_summaries.is_empty() {
            meta.insert(
                "reaction_summaries".into(),
                serde_json::json!(m.reaction_summaries),
            );
        }
        if m.is_pinned {
            meta.insert("is_pinned".into(), serde_json::json!(true));
        }
        if m.is_starred {
            meta.insert("is_starred".into(), serde_json::json!(true));
        }
        if m.edited {
            meta.insert("is_edited".into(), serde_json::json!(true));
        }
        if let Some(lurl) = &m.link_url {
            meta.insert("link_url".into(), serde_json::json!(lurl));
        }
        if let Some(ltitle) = &m.link_title {
            meta.insert("link_title".into(), serde_json::json!(ltitle));
        }
        if let Some(ldesc) = &m.link_desc {
            meta.insert("link_desc".into(), serde_json::json!(ldesc));
        }
        if let Some(lthumb) = &m.link_thumb {
            meta.insert("link_thumb".into(), serde_json::json!(lthumb));
        }
        if let Some(url) = &m.photo_original_url {
            meta.insert("photo_original_url".into(), serde_json::json!(url));
        }
        if let Some(lsrc) = &m.link_src {
            meta.insert("link_src".into(), serde_json::json!(lsrc));
        }
        if let Some(card) = &m.oa_card {
            meta.insert("oa_card".into(), serde_json::json!(card));
        }
        if let Some(group) = &m.media_group {
            meta.insert("media_group".into(), serde_json::json!(group));
        }
        if let Some(size) = &m.media_size {
            meta.insert("media_size".into(), serde_json::json!(size));
        }
        let raw_json = if meta.is_empty() || crate::chat::is_vanished_message(m) {
            String::new()
        } else {
            serde_json::Value::Object(meta).to_string()
        };
        Self {
            msg_id: if !m.storage_message_id().is_empty() {
                m.storage_message_id().to_owned()
            } else {
                format!("msg_{}", m.ts)
            },
            thread_id: String::new(),
            sender_id: if m.is_outgoing {
                "0".into()
            } else {
                m.sender.clone()
            },
            sender_name: m.sender.clone(),
            text: m.text.clone(),
            msg_type,
            ts: m.ts,
            is_outgoing: m.is_outgoing,
            raw_json,
        }
    }
}


/// Dựng `VanishSetting` từ hàng `threads` (ưu tiên), fallback bảng phụ `thread_vanish`.
/// `None` = tắt.
fn vanish_from_stored(st: &StoredThread, store: &MessageStore) -> Option<crate::chat::VanishSetting> {
    if st.vanish_duration_sec > 0 {
        return Some(crate::chat::VanishSetting {
            duration_sec: st.vanish_duration_sec,
            started_at_sec: st.vanish_started_at_sec,
        });
    }
    store
        .load_thread_vanish(&st.thread_id)
        .map(|(duration_sec, started_at_sec)| crate::chat::VanishSetting {
            duration_sec,
            started_at_sec,
        })
}

/// Áp cấu hình vanish đã lưu vào thread có sẵn (không đè vanish đang bật trong RAM).
fn apply_stored_vanish(thread: &mut Thread, st: &StoredThread, store: &MessageStore) {
    if thread.vanish.as_ref().is_some_and(|v| v.enabled()) {
        return;
    }
    thread.vanish = vanish_from_stored(st, store);
}

/// Merge a stored read-point into RAM without moving the cursor backward
/// (#565): keep the max of stored vs existing, comparing numerically; either
/// side absent or non-comparable leaves the other side intact.
pub fn merge_stored_read_point(unread: &mut crate::unread::UnreadState, stored: &str) {
    if stored.is_empty() {
        return;
    }
    match unread.last_seen_id.clone() {
        None => {
            unread.last_seen_id = Some(stored.to_string());
        }
        Some(cur) if cur == stored => {}
        Some(cur) => {
            match crate::unread::compare_ids(stored, &cur) {
                Some(std::cmp::Ordering::Greater) => {
                    unread.last_seen_id = Some(stored.to_string());
                }
                None => {
                    // Không so được (non-numeric): giữ read-point đã có trong RAM,
                    // vốn mới hơn vì được advance sau hydrate.
                }
                _ => {}
            }
        }
    }
}

/// Persist threads and their messages to SQLite store, returning the count of newly inserted messages.
pub fn persist_threads(store: &mut MessageStore, threads: &[Thread]) -> Result<usize> {
    persist_threads_in_transaction(store, threads, true, None)
}

/// Persist threads and their messages, returning `(thread_id, thread_name, is_group, StoredMessage)`
/// for every message newly inserted into SQLite.
///
/// # Errors
/// Returns an error when the transaction or any row write fails.
pub fn persist_threads_returning_new(
    store: &mut MessageStore,
    threads: &[Thread],
) -> Result<Vec<(String, String, bool, StoredMessage)>> {
    let mut inserted = Vec::new();
    let _ = persist_threads_in_transaction(store, threads, true, Some(&mut inserted))?;
    Ok(inserted)
}

/// Persist incoming threads and messages while preserving local per-thread vanish settings and
/// read-points, returning `(thread_id, thread_name, is_group, StoredMessage)` for new rows.
///
/// # Errors
/// Returns an error when the transaction or any row write fails.
pub fn persist_threads_returning_new_preserving_local(
    store: &mut MessageStore,
    threads: &[Thread],
) -> Result<Vec<(String, String, bool, StoredMessage)>> {
    let mut inserted = Vec::new();
    let _ = persist_threads_in_transaction(store, threads, false, Some(&mut inserted))?;
    Ok(inserted)
}

fn normalize_store_thread_digits(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("group_") {
        rest
    } else if (trimmed.starts_with('g') || trimmed.starts_with('G'))
        && trimmed.len() > 1
        && trimmed[1..].bytes().all(|b| b.is_ascii_digit())
    {
        &trimmed[1..]
    } else {
        trimmed
    }
}

/// Persist received messages without touching per-thread user state.
///
/// Used by listeners of inactive accounts, whose thread list is a stale snapshot: the
/// stored vanish settings and read-point are kept, only names, `last_ts` and messages
/// are merged. Returns the count of newly inserted messages.
///
/// # Errors
/// Returns an error when the transaction or any row write fails.
pub fn persist_received_messages(store: &mut MessageStore, threads: &[Thread]) -> Result<usize> {
    persist_threads_in_transaction(store, threads, false, None)
}

fn persist_threads_in_transaction(
    store: &mut MessageStore,
    threads: &[Thread],
    with_user_state: bool,
    inserted: Option<&mut Vec<(String, String, bool, StoredMessage)>>,
) -> Result<usize> {
    if !store.conn.is_autocommit() {
        return persist_threads_inner(store, threads, with_user_state, inserted);
    }
    // One transaction for the whole snapshot: in autocommit every row was its own fsync.
    store.conn.execute_batch("BEGIN")?;
    match persist_threads_inner(store, threads, with_user_state, inserted) {
        Ok(n) => {
            if let Err(e) = store.conn.execute_batch("COMMIT") {
                let _ = store.conn.execute_batch("ROLLBACK");
                return Err(e.into());
            }
            Ok(n)
        }
        Err(e) => {
            let _ = store.conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}
fn persist_threads_inner(
    store: &mut MessageStore,
    threads: &[Thread],
    with_user_state: bool,
    mut inserted: Option<&mut Vec<(String, String, bool, StoredMessage)>>,
) -> Result<usize> {
    let mut new_count = 0;
    for t in threads {
        let last_ts = t.messages.iter().map(|m| m.ts).max().unwrap_or(0);
        let st = StoredThread {
            thread_id: t.id.clone(),
            name: t.name.clone(),
            is_group: t.is_group,
            last_ts,
            vanish_duration_sec: t.vanish.as_ref().map(|v| v.duration_sec).unwrap_or(0),
            vanish_started_at_sec: t.vanish.as_ref().map(|v| v.started_at_sec).unwrap_or(0),
            // An empty read-point keeps the stored one (see the upsert's CASE).
            last_read_msg_id: if with_user_state {
                t.unread.last_seen_id.clone().unwrap_or_default()
            } else {
                String::new()
            },
        };
        // RAM snapshot carries the user's vanish intent (incl. explicit disable),
        // unlike history-sync pages which must preserve stored vanish (#376).
        store.upsert_thread_inner(&st, with_user_state, t.presentation.contact_name)?;
        for m in t.messages.iter().filter(|m| m.text != "sendBubbleMessage") {
            let mut sm = StoredMessage::from(m);
            sm.thread_id = t.id.clone();
            if sm.msg_id.is_empty() {
                sm.msg_id = format!("{}_{}", t.id, sm.ts);
            }
            if store.upsert_message(&sm)? {
                new_count += 1;
                if let Some(ref mut out) = inserted {
                    out.push((t.id.clone(), t.name.clone(), t.is_group, sm));
                }
            }
        }
    }
    Ok(new_count)
}

/// Convenience helper: open `zalo_history.db` (or `path`) and hydrate `threads` with saved history.
pub fn load_history_into_threads(path: &str, threads: &mut Vec<Thread>, limit_per_thread: usize) {
    if let Ok(store) = MessageStore::open(path) {
        let _ = store.hydrate_threads(threads, limit_per_thread);
    }
}

/// Summary returned after migrating/importing history from an external file or directory (#9).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportReport {
    pub threads_imported: usize,
    pub messages_imported: usize,
    pub sources_read: Vec<String>,
}

/// Import / migrate message history from an existing SQLite database (`.db`/`.sqlite`),
/// a JSON backup (`threads_cache.json` or export JSON), or a directory containing them (#9).
pub fn import_history_from_path(src: &std::path::Path, dst_db_path: &str) -> Result<ImportReport> {
    if !src.exists() {
        anyhow::bail!("Đường dẫn nguồn không tồn tại: {}", src.display());
    }
    let mut dst = MessageStore::open(dst_db_path)?;
    let mut report = ImportReport::default();

    let mut files_to_import = Vec::new();
    if src.is_dir() {
        for candidate in [
            "zalo_history.db",
            "ctdozlite_history.db",
            "threads_cache.json",
            "export.json",
        ] {
            let p = src.join(candidate);
            if p.is_file() {
                files_to_import.push(p);
            }
        }
        if let Ok(entries) = std::fs::read_dir(src) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_file() && !files_to_import.contains(&p) {
                    if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
                        if matches!(
                            ext.to_ascii_lowercase().as_str(),
                            "db" | "sqlite" | "sqlite3" | "json"
                        ) {
                            files_to_import.push(p);
                        }
                    }
                }
            }
        }
    } else {
        files_to_import.push(src.to_path_buf());
    }

    if files_to_import.is_empty() {
        anyhow::bail!(
            "Không tìm thấy tệp dữ liệu lịch sử (.db, .sqlite, .json) trong {}",
            src.display()
        );
    }

    for file_path in files_to_import {
        if let Ok(canon_src) = std::fs::canonicalize(&file_path) {
            if let Ok(canon_dst) = std::fs::canonicalize(dst_db_path) {
                if canon_src == canon_dst {
                    continue;
                }
            }
        }
        let bytes = std::fs::read(&file_path)?;
        if bytes.starts_with(b"SQLite format 3") {
            let src_store = MessageStore::open(file_path.to_string_lossy().as_ref())?;
            let src_threads = src_store.all_threads().unwrap_or_default();
            dst.conn.execute_batch("BEGIN")?;
            let step = (|| -> Result<(usize, usize)> {
                let mut t_cnt = 0;
                let mut m_cnt = 0;
                for st in &src_threads {
                    dst.upsert_thread(st)?;
                    t_cnt += 1;
                }
                let mut stmt = src_store.conn.prepare(
                    "SELECT msg_id, thread_id, sender_id, sender_name, text, msg_type, ts, is_outgoing, raw_json
                     FROM messages ORDER BY ts ASC",
                )?;
                let rows = stmt.query_map([], |row| {
                    let is_out: i64 = row.get(7).unwrap_or(0);
                    Ok(StoredMessage {
                        msg_id: row.get(0)?,
                        thread_id: row.get(1)?,
                        sender_id: row.get(2).unwrap_or_default(),
                        sender_name: row.get(3).unwrap_or_default(),
                        text: row.get(4).unwrap_or_default(),
                        msg_type: row.get(5).unwrap_or_default(),
                        ts: row.get(6).unwrap_or(0),
                        is_outgoing: is_out != 0,
                        raw_json: row.get(8).unwrap_or_default(),
                    })
                })?;
                for r in rows {
                    let sm = r?;
                    if dst.upsert_message(&sm)? {
                        m_cnt += 1;
                    }
                }
                Ok((t_cnt, m_cnt))
            })();
            match step {
                Ok((tc, mc)) => {
                    dst.conn.execute_batch("COMMIT")?;
                    report.threads_imported += tc;
                    report.messages_imported += mc;
                    report.sources_read.push(
                        file_path
                            .file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into(),
                    );
                }
                Err(e) => {
                    let _ = dst.conn.execute_batch("ROLLBACK");
                    return Err(e);
                }
            }
        } else if let Ok(text) = std::str::from_utf8(&bytes) {
            if let Ok(threads) = serde_json::from_str::<Vec<Thread>>(text) {
                let added = persist_threads(&mut dst, &threads)?;
                report.threads_imported += threads.len();
                report.messages_imported += added;
                report.sources_read.push(
                    file_path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into(),
                );
            } else if let Ok(val) = serde_json::from_str::<serde_json::Value>(text) {
                if let Some(arr) = val.get("threads").and_then(|v| v.as_array()) {
                    let threads: Vec<Thread> = arr
                        .iter()
                        .filter_map(|item| serde_json::from_value(item.clone()).ok())
                        .collect();
                    if !threads.is_empty() {
                        let added = persist_threads(&mut dst, &threads)?;
                        report.threads_imported += threads.len();
                        report.messages_imported += added;
                        report.sources_read.push(
                            file_path
                                .file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into(),
                        );
                    }
                }
            }
        } else if bytes.len() >= 4096 {
            if let Some(decrypted_bytes) = try_decrypt_zalo_pc_database(&bytes) {
                let tmp_dir = std::env::temp_dir();
                let tmp_name = format!(
                    "ctdozlite_import_{}_{}.db",
                    std::process::id(),
                    report.sources_read.len()
                );
                let tmp_path = tmp_dir.join(tmp_name);
                if std::fs::write(&tmp_path, &decrypted_bytes).is_ok() {
                    if let Ok(src_conn) = Connection::open(&tmp_path) {
                        let _ = import_official_zalo_pc_db(
                            &src_conn,
                            &mut dst,
                            &file_path,
                            &mut report,
                        );
                    }
                    let _ = std::fs::remove_file(&tmp_path);
                }
            }
        }
    }

    if src.is_dir() {
        let _ = scan_and_import_zalo_data_dir(src, &mut dst, &mut report);
    }

    Ok(report)
}

/// Scan a directory for Zalo PC's `Core/Message` database folder and `Index.db`, decrypting and importing them.
fn scan_and_import_zalo_data_dir(
    root: &std::path::Path,
    dst: &mut MessageStore,
    report: &mut ImportReport,
) -> Result<()> {
    // 1. Recover the 32-char XOR key from Local Storage LevelDB if present
    let mut cipher_key = recover_zalo_localstorage_key(root);
    if cipher_key.is_empty() {
        cipher_key = "de039414865b856ea650d3305b1f387f".to_string();
    }

    let mut message_dirs = Vec::new();
    let mut index_files = Vec::new();

    let search_roots = vec![root.to_path_buf()];

    for s_root in search_roots {
        let prod = s_root.join("Database").join("_production");
        if let Ok(entries) = std::fs::read_dir(&prod) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    let msg_dir = p.join("Core").join("Message");
                    if msg_dir.is_dir() {
                        message_dirs.push(msg_dir);
                    }
                    let idx_file = p.join("Core").join("Index.db");
                    if idx_file.is_file() {
                        index_files.push(idx_file);
                    }
                }
            }
        }
    }

    let mut id_to_name: std::collections::HashMap<String, (String, bool)> =
        std::collections::HashMap::new();
    for idx_path in index_files {
        if let Ok(bytes) = std::fs::read(&idx_path) {
            if let Some(dec) = decrypt_sqlcipher_bytes(&bytes, cipher_key.as_bytes()) {
                let tmp_p = std::env::temp_dir().join(format!("idx_{}.db", std::process::id()));
                if std::fs::write(&tmp_p, &dec).is_ok() {
                    if let Ok(conn) = Connection::open(&tmp_p) {
                        let _ = query_names_from_index_db(&conn, &mut id_to_name);
                    }
                    let _ = std::fs::remove_file(&tmp_p);
                }
            }
        }
    }

    for msg_dir in message_dirs {
        if let Ok(entries) = std::fs::read_dir(msg_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().and_then(|e| e.to_str()) == Some("db") {
                    let stem = p
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default()
                        .to_string();
                    if let Ok(bytes) = std::fs::read(&p) {
                        if let Some(dec) = decrypt_sqlcipher_bytes(&bytes, cipher_key.as_bytes()) {
                            let tmp_p = std::env::temp_dir().join(format!(
                                "msg_{}_{}.db",
                                std::process::id(),
                                stem
                            ));
                            if std::fs::write(&tmp_p, &dec).is_ok() {
                                if let Ok(conn) = Connection::open(&tmp_p) {
                                    let thread_id = stem.clone();
                                    let (t_name, is_group) =
                                        id_to_name.get(&thread_id).cloned().unwrap_or_else(|| {
                                            (
                                                format!("Người dùng {thread_id}"),
                                                thread_id.starts_with('g'),
                                            )
                                        });
                                    let _ = import_message_table(
                                        &conn,
                                        dst,
                                        &thread_id,
                                        &t_name,
                                        is_group,
                                        &cipher_key,
                                        report,
                                    );
                                }
                                let _ = std::fs::remove_file(&tmp_p);
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(())
}

/// Attempt to query contact & group display names from a decrypted `Index.db`.
fn query_names_from_index_db(
    conn: &Connection,
    out: &mut std::collections::HashMap<String, (String, bool)>,
) -> Result<()> {
    if let Ok(mut stmt) = conn.prepare("SELECT userId, displayName, zaloName FROM friends_info") {
        let rows = stmt.query_map([], |r| {
            let uid: String = r.get(0)?;
            let dname: String = r.get(1).unwrap_or_default();
            let zname: String = r.get(2).unwrap_or_default();
            let name = if !dname.trim().is_empty() {
                dname
            } else {
                zname
            };
            Ok((uid, name))
        })?;
        for r in rows.flatten() {
            if !r.0.is_empty() && !r.1.is_empty() {
                out.insert(r.0, (r.1, false));
            }
        }
    }
    if let Ok(mut stmt) = conn.prepare("SELECT userId, displayName, zaloName FROM friend") {
        let rows = stmt.query_map([], |r| {
            let uid: String = r.get(0)?;
            let dname: String = r.get(1).unwrap_or_default();
            let zname: String = r.get(2).unwrap_or_default();
            let name = if !dname.trim().is_empty() {
                dname
            } else {
                zname
            };
            Ok((uid, name))
        })?;
        for r in rows.flatten() {
            if !r.0.is_empty() && !r.1.is_empty() {
                out.insert(r.0, (r.1, false));
            }
        }
    }
    if let Ok(mut stmt) = conn.prepare("SELECT userId, displayName FROM [group]") {
        let rows = stmt.query_map([], |r| {
            let uid: String = r.get(0)?;
            let dname: String = r.get(1).unwrap_or_default();
            Ok((uid, dname))
        })?;
        for r in rows.flatten() {
            if !r.0.is_empty() && !r.1.is_empty() {
                let mut gid = r.0.clone();
                out.insert(gid.clone(), (r.1.clone(), true));
                if !gid.starts_with('g') {
                    gid.insert(0, 'g');
                    out.insert(gid, (r.1, true));
                }
            }
        }
    }
    Ok(())
}

/// Import a decrypted official Zalo PC `message` table into `dst`.
fn import_message_table(
    src_conn: &Connection,
    dst: &mut MessageStore,
    thread_id: &str,
    thread_name: &str,
    is_group: bool,
    cipher_key: &str,
    report: &mut ImportReport,
) -> Result<()> {
    let mut stmt = match src_conn.prepare(
        "SELECT msgId, cliMsgId, fromUid, toUid, dName, msgType, sendDttm, message, quote
         FROM message ORDER BY CAST(sendDttm AS INTEGER) ASC",
    ) {
        Ok(s) => s,
        Err(_) => return Ok(()),
    };

    let mut msgs = Vec::new();
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0).unwrap_or_default(),
            row.get::<_, String>(1).unwrap_or_default(),
            row.get::<_, String>(2).unwrap_or_default(),
            row.get::<_, String>(3).unwrap_or_default(),
            row.get::<_, String>(4).unwrap_or_default(),
            row.get::<_, i64>(5).unwrap_or(1),
            row.get::<_, String>(6).unwrap_or_default(),
            row.get::<_, String>(7).unwrap_or_default(),
            row.get::<_, Option<String>>(8).unwrap_or_default(),
        ))
    })?;

    for r in rows.flatten() {
        let (msg_id, cli_msg_id, from_uid, _to_uid, dname, mtype, send_dttm, raw_msg, quote_str) =
            r;
        let ts: i64 = send_dttm.parse().unwrap_or(0);
        let is_outgoing = from_uid == "0" || from_uid.is_empty();
        let (text, mut meta) = decode_zalo_cipher_payload_with_meta(&raw_msg, cipher_key, mtype);
        if let Some(q) = quote_str {
            if !q.is_empty() {
                meta.insert("quote".into(), serde_json::Value::String(q));
            }
        }
        let msg_type_str = match mtype {
            1 => "chat.text",
            2 => "chat.photo",
            4 => "chat.sticker",
            6 => "chat.link",
            18 => "chat.video",
            19 => "chat.file",
            _ => "chat.text",
        };
        msgs.push(StoredMessage {
            msg_id: if !msg_id.is_empty() {
                msg_id
            } else {
                cli_msg_id
            },
            thread_id: thread_id.to_string(),
            sender_id: from_uid,
            sender_name: if !dname.is_empty() {
                dname
            } else {
                if is_outgoing {
                    "Tôi".into()
                } else {
                    thread_name.into()
                }
            },
            text,
            msg_type: msg_type_str.to_string(),
            ts,
            is_outgoing,
            raw_json: if meta.is_empty() {
                String::new()
            } else {
                serde_json::Value::Object(meta).to_string()
            },
        });
    }

    if msgs.is_empty() {
        return Ok(());
    }

    let last_ts = msgs.iter().map(|m| m.ts).max().unwrap_or(0);
    dst.upsert_thread(&StoredThread {
        thread_id: thread_id.to_string(),
        name: thread_name.to_string(),
        is_group,
        last_ts,
        vanish_duration_sec: 0,
        vanish_started_at_sec: 0,
        last_read_msg_id: String::new(),
    })?;

    dst.conn.execute_batch("BEGIN")?;
    let mut added = 0;
    for m in &msgs {
        if dst.upsert_message(m)? {
            added += 1;
        }
    }
    dst.conn.execute_batch("COMMIT")?;

    report.threads_imported += 1;
    report.messages_imported += added;
    report
        .sources_read
        .push(format!("ZaloPC: {thread_name} ({thread_id})"));
    Ok(())
}

/// Recover the 32-character XOR key from LevelDB in `Partitions/zalo/Local Storage/leveldb`.
pub fn recover_zalo_localstorage_key(base_dir: &std::path::Path) -> String {
    let cand_dirs = vec![base_dir
        .join("Partitions")
        .join("zalo")
        .join("Local Storage")
        .join("leveldb")];

    let mut key = vec![None; 32];
    let u_pat = "z_ecrp_"
        .encode_utf16()
        .flat_map(|u| u.to_le_bytes())
        .collect::<Vec<u8>>();

    for ldb_dir in cand_dirs {
        let Ok(entries) = std::fs::read_dir(ldb_dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            let ext = p.extension().and_then(|e| e.to_str()).unwrap_or_default();
            if ext != "ldb" && ext != "log" {
                continue;
            }
            let Ok(b) = std::fs::read(&p) else {
                continue;
            };
            let mut pos = 0;
            while let Some(rel) = b[pos..]
                .windows(u_pat.len())
                .position(|w| w == u_pat.as_slice())
            {
                let idx = pos + rel + u_pat.len();
                pos = idx;
                let mut chars = Vec::new();
                for i in (0..64).step_by(2) {
                    if idx + i + 1 < b.len() {
                        chars.push((b[idx + i] as u16 | ((b[idx + i + 1] as u16) << 8)) as u32);
                    }
                }
                if chars.len() >= 32 {
                    let prefix = b"{\"version\":";
                    let cand: Vec<u32> = chars
                        .iter()
                        .take(prefix.len())
                        .zip(prefix.iter())
                        .map(|(c, p)| c ^ (*p as u32))
                        .collect();
                    if cand.iter().all(|x| (*x as u8 as char).is_ascii_hexdigit()) {
                        for (i, v) in cand.iter().enumerate() {
                            key[i] = Some(*v as u8 as char);
                        }
                        let suffix = b",\"list_recent\":[{\"";
                        if chars.len() >= 14 + suffix.len() {
                            let cand2: Vec<u32> = chars[14..14 + suffix.len()]
                                .iter()
                                .zip(suffix.iter())
                                .map(|(c, p)| c ^ (*p as u32))
                                .collect();
                            if cand2.iter().all(|x| (*x as u8 as char).is_ascii_hexdigit()) {
                                for (i, v) in cand2.iter().enumerate() {
                                    key[14 + i] = Some(*v as u8 as char);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let mut full_key = String::new();
    for k in key {
        match k {
            Some(c) => full_key.push(c),
            None => return "de039414865b856ea650d3305b1f387f".to_string(),
        }
    }
    full_key
}

/// Decrypt single official Zalo PC database bytes using PBKDF2-HMAC-SHA512 + AES-256-CBC (SQLCipher v4 profile).
pub fn try_decrypt_zalo_pc_database(bytes: &[u8]) -> Option<Vec<u8>> {
    let key = "de039414865b856ea650d3305b1f387f";
    decrypt_sqlcipher_bytes(bytes, key.as_bytes())
}

/// Decrypt SQLCipher v4 database pages with 80-byte reserve, 4096 page size, SHA-512 256k iterations.
pub fn decrypt_sqlcipher_bytes(bytes: &[u8], passphrase: &[u8]) -> Option<Vec<u8>> {
    use aes::cipher::{block_padding::NoPadding, BlockDecryptMut, KeyIvInit};

    type Aes256CbcDec = cbc::Decryptor<aes::Aes256>;

    if bytes.len() < 4096 {
        return None;
    }
    if bytes.starts_with(b"SQLite format 3\x00") {
        return Some(bytes.to_vec());
    }

    let salt = &bytes[0..16];
    // PBKDF2-HMAC-SHA512 256000 iterations -> 32-byte key
    let mut derived_key = [0u8; 32];
    pbkdf2_hmac_sha512(passphrase, salt, 256000, &mut derived_key);

    let page_size = 4096;
    let reserve = 80;
    let num_pages = bytes.len() / page_size;
    if num_pages == 0 {
        return None;
    }

    let mut out = Vec::with_capacity(bytes.len());
    for p in 0..num_pages {
        let page = &bytes[p * page_size..(p + 1) * page_size];
        let iv = &page[page_size - reserve..page_size - reserve + 16];
        let mut dec_buf;
        if p == 0 {
            dec_buf = page[16..page_size - reserve].to_vec();
            let decryptor = Aes256CbcDec::new((&derived_key).into(), iv.into());
            if decryptor
                .decrypt_padded_mut::<NoPadding>(&mut dec_buf)
                .is_err()
            {
                return None;
            }
            // Check SQLite magic page size (offset 0..2 in decrypted buffer)
            if dec_buf.len() < 16 || dec_buf[0] != 0x10 || dec_buf[1] != 0x00 {
                return None;
            }
            out.extend_from_slice(b"SQLite format 3\x00");
            out.extend_from_slice(&dec_buf);
            out.extend(std::iter::repeat(0u8).take(reserve));
        } else {
            dec_buf = page[0..page_size - reserve].to_vec();
            let decryptor = Aes256CbcDec::new((&derived_key).into(), iv.into());
            if decryptor
                .decrypt_padded_mut::<NoPadding>(&mut dec_buf)
                .is_err()
            {
                return None;
            }
            out.extend_from_slice(&dec_buf);
            out.extend(std::iter::repeat(0u8).take(reserve));
        }
    }
    Some(out)
}

fn pbkdf2_hmac_sha512(password: &[u8], salt: &[u8], iterations: u32, output: &mut [u8]) {
    use sha2::{Digest, Sha512};
    let mut k = [0u8; 128];
    if password.len() > 128 {
        let h = Sha512::digest(password);
        k[..64].copy_from_slice(&h);
    } else {
        k[..password.len()].copy_from_slice(password);
    }
    let mut i_pad = [0x36u8; 128];
    let mut o_pad = [0x5cu8; 128];
    for i in 0..128 {
        i_pad[i] ^= k[i];
        o_pad[i] ^= k[i];
    }
    let mut base_inner = Sha512::new();
    base_inner.update(&i_pad);
    let mut base_outer = Sha512::new();
    base_outer.update(&o_pad);

    let hmac = |data: &[u8]| -> [u8; 64] {
        let mut inner = base_inner.clone();
        inner.update(data);
        let inner_hash = inner.finalize();

        let mut outer = base_outer.clone();
        outer.update(&inner_hash);
        let mut res = [0u8; 64];
        res.copy_from_slice(&outer.finalize());
        res
    };

    let mut salt_and_i = Vec::with_capacity(salt.len() + 4);
    salt_and_i.extend_from_slice(salt);
    salt_and_i.extend_from_slice(&1u32.to_be_bytes());

    let mut u = hmac(&salt_and_i);
    let mut t = u;

    for _ in 1..iterations {
        u = hmac(&u);
        for j in 0..64 {
            t[j] ^= u[j];
        }
    }
    let len = output.len().min(64);
    output[..len].copy_from_slice(&t[..len]);
}

/// Decrypt message payload string using the 32-character XOR key.
pub fn decode_zalo_cipher_payload(raw: &str, key: &str) -> String {
    if raw.is_empty() || key.is_empty() {
        return raw.to_string();
    }
    let s = if let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) {
        if let Some(st) = val.as_str() {
            st.to_string()
        } else {
            raw.to_string()
        }
    } else {
        raw.to_string()
    };

    let key_chars: Vec<char> = key.chars().collect();
    let k_len = key_chars.len();
    let xored: String = s
        .chars()
        .enumerate()
        .map(|(i, c)| {
            let k = key_chars[i % k_len] as u32;
            let code = c as u32 ^ k;
            char::from_u32(code).unwrap_or(c)
        })
        .collect();

    let (text, _meta) = extract_zalo_message_text_and_meta(&xored, 1);
    text
}

fn decode_zalo_cipher_payload_with_meta(
    raw: &str,
    key: &str,
    mtype: i64,
) -> (String, serde_json::Map<String, serde_json::Value>) {
    if raw.is_empty() || key.is_empty() {
        return (raw.to_string(), serde_json::Map::new());
    }
    let s = if let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) {
        if let Some(st) = val.as_str() {
            st.to_string()
        } else {
            raw.to_string()
        }
    } else {
        raw.to_string()
    };
    let key_chars: Vec<char> = key.chars().collect();
    let k_len = key_chars.len();
    let xored: String = s
        .chars()
        .enumerate()
        .map(|(i, c)| {
            let k = key_chars[i % k_len] as u32;
            let code = c as u32 ^ k;
            char::from_u32(code).unwrap_or(c)
        })
        .collect();
    extract_zalo_message_text_and_meta(&xored, mtype)
}

/// Convert Zalo `.jxl` URLs (`/jxl/` ... `.jxl?jxlstatus=1`) to standard JPEG URLs (`/jpg/` ... `.jpg`)
/// matching `QWlH.toJPGUrl` in `compact-app-pc.js:8396800`.
pub fn jxl_to_jpg_url(url: &str) -> String {
    if !url.contains("/jxl/") || !url.contains(".jxl") {
        return url.to_string();
    }
    let without_flag = url
        .replace("?jxlstatus=1&", "?")
        .replace("&jxlstatus=1", "")
        .replace("?jxlstatus=1", "");
    if without_flag.contains("e2esession=") {
        return without_flag;
    }
    without_flag
        .replace("/jxl/", "/jpg/")
        .replace(".jxl", ".jpg")
}

fn extract_zalo_message_text_and_meta(
    xored: &str,
    mtype: i64,
) -> (String, serde_json::Map<String, serde_json::Value>) {
    let mut meta = serde_json::Map::new();
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(xored) {
        if let Some(inner) = val.as_str() {
            return (inner.to_string(), meta);
        }
        if let Some(arr) = val.as_array() {
            for item in arr {
                let title = item
                    .get("title")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_default();
                let desc = item
                    .get("description")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_default();
                let href = item
                    .get("href")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_default();
                let thumb = item
                    .get("thumb")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_default();
                if !title.is_empty() || !desc.is_empty() {
                    if !href.is_empty() {
                        meta.insert("link_url".into(), serde_json::json!(href));
                    }
                    if !title.is_empty() {
                        meta.insert("link_title".into(), serde_json::json!(title));
                    }
                    if !desc.is_empty() {
                        meta.insert("link_desc".into(), serde_json::json!(desc));
                    }
                    if !thumb.is_empty() {
                        meta.insert("link_thumb".into(), serde_json::json!(thumb));
                    }
                    let txt = if !title.is_empty() { title } else { desc };
                    return (txt.to_string(), meta);
                }
            }
        }
        if mtype == 4 || val.get("catId").is_some() {
            if let Some(sid) = val
                .get("id")
                .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
            {
                let cid = val
                    .get("catId")
                    .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
                    .unwrap_or(0);
                let st = val
                    .get("type")
                    .and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
                    .unwrap_or(7);
                meta.insert("stickerId".into(), serde_json::json!(sid));
                meta.insert("cateId".into(), serde_json::json!(cid));
                meta.insert("type".into(), serde_json::json!(st));
                return ("[Nhãn dán]".to_string(), meta);
            }
        }
        // Photo (msgType == 2)
        if mtype == 2 || val.get("oriUrl").is_some() || val.get("thumbUrl").is_some() {
            let ori = jxl_to_jpg_url(
                val.get("oriUrl")
                    .or_else(|| val.get("normalUrl"))
                    .and_then(|v| v.as_str())
                    .unwrap_or_default(),
            );
            let thumb = jxl_to_jpg_url(
                val.get("thumbUrl")
                    .or_else(|| val.get("oriUrl"))
                    .and_then(|v| v.as_str())
                    .unwrap_or_default(),
            );
            let title = val
                .get("title")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("[Hình ảnh]");
            if !ori.is_empty() {
                meta.insert("link_url".into(), serde_json::json!(ori));
            }
            if !thumb.is_empty() {
                meta.insert("link_thumb".into(), serde_json::json!(thumb));
            }
            meta.insert("link_title".into(), serde_json::json!(title));
            meta.insert("link_src".into(), serde_json::json!("Hình ảnh Zalo"));
            return (title.to_string(), meta);
        }
        // Call bubble or link/file (msgType == 6, 18, 19)
        if let Some(action) = val.get("action").and_then(|v| v.as_str()) {
            if action == "recommened.calltime" {
                return ("📞 Cuộc gọi thoại/video".to_string(), meta);
            } else if action == "recommened.misscall" {
                return ("📞 Cuộc gọi nhỡ".to_string(), meta);
            }
        }
        let href = val.get("href").and_then(|v| v.as_str()).unwrap_or_default();
        let title = val
            .get("title")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty() && *s != "sendBubbleMessage")
            .unwrap_or_default();
        let desc = val
            .get("description")
            .or_else(|| val.get("desc"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty() && *s != "Cuộc gọi")
            .unwrap_or_default();
        let thumb = val
            .get("thumb")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        if !href.is_empty() {
            meta.insert("link_url".into(), serde_json::json!(href));
        }
        if !title.is_empty() {
            meta.insert("link_title".into(), serde_json::json!(title));
        }
        if !desc.is_empty() {
            meta.insert("link_desc".into(), serde_json::json!(desc));
        }
        if !thumb.is_empty() {
            meta.insert("link_thumb".into(), serde_json::json!(thumb));
        }
        if !title.is_empty() {
            return (title.to_string(), meta);
        }
        if !desc.is_empty() {
            return (desc.to_string(), meta);
        }
        if !href.is_empty() {
            return (href.to_string(), meta);
        }
        if val.get("params").is_some() && val.get("childnumber").is_some() {
            return ("📢 Thông báo hệ thống Zalo".to_string(), meta);
        }
    }
    (xored.to_string(), meta)
}

fn import_official_zalo_pc_db(
    src_conn: &Connection,
    dst: &mut MessageStore,
    file_path: &std::path::Path,
    report: &mut ImportReport,
) -> Result<()> {
    let stem = file_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("import_pc");
    let cipher_key = "de039414865b856ea650d3305b1f387f";
    import_message_table(
        src_conn,
        dst,
        stem,
        stem,
        stem.starts_with('g'),
        cipher_key,
        report,
    )
}
