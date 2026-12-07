//! Scheduled message delivery (`Hẹn giờ gửi tin nhắn` & `Nhắc hẹn`, #38, #24).
//!
//! Persists scheduled messages in SQLite (`zalo_history.db`, table `scheduled_messages`)
//! so pending deliveries survive application restarts. The background worker polls
//! [`claim_due_scheduled_messages`] and dispatches due items through `chat::send_message`.

use anyhow::Result;
use chrono::{Datelike, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Timelike};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

pub const DEFAULT_DB_PATH: &str = "zalo_history.db";

/// Maximum duration allowed for a single scheduled message outbound send request before failing
/// the claim locally. Strictly shorter than [`FOREIGN_STALE_CLAIM_SECS`].
pub const SCHEDULED_SEND_TIMEOUT_SECS: u64 = 90;

/// Minimum claim age in seconds before another worker may treat an active `'sending'` claim as
/// stale and recover it (`FOREIGN_STALE_CLAIM_SECS > 3 * SCHEDULED_SEND_TIMEOUT_SECS`).
pub const FOREIGN_STALE_CLAIM_SECS: i64 = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchedulePreset {
    In15Minutes,
    In1Hour,
    Today18h,
    Tomorrow08h,
}

impl SchedulePreset {
    pub fn label(self) -> &'static str {
        match self {
            Self::In15Minutes => "Sau 15 phút",
            Self::In1Hour => "Sau 1 giờ",
            Self::Today18h => "Chiều tối nay (18:00)",
            Self::Tomorrow08h => "Sáng mai (08:00)",
        }
    }

    pub fn resolve_unix_ts(self, now_ts: i64) -> i64 {
        compute_preset_timestamp(now_ts, self)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScheduledMessage {
    pub id: i64,
    pub thread_id: String,
    pub thread_name: String,
    pub is_group: bool,
    pub text: String,
    /// Target delivery time in Unix epoch seconds.
    pub deliver_at: i64,
    /// Creation time in Unix epoch seconds.
    pub created_at: i64,
    /// `'pending'`, `'sending'`, `'sent'`, `'cancelled'`, `'failed'`.
    pub status: String,
    pub error_msg: String,
}

fn open_scheduler_db(db_path: &str) -> Result<Connection> {
    let conn = if db_path == ":memory:" {
        Connection::open_in_memory()?
    } else {
        Connection::open(db_path)?
    };
    conn.busy_timeout(std::time::Duration::from_millis(5000))?;
    init_scheduler_schema(&conn)?;
    Ok(conn)
}

fn run_immediate_tx<T, F>(conn: &Connection, f: F) -> Result<T>
where
    F: FnOnce(&Connection) -> Result<T>,
{
    conn.execute_batch("BEGIN IMMEDIATE")?;
    match f(conn) {
        Ok(val) => {
            if let Err(commit_err) = conn.execute_batch("COMMIT") {
                let _ = conn.execute_batch("ROLLBACK");
                return Err(commit_err.into());
            }
            Ok(val)
        }
        Err(err) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(err)
        }
    }
}

/// Initialize the `scheduled_messages` SQLite schema, index, and additive columns (`claim_owner`,
/// `claim_at`, `recovered_from_foreign`) idempotently inside a `BEGIN IMMEDIATE` transaction.
///
/// Inner schema initialization helper for callers that already hold an active `BEGIN IMMEDIATE` transaction.
///
/// # Errors
/// Returns an error if creating the table/index or altering missing columns fails.
pub(crate) fn init_scheduler_schema_in_tx(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS scheduled_messages (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            thread_id TEXT NOT NULL,
            thread_name TEXT NOT NULL DEFAULT '',
            is_group INTEGER NOT NULL DEFAULT 0,
            text TEXT NOT NULL,
            deliver_at INTEGER NOT NULL,
            created_at INTEGER NOT NULL,
            status TEXT NOT NULL DEFAULT 'pending',
            error_msg TEXT NOT NULL DEFAULT '',
            claim_owner TEXT NOT NULL DEFAULT '',
            claim_at INTEGER NOT NULL DEFAULT 0,
            recovered_from_foreign INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS idx_sched_status_deliver
            ON scheduled_messages(status, deliver_at);",
    )?;
    let mut has_claim_owner = false;
    let mut has_claim_at = false;
    let mut has_recovered_from_foreign = false;
    {
        let mut stmt = conn.prepare("PRAGMA table_info(scheduled_messages)")?;
        let cols = stmt.query_map([], |row| row.get::<_, String>(1))?;
        for col in cols.flatten() {
            if col == "claim_owner" {
                has_claim_owner = true;
            } else if col == "claim_at" {
                has_claim_at = true;
            } else if col == "recovered_from_foreign" {
                has_recovered_from_foreign = true;
            }
        }
    }
    if !has_claim_owner {
        conn.execute_batch(
            "ALTER TABLE scheduled_messages ADD COLUMN claim_owner TEXT NOT NULL DEFAULT '';",
        )?;
    }
    if !has_claim_at {
        conn.execute_batch(
            "ALTER TABLE scheduled_messages ADD COLUMN claim_at INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    if !has_recovered_from_foreign {
        conn.execute_batch(
            "ALTER TABLE scheduled_messages ADD COLUMN recovered_from_foreign INTEGER NOT NULL DEFAULT 0;",
        )?;
    }
    Ok(())
}

/// # Errors
/// Returns an error if creating the table/index or altering missing columns fails.
pub fn init_scheduler_schema(conn: &Connection) -> Result<()> {
    run_immediate_tx(conn, init_scheduler_schema_in_tx)
}

/// Compute a target Unix timestamp (seconds) from a quick preset relative to `now_ts`.
pub fn compute_preset_timestamp(now_ts: i64, preset: SchedulePreset) -> i64 {
    match preset {
        SchedulePreset::In15Minutes => now_ts + 15 * 60,
        SchedulePreset::In1Hour => now_ts + 60 * 60,
        SchedulePreset::Today18h => {
            if let Some(dt) = Local.timestamp_opt(now_ts, 0).single() {
                let date = dt.date_naive();
                if let Some(target_naive) = date.and_hms_opt(18, 0, 0) {
                    if let Some(target_dt) = Local.from_local_datetime(&target_naive).single() {
                        let ts = target_dt.timestamp();
                        if ts > now_ts + 60 {
                            return ts;
                        }
                    }
                }
                // If past 18:00 today, schedule for 21:00 today or 18:00 tomorrow
                if dt.hour() < 21 {
                    if let Some(t21) = date.and_hms_opt(21, 0, 0) {
                        if let Some(dt21) = Local.from_local_datetime(&t21).single() {
                            if dt21.timestamp() > now_ts + 60 {
                                return dt21.timestamp();
                            }
                        }
                    }
                }
                if let Some(next_day) = date.succ_opt() {
                    if let Some(t18) = next_day.and_hms_opt(18, 0, 0) {
                        if let Some(dt18) = Local.from_local_datetime(&t18).single() {
                            return dt18.timestamp();
                        }
                    }
                }
            }
            now_ts + 3 * 3600
        }
        SchedulePreset::Tomorrow08h => {
            if let Some(dt) = Local.timestamp_opt(now_ts, 0).single() {
                let date = dt.date_naive();
                if let Some(next_day) = date.succ_opt() {
                    if let Some(t08) = next_day.and_hms_opt(8, 0, 0) {
                        if let Some(dt08) = Local.from_local_datetime(&t08).single() {
                            return dt08.timestamp();
                        }
                    }
                }
            }
            now_ts + 12 * 3600
        }
    }
}

/// Parse user-entered schedule time (`+15m`, `+2h`, `HH:MM`, `DD/MM/YYYY HH:MM`, `YYYY-MM-DD HH:MM`).
pub fn parse_custom_schedule_input(input: &str, now_ts: i64) -> Result<i64, String> {
    let s = input.trim();
    if s.is_empty() {
        return Err(
            "Vui lòng nhập thời gian hẹn giờ (ví dụ: 08:00, +30m, 2026-12-31 09:30)".into(),
        );
    }
    if let Some(rest) = s.strip_prefix('+') {
        let rest = rest.trim();
        if let Some(mins) = rest.strip_suffix('m').or_else(|| rest.strip_suffix("ph")) {
            let n: i64 = mins
                .trim()
                .parse()
                .map_err(|_| "Số phút không hợp lệ (ví dụ: +15m)".to_string())?;
            if n <= 0 {
                return Err("Thời gian hẹn giờ phải lớn hơn thời điểm hiện tại".into());
            }
            return Ok(now_ts + n * 60);
        }
        if let Some(hours) = rest.strip_suffix('h').or_else(|| rest.strip_suffix('g')) {
            let n: i64 = hours
                .trim()
                .parse()
                .map_err(|_| "Số giờ không hợp lệ (ví dụ: +2h)".to_string())?;
            if n <= 0 {
                return Err("Thời gian hẹn giờ phải lớn hơn thời điểm hiện tại".into());
            }
            return Ok(now_ts + n * 3600);
        }
    }

    let now_local = Local
        .timestamp_opt(now_ts, 0)
        .single()
        .ok_or_else(|| "Không xác định được múi giờ hệ thống".to_string())?;

    // Try full datetime formats first (including `%H:%M · %d/%m/%Y` emitted by `format_schedule_time`)
    let rel_cand = s.strip_prefix('+').unwrap_or(s).trim();
    if let Some(secs) = rel_cand.strip_suffix('s') {
        if let Ok(n) = secs.trim().parse::<i64>() {
            if n <= 0 {
                return Err("Thời gian hẹn giờ phải lớn hơn thời điểm hiện tại".into());
            }
            return Ok(now_ts + n);
        }
    }
    if let Some(mins) = rel_cand
        .strip_suffix("ph")
        .or_else(|| rel_cand.strip_suffix('p'))
        .or_else(|| rel_cand.strip_suffix('m'))
    {
        if let Ok(n) = mins.trim().parse::<i64>() {
            if n <= 0 {
                return Err("Thời gian hẹn giờ phải lớn hơn thời điểm hiện tại".into());
            }
            return Ok(now_ts + n * 60);
        }
    }
    if let Some(hours) = rel_cand
        .strip_suffix('h')
        .or_else(|| rel_cand.strip_suffix('g'))
    {
        if let Ok(n) = hours.trim().parse::<i64>() {
            if n <= 0 {
                return Err("Thời gian hẹn giờ phải lớn hơn thời điểm hiện tại".into());
            }
            return Ok(now_ts + n * 3600);
        }
    }
    for fmt in [
        "%Y-%m-%d %H:%M",
        "%Y-%m-%d %H:%M:%S",
        "%d/%m/%Y %H:%M",
        "%d/%m/%Y %H:%M:%S",
        "%d-%m-%Y %H:%M",
        "%H:%M · %d/%m/%Y",
        "%H:%M %d/%m/%Y",
    ] {
        if let Ok(ndt) = NaiveDateTime::parse_from_str(s, fmt) {
            if let Some(ldt) = Local.from_local_datetime(&ndt).single() {
                let ts = ldt.timestamp();
                if ts <= now_ts {
                    return Err("Thời điểm hẹn giờ phải nằm trong tương lai".into());
                }
                return Ok(ts);
            }
        }
    }

    // Try `DD/MM HH:MM` (current year)
    if let Some((dpart, tpart)) = s.split_once(' ') {
        if let Some((dd, mm)) = dpart.split_once('/') {
            if dd.split('/').count() == 1 && mm.split('/').count() == 1 {
                if let (Ok(d), Ok(m)) = (dd.trim().parse::<u32>(), mm.trim().parse::<u32>()) {
                    if let Ok(nt) = NaiveTime::parse_from_str(tpart.trim(), "%H:%M") {
                        if let Some(nd) = NaiveDate::from_ymd_opt(now_local.year(), m, d) {
                            let ndt = nd.and_time(nt);
                            if let Some(ldt) = Local.from_local_datetime(&ndt).single() {
                                let ts = ldt.timestamp();
                                if ts > now_ts {
                                    return Ok(ts);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Try `HH:MM` (today if in future, else tomorrow)
    for tfmt in ["%H:%M", "%H:%M:%S"] {
        if let Ok(nt) = NaiveTime::parse_from_str(s, tfmt) {
            let today = now_local.date_naive();
            let ndt = today.and_time(nt);
            if let Some(ldt) = Local.from_local_datetime(&ndt).single() {
                if ldt.timestamp() > now_ts {
                    return Ok(ldt.timestamp());
                }
            }
            if let Some(tomorrow) = today.succ_opt() {
                let ndt_tom = tomorrow.and_time(nt);
                if let Some(ldt_tom) = Local.from_local_datetime(&ndt_tom).single() {
                    return Ok(ldt_tom.timestamp());
                }
            }
        }
    }

    Err("Định dạng thời gian không hợp lệ. Hỗ trợ: HH:MM (vd 08:00), DD/MM/YYYY HH:MM, YYYY-MM-DD HH:MM, hoặc +30m / +2h".into())
}

/// Format a scheduled delivery timestamp in local civil time (`HH:MM · DD/MM/YYYY`).
pub fn format_schedule_time(deliver_at: i64) -> String {
    if let Some(dt) = Local.timestamp_opt(deliver_at, 0).single() {
        dt.format("%H:%M · %d/%m/%Y").to_string()
    } else {
        format!("{deliver_at}")
    }
}
/// Nhãn mốc nhắc tương đối ("15 phút nữa · HH:MM · DD/MM/YYYY") cho modal nhắc tin (WaveA1).
/// Quá khứ → "tới hạn". Không dep mới, chỉ dùng `chrono::Local`.
pub fn format_reminder_time(due_at: i64, now_ts: i64) -> String {
    let when = format_schedule_time(due_at);
    let delta = due_at.saturating_sub(now_ts);
    if delta <= 0 {
        return format!("tới hạn · {when}");
    }
    let rel = if delta < 3600 {
        format!("{} phút nữa", (delta + 59) / 60)
    } else if delta < 86_400 {
        let h = delta / 3600;
        let m = (delta % 3600) / 60;
        if m == 0 {
            format!("{h} giờ nữa")
        } else {
            format!("{h} giờ {m} phút nữa")
        }
    } else {
        format!("{} ngày nữa", delta / 86_400)
    };
    format!("{rel} · {when}")
}

/// Insert a new scheduled message into SQLite.
pub fn schedule_message(
    db_path: &str,
    thread_id: &str,
    thread_name: &str,
    is_group: bool,
    text: &str,
    deliver_at: i64,
    now_ts: i64,
) -> Result<ScheduledMessage> {
    validate_scheduled_message(thread_id, text, deliver_at, now_ts)?;
    let conn = open_scheduler_db(db_path)?;
    insert_scheduled_message(
        &conn,
        thread_id,
        thread_name,
        is_group,
        text,
        deliver_at,
        now_ts,
    )
}

pub(crate) fn validate_scheduled_message(
    thread_id: &str,
    text: &str,
    deliver_at: i64,
    now_ts: i64,
) -> Result<()> {
    if text.trim().is_empty() {
        anyhow::bail!("Nội dung tin nhắn hẹn giờ không được để trống");
    }
    if thread_id.trim().is_empty() {
        anyhow::bail!("Thiếu định danh hội thoại (thread_id)");
    }
    if deliver_at <= now_ts {
        anyhow::bail!("Thời điểm phát tin phải lớn hơn thời gian hiện tại");
    }
    Ok(())
}

pub(crate) fn insert_scheduled_message(
    conn: &Connection,
    thread_id: &str,
    thread_name: &str,
    is_group: bool,
    text: &str,
    deliver_at: i64,
    now_ts: i64,
) -> Result<ScheduledMessage> {
    let trimmed = text.trim();
    conn.execute(
        "INSERT INTO scheduled_messages (thread_id, thread_name, is_group, text, deliver_at, created_at, status, error_msg)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', '')",
        params![
            thread_id,
            thread_name,
            if is_group { 1 } else { 0 },
            trimmed,
            deliver_at,
            now_ts,
        ],
    )?;
    let id = conn.last_insert_rowid();
    Ok(ScheduledMessage {
        id,
        thread_id: thread_id.to_string(),
        thread_name: thread_name.to_string(),
        is_group,
        text: trimmed.to_string(),
        deliver_at,
        created_at: now_ts,
        status: "pending".into(),
        error_msg: String::new(),
    })
}

/// List all pending (or failed) scheduled messages, optionally filtered by `thread_id`.
pub fn list_pending_scheduled(
    db_path: &str,
    thread_id: Option<&str>,
) -> Result<Vec<ScheduledMessage>> {
    let conn = Connection::open(db_path)?;
    list_pending_scheduled_on(&conn, thread_id)
}

pub(crate) fn list_pending_scheduled_on(
    conn: &Connection,
    thread_id: Option<&str>,
) -> Result<Vec<ScheduledMessage>> {
    let has_table: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'scheduled_messages')",
        [],
        |row| row.get(0),
    )?;
    if !has_table {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    if let Some(tid) = thread_id {
        let mut stmt = conn.prepare(
            "SELECT id, thread_id, thread_name, is_group, text, deliver_at, created_at, status, error_msg
             FROM scheduled_messages
             WHERE thread_id = ?1 AND status IN ('pending', 'sending', 'failed')
             ORDER BY deliver_at ASC, id ASC",
        )?;
        let rows = stmt.query_map(params![tid], map_scheduled_row)?;
        for r in rows {
            out.push(r?);
        }
    } else {
        let mut stmt = conn.prepare(
            "SELECT id, thread_id, thread_name, is_group, text, deliver_at, created_at, status, error_msg
             FROM scheduled_messages
             WHERE status IN ('pending', 'sending', 'failed')
             ORDER BY deliver_at ASC, id ASC",
        )?;
        let rows = stmt.query_map([], map_scheduled_row)?;
        for r in rows {
            out.push(r?);
        }
    }
    Ok(out)
}

fn map_scheduled_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ScheduledMessage> {
    let is_group_i: i64 = row.get(3).unwrap_or(0);
    Ok(ScheduledMessage {
        id: row.get(0)?,
        thread_id: row.get(1)?,
        thread_name: row.get(2).unwrap_or_default(),
        is_group: is_group_i != 0,
        text: row.get(4)?,
        deliver_at: row.get(5)?,
        created_at: row.get(6).unwrap_or(0),
        status: row.get(7).unwrap_or_else(|_| "pending".into()),
        error_msg: row.get(8).unwrap_or_default(),
    })
}

/// Update text and/or delivery timestamp of a pending or own-failed scheduled message (#38).
/// Rejects editing a `'failed'` row recovered from a foreign worker to avoid duplicate sends if
/// that remote send actually completed or is still completing.
///
/// # Errors
/// Returns an error if text is empty, opening/committing SQLite fails, or the message was
/// recovered from a foreign worker in flight.
pub fn update_scheduled_message(
    db_path: &str,
    id: i64,
    new_text: &str,
    new_deliver_at: i64,
) -> Result<bool> {
    let trimmed = new_text.trim();
    if trimmed.is_empty() {
        anyhow::bail!("Nội dung tin nhắn hẹn giờ không được để trống");
    }
    let conn = open_scheduler_db(db_path)?;
    run_immediate_tx(&conn, |conn| {
        let mut stmt = conn.prepare(
            "SELECT status, recovered_from_foreign FROM scheduled_messages WHERE id = ?1",
        )?;
        let mut rows = stmt.query_map(params![id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1).unwrap_or(0)))
        })?;
        let Some(row_res) = rows.next() else {
            return Ok(false);
        };
        let (status, recovered_from_foreign) = row_res?;
        drop(rows);
        drop(stmt);

        if status == "failed" && recovered_from_foreign != 0 {
            anyhow::bail!(
                "Tin nhắn hẹn giờ này được khôi phục từ tiến trình khác đang gửi nên không thể sửa trực tiếp để tránh gửi trùng — hãy kiểm tra hội thoại, hủy mục này và tạo lịch mới nếu cần"
            );
        }
        let updated = conn.execute(
            "UPDATE scheduled_messages
             SET text = ?1, deliver_at = ?2, status = 'pending', error_msg = '', recovered_from_foreign = 0
             WHERE id = ?3 AND (status = 'pending' OR (status = 'failed' AND recovered_from_foreign = 0))",
            params![trimmed, new_deliver_at, id],
        )?;
        Ok(updated > 0)
    })
}

/// Outcome of [`cancel_scheduled_message_scoped`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CancelScheduledOutcome {
    Cancelled(String),
    NotFound,
    Disallowed(String),
    AlreadyInFlightOrSent,
}

/// Cancel and remove a scheduled message before dispatch begins (#38), returning a detailed outcome.
///
/// # Errors
/// Returns an error if opening or committing the scheduler SQLite transaction fails.
pub fn cancel_scheduled_message_detailed(db_path: &str, id: i64) -> Result<CancelScheduledOutcome> {
    cancel_scheduled_message_scoped(db_path, id, |_| true)
}

/// Cancel and remove a scheduled message before dispatch begins (#38).
pub fn cancel_scheduled_message(db_path: &str, id: i64) -> Result<bool> {
    let conn = open_scheduler_db(db_path)?;
    cancel_scheduled_message_on(&conn, id)
}

pub(crate) fn cancel_scheduled_message_on(conn: &Connection, id: i64) -> Result<bool> {
    let changed = conn.execute(
        "DELETE FROM scheduled_messages WHERE id = ?1 AND status IN ('pending', 'failed')",
        params![id],
    )?;
    Ok(changed > 0)
}

/// Atomically cancel a pending or failed scheduled message only if `allow_thread(&thread_id)` passes
/// and dispatch has not already started (`status != 'sending'`, `'sent'`, or `'delivered_pending_delete'`).
///
/// # Errors
/// Returns an error if opening or committing the scheduler SQLite transaction fails.
pub fn cancel_scheduled_message_scoped<F>(
    db_path: &str,
    id: i64,
    mut allow_thread: F,
) -> Result<CancelScheduledOutcome>
where
    F: FnMut(&str) -> bool,
{
    cancel_scheduled_message_scoped_typed(db_path, id, |tid, _| allow_thread(tid))
}

/// Type-aware variant of [`cancel_scheduled_message_scoped`] passing `(thread_id, is_group)` to
/// `allow_thread` so `--thread` bindings isolate direct and group IDs cleanly.
///
/// # Errors
/// Returns an error if opening or committing the scheduler SQLite transaction fails.
pub(crate) fn cancel_scheduled_message_scoped_typed_on<F>(
    conn: &Connection,
    id: i64,
    mut allow_thread: F,
) -> Result<CancelScheduledOutcome>
where
    F: FnMut(&str, bool) -> bool,
{
    let mut stmt =
        conn.prepare("SELECT thread_id, is_group, status FROM scheduled_messages WHERE id = ?1")?;
    let mut rows = stmt.query_map(params![id], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)? != 0,
            row.get::<_, String>(2)?,
        ))
    })?;
    let Some(row_res) = rows.next() else {
        return Ok(CancelScheduledOutcome::NotFound);
    };
    let (thread_id, is_group, status) = row_res?;
    drop(rows);
    drop(stmt);

    if !allow_thread(&thread_id, is_group) {
        return Ok(CancelScheduledOutcome::Disallowed(thread_id));
    }
    if matches!(
        status.as_str(),
        "sending" | "sent" | "delivered_pending_delete"
    ) {
        return Ok(CancelScheduledOutcome::AlreadyInFlightOrSent);
    }
    let changed = conn.execute(
        "DELETE FROM scheduled_messages WHERE id = ?1 AND status IN ('pending', 'failed')",
        params![id],
    )?;
    if changed > 0 {
        Ok(CancelScheduledOutcome::Cancelled(thread_id))
    } else {
        Ok(CancelScheduledOutcome::AlreadyInFlightOrSent)
    }
}

pub fn cancel_scheduled_message_scoped_typed<F>(
    db_path: &str,
    id: i64,
    allow_thread: F,
) -> Result<CancelScheduledOutcome>
where
    F: FnMut(&str, bool) -> bool,
{
    let conn = open_scheduler_db(db_path)?;
    run_immediate_tx(&conn, |conn| {
        cancel_scheduled_message_scoped_typed_on(conn, id, allow_thread)
    })
}

/// Atomically claim all scheduled messages whose `deliver_at <= now_ts` and `status = 'pending'`.
pub fn claim_due_scheduled_messages(db_path: &str, now_ts: i64) -> Result<Vec<ScheduledMessage>> {
    let conn = open_scheduler_db(db_path)?;
    run_immediate_tx(&conn, |conn| {
        let mut stmt = conn.prepare(
            "SELECT id, thread_id, thread_name, is_group, text, deliver_at, created_at, status, error_msg
             FROM scheduled_messages
             WHERE status = 'pending' AND deliver_at <= ?1
             ORDER BY deliver_at ASC, id ASC",
        )?;
        let rows = stmt.query_map(params![now_ts], map_scheduled_row)?;
        let mut due = Vec::new();
        for r in rows {
            due.push(r?);
        }
        for item in &due {
            conn.execute(
                "UPDATE scheduled_messages SET status = 'sending', claim_owner = 'gui', claim_at = ?1, recovered_from_foreign = 0 WHERE id = ?2",
                params![now_ts, item.id],
            )?;
        }
        Ok(due)
    })
}

/// Atomically claim the next due `'pending'` message permitted by `allow_thread`, recording
/// `owner` and `now_ts` so excluded threads remain untouched for other workers.
///
/// # Errors
/// Returns an error if opening or committing the scheduler SQLite transaction fails.
pub fn claim_next_due_scheduled_message_scoped<F>(
    db_path: &str,
    now_ts: i64,
    owner: &str,
    mut allow_thread: F,
) -> Result<Option<ScheduledMessage>>
where
    F: FnMut(&str) -> bool,
{
    claim_next_due_scheduled_message_scoped_typed(db_path, now_ts, owner, |tid, _| {
        allow_thread(tid)
    })
}

/// Type-aware variant of [`claim_next_due_scheduled_message_scoped`] passing `(thread_id, is_group)`.
///
/// # Errors
/// Returns an error if opening or committing the scheduler SQLite transaction fails.
pub fn claim_next_due_scheduled_message_scoped_typed<F>(
    db_path: &str,
    now_ts: i64,
    owner: &str,
    mut allow_thread: F,
) -> Result<Option<ScheduledMessage>>
where
    F: FnMut(&str, bool) -> bool,
{
    let conn = open_scheduler_db(db_path)?;
    run_immediate_tx(&conn, |conn| {
        let mut stmt = conn.prepare(
            "SELECT id, thread_id, thread_name, is_group, text, deliver_at, created_at, status, error_msg
             FROM scheduled_messages
             WHERE status = 'pending' AND deliver_at <= ?1
             ORDER BY deliver_at ASC, id ASC",
        )?;
        let rows = stmt.query_map(params![now_ts], map_scheduled_row)?;
        let mut chosen = None;
        for r in rows {
            let item = r?;
            if allow_thread(&item.thread_id, item.is_group) {
                chosen = Some(item);
                break;
            }
        }
        drop(stmt);
        if let Some(mut item) = chosen {
            let updated = conn.execute(
                "UPDATE scheduled_messages
                 SET status = 'sending', claim_owner = ?1, claim_at = ?2, recovered_from_foreign = 0
                 WHERE id = ?3 AND status = 'pending'",
                params![owner, now_ts, item.id],
            )?;
            if updated > 0 {
                item.status = "sending".into();
                return Ok(Some(item));
            }
        }
        Ok(None)
    })
}

/// Return a claimed `'sending'` row back to `'pending'` if `owner` has not yet dispatched it
/// (for instance, when the active account changed before sending).
///
/// # Errors
/// Returns an error if updating SQLite fails.
pub fn release_claimed_scheduled_message(db_path: &str, id: i64, owner: &str) -> Result<bool> {
    let conn = open_scheduler_db(db_path)?;
    let updated = conn.execute(
        "UPDATE scheduled_messages
         SET status = 'pending', claim_owner = '', claim_at = 0
         WHERE id = ?1 AND status = 'sending' AND claim_owner = ?2",
        params![id, owner],
    )?;
    Ok(updated > 0)
}

/// Mark a claimed or unreconciled scheduled message as sent and remove it from the active queue
/// without touching unrelated `'pending'` rows or own-recovered `'failed'` rows.
///
/// # Errors
/// Returns an error if deleting from SQLite fails.
pub fn mark_scheduled_sent(db_path: &str, id: i64) -> Result<()> {
    let conn = open_scheduler_db(db_path)?;
    conn.execute(
        "DELETE FROM scheduled_messages
         WHERE id = ?1 AND (status IN ('sending', 'delivered_pending_delete') OR (status = 'failed' AND recovered_from_foreign = 1))",
        params![id],
    )?;
    Ok(())
}

/// Mark a claimed scheduled message owned by `owner` as sent (removing it from the queue),
/// or clean up a foreign-recovered `'failed'` row if another worker recovered the claim just before
/// delivery completed. Returns `Ok(false)` if the row is no longer eligible (for example, already deleted).
///
/// # Errors
/// Returns an error if deleting from SQLite fails.
pub fn mark_scheduled_sent_for_owner(db_path: &str, id: i64, owner: &str) -> Result<bool> {
    let conn = open_scheduler_db(db_path)?;
    let deleted = conn.execute(
        "DELETE FROM scheduled_messages
         WHERE id = ?1 AND ((status = 'sending' AND (claim_owner = ?2 OR claim_owner = ''))
            OR status = 'delivered_pending_delete'
            OR (status = 'failed' AND recovered_from_foreign = 1))",
        params![id, owner],
    )?;
    Ok(deleted > 0)
}

/// Record failure on an active `'sending'` scheduled message so the user can see the error and
/// retry or edit, leaving `'pending'` or already recovered rows untouched.
///
/// # Errors
/// Returns an error if updating SQLite fails.
pub fn mark_scheduled_failed(db_path: &str, id: i64, err: &str) -> Result<()> {
    let conn = open_scheduler_db(db_path)?;
    conn.execute(
        "UPDATE scheduled_messages
         SET status = 'failed', error_msg = ?1, claim_owner = '', claim_at = 0, recovered_from_foreign = 0
         WHERE id = ?2 AND status = 'sending'",
        params![err, id],
    )?;
    Ok(())
}

/// Record failure on an active `'sending'` scheduled message still owned by `owner` (or unowned),
/// avoiding clobbering state if another worker already recovered the row.
///
/// # Errors
/// Returns an error if updating SQLite fails.
pub fn mark_scheduled_failed_for_owner(
    db_path: &str,
    id: i64,
    owner: &str,
    err: &str,
) -> Result<bool> {
    let conn = open_scheduler_db(db_path)?;
    let updated = conn.execute(
        "UPDATE scheduled_messages
         SET status = 'failed', error_msg = ?1, claim_owner = '', claim_at = 0, recovered_from_foreign = 0
         WHERE id = ?2 AND status = 'sending' AND (claim_owner = ?3 OR claim_owner = '')",
        params![err, id, owner],
    )?;
    Ok(updated > 0)
}

/// Mark a confirmed remote delivery whose local DELETE transiently failed as `'delivered_pending_delete'`
/// so scheduler retries remove it cleanly without re-sending or exposing it as `'failed'`.
///
/// # Errors
/// Returns an error if updating SQLite fails.
pub fn mark_scheduled_delivered_unreconciled(db_path: &str, id: i64, err: &str) -> Result<()> {
    let conn = open_scheduler_db(db_path)?;
    conn.execute(
        "UPDATE scheduled_messages
         SET status = 'delivered_pending_delete', error_msg = ?1, claim_owner = '', claim_at = 0
         WHERE id = ?2 AND (status IN ('sending', 'delivered_pending_delete') OR (status = 'failed' AND recovered_from_foreign = 1))",
        params![err, id],
    )?;
    Ok(())
}

/// Remove any `'delivered_pending_delete'` rows left over from an earlier confirmed delivery whose
/// local DELETE failed transiently.
///
/// # Errors
/// Returns an error if deleting from SQLite fails.
pub fn cleanup_delivered_pending_delete(db_path: &str) -> Result<usize> {
    let conn = open_scheduler_db(db_path)?;
    let deleted = conn.execute(
        "DELETE FROM scheduled_messages WHERE status = 'delivered_pending_delete'",
        [],
    )?;
    Ok(deleted)
}

/// Transition any stale `'sending'` rows left behind by an abrupt GUI process exit (or unowned
/// claims) to `'failed'`, while never reclaiming claims owned by foreign MCP workers.
///
/// # Errors
/// Returns an error if opening or committing the scheduler SQLite transaction fails.
pub fn recover_stale_sending_messages(db_path: &str) -> Result<usize> {
    recover_stale_sending_messages_for_owner(db_path, "gui", 0, |_| true)
}

/// Recover interrupted `'sending'` rows owned by `owner`, unowned (`''`), or (when `stale_before_ts > 0`)
/// older than `stale_before_ts` whose thread is permitted by `allow_thread`, marking them `'failed'`
/// without auto-resending and tagging foreign-recovered rows with `recovered_from_foreign = 1`.
///
/// # Errors
/// Returns an error if opening or committing the scheduler SQLite transaction fails.
pub fn recover_stale_sending_messages_for_owner<F>(
    db_path: &str,
    owner: &str,
    stale_before_ts: i64,
    mut allow_thread: F,
) -> Result<usize>
where
    F: FnMut(&str) -> bool,
{
    recover_stale_sending_messages_for_owner_typed(db_path, owner, stale_before_ts, |tid, _| {
        allow_thread(tid)
    })
}

/// Type-aware variant of [`recover_stale_sending_messages_for_owner`] passing `(thread_id, is_group)`.
///
/// # Errors
/// Returns an error if opening or committing the scheduler SQLite transaction fails.
pub fn recover_stale_sending_messages_for_owner_typed<F>(
    db_path: &str,
    owner: &str,
    stale_before_ts: i64,
    mut allow_thread: F,
) -> Result<usize>
where
    F: FnMut(&str, bool) -> bool,
{
    let conn = open_scheduler_db(db_path)?;
    run_immediate_tx(&conn, |conn| {
        let mut stmt = conn.prepare(
            "SELECT id, thread_id, is_group, claim_owner
             FROM scheduled_messages
             WHERE status = 'sending'
               AND (claim_owner = ?1 OR claim_owner = '' OR (?2 > 0 AND claim_at > 0 AND claim_at <= ?2))",
        )?;
        let rows = stmt.query_map(params![owner, stale_before_ts], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)? != 0,
                row.get::<_, String>(3).unwrap_or_default(),
            ))
        })?;
        let mut targets = Vec::new();
        for r in rows {
            let (id, tid, is_group, claim_owner) = r?;
            if allow_thread(&tid, is_group) {
                let from_foreign: i64 = if !claim_owner.is_empty() && claim_owner != owner {
                    1
                } else {
                    0
                };
                targets.push((id, from_foreign));
            }
        }
        drop(stmt);
        let mut updated = 0usize;
        for (id, from_foreign) in targets {
            let n = conn.execute(
                "UPDATE scheduled_messages
                 SET status = 'failed', error_msg = ?1, claim_owner = '', claim_at = 0, recovered_from_foreign = ?2
                 WHERE id = ?3 AND status = 'sending'",
                params![
                    "Tiến trình trước đã ngắt giữa chừng khi đang gửi — vui lòng kiểm tra trước khi gửi lại",
                    from_foreign,
                    id
                ],
            )?;
            updated += n;
        }
        Ok(updated)
    })
}

/// Periodically recover aged foreign `'sending'` rows (`claim_owner != own_owner`) whose claim
/// timestamp is at or before `stale_before_ts`, tagging foreign claims with `recovered_from_foreign = 1`
/// without disrupting active sends owned by `own_owner`.
///
/// # Errors
/// Returns an error if opening or committing the scheduler SQLite transaction fails.
pub fn recover_aged_foreign_sending_messages(
    db_path: &str,
    own_owner: &str,
    stale_before_ts: i64,
) -> Result<usize> {
    let conn = open_scheduler_db(db_path)?;
    run_immediate_tx(&conn, |conn| {
        let updated = conn.execute(
            "UPDATE scheduled_messages
             SET status = 'failed',
                 error_msg = ?1,
                 recovered_from_foreign = CASE WHEN claim_owner != '' AND claim_owner != ?2 THEN 1 ELSE 0 END,
                 claim_owner = '',
                 claim_at = 0
             WHERE status = 'sending'
               AND claim_owner != ?2
               AND (claim_owner = '' OR (claim_at > 0 AND claim_at <= ?3))",
            params![
                "Tiến trình trước đã ngắt giữa chừng khi đang gửi — vui lòng kiểm tra trước khi gửi lại",
                own_owner,
                stale_before_ts
            ],
        )?;
        Ok(updated)
    })
}
