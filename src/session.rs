//! HTTP session: cookie jar, domain table, common params, request encoding.
//!
//! Mirrors the `_get` / `_post` / `_getCommonParams` / `getEncodedParams` helpers from
//! `compact-app-pc-*.js`. See `re-notes/02_chat_data.md` §2–§4.

use std::sync::Arc;

use anyhow::{bail, Result};
use reqwest::cookie::Jar;
use reqwest::header::{HeaderMap, HeaderValue, ORIGIN, REFERER};
use reqwest::{Client, Method};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::crypto;

pub const ZPW_VER: &str = "697";
pub const ZPW_TYPE: &str = "30";
pub const CONFIG_DOMAIN: &str = "zaloapp.com";


// ---------------------------------------------------------------------------
// Client-Side Privacy Blocker (block outbound typing / delivered / seen)
/// ---------------------------------------------------------------------------
static PRIVACY_BLOCK_TYPING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static PRIVACY_BLOCK_DELIVERED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static PRIVACY_BLOCK_SEEN: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Update the active client-side privacy blocker switches (`block_typing`, `block_delivered`, `block_seen`).
pub fn set_privacy_blocker(block_typing: bool, block_delivered: bool, block_seen: bool) {
    use std::sync::atomic::Ordering;
    PRIVACY_BLOCK_TYPING.store(block_typing, Ordering::Relaxed);
    PRIVACY_BLOCK_DELIVERED.store(block_delivered, Ordering::Relaxed);
    PRIVACY_BLOCK_SEEN.store(block_seen, Ordering::Relaxed);
}

/// Return `(block_typing, block_delivered, block_seen)`.
pub fn privacy_blocker_state() -> (bool, bool, bool) {
    use std::sync::atomic::Ordering;
    (
        PRIVACY_BLOCK_TYPING.load(Ordering::Relaxed),
        PRIVACY_BLOCK_DELIVERED.load(Ordering::Relaxed),
        PRIVACY_BLOCK_SEEN.load(Ordering::Relaxed),
    )
}

/// Check whether `url` matches an outbound typing / delivered / seen telemetry endpoint
/// that the user has actively blocked in Privacy Guard.
pub fn is_url_blocked_by_privacy(url: &str) -> bool {
    use std::sync::atomic::Ordering;
    if PRIVACY_BLOCK_TYPING.load(Ordering::Relaxed)
        && (url.contains("/api/message/typing") || url.contains("/api/group/typing"))
    {
        return true;
    }
    if PRIVACY_BLOCK_DELIVERED.load(Ordering::Relaxed)
        && (url.contains("/api/message/delivered")
            || url.contains("/api/group/delivered")
            || url.contains("/api/e2ee/pc/t/message/delivered"))
    {
        return true;
    }
    if PRIVACY_BLOCK_SEEN.load(Ordering::Relaxed)
        && (url.contains("/api/message/seen")
            || url.contains("/api/group/seen")
            || url.contains("/api/e2ee/pc/t/message/seen")
            || url.contains("/api/e2ee/pc/t/group/seen"))
    {
        return true;
    }
    false
}
/// Domain table.
///
/// [O] **Live-verified** against a QR-authenticated Zalo Web session on 2026-10-21.
/// Every host below answered `error_code 0` for its endpoint. Note these are
/// `*.chat.zalo.me`, not the `*.zaloapp.com` names the PC bundle defaults to — the two
/// flavours differ, and using the wrong set yields nginx 404s.
///
/// The hosts that *are* in [`crate::endpoints::SERVICE_MAP_V3`] are authoritative:
/// [`Domains::heal_from_verified`] restores them on every load and
/// [`Session::apply_server_info`] refuses to overwrite them, because the server still
/// hands out the stale `*.zaloapp.com` flavour for `friend`/`profile` (#22).
///
/// Only the hosts with no verified entry — `lp_chat`, `lp_control`, `ws`,
/// `cloud_msg` — are taken from the login payload on each run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Domains {
    /// `wpa.zaloapp.com` — `reqqr`, password login.
    pub auth: String,
    /// `wpa.chat.zalo.me` — `getServerInfo` / `getLoginInfo` once a session exists.
    pub wpa_chat: String,
    /// `zpw_service_map_v3.chat[0]` — message send (`tt-chat*-wpa.*`).
    pub chat: String,
    /// `zpw_service_map_v3.conversation[0]` — conversation control (pins, preload).
    pub conversation: String,
    /// `zpw_chts_new[0]` — HTTP long-polling message receiver (`getChatFromPolling`, `p*-msg-chat.zaloapp.com`).
    #[serde(default = "default_lp_chat")]
    pub lp_chat: String,
    /// `zpw_ctrs_new[0]` — HTTP long-polling control receiver (`getControllFromPolling`, `p*-ctl-chat.zaloapp.com`).
    #[serde(default = "default_lp_control")]
    pub lp_control: String,
    /// `zpw_service_map_v3.friend[0]` — `social/friend/getfriends`.
    pub friend: String,
    /// `zpw_service_map_v3.conversation[0]` — `conv/*`, `hiddenconvers/*`.
    pub convers_api: String,
    /// `zpw_service_map_v3.profile[0]` — `getprofiles`, `me-v2`.
    pub profile: String,
    pub group: String,
    pub file: String,
    /// `zpw_service_map_v3.group_cloud_message[0]` — `/api/cm/getoldv2`, `/api/cm/getrecentv2`.
    #[serde(default = "default_cloud_msg")]
    pub cloud_msg: String,
    /// `zpw_service_map_v3.voice_call[0]` — `/api/voicecall/*` signaling endpoints.
    #[serde(default = "default_voice_call")]
    pub voice_call: String,
    /// `zpw_service_map_v3.sticker[0]` — `/api/message/sticker/*` catalog & search endpoints.
    #[serde(default = "default_sticker")]
    pub sticker: String,
    /// `zpw_service_map_v3.label[0]` — `/api/archivedchat/*` and label endpoints.
    #[serde(default = "default_label")]
    pub label: String,
    /// `zpw_ws[...]` — control websocket endpoints (`wss://wsN-msg.chat.zalo.me`).
    ///
    /// [O] The server hands back full `wss://` URLs in the login config; the client never
    /// builds them from a literal. Real-time VoIP invites only arrive over this transport.
    #[serde(default = "default_ws")]
    pub ws: Vec<String>,
    /// Candidate hosts returned by `zpw_service_map_v3` for each endpoint (#27),
    /// kept in-memory as secondary candidates after the verified constant.
    #[serde(skip)]
    pub service_map_candidates: std::collections::BTreeMap<String, Vec<String>>,
    /// Candidate hosts read from `session.json` before `heal_from_verified` replaced
    /// the primary slots (#27), kept as tertiary candidates.
    #[serde(skip)]
    pub saved_candidates: std::collections::BTreeMap<String, String>,
    /// Winning host per endpoint remembered in-memory for the current session (#27).
    #[serde(skip)]
    pub preferred_host: Arc<std::sync::Mutex<std::collections::BTreeMap<String, String>>>,
}

fn default_lp_chat() -> String {
    "https://p4-msg-chat.zaloapp.com".into()
}

fn default_lp_control() -> String {
    "https://p4-ctl-chat.zaloapp.com".into()
}

fn default_cloud_msg() -> String {
    "https://tt-group-cm.api.zaloapp.com".into()
}

fn default_voice_call() -> String {
    "https://voicecall-wpa.chat.zalo.me".into()
}

fn default_sticker() -> String {
    crate::endpoints::service("sticker")
        .unwrap_or("https://tt-sticker-wpa.chat.zalo.me")
        .into()
}

fn default_label() -> String {
    crate::endpoints::service("label")
        .unwrap_or_default()
        .into()
}

/// [O] `re-notes/02_chat_data.md`: `zpw_ws` = `wss://ws{1..8}-msg.chat.zalo.me`.
fn default_ws() -> Vec<String> {
    (1..=8)
        .map(|n| format!("wss://ws{n}-msg.chat.zalo.me"))
        .collect()
}

impl Default for Domains {
    fn default() -> Self {
        // `chat` / `conversation` are seeded with the two long-polling hosts the client
        // has observed; `heal_from_verified` then rewrites **every** verified slot, so
        // those seeds only survive if `SERVICE_MAP_V3` ever loses the key.
        let mut domains = Self {
            auth: crate::endpoints::AUTH.into(),
            wpa_chat: crate::endpoints::WPA_CHAT.into(),
            chat: crate::endpoints::MSG_CHAT.into(),
            conversation: crate::endpoints::CONVERS_CTL.into(),
            lp_chat: default_lp_chat(),
            lp_control: default_lp_control(),
            friend: "https://tt-friend-wpa.chat.zalo.me".into(),
            convers_api: "https://tt-convers-wpa.chat.zalo.me".into(),
            profile: "https://tt-profile-wpa.chat.zalo.me".into(),
            group: "https://tt-group-wpa.zaloapp.com".into(),
            file: "https://tt-files-wpa.zaloapp.com".into(),
            cloud_msg: default_cloud_msg(),
            voice_call: default_voice_call(),
            sticker: default_sticker(),
            label: default_label(),
            ws: default_ws(),
            service_map_candidates: std::collections::BTreeMap::new(),
            saved_candidates: std::collections::BTreeMap::new(),
            preferred_host: Arc::new(std::sync::Mutex::new(std::collections::BTreeMap::new())),
        };
        domains.heal_from_verified();
        domains
    }
}

/// First entry of a `zpw_service_map_v3` value, which can be either an array or a string.
fn first_url(v: &Value) -> Option<String> {
    all_urls(v).into_iter().next()
}

/// All normalized URLs in a `zpw_service_map_v3` entry (array or string).
fn all_urls(v: &Value) -> Vec<String> {
    if let Some(arr) = v.as_array() {
        arr.iter()
            .filter_map(|x| x.as_str())
            .map(|s| s.trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty())
            .collect()
    } else if let Some(s) = v.as_str() {
        let trimmed = s.trim_end_matches('/').to_string();
        if trimmed.is_empty() {
            Vec::new()
        } else {
            vec![trimmed]
        }
    } else {
        Vec::new()
    }
}

fn push_unique_host(out: &mut Vec<String>, candidate: &str) {
    let trimmed = candidate.trim().trim_end_matches('/');
    if !trimmed.is_empty() && !out.iter().any(|existing| existing == trimmed) {
        out.push(trimmed.to_string());
    }
}

/// Return whether `raw` is a safe `https://` Zalo service origin for the `label` endpoint.
pub fn is_valid_label_host(raw: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(raw.trim()) else {
        return false;
    };
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !(url.path().is_empty() || url.path() == "/")
    {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.to_ascii_lowercase();
    if host.starts_with('.') || host.ends_with('.') || host.contains("..") {
        return false;
    }
    (host.ends_with(".chat.zalo.me") && host.len() > ".chat.zalo.me".len())
        || (host.ends_with(".zaloapp.com") && host.len() > ".zaloapp.com".len())
}

impl Domains {
    /// Restore every endpoint that has a **verified** entry in
    /// [`crate::endpoints::SERVICE_MAP_V3`], overriding whatever a previous run
    /// persisted while keeping the previous host in `saved_candidates` (#27).
    pub fn heal_from_verified(&mut self) {
        use crate::endpoints::service;

        if let Some(v) = service("chat") {
            let prev = self.chat.trim_end_matches('/').to_string();
            if !prev.is_empty() && !prev.contains("-msg-chat.") {
                self.saved_candidates.insert("chat".into(), prev);
            }
            self.chat = v.into();
        }
        if let Some(v) = service("conversation") {
            let prev = self.convers_api.trim_end_matches('/').to_string();
            if !prev.is_empty() && !prev.contains("-ctl-chat.") {
                self.saved_candidates.insert("conversation".into(), prev);
            }
            self.conversation = v.into();
            self.convers_api = v.into();
        }
        for (key, slot) in [
            ("friend", &mut self.friend),
            ("profile", &mut self.profile),
            ("group", &mut self.group),
            ("file", &mut self.file),
            ("voice_call", &mut self.voice_call),
            ("sticker", &mut self.sticker),
            ("label", &mut self.label),
        ] {
            if let Some(v) = service(key) {
                let prev = slot.trim_end_matches('/').to_string();
                let allow_saved = !prev.is_empty() && (key != "label" || is_valid_label_host(&prev));
                if allow_saved {
                    self.saved_candidates.insert(key.into(), prev);
                }
                *slot = v.into();
            }
        }
    }

    /// Apply `zpw_service_map_v3` **without** overriding verified primary slots,
    /// while recording all server-returned hosts in `service_map_candidates` (#27).
    pub fn apply_service_map(&mut self, map: &Value) {
        for (key, slot) in [
            ("chat", &mut self.chat),
            ("friend", &mut self.friend),
            ("conversation", &mut self.convers_api),
            ("profile", &mut self.profile),
            ("group", &mut self.group),
            ("file", &mut self.file),
            ("group_cloud_message", &mut self.cloud_msg),
            ("voice_call", &mut self.voice_call),
            ("sticker", &mut self.sticker),
            ("label", &mut self.label),
        ] {
            let mut urls = map.get(key).map(all_urls).unwrap_or_default();
            if key == "label" {
                urls.retain(|u| is_valid_label_host(u));
            }
            if !urls.is_empty() {
                self.service_map_candidates.insert(key.into(), urls.clone());
            }
            let Some(v) = urls.into_iter().next() else {
                continue;
            };
            let verified = crate::endpoints::service(key).is_some();
            if !verified || slot.is_empty() || (key == "label" && !is_valid_label_host(slot)) {
                *slot = v;
            }
        }
        if crate::endpoints::service("conversation").is_none() {
            if let Some(v) = map.get("conversation").and_then(first_url) {
                self.conversation = v;
            }
        }
        // `group_poll` has no dedicated slot: its hosts are only failover candidates.
        let poll_urls = map.get("group_poll").map(all_urls).unwrap_or_default();
        if !poll_urls.is_empty() {
            self.service_map_candidates
                .insert("group_poll".into(), poll_urls);
        }
    }

    /// Primary slot value for a named endpoint key.
    fn slot_for(&self, endpoint: &str) -> &str {
        match endpoint {
            "chat" => &self.chat,
            "friend" => &self.friend,
            "conversation" | "convers_api" => &self.convers_api,
            "profile" => &self.profile,
            "group" => &self.group,
            "file" => &self.file,
            "group_cloud_message" | "cloud_msg" => &self.cloud_msg,
            "voice_call" => &self.voice_call,
            "sticker" => &self.sticker,
            "label" => &self.label,
            "auth" => &self.auth,
            "wpa_chat" => &self.wpa_chat,
            _ => "",
        }
    }

    /// Ordered candidate hosts for `endpoint` (#27):
    /// 1. Winning host remembered in-memory during this session (if any)
    /// 2. Verified constant from [`crate::endpoints::SERVICE_MAP_V3`] (or primary slot)
    /// 3. Hosts returned by `zpw_service_map_v3`
    /// 4. Host loaded from `session.json` before healing
    /// 5. For `friend`, fallback to `profile` host if distinct
    pub fn candidates(&self, endpoint: &str) -> Vec<String> {
        let canonical = if endpoint == "convers_api" {
            "conversation"
        } else if endpoint == "cloud_msg" {
            "group_cloud_message"
        } else {
            endpoint
        };
        let mut list = Vec::new();
        if let Ok(pref) = self.preferred_host.lock() {
            if let Some(winner) = pref.get(canonical) {
                push_unique_host(&mut list, winner);
            }
        }
        push_unique_host(&mut list, self.slot_for(canonical));
        if let Some(v) = crate::endpoints::service(canonical) {
            push_unique_host(&mut list, v);
        }
        if let Some(mapped) = self.service_map_candidates.get(canonical) {
            for u in mapped {
                push_unique_host(&mut list, u);
            }
        }
        if let Some(saved) = self.saved_candidates.get(canonical) {
            push_unique_host(&mut list, saved);
        }
        if canonical == "group_cloud_message" {
            push_unique_host(&mut list, "https://tt-group-cm.chat.zalo.me");
            push_unique_host(&mut list, "https://tt-group-cm.api.zaloapp.com");
        }
        if canonical == "friend" {
            push_unique_host(&mut list, &self.profile);
        }
        // Zalo Web resolves polls through `getGroupPollDomain()` (service key `group_poll`,
        // re-notes/44_group_poll.md). A session without that entry tries the group host.
        if canonical == "group_poll" {
            push_unique_host(&mut list, &self.group);
        }
        if canonical == "wpa_chat" {
            push_unique_host(&mut list, crate::endpoints::WPA_CHAT);
        }
        if canonical == "label" {
            list.retain(|u| is_valid_label_host(u));
        }
        list
    }

    /// Remember the winning host for `endpoint` for the remainder of the session (#27).
    pub fn remember_winner(&self, endpoint: &str, host: &str) {
        let canonical = if endpoint == "convers_api" {
            "conversation"
        } else if endpoint == "cloud_msg" {
            "group_cloud_message"
        } else {
            endpoint
        };
        let trimmed = host.trim().trim_end_matches('/');
        if canonical == "label" && !is_valid_label_host(trimmed) {
            return;
        }
        if !trimmed.is_empty() {
            if let Ok(mut pref) = self.preferred_host.lock() {
                pref.insert(canonical.to_string(), trimmed.to_string());
            }
        }
    }
}

/// The signed-in user's own profile as far as a response exposes it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct OwnProfile {
    pub uid: Option<String>,
    pub name: String,
    pub avatar: String,
    /// Display form (see [`display_phone`]); empty when the response has no phone.
    pub phone: String,
}

const OWN_PROFILE_ID_KEYS: [&str; 4] = ["userId", "uid", "id", "fid"];
const OWN_PROFILE_NAME_KEYS: [&str; 6] = [
    "displayName",
    "zaloName",
    "zalo_name",
    "display_name",
    "username",
    "name",
];
const OWN_PROFILE_AVATAR_KEYS: [&str; 4] = ["avatar", "avt", "avatarUrl", "fullAvt"];
const OWN_PROFILE_PHONE_KEYS: [&str; 4] = ["phoneNumber", "phone_number", "phone", "phoneNum"];

fn first_text(obj: &Value, keys: &[&str]) -> String {
    keys.iter()
        .filter_map(|k| obj.get(*k))
        .find_map(|v| match v {
            Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
        .unwrap_or_default()
}

/// Objects that may hold the own profile, most specific first.
///
/// The response shape of `me-v2` is not pinned down: the profile has been seen under
/// `data.profile`, and other clients also accept `data.info` and a bare `data`. The
/// decrypted body can additionally be a nested `{error_code, data}` envelope.
fn own_profile_candidates(dec: &Value) -> Vec<&Value> {
    let mut out = Vec::new();
    let bases = [dec.pointer("/data/data"), dec.get("data"), Some(dec)];
    for base in bases.into_iter().flatten() {
        for key in ["profile", "info", "user"] {
            if let Some(v) = base.get(key).filter(|v| v.is_object()) {
                out.push(v);
            }
        }
    }
    for base in bases.into_iter().flatten() {
        if base.is_object() {
            out.push(base);
        }
    }
    out
}

/// Extract the own profile from a decrypted `me-v2` style response.
///
/// Returns an empty profile when no candidate object carries a name, avatar or id.
pub(crate) fn parse_own_profile(dec: &Value) -> OwnProfile {
    for obj in own_profile_candidates(dec) {
        let uid = first_text(obj, &OWN_PROFILE_ID_KEYS);
        let name = first_text(obj, &OWN_PROFILE_NAME_KEYS);
        let avatar = first_text(obj, &OWN_PROFILE_AVATAR_KEYS);
        if uid.is_empty() && name.is_empty() && avatar.is_empty() {
            continue;
        }
        return OwnProfile {
            uid: (!uid.is_empty() && uid != "0").then_some(uid),
            name,
            avatar,
            phone: display_phone(&first_text(obj, &OWN_PROFILE_PHONE_KEYS)),
        };
    }
    OwnProfile::default()
}

/// Comma-separated field names of the first profile candidate, for diagnostics.
fn own_profile_field_names(dec: &Value) -> String {
    own_profile_candidates(dec)
        .first()
        .and_then(|v| v.as_object())
        .map(|o| o.keys().cloned().collect::<Vec<_>>().join(", "))
        .unwrap_or_else(|| "<none>".to_string())
}

/// Phone number as Vietnamese users write it: `+84 912 345 678` / `84912345678` become
/// `0912345678`. Numbers of other countries keep their digits (and a leading `+`).
pub fn display_phone(raw: &str) -> String {
    let trimmed = raw.trim();
    let digits: String = trimmed.chars().filter(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return String::new();
    }
    if let Some(national) = digits.strip_prefix("84") {
        if (9..=10).contains(&national.len()) && !national.starts_with('0') {
            return format!("0{national}");
        }
    }
    if trimmed.starts_with('+') {
        format!("+{digits}")
    } else {
        digits
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LoginInfo {
    pub uin: String,
    /// `zpw_enk` — base64 AES-256 key for legacy param encryption.
    pub zpw_enk: String,
    /// `zpw_sek` — session encryption/cookie token for authenticated endpoints.
    pub zpw_sek: String,
    pub display_name: String,
    pub send2me_id: String,
    #[serde(default)]
    pub avatar: String,
    /// Phone number of the account when known (password login or own profile); only
    /// used to label the account locally. Absent in files from older builds.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub phone: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedSession {
    pub imei: String,
    pub computer_name: String,
    pub secret_key_b64: Option<String>,
    pub session_key: Option<String>,
    pub zpw_sek: Option<String>,
    pub login: Option<LoginInfo>,
    pub domains: Domains,
    /// Epoch seconds at which the server last refused these credentials (#21).
    ///
    /// Written **without touching the rest of the file**, so the old session survives
    /// until a fresh login replaces it. Absent in files from older builds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expired_at: Option<i64>,
    /// Optional HTTP/HTTPS/SOCKS5 proxy URL configured for this account/profile (#64).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_url: Option<String>,
}

#[derive(Clone)]
pub struct Session {
    pub http: Client,
    pub jar: Arc<Jar>,
    pub domains: Domains,
    pub imei: String,
    pub computer_name: String,
    pub secret_key: Option<Vec<u8>>,
    /// Same key as a string, for `maybe_decrypt`.
    pub session_key: Option<String>,
    pub zpw_sek: Option<String>,
    pub login: Option<LoginInfo>,
    /// Draw commands in front of the user so they can be reproduced by hand.
    pub verbose: bool,
    /// Append every exchange (pretty-printed) to `dump/<n>-<slug>.json`.
    pub dump: bool,
    /// Skip URL redaction in dumps (needed to reproduce signature failures).
    pub dump_raw: bool,
    /// `Some(epoch)` once the server has refused these credentials (#21): the marker
    /// persists in `session.json` so the next start asks for a login instead of
    /// re-testing a dead session.
    pub expired_at: Option<i64>,
    /// Optional outbound proxy URL (`http://`, `https://`, `socks5://`, `socks5h://`) for multi-account setups (#64).
    pub proxy_url: Option<String>,
}

/// Normalize and validate a proxy URL string (`http://`, `https://`, `socks5://`, `socks5h://`, or `host:port`, #64).
pub fn normalize_proxy_url(raw: &str) -> Result<Option<String>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    };
    let parsed = reqwest::Url::parse(&with_scheme)
        .map_err(|e| anyhow::anyhow!("Định dạng Proxy không hợp lệ ({e})"))?;
    let scheme = parsed.scheme();
    if !matches!(scheme, "http" | "https" | "socks5" | "socks5h") {
        bail!("Giao thức Proxy không được hỗ trợ: '{scheme}://' (chỉ hỗ trợ http://, https://, socks5://)");
    }
    if parsed.host_str().unwrap_or("").is_empty() {
        bail!("Địa chỉ Proxy thiếu tên miền hoặc IP máy chủ");
    }
    let _ = reqwest::Proxy::all(with_scheme.as_str())
        .map_err(|e| anyhow::anyhow!("Không tạo được cấu hình Proxy: {e}"))?;
    Ok(Some(with_scheme))
}

/// Mask `user:password@` credentials in a proxy URL so secrets never appear in logs or status text (#64).
pub fn redact_proxy_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if let Ok(mut parsed) = reqwest::Url::parse(trimmed) {
        if !parsed.username().is_empty() || parsed.password().is_some() {
            let _ = parsed.set_username("***");
            let _ = parsed.set_password(Some("***"));
            return parsed.to_string();
        }
    }
    if let Some((scheme, rest)) = trimmed.split_once("://") {
        if let Some((_, host_part)) = rest.rsplit_once('@') {
            return format!("{scheme}://***:***@{host_part}");
        }
    }
    trimmed.to_string()
}

fn apply_proxy_to_builder(
    mut builder: reqwest::ClientBuilder,
    proxy_url: Option<&str>,
) -> Result<reqwest::ClientBuilder> {
    if let Some(raw_proxy) = proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(norm) = normalize_proxy_url(raw_proxy)? {
            let mut proxy = reqwest::Proxy::all(&norm)?;
            if let Ok(parsed) = reqwest::Url::parse(&norm) {
                let user = parsed.username();
                if !user.is_empty() {
                    let pass = parsed.password().unwrap_or("");
                    proxy = proxy.basic_auth(user, pass);
                }
            }
            builder = builder.proxy(proxy);
        }
    }
    Ok(builder)
}

fn build_http_client(jar: &Arc<Jar>, proxy_url: Option<&str>) -> Result<Client> {
    let mut default_headers = HeaderMap::new();
    default_headers.insert(REFERER, HeaderValue::from_static("https://chat.zalo.me/"));
    default_headers.insert(ORIGIN, HeaderValue::from_static("https://chat.zalo.me"));
    let builder = Client::builder()
        .cookie_provider(Arc::clone(jar))
        .default_headers(default_headers)
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(35))
        .user_agent(
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
             (KHTML, like Gecko) ZaloPC/26.10.11 Chrome/122.0.0.0 Electron/29.0.0 Safari/537.36",
        );
    let builder = apply_proxy_to_builder(builder, proxy_url)?;
    Ok(builder.build()?)
}

/// `error_code` values Zalo answers when the stored credentials are no longer usable.
pub const AUTH_ERROR_CODES: &[i64] = &[600, -102];

/// A non-zero `error_code` from Zalo, carrying the number instead of burying it in a
/// formatted message.
///
/// [`Session::send`] bails with this so callers can tell "the session is gone" (#21)
/// from "the network is down" without matching substrings.
#[derive(Debug)]
pub struct SessionError {
    pub code: i64,
    pub message: String,
    pub url: String,
}

impl SessionError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            url: String::new(),
        }
    }

    /// Attach the endpoint that answered, when the caller knows it.
    pub fn at(mut self, url: impl Into<String>) -> Self {
        self.url = url.into();
        self
    }

    /// The server rejected the credentials, not the request.
    pub fn is_auth(&self) -> bool {
        AUTH_ERROR_CODES.contains(&self.code)
    }
}

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.url.is_empty() {
            write!(f, "server error {}: {}", self.code, self.message)
        } else {
            write!(
                f,
                "server error {}: {} (from {})",
                self.code, self.message, self.url
            )
        }
    }
}

impl std::error::Error for SessionError {}

/// What the server — or the network — last said about the stored session (#21).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionStatus {
    Valid,
    /// The server refused the credentials: re-login required.
    Expired,
    /// No verdict: transport, HTTP, unreadable body, or an unrelated `error_code`.
    /// Never destroy `session.json` for this.
    Unreachable,
}

impl SessionStatus {
    /// Only [`AUTH_ERROR_CODES`] mean the session is gone; `0` is success and anything
    /// else leaves the status undetermined.
    pub fn from_error_code(code: i64) -> Self {
        if code == 0 {
            Self::Valid
        } else if AUTH_ERROR_CODES.contains(&code) {
            Self::Expired
        } else {
            Self::Unreachable
        }
    }

    /// Classify a failed request. Only a [`SessionError`] knows its code; every other
    /// error (timeout, DNS, `HTTP 500`, parse) is [`SessionStatus::Unreachable`].
    pub fn from_error(err: &anyhow::Error) -> Self {
        match err.downcast_ref::<SessionError>() {
            Some(e) => Self::from_error_code(e.code),
            None => Self::Unreachable,
        }
    }

    pub fn is_valid(self) -> bool {
        matches!(self, Self::Valid)
    }
}

impl Session {
    pub fn new(verbose: bool, dump: bool, dump_raw: bool) -> Result<Self> {
        let jar = Arc::new(Jar::default());
        let env_proxy = std::env::var("ZALO_PROXY")
            .or_else(|_| std::env::var("CTDOZLITE_PROXY"))
            .ok()
            .and_then(|v| normalize_proxy_url(&v).ok().flatten());
        let http = build_http_client(&jar, env_proxy.as_deref())?;
        Ok(Self {
            http,
            jar,
            domains: Domains::default(),
            imei: random_imei(),
            computer_name: Self::real_computer_name(),
            secret_key: None,
            session_key: None,
            zpw_sek: None,
            login: None,
            verbose,
            dump,
            dump_raw,
            expired_at: None,
            proxy_url: env_proxy,
        })
    }

    /// Configure or clear the HTTP/HTTPS/SOCKS5 proxy for this session, rebuilding the underlying
    /// `reqwest::Client` while preserving all session cookies (`zpw_sek`, #64).
    pub fn set_proxy(&mut self, proxy_url: Option<&str>) -> Result<Option<String>> {
        let norm = match proxy_url {
            Some(raw) => normalize_proxy_url(raw)?,
            None => None,
        };
        self.http = build_http_client(&self.jar, norm.as_deref())?;
        self.proxy_url = norm.clone();
        if let Some(sek) = self.effective_zpw_sek() {
            self.set_zpw_sek(sek);
        }
        Ok(norm)
    }

    /// Build an isolated HTTP client for attachment downloads (`redirect::Policy::none()`),
    /// attaching Zalo cookies and `Referer`/`Origin` headers only when `include_zalo_auth` is
    /// `true`, and pinning resolved socket addresses when `resolve_pin` is provided.
    ///
    /// # Errors
    /// Returns an error if proxy configuration or `reqwest::Client` construction fails.
    pub fn build_safe_download_client(
        &self,
        include_zalo_auth: bool,
        resolve_pin: Option<(&str, &[std::net::SocketAddr])>,
    ) -> Result<Client> {
        let mut builder = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(std::time::Duration::from_secs(10))
            .timeout(std::time::Duration::from_secs(60))
            .user_agent(
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
                 (KHTML, like Gecko) ZaloPC/26.10.11 Chrome/122.0.0.0 Electron/29.0.0 Safari/537.36",
            );
        if include_zalo_auth {
            let mut default_headers = HeaderMap::new();
            default_headers.insert(
                REFERER,
                HeaderValue::from_static(crate::endpoints::CHAT_WEB_REFERER),
            );
            default_headers.insert(
                ORIGIN,
                HeaderValue::from_static(crate::endpoints::CHAT_WEB_ORIGIN),
            );
            builder = builder
                .cookie_provider(Arc::clone(&self.jar))
                .default_headers(default_headers);
        }
        if let Some((host, addrs)) = resolve_pin {
            builder = builder.resolve_to_addrs(host, addrs);
        }
        let builder = apply_proxy_to_builder(builder, self.proxy_url.as_deref())?;
        Ok(builder.build()?)
    }

    /// Extract active `zpw_sek` from `self.zpw_sek`, `self.login`, or cookies captured in `self.jar`
    /// on `.zaloapp.com` (`qr-id.zaloapp.com`, `wpa.zaloapp.com`) or `.chat.zalo.me` (#115).
    pub fn effective_zpw_sek(&self) -> Option<String> {
        if let Some(sek) = self
            .zpw_sek
            .as_deref()
            .filter(|s| !s.is_empty() && *s != "EXPIRED")
        {
            return Some(sek.to_string());
        }
        if let Some(sek) = self
            .login
            .as_ref()
            .map(|l| l.zpw_sek.as_str())
            .filter(|s| !s.is_empty() && *s != "EXPIRED")
        {
            return Some(sek.to_string());
        }
        use reqwest::cookie::CookieStore;
        let probe_urls = [
            "https://qr-id.zaloapp.com",
            "https://wpa.zaloapp.com",
            "https://chat.zalo.me",
            "https://wpa.chat.zalo.me",
            "https://tt-profile-wpa.chat.zalo.me",
            "https://tt-profile-wpa.zaloapp.com",
            "https://tt-friend-wpa.chat.zalo.me",
            "https://tt-friend-wpa.zaloapp.com",
        ];
        for raw_url in probe_urls {
            let Ok(url) = reqwest::Url::parse(raw_url) else {
                continue;
            };
            let Some(header_val) = self.jar.cookies(&url) else {
                continue;
            };
            let Ok(cookie_str) = header_val.to_str() else {
                continue;
            };
            for part in cookie_str.split(';') {
                let trimmed = part.trim();
                if let Some(val) = trimmed.strip_prefix("zpw_sek=") {
                    let clean = val.trim();
                    if !clean.is_empty() && clean != "EXPIRED" {
                        return Some(clean.to_string());
                    }
                }
            }
        }
        None
    }

    /// Seed `zpw_sek` into `self.jar` for both `.zaloapp.com` and `.chat.zalo.me` domain families
    /// and all known Zalo service hosts (#115).
    pub fn seed_zpw_sek_cookies(&self, v: &str) {
        if v.is_empty() || v == "EXPIRED" {
            return;
        }
        let domain_seeds = [
            ("https://wpa.zaloapp.com", "zaloapp.com"),
            ("https://qr-id.zaloapp.com", "zaloapp.com"),
            ("https://chat.zalo.me", "chat.zalo.me"),
            ("https://chat.zalo.me", "zalo.me"),
        ];
        for (base_url, domain) in domain_seeds {
            if let Ok(url) = reqwest::Url::parse(base_url) {
                self.jar.add_cookie_str(
                    &format!("zpw_sek={v}; Domain={domain}; Path=/; Secure"),
                    &url,
                );
                self.jar.add_cookie_str(
                    &format!("zpw_sek={v}; Domain=.{domain}; Path=/; Secure"),
                    &url,
                );
            }
        }
        let hosts = [
            "https://chat.zalo.me",
            "https://wpa.zaloapp.com",
            "https://qr-id.zaloapp.com",
            "https://wpa.chat.zalo.me",
            "https://tt-profile-wpa.chat.zalo.me",
            "https://tt-profile-wpa.zaloapp.com",
            "https://tt-friend-wpa.chat.zalo.me",
            "https://tt-friend-wpa.zaloapp.com",
            "https://tt-convers-wpa.chat.zalo.me",
            "https://tt-conversation-wpa.zaloapp.com",
            "https://tt-group-wpa.chat.zalo.me",
            "https://tt-group-wpa.api.zaloapp.com",
            "https://tt-chat1-wpa.chat.zalo.me",
            "https://tt-chat2-wpa.chat.zalo.me",
            "https://tt-chat3-wpa.chat.zalo.me",
            "https://tt-chat3-wpa.api.zaloapp.com",
            "https://tt-files-wpa.chat.zalo.me",
            "https://tt-files-wpa.zaloapp.com",
            "https://tt-sticker-wpa.chat.zalo.me",
            "https://tt-sticker-wpa.zaloapp.com",
            "https://sticker-wpa.chat.zalo.me",
            &self.domains.auth,
            &self.domains.chat,
            &self.domains.conversation,
            &self.domains.lp_chat,
            &self.domains.lp_control,
            &self.domains.convers_api,
            &self.domains.profile,
            &self.domains.friend,
            &self.domains.group,
            &self.domains.file,
            &self.domains.cloud_msg,
            &self.domains.voice_call,
            &self.domains.sticker,
        ];
        for host in hosts {
            if let Ok(url) = reqwest::Url::parse(host) {
                let cookie = format!("zpw_sek={v}; Path=/; Secure");
                self.jar.add_cookie_str(&cookie, &url);
            }
        }
        if is_valid_label_host(&self.domains.label) {
            if let Ok(url) = reqwest::Url::parse(&self.domains.label) {
                let cookie = format!("zpw_sek={v}; Path=/; Secure");
                self.jar.add_cookie_str(&cookie, &url);
            }
        }
        for (_, host) in crate::endpoints::SERVICE_MAP_V3 {
            if let Ok(url) = reqwest::Url::parse(host) {
                let cookie = format!("zpw_sek={v}; Path=/; Secure");
                self.jar.add_cookie_str(&cookie, &url);
            }
        }
    }

    /// Store `zpw_sek` session token, attach it to `self.login`, and insert the session cookie.
    pub fn set_zpw_sek(&mut self, v: String) {
        if v.is_empty() {
            return;
        }
        self.seed_zpw_sek_cookies(&v);
        self.zpw_sek = Some(v.clone());
        if let Some(ref mut li) = self.login {
            li.zpw_sek = v;
        }
    }

    /// The stored session is already known to be refused by the server (#21).
    pub fn is_expired_marked(&self) -> bool {
        self.expired_at.is_some()
    }

    /// Record that the server refused these credentials. The file is rewritten with the
    /// marker but **keeps every credential**, so it can still be read if the verdict was
    /// wrong — and it is only replaced once a fresh login succeeds.
    pub fn mark_expired(&mut self) {
        self.expired_at = Some(crate::login::unix_now());
    }

    /// A fresh login succeeded: the marker must not leak into the new session.
    pub fn clear_expired(&mut self) {
        self.expired_at = None;
    }

    /// Ask the server whether the stored session still works.
    ///
    /// Only `error_code` `600` / `-102` mean the session is gone. Transport failures,
    /// HTTP errors, unreadable bodies and unrelated codes are
    /// [`SessionStatus::Unreachable`] — the caller must not touch `session.json` for
    /// those (#21). A session with no credentials has nothing to validate and reports
    /// [`SessionStatus::Expired`].
    pub async fn session_status(&self) -> SessionStatus {
        if self.login.is_none() || self.effective_zpw_sek().is_none() {
            return SessionStatus::Expired;
        }
        let body = serde_json::json!({
            "avatar_size": 160,
            "imei": self.imei,
        });
        let url = match self.encoded_params(&body) {
            Ok(enc) => format!(
                "{}/api/social/profile/me-v2?{}&params={enc}&os=8",
                self.domains.profile,
                self.common_params()
            ),
            Err(_) => format!(
                "{}/api/social/profile/me-v2?{}",
                self.domains.profile,
                self.common_params()
            ),
        };
        let resp = match self.get(&url).await {
            Ok(r) => r,
            Err(e) => return SessionStatus::from_error(&e),
        };
        // `me-v2` answers param-encrypted requests with a base64 body, so decode before
        // reading the code — otherwise a live session looks like a malformed response.
        let dec = self.maybe_decrypt(resp, self.session_key_bytes()).await;
        match dec.get("error_code").and_then(serde_json::Value::as_i64) {
            Some(code) => SessionStatus::from_error_code(code),
            None => SessionStatus::Unreachable,
        }
    }

    /// Fetch the authenticated user's own id, name, avatar and phone number.
    ///
    /// Reads `/api/social/profile/me-v2` and, when it lacks the name or avatar, falls
    /// back to `getprofiles` on the own uid. Found fields are stored in `self.login`.
    /// Returns the uid and name, or `None` when signed out or no uid is known.
    pub async fn sync_profile_me(&mut self) -> Option<(String, String)> {
        if self.login.is_none() || self.effective_zpw_sek().is_none() {
            return None;
        }
        let body = serde_json::json!({
            "avatar_size": 160,
            "imei": self.imei,
        });
        let enc = self.encoded_params(&body).ok()?;
        let url = format!(
            "{}/api/social/profile/me-v2?{}&params={enc}&os=8",
            self.domains.profile,
            self.common_params()
        );
        let mut own = OwnProfile::default();
        if let Ok(resp) = self.get(&url).await {
            let dec = self.maybe_decrypt(resp, self.session_key_bytes()).await;
            if self.verbose {
                // Field names only: the values are personal data.
                eprintln!("  me-v2 profile fields: {}", own_profile_field_names(&dec));
            }
            own = parse_own_profile(&dec);
        }

        let known_uin = self
            .login
            .as_ref()
            .map(|l| l.uin.clone())
            .unwrap_or_default();
        let uid = own.uid.clone().unwrap_or_else(|| known_uin.clone());
        if uid.is_empty() {
            return None;
        }
        // `me-v2` does not always carry the name or avatar. `getprofiles` on the own uid
        // is the same fallback the feed uses for its profile header.
        if own.name.is_empty() || own.avatar.is_empty() {
            if let Ok(social) = self.get_friend_social_profile(&uid).await {
                if own.name.is_empty() {
                    own.name = if social.display_name.trim().is_empty() {
                        social.zalo_name.trim().to_string()
                    } else {
                        social.display_name.trim().to_string()
                    };
                }
                if own.avatar.is_empty() {
                    own.avatar = social.avatar_url.trim().to_string();
                }
            }
        }
        if let Some(ref mut li) = self.login {
            li.uin = uid.clone();
            if !own.name.is_empty() {
                li.display_name = own.name.clone();
            }
            if !own.avatar.is_empty() {
                li.avatar = own.avatar.clone();
            }
            if !own.phone.is_empty() {
                li.phone = own.phone.clone();
            }
        }
        Some((uid, own.name))
    }

    /// Clear all session credentials, tokens, keys, and cookies.
    pub fn logout(&mut self) {
        self.login = None;
        self.zpw_sek = None;
        self.secret_key = None;
        self.session_key = None;
        self.jar = Arc::new(Jar::default());
        if let Ok(c) = build_http_client(&self.jar, self.proxy_url.as_deref()) {
            self.http = c;
        }
    }

    /// Save the authenticated session to disk so subsequent runs can restore it without re-authenticating.
    pub fn save_to_file(&self, path: &str) -> Result<()> {
        use base64::Engine;
        let saved = SavedSession {
            imei: self.imei.clone(),
            computer_name: self.computer_name.clone(),
            secret_key_b64: self
                .secret_key
                .as_ref()
                .map(|k| base64::engine::general_purpose::STANDARD.encode(k)),
            session_key: self.session_key.clone(),
            zpw_sek: self.zpw_sek.clone(),
            login: self.login.clone(),
            domains: self.domains.clone(),
            expired_at: self.expired_at,
            proxy_url: self.proxy_url.clone(),
        };
        let text = serde_json::to_string_pretty(&saved)?;
        crate::data_dir::write_private_atomic(std::path::Path::new(path), text.as_bytes())?;
        Ok(())
    }

    /// Tên máy thật cho sync (phone hiển thị/match theo tên này).
    /// Ưu tiên `COMPUTERNAME` (Windows) → `HOSTNAME` → `scutil` (macOS).
    fn real_computer_name() -> String {
        std::env::var("COMPUTERNAME")
            .or_else(|_| std::env::var("HOSTNAME"))
            .ok()
            .filter(|h| !h.trim().is_empty())
            .or_else(|| {
                std::process::Command::new("scutil")
                    .args(["--get", "ComputerName"])
                    .output()
                    .ok()
                    .and_then(|o| String::from_utf8(o.stdout).ok())
                    .map(|h| h.trim().trim_end_matches(".local").to_string())
                    .filter(|h| !h.is_empty())
            })
            .unwrap_or_else(|| "DESKTOP".into())
    }

    /// Load a previously saved session from disk and restore cookies, keys, and endpoints.
    pub fn load_from_file(&mut self, path: &str) -> Result<()> {
        use base64::Engine;
        let text = std::fs::read_to_string(path)?;
        let saved: SavedSession = serde_json::from_str(&text)?;

        if self.proxy_url.is_none() {
            if let Some(ref p) = saved.proxy_url {
                let _ = self.set_proxy(Some(p));
            }
        }
        self.imei = if saved.imei.len() == 69 {
            saved.imei
        } else {
            random_imei()
        };
        // Session cũ lưu "DESKTOP" cứng (macOS không có COMPUTERNAME) — thay bằng
        // hostname thật để phone hiển thị/match đúng tên máy khi sync.
        self.computer_name = if saved.computer_name.trim().is_empty() || saved.computer_name == "DESKTOP" {
            Self::real_computer_name()
        } else {
            saved.computer_name
        };
        self.domains = saved.domains;
        // Older sessions stored the long-polling hosts in `chat` / `conversation`
        // when `zpw_chts_new` / `zpw_ctrs_new` overwrote the REST domains. Rescind
        // them before the verified baseline replaces the REST fields.
        if self.domains.chat.contains("-msg-chat.") && self.domains.lp_chat.is_empty() {
            self.domains.lp_chat = self.domains.chat.clone();
        }
        if self.domains.conversation.contains("-ctl-chat.") && self.domains.lp_control.is_empty() {
            self.domains.lp_control = self.domains.conversation.clone();
        }
        // Verified endpoints win over anything a previous run persisted (#22).
        self.domains.heal_from_verified();
        // Server-owned endpoints are never in the verified table, so fill gaps.
        if self.domains.lp_chat.is_empty() {
            self.domains.lp_chat = default_lp_chat();
        }
        if self.domains.lp_control.is_empty() {
            self.domains.lp_control = default_lp_control();
        }
        if self.domains.ws.is_empty() {
            self.domains.ws = default_ws();
        }
        self.session_key = saved.session_key;
        self.expired_at = saved.expired_at;
        let sek = saved
            .zpw_sek
            .filter(|s| !s.is_empty())
            .or_else(|| saved.login.as_ref().map(|l| l.zpw_sek.clone()))
            .filter(|s| !s.is_empty());

        if let Some(b64) = saved.secret_key_b64 {
            if let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(b64) {
                self.secret_key = Some(raw);
            }
        }

        self.login = saved.login;

        if let Some(s) = sek {
            self.set_zpw_sek(s);
        } else {
            self.login = None;
            anyhow::bail!("session.json thiếu mã xác thực zpw_sek");
        }

        Ok(())
    }

    /// Persist one request/response pair for later schema mining.
    ///
    /// Credentials are redacted; the point is the response *shape*, not the content.
    fn dump_exchange(&self, method: &str, url: &str, status: u16, body: &str) {
        let dir = std::path::Path::new("dump");
        if let Err(e) = std::fs::create_dir_all(dir) {
            eprintln!("! dump dir: {e}");
            return;
        }
        let n = std::fs::read_dir(dir).map(|d| d.count()).unwrap_or(0) + 1;
        // Name the file from the path only; the query carries ids we should not keep.
        let path_part = url.split('?').next().unwrap_or(url);
        let slug: String = path_part
            .split("/api/")
            .nth(1)
            .unwrap_or("root")
            .split('/')
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("-");
        let path = dir.join(format!("{n:02}-{slug}.json"));

        // Parse to a real JSON object so the dump nests properly instead of holding a
        // double-encoded string.
        let body_json =
            serde_json::from_str::<Value>(body).unwrap_or_else(|_| Value::String(body.to_string()));

        let doc = serde_json::json!({
            "method": method,
            // `dump_raw` keeps the full URL so a signature mismatch can be reproduced
            // offline. Only use it on a throwaway account.
            "url": if self.dump_raw { url.to_string() } else { redact_url(url) },
            "status": status,
            "body": body_json,
        });
        let text = serde_json::to_string_pretty(&doc).unwrap_or_default();
        if let Err(e) = std::fs::write(&path, text) {
            eprintln!("! dump write: {e}");
        } else {
            eprintln!("  dumped → {}", path.display());
        }
    }

    /// `_constructUrlParams(se)` → `zpw_ver=693&zpw_type=30`. That is the whole object.
    pub fn common_params(&self) -> String {
        format!("zpw_ver={ZPW_VER}&zpw_type={ZPW_TYPE}")
    }

    /// The raw session AES key as bytes, for response decryption.
    pub fn session_key_bytes(&self) -> &[u8] {
        self.secret_key.as_deref().unwrap_or(&[])
    }

    /// `getEncodedParams(obj)` → url-encoded `encodeAES(json)`.
    ///
    /// Requires the session key; before login there is nothing to encrypt, so callers
    /// that run pre-auth use plain params instead.
    pub fn encoded_params(&self, v: &Value) -> Result<String> {
        let key = self
            .secret_key
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("no session key yet (pre-login)"))?;
        let b64 = crypto::encode_aes(key, &v.to_string())?;
        Ok(urlencode(&b64))
    }

    /// Plain `params=<url-encoded json>` — accepted by the server when param encryption
    /// is off, which is the MVP path.
    pub fn plain_params(v: &Value) -> String {
        format!("params={}", urlencode(&v.to_string()))
    }

    /// Re-apply the endpoint table from a `getServerInfo` / `getLoginInfo` payload.
    ///
    /// [O] `setEndpoints(chts, ctrs, serviceMapNew, conf, ws)`:
    /// `zpw_chts_new` → chat, `zpw_ctrs_new` → conversation,
    /// `zpw_service_map_new.{friend,conversation,profile,group,file}` → the rest.
    pub fn apply_server_info(&mut self, data: &Value) {
        if let Some(v) = data.get("zpw_chts_new").and_then(first_url) {
            self.domains.lp_chat = v;
        }
        if let Some(v) = data.get("zpw_ctrs_new").and_then(first_url) {
            self.domains.lp_control = v;
        }
        if let Some(arr) = data.get("zpw_ws").and_then(|v| v.as_array()) {
            let list: Vec<String> = arr
                .iter()
                .filter_map(|x| x.as_str())
                .map(|s| s.trim_end_matches('/').to_string())
                .filter(|s| s.starts_with("wss://") || s.starts_with("ws://"))
                .collect();
            if !list.is_empty() {
                self.domains.ws = list;
            }
        }
        if let Some(map) = data
            .get("zpw_service_map_v3")
            .or_else(|| data.get("zpw_service_map_new"))
        {
            self.domains.apply_service_map(map);
        }
        if let Some(sek) = self.effective_zpw_sek() {
            self.set_zpw_sek(sek);
        }
    }

    pub async fn get(&self, url: &str) -> Result<Value> {
        self.send(Method::GET, url, None).await
    }

    pub async fn post_form(&self, url: &str, body: String) -> Result<Value> {
        self.send(Method::POST, url, Some(body)).await
    }

    /// True only when an error is a transport failure or HTTP 404 (#27).
    /// Business / auth errors (`SessionError` with `600`, `-102`, etc.) never failover.
    pub fn should_failover_candidate(err: &anyhow::Error) -> bool {
        if err.downcast_ref::<SessionError>().is_some() {
            return false;
        }
        if err.downcast_ref::<reqwest::Error>().is_some() {
            return true;
        }
        let msg = err.to_string();
        msg.starts_with("HTTP 404")
            || msg.contains("HTTP 404 ")
            || msg.contains("connection refused")
            || msg.contains("timed out")
            || msg.contains("dns error")
    }

    /// Try each candidate host for `endpoint` in priority order until one succeeds (#27).
    ///
    /// Remembers the winning host in-memory for subsequent requests in the same session,
    /// without mutating the `session.json` format. Stops immediately on `SessionError`
    /// (`600`, `-102`, or any other non-zero `error_code`).
    pub async fn request_with_candidates<F, Fut>(
        &self,
        endpoint: &str,
        path_and_query: &str,
        mut send_fn: F,
    ) -> Result<Value>
    where
        F: FnMut(String) -> Fut,
        Fut: std::future::Future<Output = Result<Value>>,
    {
        let candidates = self.domains.candidates(endpoint);
        let suffix = if path_and_query.starts_with('/') {
            path_and_query.to_string()
        } else {
            format!("/{path_and_query}")
        };
        let mut last_err: Option<anyhow::Error> = None;
        for host in candidates {
            let url = format!("{host}{suffix}");
            match send_fn(url).await {
                Ok(val) => {
                    self.domains.remember_winner(endpoint, &host);
                    return Ok(val);
                }
                Err(e) => {
                    if !Self::should_failover_candidate(&e) {
                        return Err(e);
                    }
                    crate::logger::log_error(
                        &format!("session::failover::{endpoint}"),
                        &format!("host {host} failed ({e}), trying next candidate"),
                    );
                    last_err = Some(e);
                }
            }
        }
        Err(last_err
            .unwrap_or_else(|| anyhow::anyhow!("no host candidates for endpoint {endpoint}")))
    }

    /// Perform a `GET` request against `endpoint` with multi-candidate host failover (#27).
    pub async fn get_endpoint(&self, endpoint: &str, path_and_query: &str) -> Result<Value> {
        self.request_with_candidates(endpoint, path_and_query, |url| async move {
            self.get(&url).await
        })
        .await
    }

    /// Perform a `POST` form request against `endpoint` with multi-candidate host failover (#27).
    pub async fn post_endpoint_form(
        &self,
        endpoint: &str,
        path_and_query: &str,
        body: String,
    ) -> Result<Value> {
        self.request_with_candidates(endpoint, path_and_query, |url| {
            let b = body.clone();
            async move { self.post_form(&url, b).await }
        })
        .await
    }

    /// Send an RFC 7578 `multipart/form-data` binary upload (`chunkContent` or `fileContent`)
    /// to Zalo's file/photo servers.
    pub async fn post_multipart(
        &self,
        url: &str,
        field_name: &str,
        file_name: &str,
        mime_type: &str,
        file_bytes: &[u8],
    ) -> Result<Value> {
        let boundary = format!(
            "----WebKitFormBoundary{}",
            crate::param_cipher::random_hex(16)
        );
        let safe_name = file_name.replace(['"', '\r', '\n'], "_");
        let head = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{field_name}\"; filename=\"{safe_name}\"\r\nContent-Type: {mime_type}\r\n\r\n"
        );
        let tail = format!("\r\n--{boundary}--\r\n");
        let mut body = Vec::with_capacity(head.len() + file_bytes.len() + tail.len());
        body.extend_from_slice(head.as_bytes());
        body.extend_from_slice(file_bytes);
        body.extend_from_slice(tail.as_bytes());

        let start = std::time::Instant::now();
        let mut rb = self
            .http
            .request(Method::POST, url)
            .timeout(std::time::Duration::from_secs(90))
            .header(
                "Content-Type",
                format!("multipart/form-data; boundary={boundary}"),
            );
        if let Some(sek) = self.effective_zpw_sek() {
            self.seed_zpw_sek_cookies(&sek);
            rb = rb
                .header("Cookie", format!("zpw_sek={sek}; _zlang=vi"))
                .header("zpw_sek", &sek)
                .header("Origin", "https://chat.zalo.me")
                .header("Referer", "https://chat.zalo.me/");
        }
        let resp = rb.body(body).send().await?;
        let latency_ms = start.elapsed().as_millis();
        let status = resp.status();
        let text = resp.text().await?;
        crate::logger::log_request(
            "POST(multipart)",
            url,
            Some(status.as_u16()),
            latency_ms,
            &format!("[{field_name}: {safe_name} ({} bytes)]", file_bytes.len()),
            Some(&text),
            if status.is_success() {
                None
            } else {
                Some("HTTP multipart error")
            },
        );
        if !status.is_success() {
            anyhow::bail!("HTTP {status} from {url}: {}", truncate(&text, 300));
        }
        if text.trim().is_empty() {
            return Ok(serde_json::json!({ "error_code": 0, "data": null }));
        }
        let v: Value = serde_json::from_str(&text)
            .unwrap_or_else(|_| serde_json::json!({ "data": text.trim() }));
        Ok(v)
    }

    async fn send(&self, m: Method, url: &str, body: Option<String>) -> Result<Value> {
        let start = std::time::Instant::now();
        if is_url_blocked_by_privacy(url) {
            let method = m.as_str().to_string();
            crate::logger::log_request(
                &method,
                url,
                Some(200),
                0,
                body.as_deref().unwrap_or(""),
                Some(r#"{"error_code":0,"error_message":"Blocked by Privacy Guard","data":{}}"#),
                None,
            );
            return Ok(serde_json::json!({
                "error_code": 0,
                "error_message": "Blocked by Privacy Guard",
                "data": {}
            }));
        }
        if self.verbose {
            eprintln!(
                "→ {} {}",
                m,
                if self.dump_raw {
                    url.to_string()
                } else {
                    redact_url(url)
                }
            );
            if let Some(b) = &body {
                eprintln!("  body: {}", truncate(b, 400));
            }
        }
        let method = m.as_str().to_string();
        let mut rb = self.http.request(m, url);
        if let Some(sek) = self.effective_zpw_sek() {
            self.seed_zpw_sek_cookies(&sek);
            let is_zalo_host = reqwest::Url::parse(url)
                .map(|u| {
                    u.host_str()
                        .map(|h| {
                            h == "zalo.me"
                                || h.ends_with(".zalo.me")
                                || h == "zaloapp.com"
                                || h.ends_with(".zaloapp.com")
                        })
                        .unwrap_or(false)
                })
                .unwrap_or_else(|_| url.contains("zalo.me") || url.contains("zaloapp.com"));
            if is_zalo_host {
                rb = rb.header("Cookie", format!("zpw_sek={sek}; _zlang=vi"));
                rb = rb.header("zpw_sek", &sek);
                rb = rb.header("Origin", "https://chat.zalo.me");
                rb = rb.header("Referer", "https://chat.zalo.me/");
            }
        }
        if let Some(b) = &body {
            rb = rb
                .header("Content-Type", "application/x-www-form-urlencoded")
                .body(b.clone());
        }
        let resp_result = rb.send().await;
        let latency_ms = start.elapsed().as_millis();

        let resp = match resp_result {
            Ok(r) => r,
            Err(e) => {
                crate::logger::log_request(
                    &method,
                    url,
                    None,
                    latency_ms,
                    body.as_deref().unwrap_or(""),
                    None,
                    Some(&e.to_string()),
                );
                return Err(e.into());
            }
        };

        let status = resp.status();
        let text = resp.text().await?;
        if self.verbose {
            eprintln!("← {status} {}", truncate(&text, 400));
        }
        if self.dump {
            self.dump_exchange(&method, url, status.as_u16(), &text);
        }

        let is_err = !status.is_success();
        let err_str = if is_err {
            Some(format!("HTTP {status}"))
        } else {
            None
        };

        crate::logger::log_request(
            &method,
            url,
            Some(status.as_u16()),
            latency_ms,
            body.as_deref().unwrap_or(""),
            Some(&text),
            err_str.as_deref(),
        );

        if is_err {
            bail!("HTTP {status} from {url}: {}", truncate(&text, 300));
        }
        if text.trim().is_empty() {
            // Long-polling endpoints (`p4-msg-chat.zaloapp.com`) return HTTP 200 with an empty body `""`
            // on keepalive timeout (`if ("" === e.data) return void this.processEmptyData()`).
            return Ok(serde_json::json!({ "error_code": 0, "data": null }));
        }
        let v: Value = serde_json::from_str(&text).unwrap_or_else(|_| {
            // Encrypted responses arrive as a bare base64 blob, not JSON. Hand the raw
            // text back so callers can decrypt it instead of failing here.
            Value::String(text.clone())
        });
        let code = v.get("error_code").and_then(|c| c.as_i64()).unwrap_or(0);
        if code != 0 {
            let msg = v
                .get("error_message")
                .and_then(|m| m.as_str())
                .unwrap_or("");
            crate::logger::log_request(
                &method,
                url,
                Some(status.as_u16()),
                latency_ms,
                body.as_deref().unwrap_or(""),
                Some(&text),
                Some(&format!("server error {code}: {msg}")),
            );
            return Err(SessionError::new(code, msg).at(url).into());
        }
        Ok(v)
    }

    /// `decryptResp` — when the request was param-encrypted, `data` comes back as
    /// base64 AES over the key (AES-128 or AES-256), not plain JSON.
    pub async fn maybe_decrypt(&self, v: Value, key: &[u8]) -> Value {
        let Some(data) = v.get("data") else {
            return v;
        };
        let Some(b64) = data.as_str() else {
            return v;
        };
        if b64.is_empty() || b64.starts_with('{') {
            return v;
        }
        if key.is_empty() {
            return v;
        }
        match crate::crypto::decode_aes(key, b64) {
            Ok(pt) => match serde_json::from_str::<Value>(&pt) {
                Ok(inner) => {
                    if self.verbose {
                        eprintln!("  data decrypted ({} bytes)", pt.len());
                    }
                    // The decrypted payload is itself a full response envelope with its
                    // own error_code — propagate it instead of masking as success.
                    inner
                }
                Err(e) => {
                    if self.verbose {
                        eprintln!(
                            "  data decrypted but not JSON: {e} / {}",
                            truncate(&pt, 200)
                        );
                    }
                    v
                }
            },
            Err(e) => {
                if self.verbose {
                    eprintln!("  data decrypt failed: {e}");
                }
                v
            }
        }
    }
}

/// Build `{a:1,b:"x"}` maps tersely.
pub fn obj(pairs: &[(&str, Value)]) -> Value {
    let mut m = Map::new();
    for (k, v) in pairs {
        m.insert((*k).to_string(), v.clone());
    }
    Value::Object(m)
}

/// Strip anything that could be a credential before a URL lands in a dump file.
pub fn redact_url(url: &str) -> String {
    const SENSITIVE: &[&str] = &[
        "password", "passw", "zpw_sek", "zpw_enk", "cookie", "token", "signkey", "params", "imei",
    ];
    let Some((base, query)) = url.split_once('?') else {
        return url.to_string();
    };
    let cleaned: Vec<String> = query
        .split('&')
        .map(|kv| {
            let key = kv.split('=').next().unwrap_or("").to_ascii_lowercase();
            if SENSITIVE.iter().any(|s| key.contains(s)) {
                format!("{}=<redacted>", kv.split('=').next().unwrap_or(""))
            } else {
                kv.to_string()
            }
        })
        .collect();
    format!("{base}?{}", cleaned.join("&"))
}

/// Redact a sensitive secret string, showing at most the first 8 characters followed by `…<redacted>`.
pub fn redact_secret(s: &str) -> String {
    let prefix: String = s.chars().take(8).collect();
    format!("{prefix}…<redacted>")
}

pub fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let t: String = s.chars().take(n).collect();
        format!("{t}…")
    }
}

/// Client-generated device id. Persisted only in memory for now — regenerate per run.
fn random_imei() -> String {
    crate::call::official_imei()
}
