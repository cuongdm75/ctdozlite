//! Zalo Call & Video Call (`zcall-v2`) native bridge and signaling protocol.
//!
//! Reverse-engineered from `Zalo-26.10.11`:
//! - Main process bridge (`main-dist/main.js` modules `"3Zc2"`, `"vqv6"`, `"5NUA"`, `"bhjE"`, `"ZQzv"`):
//!   - Verifies `plugins/capture/ZaloCall.exe` MD5 (`a2b920c00115ba11a7fcdcb642147e9c`).
//!   - Creates Windows Named Pipes `\\.\pipe\PipeZCallRecv` and `\\.\pipe\PipeZCallSend`.
//!   - Encrypts/decrypts JSON frames with AES-128-CBC (`key = base64("yjAF9oqMWl6XfXYJn9mA7w==")`,
//!     `iv = [0u8; 16]`), hex-encoded and delimited by `'$'`.
//! - Renderer `[zcall-v2] call-helper` (`default-login-main-startup-shared-worker-znotification.*.js`):
//!   - Dispatches `sendSignal` (`401`–`416`, `12006`–`12447`) over `/api/voicecall/*` and `/api/voicecall/group/*`,
//!     returning decrypted `data` payloads via `recvSignal`.
//!   - Forwards incoming VoIP control events (`act_type == "voip"`) from `lp_control` (`queueIds: [4, 5]`)
//!     to `ZaloCall.exe` via `{ "type": "control", "data": event }`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use aes::Aes128;
use anyhow::{anyhow, bail, Result};
use cbc::cipher::{block_padding::Pkcs7, BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot, Mutex};

use crate::chat::QueueCursor;
use crate::gui::GuiEvent;
use crate::session::Session;

/// Expected MD5 digest of `Zalo-26.10.11/plugins/capture/ZaloCall.exe` (`CALL_NATIVE_HASH` in module `"ZQzv"`).
pub const CALL_NATIVE_HASH: &str = "a2b920c00115ba11a7fcdcb642147e9c";

/// Named Pipe where `ctdozlite` receives frames from `ZaloCall.exe`.
pub const PIPE_ZCALL_RECV: &str = r"\\.\pipe\PipeZCallRecv";

/// Named Pipe where `ctdozlite` sends frames to `ZaloCall.exe`.
pub const PIPE_ZCALL_SEND: &str = r"\\.\pipe\PipeZCallSend";

/// `callV2TransportAesKey = "yjAF9oqMWl6XfXYJn9mA7w=="` decoded to 16 raw bytes.
pub const CALL_V2_AES_KEY: [u8; 16] = [
    0xca, 0x30, 0x05, 0xf6, 0x8a, 0x8c, 0x5a, 0x5e, 0x97, 0x7d, 0x76, 0x09, 0x9f, 0xd9, 0x80, 0xef,
];

const ZERO_IV: [u8; 16] = [0u8; 16];

/// Call type constants matching `[zcall-v2] call-helper::makeCall` (`r = n ? (t ? 6 : 5) : (t ? 3 : 1)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CallType {
    DirectAudio = 1,
    DirectVideo = 3,
    GroupAudio = 5,
    GroupVideo = 6,
}

impl CallType {
    pub fn from_flags(is_video: bool, is_group: bool) -> Self {
        match (is_group, is_video) {
            (false, false) => Self::DirectAudio,
            (false, true) => Self::DirectVideo,
            (true, false) => Self::GroupAudio,
            (true, true) => Self::GroupVideo,
        }
    }

    pub fn label_vi(self) -> &'static str {
        match self {
            Self::DirectAudio => "Gọi thoại",
            Self::DirectVideo => "Gọi video",
            Self::GroupAudio => "Gọi nhóm thoại",
            Self::GroupVideo => "Gọi nhóm video",
        }
    }
}

/// Gate for an outbound call: unlocked for all valid 1-1 and group targets.
pub fn call_target_allowed(partner_id: &str, partner_name: &str, _is_group: bool) -> bool {
    !partner_id.trim().is_empty() || !partner_name.trim().is_empty()
}

/// Validate that the outbound call target is non-empty.
pub fn ensure_call_target_allowed(
    partner_id: &str,
    partner_name: &str,
    is_group: bool,
) -> Result<()> {
    if call_target_allowed(partner_id, partner_name, is_group) {
        return Ok(());
    }
    bail!("Không xác định được người nhận hoặc nhóm để gọi")
}

/// Encrypt a JSON string into a `$`-terminated hex AES-128-CBC frame (`encrypt` in module `"vqv6"`).
pub fn encrypt_pipe_frame(plain_json: &str) -> Result<String> {
    let bytes = plain_json.as_bytes();
    let mut buf = vec![0u8; bytes.len() + 16];
    buf[..bytes.len()].copy_from_slice(bytes);
    let enc = cbc::Encryptor::<Aes128>::new_from_slices(&CALL_V2_AES_KEY, &ZERO_IV)?;
    let ct = enc
        .encrypt_padded_mut::<Pkcs7>(&mut buf, bytes.len())
        .map_err(|_| anyhow!("AES-128-CBC pipe encryption padding failed"))?;

    let mut out = String::with_capacity(ct.len() * 2 + 1);
    for b in ct {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    out.push('$');
    Ok(out)
}

/// Decrypt a single hex-encoded AES-128-CBC frame (without the trailing `$`) into UTF-8 JSON (`decrypt` in `"vqv6"`).
pub fn decrypt_pipe_frame(hex_cipher: &str) -> Result<String> {
    let trimmed = hex_cipher.trim().trim_end_matches('$');
    if trimmed.is_empty() {
        bail!("empty pipe frame");
    }
    if trimmed.len() % 2 != 0 {
        bail!("odd hex length in pipe frame: {}", trimmed.len());
    }
    let mut raw = Vec::with_capacity(trimmed.len() / 2);
    let bytes = trimmed.as_bytes();
    for chunk in bytes.chunks_exact(2) {
        let s = std::str::from_utf8(chunk)?;
        let b = u8::from_str_radix(s, 16)?;
        raw.push(b);
    }
    let dec = cbc::Decryptor::<Aes128>::new_from_slices(&CALL_V2_AES_KEY, &ZERO_IV)?;
    let pt = dec
        .decrypt_padded_mut::<Pkcs7>(&mut raw)
        .map_err(|_| anyhow!("AES-128-CBC pipe unpad failed"))?;
    Ok(String::from_utf8(pt.to_vec())?)
}

/// Extract complete `$`-delimited frames from an accumulation buffer, leaving any partial tail in `accum`.
pub fn drain_pipe_frames(accum: &mut String) -> Vec<String> {
    let mut frames = Vec::new();
    while let Some(pos) = accum.find('$') {
        let token: String = accum.drain(..=pos).collect();
        let hex_part = token.trim_end_matches('$').trim();
        if !hex_part.is_empty() {
            frames.push(hex_part.to_string());
        }
    }
    frames
}

/// Compute lowercase hex MD5 of a file on disk (`verifyMd5` in module `"vqv6"`).
pub fn compute_file_md5(path: &Path) -> Result<String> {
    let bytes = std::fs::read(path)?;
    let mut h = Md5::new();
    h.update(&bytes);
    let out = h.finalize();
    Ok(out.iter().fold(String::with_capacity(32), |mut acc, b| {
        use std::fmt::Write;
        let _ = write!(acc, "{b:02x}");
        acc
    }))
}

/// Locate `ZaloCall.exe` across workspace and standard Zalo PC install directories.
pub fn find_zalocall_exe() -> Option<PathBuf> {
    let mut candidates = vec![
        PathBuf::from(r"..\Zalo-26.10.11\plugins\capture\ZaloCall.exe"),
        PathBuf::from(r"Zalo-26.10.11\plugins\capture\ZaloCall.exe"),
        PathBuf::from(r"plugins\capture\ZaloCall.exe"),
        PathBuf::from(
            r"F:\CODE\Reverse-engineer\DATA\4_zalo\Zalo-26.10.11\plugins\capture\ZaloCall.exe",
        ),
    ];

    if let Ok(local_app) = std::env::var("LOCALAPPDATA") {
        let zalo_root = Path::new(&local_app).join("Programs").join("Zalo");
        if let Ok(entries) = std::fs::read_dir(&zalo_root) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    let candidate = p.join("plugins").join("capture").join("ZaloCall.exe");
                    candidates.push(candidate);
                }
            }
        }
    }

    candidates.into_iter().find(|p| p.is_file())
}

/// Build the `init` / `updateLocal` payload expected by `ZaloCall.exe` (`getInitialData` in `[zcall-v2] call-helper`).
pub fn build_init_payload(s: &Session, command: &str, should_start_native: bool) -> Value {
    let (uid, dname) = s
        .login
        .as_ref()
        .map(|l| {
            // `ZaloCall.exe` converts `local.id` to a 64-bit integer via `std::stoull`.
            // Prefer the user's decimal `userId` (`l.uin`); fall back to `send2me_id` only if `uin` is a hex `dkey`.
            let numeric_uid = if !l.uin.is_empty() && l.uin.chars().all(|c| c.is_ascii_digit()) {
                l.uin.clone()
            } else if !l.send2me_id.is_empty() && l.send2me_id.chars().all(|c| c.is_ascii_digit()) {
                l.send2me_id.clone()
            } else if !l.uin.is_empty() {
                l.uin.clone()
            } else {
                l.send2me_id.clone()
            };
            (numeric_uid, l.display_name.clone())
        })
        .unwrap_or_else(|| ("0".into(), "Zalo User".into()));

    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let log_dir = cwd.join("dump");
    let _ = std::fs::create_dir_all(&log_dir);

    let call_log = log_dir.join("call.log").to_string_lossy().to_string();
    let zrtc_log = log_dir.join("zrtc.log").to_string_lossy().to_string();
    let crash_dmp = log_dir.join("crash.dmp").to_string_lossy().to_string();

    let os_info = format!(
        "Windows_NT_10.0_win32_x64;{} ({})",
        s.computer_name,
        std::env::consts::ARCH
    );

    json!({
        "type": "update",
        "command": command,
        "data": {
            "local": {
                "id": uid,
                "avatar": "",
                "name": if dname.is_empty() { "Zalo User" } else { &dname }
            },
            "osInfo": os_info,
            "mainWindowId": uid,
            "logPath": call_log,
            "zrtcLogPath": zrtc_log,
            "dumpPath": crash_dmp,
            "clientVersion": 694,
            "language": "vi",
            "timeoutMakeCall2ZRtp": 15000,
            "enablePreviewDeviceOutgoing": true,
            "enablePreviewDeviceIncall": true,
            "enableUnstableConnecting": true,
            "receiveCallWhileNoMicrophoneDetected": true,
            "receiveCallWhileNoSpeakerDetected": true,
            "autoAudioInput": true,
            "autoAudioOutput": true,
            "defaultAudInputDevice": null,
            "defaultAudOutputDevice": null,
            "defaultVidDevice": null
        },
        "_optional": !should_start_native
    })
}

/// Build the `makeCall` request frame (`makeCall` in `[zcall-v2] call-helper`).
pub fn build_make_call_payload(
    partner_id: &str,
    partner_name: &str,
    partner_avatar: Option<&str>,
    is_video: bool,
    is_group: bool,
) -> Value {
    let call_type = CallType::from_flags(is_video, is_group) as u8;
    let avatar_url = partner_avatar.unwrap_or("");
    let group_info = if is_group {
        let clean_gid = partner_id
            .trim_start_matches("group_")
            .trim_start_matches('g')
            .trim_start_matches('G');
        json!({
            "id": format!("group_{clean_gid}"),
            "name": partner_name,
            "avatar": avatar_url
        })
    } else {
        Value::Null
    };

    json!({
        "type": "request",
        "command": "makeCall",
        "data": {
            "partner": [
                {
                    "id": partner_id,
                    "avatar": avatar_url,
                    "name": partner_name
                }
            ],
            "type": call_type,
            "groupInfo": group_info,
            "isFirstCall": false
        }
    })
}

// Outbound Native-to-Server Signaling (`/api/voicecall/*` & `/api/voicecall/group/*`)

fn voice_call_domain(s: &Session) -> &str {
    if s.domains.voice_call.is_empty() {
        "https://voicecall-wpa.chat.zalo.me"
    } else {
        &s.domains.voice_call
    }
}

/// Normalize a `/api/voicecall/*` response `data` field so `ZaloCall.exe` (`zmessagedeseralizer.cpp`)
/// always receives a non-null JSON object (`Json::Value::isObject() == true`).
pub fn normalize_voicecall_data(raw: Value) -> Value {
    match raw {
        Value::Object(_) => raw,
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                json!({})
            } else if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
                match parsed {
                    Value::Object(_) => parsed,
                    other => json!({ "value": other }),
                }
            } else {
                json!({ "value": s })
            }
        }
        Value::Null => json!({}),
        other => json!({ "value": other }),
    }
}

async fn voicecall_get(s: &Session, endpoint_path: &str, payload: &Value) -> Result<Value> {
    if s.login.is_none() {
        bail!("chưa đăng nhập");
    }
    let encoded = s.encoded_params(payload)?;
    let host = voice_call_domain(s).trim_end_matches('/').to_string();
    trace_line("VCALL", format!("{host}{endpoint_path}"));
    // `ZCALL_ZPW=ver:type` overrides `zpw_ver`/`zpw_type` **for voicecall only**. The captured
    // official desktop sends `693&24` on these endpoints while the rest of its API surface uses
    // `694&30`, so this knob tests whether the backend keys the invite/media decision on the pair.
    let zpw = std::env::var("ZCALL_ZPW")
        .ok()
        .filter(|v| v.contains(':'))
        .map(|v| {
            let (ver, ty) = v.split_once(':').unwrap();
            format!("zpw_ver={}&zpw_type={}", ver.trim(), ty.trim())
        })
        .unwrap_or_else(|| s.common_params());
    let url = format!(
        "{}{endpoint_path}?{}&params={encoded}",
        voice_call_domain(s).trim_end_matches('/'),
        zpw
    );
    let resp = s.get(&url).await?;
    let decrypted = s.maybe_decrypt(resp, s.session_key_bytes()).await;
    if let Some(code) = decrypted.get("error_code").and_then(Value::as_i64) {
        if code != 0 {
            let msg = decrypted
                .get("error_message")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            bail!("voicecall error {code}: {msg}");
        }
    }
    let raw_data = decrypted.get("data").cloned().unwrap_or(Value::Null);
    Ok(normalize_voicecall_data(raw_data))
}

/// Upgrade the active Zalo session on the backend to PC desktop (`type=24`, `client_version=665`)
/// so `/api/voicecall/group/requestcall` (`12433`) is enabled even after a Web (`type=30`) QR login.
pub async fn upgrade_session_for_group_call(s: &Session) -> Result<()> {
    let client_time = crate::login::unix_now();
    let payload = json!({
        "imei": s.imei,
        "computer_name": s.computer_name,
        "language": "vi",
        "ts": client_time,
    });
    let cipher = crate::param_cipher::ParamCipher::new("24", &s.imei, client_time)?;
    let body = cipher.build_body("24", "665", &payload, "getlogininfo")?;
    let query = body
        .as_object()
        .map(|m| {
            m.iter()
                .map(|(k, v)| {
                    let s = v
                        .as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| v.to_string());
                    format!("{k}={}", crate::session::urlencode(&s))
                })
                .collect::<Vec<_>>()
                .join("&")
        })
        .unwrap_or_default();
    for host in [&s.domains.auth, &s.domains.wpa_chat] {
        let url = format!("{host}/api/login/getLoginInfo?{query}&nretry=0");
        if s.get(&url).await.is_ok() {
            break;
        }
    }
    Ok(())
}

/// Append a diagnostic line to `call_trace.log` (current directory) and mirror it to stderr.
///
/// The trace contains decrypted signaling payloads (call ids, session ids, RTP addresses),
/// so treat `call_trace.log` like `session.json`: never commit it.
pub fn trace_line(tag: &str, body: impl AsRef<str>) {
    use std::io::Write;
    let body = body.as_ref();
    let ts = crate::login::unix_now();
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("call_trace.log")
    {
        let _ = writeln!(f, "[{ts}] {tag} {body}");
    }
    eprintln!("[call] {tag} {body}");
}

/// Execute the exact Zalo signaling HTTP endpoint for a native `sendSignal` command (`handleSendSignal`).
/// Every request/response pair is mirrored into `call_trace.log`.
pub async fn dispatch_send_signal(s: &Session, command: i64, n: &Value) -> Result<Value> {
    trace_line("SIG>", format!("cmd={command} {}", n));
    let result = dispatch_send_signal_inner(s, command, n).await;
    match &result {
        Ok(v) => trace_line("SIG<", format!("cmd={command} {v}")),
        Err(e) => trace_line("SIG!", format!("cmd={command} err={e}")),
    }
    result
}

async fn dispatch_send_signal_inner(s: &Session, command: i64, n: &Value) -> Result<Value> {
    // Outbound-dial lock: `401`/`416` are the only commands that create a call record server-side,
    // so refusing them here covers the GUI, `call_probe` and any future caller in one place.
    if matches!(command, 401 | 416) {
        let callee = n
            .get("calleeId")
            .map(|v| match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            })
            .unwrap_or_default();
        ensure_call_target_allowed(&callee, "", false)?;
    }

    match command {
        // 401 -> cmd 11300: `/api/voicecall/requestcall`
        401 => {
            // The server pushes the callee invite at *this* request, so the media description has
            // to ride on the 401: the official client sends `extendData` (with its cached relay in
            // `serverAddr`), `rtpAddress`, `rtcpAddress` and its own `session` here — and nothing
            // else. The desktop body has exactly these seven keys: no `typeRequest`, no `imei`,
            // no `subCommand` (`subCommand:3` belongs to the 416 only). Extra keys made the
            // backend degrade the invite (`params.status=5`, `extendData` stripped).
            let has_media = n
                .get("extendData")
                .filter(|v| !v.is_null() && v.as_str() != Some(""))
                .is_some();
            let body = if has_media {
                json!({
                    "callId": n.get("callId").cloned().unwrap_or(json!(0)),
                    "calleeId": n.get("calleeId").cloned().unwrap_or(json!("")),
                    "codec": n.get("codec").cloned().unwrap_or(json!("[]")),
                    "extendData": n.get("extendData").cloned().unwrap_or(json!("")),
                    "rtcpAddress": n.get("rtcpAddress").cloned().unwrap_or(json!("")),
                    "rtpAddress": n.get("rtpAddress").cloned().unwrap_or(json!("")),
                    "session": n.get("session").cloned().unwrap_or(json!("")),
                })
            } else {
                // Legacy path (no cached relay yet): keep the original minimal dial body.
                json!({
                    "calleeId": n.get("calleeId").cloned().unwrap_or(json!("")),
                    "callId": n.get("callId").cloned().unwrap_or(json!(0)),
                    "codec": n.get("codec").cloned().unwrap_or(json!("[]")),
                    "typeRequest": n.get("type").cloned().unwrap_or(json!(1)),
                    "imei": s.imei,
                })
            };
            voicecall_get(s, "/api/voicecall/requestcall", &body).await
        }
        // 416 -> cmd 11301: `/api/voicecall/request`
        416 => {
            let mut body = json!({
                "calleeId": n.get("calleeId").cloned().unwrap_or(json!("")),
                "rtcpAddress": n.get("rtcpAddress").cloned().unwrap_or(json!("")),
                "rtpAddress": n.get("rtpAddress").cloned().unwrap_or(json!("")),
                "codec": n.get("codec").cloned().unwrap_or(json!("[]")),
                "session": n.get("session").cloned().unwrap_or(json!("")),
                "callId": n.get("callId").cloned().unwrap_or(json!(0)),
                "imei": s.imei,
            });
            if let Some(ext) = n.get("extendData").filter(|v| !v.is_null()) {
                if let Some(obj) = body.as_object_mut() {
                    obj.insert("extendData".into(), ext.clone());
                    obj.insert("subCommand".into(), json!(3));
                }
            }
            voicecall_get(s, "/api/voicecall/request", &body).await
        }
        // 407 -> cmd 11302: `/api/voicecall/ringring`
        407 => {
            let body = json!({
                "callerId": n.get("callerId").cloned().unwrap_or(json!("")),
                "callId": n.get("callId").cloned().unwrap_or(json!(0)),
                "status": 0,
                "imei": s.imei,
            });
            voicecall_get(s, "/api/voicecall/ringring", &body).await
        }
        // 402 -> cmd 11303: `/api/voicecall/answer`
        402 => {
            // Mirror the official `sendAnswerCall(callerId, callId, status, codec, extendData,
            // rtcpAddress, rtpAddress, session_id)`: keys with empty values are omitted the same
            // way `JSON.stringify` drops `undefined`, because the server answers `114` for an
            // empty `rtpAddress`/`session_id`.
            let mut body = json!({});
            let obj = body.as_object_mut().expect("json object");
            for key in [
                "callerId",
                "callId",
                "status",
                "codec",
                "rtcpAddress",
                "rtpAddress",
            ] {
                if let Some(v) = n.get(key) {
                    if !v.is_null() {
                        obj.insert(key.to_string(), v.clone());
                    }
                }
            }
            let sess = n
                .get("session_id")
                .or_else(|| n.get("session"))
                .filter(|v| v.as_str().map(|x| !x.is_empty()).unwrap_or(true));
            if let Some(v) = sess {
                obj.insert("session_id".to_string(), v.clone());
            }
            if let Some(v) = n.get("imei").filter(|v| !v.is_null()) {
                obj.insert("imei".to_string(), v.clone());
            }
            if let Some(ext) = n.get("extendData").filter(|v| !v.is_null()) {
                obj.insert("extendData".to_string(), ext.clone());
                obj.insert("subCommand".to_string(), json!(3));
            }
            voicecall_get(s, "/api/voicecall/answer", &body).await
        }
        // 408 -> cmd 11304: `/api/voicecall/answerack`
        408 => {
            let body = json!({
                "calleeId": n.get("calleeId").cloned().unwrap_or(json!("")),
                "callId": n.get("callId").cloned().unwrap_or(json!(0)),
                "status": 0,
                "imei": s.imei,
            });
            voicecall_get(s, "/api/voicecall/answerack", &body).await
        }
        // 405 -> cmd 11305: `/api/voicecall/cancel`
        405 => {
            let body = json!({
                "callerId": n.get("toId").or_else(|| n.get("callerId")).cloned().unwrap_or(json!("")),
                "callId": n.get("callId").cloned().unwrap_or(json!(0)),
                "callType": n.get("callType").cloned().unwrap_or(json!(1)),
                "status": 0,
                "imei": s.imei,
            });
            voicecall_get(s, "/api/voicecall/cancel", &body).await
        }
        // 409 -> cmd 11306: `/api/voicecall/endcall`
        409 => {
            let body = json!({
                "uidTo": n.get("toId").or_else(|| n.get("uidTo")).cloned().unwrap_or(json!("")),
                "callId": n.get("callId").cloned().unwrap_or(json!(0)),
                "status": 3,
                "imei": s.imei,
            });
            voicecall_get(s, "/api/voicecall/endcall", &body).await
        }
        // 411 -> cmd 11307: `/api/voicecall/holdreq`
        411 => {
            let body = json!({ "toId": n.get("toId").cloned().unwrap_or(json!("")) });
            voicecall_get(s, "/api/voicecall/holdreq", &body).await
        }
        // 412 -> cmd 11308: `/api/voicecall/holdresp`
        412 => {
            let body = json!({ "toId": n.get("toId").cloned().unwrap_or(json!("")) });
            voicecall_get(s, "/api/voicecall/holdresp", &body).await
        }
        // 413 -> cmd 11309: `/api/voicecall/unholdreq`
        413 => {
            let body = json!({ "toId": n.get("toId").cloned().unwrap_or(json!("")) });
            voicecall_get(s, "/api/voicecall/unholdreq", &body).await
        }
        // 414 -> cmd 11310: `/api/voicecall/unholdresp`
        414 => {
            let body = json!({ "toId": n.get("toId").cloned().unwrap_or(json!("")) });
            voicecall_get(s, "/api/voicecall/unholdresp", &body).await
        }
        // 406 -> cmd 11311: `/api/voicecall/logendcall`
        406 => {
            let body = json!({
                "call_id": n.get("callId").cloned().unwrap_or(json!(0)),
                "partner_id": n.get("partnerId").cloned().unwrap_or(json!("")),
                "status": n.get("status").cloned().unwrap_or(json!(0)),
                "logdata": n.get("data").cloned().unwrap_or(json!("")),
                "duration": n.get("duration").cloned().unwrap_or(json!(0)),
                "role": n.get("role").cloned().unwrap_or(json!(0)),
                "imei": s.imei,
            });
            voicecall_get(s, "/api/voicecall/logendcall", &body).await
        }
        // 12006 -> `/api/voicecall/conf` (cam/mic toggle & audio-to-video upgrade)
        12006 => {
            let body = json!({
                "calleeId": n.get("calleeId").cloned().unwrap_or(json!("")),
                "callId": n.get("callId").cloned().unwrap_or(json!(0)),
                "isOnCam": n.get("isOnCam").cloned().unwrap_or(json!(0)),
                "isOnMic": n.get("isOnMic").cloned().unwrap_or(json!(1)),
                "data": n.get("data").cloned().unwrap_or(json!("")),
            });
            voicecall_get(s, "/api/voicecall/conf", &body).await
        }
        // 12064 -> `/api/voicecall/requestsharescreen`
        12064 => {
            let body = json!({
                "uidTo": n.get("uidTo").cloned().unwrap_or(json!("")),
                "callId": n.get("callId").cloned().unwrap_or(json!(0)),
                "status": n.get("status").cloned().unwrap_or(json!(0)),
            });
            voicecall_get(s, "/api/voicecall/requestsharescreen", &body).await
        }
        // 12433 -> `/api/voicecall/group/requestcall`
        12433 => {
            let body = json!({
                "groupId": n.get("groupId").cloned().unwrap_or(json!("")),
                "callId": n.get("callId").cloned().unwrap_or(json!(0)),
                "typeRequest": n.get("typeRequest").cloned().unwrap_or(json!(5)),
                "data": n.get("data").cloned().unwrap_or(json!("")),
                "partners": n.get("partners").cloned().unwrap_or(json!([])),
            });
            voicecall_get(s, "/api/voicecall/group/requestcall", &body).await
        }
        // 12434 -> `/api/voicecall/group/request`
        12434 => {
            let body = json!({
                "calleeId": n.get("calleeId").cloned().unwrap_or(json!("")),
                "callId": n.get("callId").cloned().unwrap_or(json!(0)),
                "callType": n.get("callType").cloned().unwrap_or(json!(5)),
                "data": n.get("data").cloned().unwrap_or(json!("")),
                "session": n.get("session").cloned().unwrap_or(json!("")),
                "partners": n.get("partners").cloned().unwrap_or(json!([])),
                "groupId": n.get("groupId").cloned().unwrap_or(json!("")),
            });
            voicecall_get(s, "/api/voicecall/group/request", &body).await
        }
        // 12435 -> `/api/voicecall/group/adduser` (`groupId` also accepted)
        12435 => {
            let body = json!({
                "calleeId": n.get("calleeId").cloned().unwrap_or(json!("")),
                "callId": n.get("callId").cloned().unwrap_or(json!(0)),
                "callType": n.get("callType").cloned().unwrap_or(json!(5)),
                "hostCall": n.get("hostCall").cloned().unwrap_or(json!("")),
                "data": n.get("data").cloned().unwrap_or(json!("")),
                "session": n.get("session").cloned().unwrap_or(json!("")),
                "partners": n.get("partners").cloned().unwrap_or(json!([])),
                "groupId": n.get("groupId").cloned().unwrap_or(json!("")),
            });
            voicecall_get(s, "/api/voicecall/group/adduser", &body).await
        }
        // 12436 -> `/api/voicecall/group/answer`
        12436 => {
            let body = json!({
                "calleeId": n.get("calleeId").cloned().unwrap_or(json!("")),
                "callId": n.get("callId").cloned().unwrap_or(json!(0)),
                "callType": n.get("callType").cloned().unwrap_or(json!(5)),
                "hostCall": n.get("hostCall").cloned().unwrap_or(json!("")),
                "data": n.get("data").cloned().unwrap_or(json!("")),
                "partners": n.get("partners").cloned().unwrap_or(json!([])),
                "groupId": n.get("groupId").cloned().unwrap_or(json!("")),
            });
            voicecall_get(s, "/api/voicecall/group/answer", &body).await
        }
        // 12437 -> `/api/voicecall/group/cancel`
        12437 => {
            let body = json!({
                "calleeId": n.get("calleeId").cloned().unwrap_or(json!("")),
                "callId": n.get("callId").cloned().unwrap_or(json!(0)),
                "callType": n.get("callType").cloned().unwrap_or(json!(5)),
                "hostCall": n.get("hostCall").cloned().unwrap_or(json!("")),
                "data": n.get("data").cloned().unwrap_or(json!("")),
                "partners": n.get("partners").cloned().unwrap_or(json!([])),
                "groupId": n.get("groupId").cloned().unwrap_or(json!("")),
            });
            voicecall_get(s, "/api/voicecall/group/cancel", &body).await
        }
        // 12438 -> `/api/voicecall/group/endcall`
        12438 => {
            let body = json!({
                "calleeId": n.get("calleeId").cloned().unwrap_or(json!("")),
                "callId": n.get("callId").cloned().unwrap_or(json!(0)),
                "callType": n.get("callType").cloned().unwrap_or(json!(5)),
                "hostCall": n.get("hostCall").cloned().unwrap_or(json!("")),
                "data": n.get("data").cloned().unwrap_or(json!("")),
                "partners": n.get("partners").cloned().unwrap_or(json!([])),
                "groupId": n.get("groupId").cloned().unwrap_or(json!("")),
            });
            voicecall_get(s, "/api/voicecall/group/endcall", &body).await
        }
        // 12439 -> `/api/voicecall/group/ringring`
        12439 => {
            let body = json!({
                "calleeId": n.get("calleeId").cloned().unwrap_or(json!("")),
                "callId": n.get("callId").cloned().unwrap_or(json!(0)),
                "callType": n.get("callType").cloned().unwrap_or(json!(5)),
                "hostCall": n.get("hostCall").cloned().unwrap_or(json!("")),
                "data": n.get("data").cloned().unwrap_or(json!("")),
                "partners": n.get("partners").cloned().unwrap_or(json!([])),
            });
            voicecall_get(s, "/api/voicecall/group/ringring", &body).await
        }
        // 12445 -> `/api/voicecall/group/state`
        12445 => {
            let body = json!({
                "callId": n.get("callId").cloned().unwrap_or(json!(0)),
                "hostCall": n.get("hostCall").cloned().unwrap_or(json!("")),
                "callType": n.get("callType").cloned().unwrap_or(json!(5)),
            });
            voicecall_get(s, "/api/voicecall/group/state", &body).await
        }
        // 12446 -> `/api/voicecall/group/finish`
        12446 => {
            let body = json!({
                "callId": n.get("callId").cloned().unwrap_or(json!(0)),
                "callType": n.get("callType").cloned().unwrap_or(json!(5)),
                "data": n.get("data").cloned().unwrap_or(json!("")),
                "duration": n.get("duration").cloned().unwrap_or(json!(0)),
                "hostCall": n.get("hostCall").cloned().unwrap_or(json!("")),
                "partners": n.get("partners").cloned().unwrap_or(json!([])),
                "status": n.get("status").cloned().unwrap_or(json!(0)),
                "joinTime": n.get("joinTime").cloned().unwrap_or(json!(0)),
            });
            voicecall_get(s, "/api/voicecall/group/finish", &body).await
        }
        // 12447 -> `/api/voicecall/group/notify`
        12447 => {
            let body = json!({
                "callId": n.get("callId").cloned().unwrap_or(json!(0)),
                "hostCall": n.get("hostCall").cloned().unwrap_or(json!("")),
                "callType": n.get("callType").cloned().unwrap_or(json!(5)),
                "status": n.get("status").cloned().unwrap_or(json!(0)),
                "data": n.get("data").cloned().unwrap_or(json!("")),
            });
            voicecall_get(s, "/api/voicecall/group/notify", &body).await
        }
        // 12097 -> `/api/voicecall/group/ping`
        12097 => {
            let body = json!({
                "callId": n.get("callId").cloned().unwrap_or(json!(0)),
                "hostCall": n.get("hostCall").cloned().unwrap_or(json!("")),
                "userId": n.get("userId").cloned().unwrap_or(json!("")),
                "callstate": n.get("callState").cloned().unwrap_or(json!(0)),
                "audiostate": n.get("audioState").cloned().unwrap_or(json!(0)),
                "videostate": n.get("videoState").cloned().unwrap_or(json!(0)),
                "params": n.get("params").cloned().unwrap_or(json!("")),
            });
            voicecall_get(s, "/api/voicecall/group/ping", &body).await
        }
        // 12098 -> `/api/voicecall/group/broadcast`
        12098 => {
            let call_st = n
                .get("callState")
                .or_else(|| n.get("callstate"))
                .cloned()
                .unwrap_or(json!(3));
            let aud_st = n
                .get("audioState")
                .or_else(|| n.get("audiostate"))
                .or_else(|| n.get("isOnMic"))
                .cloned()
                .unwrap_or(json!(1));
            let vid_st = n
                .get("videoState")
                .or_else(|| n.get("videostate"))
                .or_else(|| n.get("isOnCam"))
                .cloned()
                .unwrap_or(json!(0));
            let host_val = n
                .get("hostCall")
                .or_else(|| n.get("groupId"))
                .cloned()
                .unwrap_or(json!(""));
            let self_uid_val = n.get("userId").cloned().unwrap_or_else(|| {
                s.zpw_sek
                    .as_deref()
                    .and_then(|sek| sek.split('.').nth(1))
                    .and_then(|u| u.parse::<u64>().ok())
                    .map(|u| json!(u))
                    .unwrap_or_else(|| json!(""))
            });
            let body = json!({
                "callId": n.get("callId").cloned().unwrap_or(json!(0)),
                "hostCall": host_val,
                "userId": self_uid_val,
                "callstate": call_st,
                "audiostate": aud_st,
                "videostate": vid_st,
                "params": n.get("params").cloned().unwrap_or(json!("")),
            });
            voicecall_get(s, "/api/voicecall/group/broadcast", &body).await
        }
        // 12043 -> `/api/voicecall/group/join`
        12043 => {
            let body = json!({
                "userId": n.get("userId").cloned().unwrap_or(json!("")),
                "callId": n.get("callId").cloned().unwrap_or(json!(0)),
                "hostCall": n.get("hostCall").cloned().unwrap_or(json!("")),
                "status": n.get("status").cloned().unwrap_or(json!(0)),
                "srcJoinCall": n.get("srcJoinCall").cloned().unwrap_or(json!(0)),
                "audiostate": n.get("audioState").cloned().unwrap_or(json!(0)),
                "videostate": n.get("videoState").cloned().unwrap_or(json!(0)),
                "data": n.get("data").cloned().unwrap_or(json!("")),
            });
            voicecall_get(s, "/api/voicecall/group/join", &body).await
        }
        // 12044 -> `/api/voicecall/group/sharescreen`
        12044 => {
            let body = json!({
                "userId": n.get("userId").cloned().unwrap_or(json!("")),
                "callId": n.get("callId").cloned().unwrap_or(json!(0)),
                "hostCall": n.get("hostCall").cloned().unwrap_or(json!("")),
                "status": n.get("status").cloned().unwrap_or(json!(0)),
                "audiostate": n.get("audioState").cloned().unwrap_or(json!(0)),
                "videostate": n.get("videoState").cloned().unwrap_or(json!(0)),
                "data": n.get("data").cloned().unwrap_or(json!("")),
            });
            voicecall_get(s, "/api/voicecall/group/sharescreen", &body).await
        }
        other => bail!("unsupported call sendSignal command: {other}"),
    }
}

// Incoming VoIP Control Polling (`getControllFromPolling`, cmd `99101`)

/// State machine for `lp_control` (`p4-ctl-chat.zaloapp.com`, `queueIds: ["4", "5"]`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CtrlPollState {
    pub last_action_id: String,
    pub last_action_id_other: String,
    pub queues: BTreeMap<String, QueueCursor>,
}

impl Default for CtrlPollState {
    fn default() -> Self {
        let mut queues = BTreeMap::new();
        // Queue ids the official PC client tracks for `lp_ctrl` (`evict_broadcast_queues.lp_ctrl`).
        // `ZCALL_QUEUES=a,b,c` replaces the set (dev knob). Captured ground truth: the official
        // desktop subscribes to `603_1`, `603_0`, `604_0`, and the full media-carrying
        // `act:"request"` invite only arrives on those; the generic set below yields only the
        // ~716-byte `act:"answer"` stub.
        let ids: Vec<String> = std::env::var("ZCALL_QUEUES")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(|v| {
                v.split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_else(|| {
                ["4", "5", "14", "17", "18", "19", "20"]
                    .iter()
                    .map(|s| s.to_string())
                    .collect()
            });
        for qid in ids {
            queues.insert(
                qid,
                QueueCursor {
                    last_id: "1".into(),
                    ids: Vec::new(),
                },
            );
        }
        Self {
            last_action_id: "1".into(),
            last_action_id_other: "1".into(),
            queues,
        }
    }
}

impl CtrlPollState {
    pub fn encode_params(&self) -> String {
        use base64::Engine;
        let q_json = serde_json::to_string(&self.queues).unwrap_or_else(|_| "{}".into());
        let b64 = base64::engine::general_purpose::STANDARD.encode(q_json.as_bytes());
        let tail = crate::session::urlencode(&format!("{b64},1"));
        format!(
            "{},{},{}",
            self.last_action_id, self.last_action_id_other, tail
        )
    }

    pub fn update_from_response(&mut self, data_node: &Value) {
        if let Some(reset_id) = data_node.get("resetLastActionId").and_then(Value::as_str) {
            if reset_id != "0" && reset_id.parse::<u128>().unwrap_or(0) > 0 {
                self.last_action_id = reset_id.to_string();
                self.last_action_id_other = "1".into();
                for q in self.queues.values_mut() {
                    q.last_id = reset_id.to_string();
                    q.ids.clear();
                }
                return;
            }
        }
        if let Some(lai) = data_node.get("lastActionId").and_then(Value::as_str) {
            if lai != "0"
                && lai.parse::<u128>().unwrap_or(0)
                    > self.last_action_id.parse::<u128>().unwrap_or(0)
            {
                self.last_action_id = lai.to_string();
            }
        }
        if let Some(qs) = data_node.get("queueStatus").and_then(Value::as_object) {
            for (qid, qval) in qs {
                let entry = self
                    .queues
                    .entry(qid.clone())
                    .or_insert_with(|| QueueCursor {
                        last_id: "1".into(),
                        ids: Vec::new(),
                    });
                if let Some(lid) = qval.get("lastId").and_then(Value::as_str) {
                    if lid != "0"
                        && lid.parse::<u128>().unwrap_or(0)
                            > entry.last_id.parse::<u128>().unwrap_or(0)
                    {
                        entry.last_id = lid.to_string();
                    }
                }
                // The server keeps re-delivering a queue entry until the client echoes its
                // action id back in `ids`. `getIdsForParam()` does exactly this upstream.
                if let Some(ids_arr) = qval.get("ids").and_then(Value::as_array) {
                    let max_lid = entry.last_id.parse::<u128>().unwrap_or(u128::MAX);
                    let mut new_ids: Vec<String> = ids_arr
                        .iter()
                        .filter_map(|v| match v {
                            Value::String(s) if !s.is_empty() => Some(s.clone()),
                            Value::Number(n) => Some(n.to_string()),
                            _ => None,
                        })
                        .filter(|s| s.parse::<u128>().map(|n| n <= max_lid).unwrap_or(true))
                        .collect();
                    if !new_ids.is_empty() {
                        new_ids.sort_by_key(|s| std::cmp::Reverse(s.parse::<u128>().unwrap_or(0)));
                        new_ids.dedup();
                        new_ids.truncate(10);
                        new_ids.reverse();
                        entry.ids = new_ids;
                    } else {
                        entry.ids.clear();
                    }
                }
            }
        }
    }
}

/// Control events carry their media handshake as a JSON **string** inside `data.params`
/// (`sessId`, `rtpIP`, `codec`, `extendData`, ...). Return it parsed for callers that need
/// to answer an invite.
pub fn event_media_params(data: &Value) -> Value {
    let Some(raw) = data.get("params").and_then(Value::as_str) else {
        return Value::Null;
    };
    let trimmed = raw.trim();
    if !(trimmed.starts_with('{') || trimmed.starts_with('[')) {
        return Value::Null;
    }
    serde_json::from_str::<Value>(trimmed).unwrap_or(Value::Null)
}

/// Extract `voip` control events from a decrypted `getControllFromPolling` payload (`_processCtrlMessages`).
pub fn extract_voip_controls(data_node: &Value) -> Vec<Value> {
    let mut voip_events = Vec::new();
    let Some(controls) = data_node.get("controls").and_then(Value::as_array) else {
        return voip_events;
    };
    for item in controls {
        let Some(mut content) = item.get("content").cloned() else {
            continue;
        };
        let act_type = content
            .get("act_type")
            .and_then(Value::as_str)
            .unwrap_or("");
        if act_type != "voip" {
            continue;
        }
        if let Some(data_str) = content.get("data").and_then(Value::as_str) {
            let trimmed = data_str.trim();
            if trimmed.starts_with('{') || trimmed.starts_with('[') {
                if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
                    if let Some(obj) = content.as_object_mut() {
                        obj.insert("data".into(), parsed);
                    }
                }
            }
        }
        voip_events.push(content);
    }
    voip_events
}

/// Decoded control events returned by a single `lp_control` long-poll cycle.
#[derive(Debug, Default)]
pub struct PolledControlEvents {
    pub voip: Vec<Value>,
    pub mute: Vec<crate::chat::MuteControlEvent>,
    pub typing: Vec<crate::chat::TypingEvent>,
    pub seen: Vec<crate::chat::SeenEvent>,
    pub sync: Vec<crate::chat::MobileSyncControlEvent>,
    pub archived_chat: Vec<crate::chat::ArchivedChatControlEvent>,
    pub archived_chat_status: Vec<crate::chat::ArchivedChatStatusEvent>,
    /// True on an initial-cursor poll when historical `my_settings` events contained
    /// `archived_chat_status`, signalling the worker to run an authoritative GET instead of
    /// applying historical replay values directly.
    pub archived_status_needs_resync: bool,
}

/// Decode a single `lp_control` response payload into structured control events.
///
/// On an initial-cursor poll (`"1"` or `"0"`), historical `archived_chat` events are preserved
/// only to drive version-guarded authoritative list reconciliation, while `archived_chat_status`
/// updates are converted into [`PolledControlEvents::archived_status_needs_resync`] so stale
/// cursor-`1` replay values cannot overwrite current account settings.
pub fn decode_polled_control_events(
    data_node: &Value,
    is_initial_cursor: bool,
    now_sec: i64,
) -> PolledControlEvents {
    let mute = crate::chat::extract_mute_controls(data_node, now_sec);
    let (typing, seen) = crate::chat::extract_typing_and_seen_controls(data_node);
    let archived_chat = crate::chat::extract_archived_chat_controls(data_node);
    let archived_chat_status = crate::chat::extract_archived_chat_status_controls(data_node);
    if is_initial_cursor {
        let now_ms = now_sec.saturating_mul(1000);
        let fresh_invites: Vec<Value> = extract_voip_controls(data_node)
            .into_iter()
            .filter(|ev| {
                let act = ev.get("act").and_then(Value::as_str).unwrap_or("");
                if !matches!(act, "request" | "group_request") {
                    return false;
                }
                let ev_ts = ev
                    .get("data")
                    .and_then(|d| d.get("ts"))
                    .and_then(|v| {
                        v.as_i64()
                            .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                    })
                    .unwrap_or(0);
                let ev_ms = if ev_ts > 0 && ev_ts < 10_000_000_000 {
                    ev_ts * 1000
                } else {
                    ev_ts
                };
                ev_ms > 0 && now_ms.saturating_sub(ev_ms) <= 45_000
            })
            .collect();
        return PolledControlEvents {
            voip: fresh_invites,
            mute,
            typing,
            seen,
            sync: Vec::new(),
            archived_chat,
            archived_chat_status: Vec::new(),
            archived_status_needs_resync: !archived_chat_status.is_empty(),
        };
    }
    let sync = crate::chat::extract_mobile_sync_controls(data_node);
    let voip = extract_voip_controls(data_node);
    PolledControlEvents {
        voip,
        mute,
        typing,
        seen,
        sync,
        archived_chat,
        archived_chat_status,
        archived_status_needs_resync: false,
    }
}

/// Poll `lp_control` (`getControllFromPolling`, cmd `99101`) once and return all decoded
/// control events including `archived_chat` and `my_settings` updates.
///
/// # Errors
/// Returns an error when not signed in or when the HTTP request fails.
pub async fn poll_control_events_full(
    s: &Session,
    state: &mut CtrlPollState,
) -> Result<PolledControlEvents> {
    if s.login.is_none() {
        bail!("chưa đăng nhập");
    }
    let is_initial_cursor = state.last_action_id == "1" || state.last_action_id == "0";
    let host = if s.domains.lp_control.is_empty() {
        "https://p4-ctl-chat.zaloapp.com"
    } else {
        &s.domains.lp_control
    };
    let ts = crate::login::unix_now();
    let url = format!(
        "{}/?{}&params={}&ts={ts}",
        host.trim_end_matches('/'),
        s.common_params(),
        state.encode_params()
    );
    let resp = s.get(&url).await?;
    let decrypted = s.maybe_decrypt(resp, s.session_key_bytes()).await;
    let mut data_node = decrypted.get("data").unwrap_or(&decrypted);
    if let Some(inner) = data_node.get("data").filter(|v| v.is_object()) {
        data_node = inner;
    }
    state.update_from_response(data_node);
    crate::chat::dispatch_file_done_controls(data_node);
    let events = decode_polled_control_events(data_node, is_initial_cursor, ts);
    if !is_initial_cursor && !events.voip.is_empty() {
        trace_line(
            "CTRL",
            format!(
                "n={} lastActionId={} raw={}",
                events.voip.len(),
                state.last_action_id,
                data_node
            ),
        );
    }
    Ok(events)
}

/// Poll `lp_control` (`getControllFromPolling`, cmd `99101`) once and return incoming VoIP
/// control events, real-time conversation mute/unmute events, typing indicators, seen events,
/// and mobile sync control events (`transfer_msg` / `syncmsgmb` / `transfer_sync2`).
pub async fn poll_control_events(
    s: &Session,
    state: &mut CtrlPollState,
) -> Result<(
    Vec<Value>,
    Vec<crate::chat::MuteControlEvent>,
    Vec<crate::chat::TypingEvent>,
    Vec<crate::chat::SeenEvent>,
    Vec<crate::chat::MobileSyncControlEvent>,
)> {
    let batch = poll_control_events_full(s, state).await?;
    Ok((
        batch.voip,
        batch.mute,
        batch.typing,
        batch.seen,
        batch.sync,
    ))
}

/// Poll `lp_control` (`getControllFromPolling`, cmd `99101`) once and return any incoming VoIP control events.
pub async fn poll_voip_controls(s: &Session, state: &mut CtrlPollState) -> Result<Vec<Value>> {
    let (voip, _, _, _, _) = poll_control_events(s, state).await?;
    Ok(voip)
}

// Pure-Rust In-App VoIP Signaling & ZRTP Relay Engine (Zero external `ZaloCall.exe` process)

struct GroupMemberLeg {
    call_id: i64,
    partner_id: String,
    is_connected: bool,
    from_uid_u32: u32,
    partner_uid_u32: u32,
    sess_id: String,
    rtp_ip: String,
    rtcp_ip: String,
    extend_data: String,
    relay_token: u32,
    server_tokens: BTreeMap<String, u32>,
    udp_rtp_sock: Option<Arc<tokio::net::UdpSocket>>,
    udp_rtcp_sock: Option<Arc<tokio::net::UdpSocket>>,
    keepalive_abort: Option<tokio::sync::watch::Sender<bool>>,
    media: Option<crate::media::MediaHandle>,
}

impl Drop for GroupMemberLeg {
    fn drop(&mut self) {
        if let Some(tx) = self.keepalive_abort.take() {
            let _ = tx.send(true);
        }
    }
}

static CALL_AUDIO_GEN_SEQ: AtomicU64 = AtomicU64::new(1);

fn next_call_audio_gen() -> u64 {
    CALL_AUDIO_GEN_SEQ.fetch_add(1, Ordering::Relaxed)
}

struct PureRustCallState {
    call_id: i64,
    dial_id: Option<u64>,
    audio_gen: u64,
    thread_id: String,
    partner_id: String,
    partner_name: String,
    is_video: bool,
    mic_enabled: bool,
    cam_enabled: bool,
    is_group: bool,
    is_native_group: bool,
    is_caller: bool,
    is_connected: bool,
    answer_in_progress: bool,
    started_at: std::time::Instant,
    sess_id: String,
    rtp_ip: String,
    rtcp_ip: String,
    extend_data: String,
    from_uid_u32: u32,
    partner_uid_u32: u32,
    relay_token: u32,
    group_id_u32: u32,
    group_host_call: String,
    group_partners_str: String,
    group_pending_uids: Vec<u32>,
    group_active_uids: Vec<u32>,
    server_tokens: BTreeMap<String, u32>,
    udp_rtp_sock: Option<Arc<tokio::net::UdpSocket>>,
    udp_rtcp_sock: Option<Arc<tokio::net::UdpSocket>>,
    keepalive_abort: Option<tokio::sync::watch::Sender<bool>>,
    /// Phase 1 audio session (mic->speaker pass-through). None until media starts.
    audio: Option<crate::audio::AudioHandle>,
    /// Phase 2 media session (Opus/RTP over UDP). None until connected.
    media: Option<crate::media::MediaHandle>,
    /// Additional concurrent member legs for multi-member group calls.
    extra_legs: Vec<GroupMemberLeg>,
    /// Invite gốc (media/data) để probe UDP + answer SAU khi user bấm Nghe.
    /// Passive ringing: invite tới chỉ hiện chuông, không gửi 407/probe,
    /// tránh chiếm relay khiến mobile không vào được call.
    invite_payload: Value,
    /// Đã gửi 407 ringing lên server chưa (chỉ gửi khi user bấm Nghe).
    ringing_sent: bool,
}

impl PureRustCallState {
    fn swap_with_extra_leg(&mut self, idx: usize) {
        if idx >= self.extra_legs.len() {
            return;
        }
        let old_cid = self.call_id;
        let leg = &mut self.extra_legs[idx];
        std::mem::swap(&mut self.call_id, &mut leg.call_id);
        std::mem::swap(&mut self.partner_id, &mut leg.partner_id);
        std::mem::swap(&mut self.is_connected, &mut leg.is_connected);
        std::mem::swap(&mut self.from_uid_u32, &mut leg.from_uid_u32);
        std::mem::swap(&mut self.partner_uid_u32, &mut leg.partner_uid_u32);
        std::mem::swap(&mut self.sess_id, &mut leg.sess_id);
        std::mem::swap(&mut self.rtp_ip, &mut leg.rtp_ip);
        std::mem::swap(&mut self.rtcp_ip, &mut leg.rtcp_ip);
        std::mem::swap(&mut self.extend_data, &mut leg.extend_data);
        std::mem::swap(&mut self.relay_token, &mut leg.relay_token);
        std::mem::swap(&mut self.server_tokens, &mut leg.server_tokens);
        std::mem::swap(&mut self.udp_rtp_sock, &mut leg.udp_rtp_sock);
        std::mem::swap(&mut self.udp_rtcp_sock, &mut leg.udp_rtcp_sock);
        std::mem::swap(&mut self.keepalive_abort, &mut leg.keepalive_abort);
        std::mem::swap(&mut self.media, &mut leg.media);
        if self.audio_gen != 0 && self.call_id != old_cid {
            crate::media::rebind_active_media_call_id(old_cid, self.call_id, self.audio_gen);
        }
    }
}

impl Drop for PureRustCallState {
    fn drop(&mut self) {
        if let Some(tx) = self.keepalive_abort.take() {
            let _ = tx.send(true);
        }
        if self.audio_gen != 0 {
            crate::media::reset_call_audio_buffers_if_owner(self.call_id, self.audio_gen);
        }
    }
}

async fn send_hangup_signals_for_state(s_snap: Session, mut st: PureRustCallState) {
    let duration_sec = if st.is_connected {
        st.started_at.elapsed().as_secs()
    } else {
        0
    };
    let thread_id = st.thread_id.clone();
    let partner_id = st.partner_id.clone();
    let call_id = st.call_id;
    let call_type = CallType::from_flags(st.is_video, st.is_group) as u8;
    let leg_call_type: u8 = if st.is_video { 3 } else { 1 };
    let rtp_ip = st.rtp_ip.clone();
    let rtcp_ip = st.rtcp_ip.clone();
    let sess_id = st.sess_id.clone();
    let is_native_group = st.is_native_group;
    let is_caller = st.is_caller;
    let is_connected = st.is_connected;
    let group_host_call = st.group_host_call.clone();
    let group_partners_str = st.group_partners_str.clone();
    let extra_hangup: Vec<(String, i64, bool)> = st
        .extra_legs
        .drain(..)
        .map(|l| (l.partner_id.clone(), l.call_id, l.is_connected))
        .collect();
    drop(st);

    if is_native_group {
        let clean_gid = thread_id
            .trim_start_matches("group_")
            .trim_start_matches('g')
            .trim_start_matches('G')
            .to_string();
        let grp_call_type_wire: u8 = if call_type == CallType::GroupVideo as u8 {
            1
        } else {
            0
        };
        let cmd_code = if is_connected { 12438 } else { 12437 };
        let host_val: Value = group_host_call
            .parse::<u64>()
            .map(|n| json!(n))
            .unwrap_or_else(|_| json!(group_host_call));
        let partners_val = if group_partners_str.is_empty() {
            "[]".to_string()
        } else {
            group_partners_str
        };
        let body = json!({
            "calleeId": host_val,
            "callId": call_id,
            "callType": grp_call_type_wire,
            "hostCall": host_val,
            "data": "",
            "partners": partners_val,
            "groupId": clean_gid
        });
        let _ = dispatch_send_signal(&s_snap, cmd_code, &body).await;
    } else if is_caller && !is_connected {
        let req_405 = json!({
            "toId": partner_id,
            "callId": call_id,
            "callType": leg_call_type
        });
        let _ = dispatch_send_signal(&s_snap, 405, &req_405).await;
    } else if !is_caller && !is_connected {
        let req_402 = json!({
            "callerId": partner_id,
            "callId": call_id,
            "status": 3,
            "codec": "",
            "rtcpAddress": rtcp_ip,
            "rtpAddress": rtp_ip,
            "session_id": sess_id
        });
        let _ = dispatch_send_signal(&s_snap, 402, &req_402).await;
    } else {
        let req_409 = json!({
            "toId": partner_id,
            "callId": call_id
        });
        let _ = dispatch_send_signal(&s_snap, 409, &req_409).await;
        let req_406 = json!({
            "callId": call_id,
            "partnerId": partner_id,
            "status": 0,
            "data": "{}",
            "duration": duration_sec,
            "role": if is_caller { 1 } else { 0 }
        });
        let _ = dispatch_send_signal(&s_snap, 406, &req_406).await;
    }
    for (ext_pid, ext_cid, ext_conn) in extra_hangup {
        if ext_conn {
            let r409 = json!({ "toId": ext_pid, "callId": ext_cid });
            let _ = dispatch_send_signal(&s_snap, 409, &r409).await;
        } else {
            let r405 = json!({
                "toId": ext_pid,
                "callId": ext_cid,
                "callType": leg_call_type
            });
            let _ = dispatch_send_signal(&s_snap, 405, &r405).await;
        }
    }
}

/// Return true only when an active call already has a connected relay endpoint and RTP socket,
/// preventing `SetMediaState` from spawning `MediaHandle` with empty addresses and `None` sockets.
fn can_upgrade_call_media(st: &PureRustCallState) -> bool {
    st.is_connected && !st.rtp_ip.trim().is_empty() && st.udp_rtp_sock.is_some()
}

/// Convert a decimal 64-bit Zalo user ID string to the lower 32-bit `u32` ID used in ZRTP UDP headers (`std::stoull` cast to `uint32_t`).
pub fn uid_str_to_u32(uid: &str) -> u32 {
    uid.trim().parse::<u64>().unwrap_or(0) as u32
}

/// Build the binary 21-byte common ZRTP UDP request header (`0x00892F43` in `ZaloCall.exe`).
fn write_zrtp_common_header(
    buf: &mut Vec<u8>,
    payload_type: u8,
    seq_or_ts: u32,
    ssrc_or_seq: u32,
    from_id: u32,
    call_or_magic: u32,
    cmd: u16,
    sub_cmd: u8,
) {
    buf.push(0x01); // [esi+0x04] magic = 1
    buf.push(payload_type); // [esi+0x05] 0x7E for InitZRTP, 0x01 for Ping/Echo/End
    buf.extend_from_slice(&seq_or_ts.to_le_bytes()); // [esi+0x08]
    buf.extend_from_slice(&ssrc_or_seq.to_le_bytes()); // [esi+0x0C]
    buf.extend_from_slice(&from_id.to_le_bytes()); // [esi+0x10]
    buf.extend_from_slice(&call_or_magic.to_le_bytes()); // [esi+0x14]
    buf.extend_from_slice(&cmd.to_le_bytes()); // [esi+0x18]
    buf.push(sub_cmd); // [esi+0x1A]
}

/// Build `_sendRequestInitZRTPToServer` UDP packet (`0x0089419C` -> `0x008931D9` in `ZaloCall.exe`).
/// - `is_caller == true`  -> `cmd = 11 = 0x000B` (`0x008941BB: xor al, 1; add ax, 0x0B`)
/// - `is_caller == false` -> `cmd = 12 = 0x000C`
/// - `sub_cmd`: `2` for `protocol = 3` (requests `"public_ip|public_port"` in reply), `1` otherwise.
/// - Body order (`0x008931D9..0x008931EF`): `[esi+0x34] = call_id` FIRST, `[esi+0x38] = partner_uid` SECOND,
///   followed by `u16 LE` length + `sess_id`.
pub fn build_zrtp_init_packet(
    is_caller: bool,
    from_uid: u32,
    partner_uid: u32,
    call_id: u32,
    sub_cmd: u8,
    sess_id: &str,
) -> Vec<u8> {
    let cmd: u16 = if is_caller { 0x000B } else { 0x000C };
    let sess_bytes = sess_id.as_bytes();
    let mut buf = Vec::with_capacity(21 + 10 + sess_bytes.len());
    write_zrtp_common_header(&mut buf, 0x7E, 0, 0, from_uid, 0, cmd, sub_cmd);
    buf.extend_from_slice(&call_id.to_le_bytes()); // [esi+0x34] = callId
    buf.extend_from_slice(&partner_uid.to_le_bytes()); // [esi+0x38] = partnerId
    buf.extend_from_slice(&(sess_bytes.len() as u16).to_le_bytes()); // write_str_u16_le (0x00892D42)
    buf.extend_from_slice(sess_bytes);
    buf
}

/// Build `GroupCallController::_sendRequestInitZRTPToServer` UDP packet (`0x008940FF` -> `0x008931D9` in `ZaloCall.exe`).
/// - `cmd = 0x000B`, `sub_cmd = 4`
/// - `payload = [callId: u32 LE][groupId: u32 LE][u16_len][sessId][0x0004: u16 LE][0x00, 0x03, 0x01, 0x01]`
pub fn build_zrtp_group_init_packet(
    from_uid: u32,
    call_id: u32,
    group_id: u32,
    _sub_cmd: u8,
    sess_id: &str,
) -> Vec<u8> {
    let sess_bytes = sess_id.as_bytes();
    let extra = [0x00u8, 0x03, 0x01, 0x01];
    let mut buf = Vec::with_capacity(21 + 10 + sess_bytes.len() + 6);
    write_zrtp_common_header(&mut buf, 0x7E, 0, 0, from_uid, 0, 0x000B, 4);
    buf.extend_from_slice(&call_id.to_le_bytes());
    buf.extend_from_slice(&group_id.to_le_bytes());
    buf.extend_from_slice(&(sess_bytes.len() as u16).to_le_bytes());
    buf.extend_from_slice(sess_bytes);
    buf.extend_from_slice(&(extra.len() as u16).to_le_bytes());
    buf.extend_from_slice(&extra);
    buf
}

/// Alternate Group InitZRTP variant (`0x00893142`: `cmd = 0x000C, sub_cmd = 6`, `[callId: u32 LE][0, 3, 0][sessId][extra]`).
pub fn build_zrtp_group_init_packet_v6(from_uid: u32, call_id: u32, sess_id: &str) -> Vec<u8> {
    let sess_bytes = sess_id.as_bytes();
    let extra = [0x00u8, 0x03, 0x01, 0x01];
    let mut buf = Vec::with_capacity(21 + 9 + sess_bytes.len() + 6);
    write_zrtp_common_header(&mut buf, 0x7E, 0, 0, from_uid, 0, 0x000C, 6);
    buf.extend_from_slice(&call_id.to_le_bytes());
    buf.extend_from_slice(&[0x00, 0x03, 0x00]);
    buf.extend_from_slice(&(sess_bytes.len() as u16).to_le_bytes());
    buf.extend_from_slice(sess_bytes);
    buf.extend_from_slice(&(extra.len() as u16).to_le_bytes());
    buf.extend_from_slice(&extra);
    buf
}

/// Build `GroupCallController::_handlePingTimer` UDP packet (`0x0092647D` -> `0x008942B1` -> `0x008931D9` in `ZaloCall.exe`).
/// - `cmd = 0x0033`, `sub_cmd = 1`, `token` at header `[0x14]` (`[esi+0x14]`)
/// - `payload = [callId: u32 LE][groupId: u32 LE][u16_len][sessId][0x0003: u16 LE][0x00, 0x03, 0x01]`
pub fn build_zrtp_group_ping_packet(
    from_uid: u32,
    token: u32,
    call_id: u32,
    group_id: u32,
    sess_id: &str,
) -> Vec<u8> {
    let sess_bytes = sess_id.as_bytes();
    let extra = [0x00u8, 0x03, 0x01];
    let mut buf = Vec::with_capacity(21 + 10 + sess_bytes.len() + 5);
    write_zrtp_common_header(&mut buf, 0x7E, 0, 0, from_uid, token, 0x0033, 0x01);
    buf.extend_from_slice(&call_id.to_le_bytes());
    buf.extend_from_slice(&group_id.to_le_bytes());
    buf.extend_from_slice(&(sess_bytes.len() as u16).to_le_bytes());
    buf.extend_from_slice(sess_bytes);
    buf.extend_from_slice(&(extra.len() as u16).to_le_bytes());
    buf.extend_from_slice(&extra);
    buf
}

/// Build `GroupCallController::requestStartReceiveVideo` UDP packet (`0x0092EB2E` -> `0x00893F37` in `ZaloCall.exe`).
/// - `cmd = 0x0020`, `sub_cmd = 0x0D`, `pkt_type = 0x01`
/// - `payload = [u16_len][count: u8]([partner_uid: u32 LE][quality_id: u8 = 0])*`
///   (`quality_id = 0` is base spatial layer `S=0`, which every mobile/PC sender encodes;
///   requesting `quality_id = 2` gets dropped by the SFU when the sender only transmits `S=0`.)
pub fn build_zrtp_group_subscribe_video_packet(
    from_uid: u32,
    token: u32,
    seq: u32,
    partner_uids: &[u32],
) -> Vec<u8> {
    let count = partner_uids.len().min(32);
    let body_len = 1 + count * 5;
    let mut buf = Vec::with_capacity(21 + 2 + body_len);
    write_zrtp_common_header(&mut buf, 0x01, 0, seq, from_uid, token, 0x0020, 0x0D);
    buf.extend_from_slice(&(body_len as u16).to_le_bytes());
    buf.push(count as u8);
    for &uid in partner_uids.iter().take(count) {
        buf.extend_from_slice(&uid.to_le_bytes());
        buf.push(0); // quality_id = 0 (base spatial layer S=0, guaranteed present on all senders)
    }
    buf
}

/// Build `GroupCallController` video encoder spatial-layer announcement (`0x0092E8FB` -> `0x00893ED5` in `ZaloCall.exe`).
/// - `cmd = 0x0020`, `sub_cmd = 0x0C`, `pkt_type = 0x01`
pub fn build_zrtp_group_video_layers_packet(from_uid: u32, token: u32, seq: u32) -> Vec<u8> {
    // Announce 3 spatial layers (`quality_id = 3 * s + 0` -> `0, 3, 6`, matching `0x0092B62A` and
    // `0x00A91735` in `ZaloCall.exe`) so remote clients' `getPreferredQualityId` (`0x0092B4D6`)
    // always resolves to a valid qualityId regardless of tile mode (1=low, 2=medium, 3=high).
    let layers: [(u8, u32, u16, u16); 3] =
        [(0, 120, 160, 120), (3, 300, 320, 240), (6, 600, 640, 480)];
    let body_len = 1 + layers.len() * 9;
    let mut buf = Vec::with_capacity(21 + 2 + body_len);
    write_zrtp_common_header(&mut buf, 0x01, 0, seq, from_uid, token, 0x0020, 0x0C);
    buf.extend_from_slice(&(body_len as u16).to_le_bytes());
    buf.push(layers.len() as u8);
    for (qid, br, w, h) in layers {
        buf.push(qid);
        buf.extend_from_slice(&br.to_le_bytes());
        buf.extend_from_slice(&w.to_le_bytes());
        buf.extend_from_slice(&h.to_le_bytes());
    }
    buf
}

/// Build `_sendRequestZRTPPing` UDP packet (`0x00894388` -> `0x00893126` in `ZaloCall.exe`).
/// - `cmd = 0x0002`, `sub_cmd = 1`
pub fn build_zrtp_ping_packet(from_uid: u32, call_id: u32, sess_id: &str) -> Vec<u8> {
    let sess_bytes = sess_id.as_bytes();
    let mut buf = Vec::with_capacity(21 + 2 + sess_bytes.len());
    write_zrtp_common_header(&mut buf, 0x01, 0, 0, from_uid, call_id, 0x0002, 0x01);
    buf.extend_from_slice(&(sess_bytes.len() as u16).to_le_bytes());
    buf.extend_from_slice(sess_bytes);
    buf
}

/// Build `_sendEchoRequestToServers` UDP packet (`0x00894003` -> `0x008930C5` in `ZaloCall.exe`).
/// - `cmd = 0x0005`, `sub_cmd = 0`, magic `fromId = 0x003E9765`, `callId = 0x012F833C`.
pub fn build_zrtp_echo_packet(seq: u32, ts_str: &str) -> Vec<u8> {
    let ts_bytes = ts_str.as_bytes();
    let mut buf = Vec::with_capacity(21 + 2 + ts_bytes.len());
    write_zrtp_common_header(&mut buf, 0x01, 0, seq, 0x003E9765, 0x012F833C, 0x0005, 0x00);
    buf.extend_from_slice(&(ts_bytes.len() as u16).to_le_bytes());
    buf.extend_from_slice(ts_bytes);
    buf
}

/// Build `_sendRequestZRTPEndCall` UDP packet (`0x0089409A` -> `0x00893142` in `ZaloCall.exe`).
/// - `cmd = 0x0020`, `sub_cmd = 0x09`, `sessId` prefixed by `u32 LE` length (`write_str_u32_le`).
pub fn build_zrtp_end_packet(from_uid: u32, call_id: u32, sess_id: &str) -> Vec<u8> {
    let sess_bytes = sess_id.as_bytes();
    let mut buf = Vec::with_capacity(21 + 4 + sess_bytes.len());
    write_zrtp_common_header(&mut buf, 0x01, 0, 0, from_uid, call_id, 0x0020, 0x09);
    buf.extend_from_slice(&(sess_bytes.len() as u32).to_le_bytes());
    buf.extend_from_slice(sess_bytes);
    buf
}

/// Build `GroupCallController::_sendRequestZRTPEndCall` UDP packet (`0x009263CE` -> `0x00894063` in `ZaloCall.exe`).
/// - `cmd = 0x0003`, `sub_cmd = 1`, `pkt_type = 0x7E`, `payload = [callId: u32 LE]`
pub fn build_zrtp_group_end_packet(from_uid: u32, token: u32, call_id: u32) -> Vec<u8> {
    let mut buf = Vec::with_capacity(25);
    write_zrtp_common_header(&mut buf, 0x7E, 0, 0, from_uid, token, 0x0003, 0x01);
    buf.extend_from_slice(&call_id.to_le_bytes());
    buf
}

/// Collect all candidate `(rtp_addr, rtcp_addr)` IPv4 relay server pairs from a `401` or `request` payload.
fn collect_relay_servers(payload: &Value) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if let Some(arr) = payload
        .get("servers")
        .or_else(|| payload.pointer("/callSetting/servers"))
        .and_then(Value::as_array)
    {
        for srv in arr {
            let rtp = srv
                .get("rtpaddr")
                .or_else(|| srv.get("rtp"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let rtcp = srv
                .get("rtcpaddr")
                .or_else(|| srv.get("rtcp"))
                .and_then(Value::as_str)
                .unwrap_or(&rtp)
                .trim()
                .to_string();
            if !rtp.is_empty() && !out.iter().any(|(r, _)| r == &rtp) {
                out.push((rtp, rtcp));
            }
        }
    }
    if let Some(ext_str) = payload.get("extendData").and_then(Value::as_str) {
        if let Ok(ext_json) = serde_json::from_str::<Value>(ext_str.trim()) {
            if let Some(arr) = ext_json.get("serverAddr").and_then(Value::as_array) {
                for srv in arr {
                    let rtp = srv
                        .get("rtp")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .trim()
                        .to_string();
                    let rtcp = srv
                        .get("rtcp")
                        .and_then(Value::as_str)
                        .unwrap_or(&rtp)
                        .trim()
                        .to_string();
                    if !rtp.is_empty() && !out.iter().any(|(r, _)| r == &rtp) {
                        out.push((rtp, rtcp));
                    }
                }
            }
        }
    }
    let top_rtp = payload
        .get("rtpIP")
        .or_else(|| payload.get("rtpAddress"))
        .or_else(|| payload.get("rtpSerIp"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let top_rtcp = payload
        .get("rtcpIP")
        .or_else(|| payload.get("rtcpAddress"))
        .and_then(Value::as_str)
        .unwrap_or(&top_rtp)
        .trim()
        .to_string();
    if !top_rtp.is_empty() && !out.iter().any(|(r, _)| r == &top_rtp) {
        out.push((top_rtp, top_rtcp));
    }
    out
}

/// Results gathered during the pre-call UDP Echo (`cmd=5`) and ZRTP Init (`cmd=12`/`11`) handshake.
#[derive(Debug, Clone, Default)]
pub struct ZrtpProbeResult {
    pub local_port: u16,
    /// Public `(ip, port)` observed by the relay server in its `InitZRTP` (`0x7E`, `cmd=12`/`11`) reply.
    pub public_p2p: Option<(String, u16)>,
    /// Per-relay `(recv_count, avg_rtt_ms)` keyed by RTP `"ip:port"`.
    pub echo_stats: BTreeMap<String, (i64, i64)>,
    /// Relay RTP `"ip:port"` that first answered `InitZRTP` with `res == 0`.
    pub selected_rtp: Option<String>,
    /// Token returned by the relay server in `InitZRTP`.
    pub token: u32,
    /// Per-relay token map (`"ip:port" -> token`) so the caller can switch to `rtpSerIp` on `answer`.
    pub server_tokens: BTreeMap<String, u32>,
}

/// Parse a relay server's UDP response to `InitZRTP` (`0x008934FA` -> `0x00893810` in `ZaloCall.exe`).
///
/// Layout after the 21-byte common header when `buf[0] == 0x02` (or `0x01`), `buf[1] in [0x7E, 0x7F]`,
/// `cmd in [0x000B, 0x000C]`:
/// - `21..25`: `res: i32 LE` (`0` = success, `-106` = invalid call/role)
/// - if `res == 0` and `buf.len() >= 33`:
///   - `25..29`: `call_id: u32 LE` (`[esi+0x34]`)
///   - `29..33`: `token: u32 LE` (`[esi+0x14]`)
///   - `33..35` (when `sub_cmd == 2`): `addr_len: u16 LE`
///   - `35..35+addr_len`: UTF-8 `"public_ip|public_port"` (or `"public_ip:public_port"`)
pub fn parse_zrtp_init_response(buf: &[u8]) -> Option<(i32, u32, u32, Option<(String, u16)>)> {
    if buf.len() < 25 || !matches!(buf[0], 0x01 | 0x02) || !matches!(buf[1], 0x7E | 0x7F) {
        return None;
    }
    let cmd = u16::from_le_bytes([buf[18], buf[19]]);
    if !matches!(cmd, 0x000B | 0x000C) {
        return None;
    }
    let res = i32::from_le_bytes([buf[21], buf[22], buf[23], buf[24]]);
    if res != 0 || buf.len() < 33 {
        return Some((res, 0, 0, None));
    }
    let ret_call_id = u32::from_le_bytes([buf[25], buf[26], buf[27], buf[28]]);
    let token = u32::from_le_bytes([buf[29], buf[30], buf[31], buf[32]]);
    let public_p2p = if buf.len() >= 35 {
        let addr_len = u16::from_le_bytes([buf[33], buf[34]]) as usize;
        if addr_len > 0 && buf.len() >= 35 + addr_len {
            let raw = std::str::from_utf8(&buf[35..35 + addr_len])
                .unwrap_or("")
                .trim();
            raw.rsplit_once('|')
                .or_else(|| raw.rsplit_once(':'))
                .and_then(|(ip, p)| {
                    p.trim()
                        .parse::<u16>()
                        .ok()
                        .map(|port| (ip.trim().to_string(), port))
                })
        } else {
            None
        }
    } else {
        None
    };
    Some((res, ret_call_id, token, public_p2p))
}

/// Bind RTP & RTCP UDP sockets, run the Echo (`cmd=5`) + ZRTP Init (`cmd=12`/`11`) handshake
/// against the relay servers, collect public P2P & RTT measurements, and spawn the keepalive loop.
pub async fn start_zrtp_udp_relay_session_with_probe(
    payload: &Value,
    from_uid: u32,
    partner_uid: u32,
    call_id: u32,
    is_caller: bool,
    sess_id: &str,
    group_id: Option<u32>,
) -> (
    Option<Arc<tokio::net::UdpSocket>>,
    Option<Arc<tokio::net::UdpSocket>>,
    Option<tokio::sync::watch::Sender<bool>>,
    ZrtpProbeResult,
) {
    let mut probe = ZrtpProbeResult {
        local_port: 60020,
        ..Default::default()
    };
    let rtp_sock = match tokio::net::UdpSocket::bind("0.0.0.0:0").await {
        Ok(s) => Arc::new(s),
        Err(_) => return (None, None, None, probe),
    };
    let rtcp_sock = match tokio::net::UdpSocket::bind("0.0.0.0:0").await {
        Ok(s) => Arc::new(s),
        Err(_) => rtp_sock.clone(),
    };
    let local_port = rtp_sock.local_addr().map(|a| a.port()).unwrap_or(60020);
    probe.local_port = local_port;

    let servers = collect_relay_servers(payload);
    // `protocol == 3` uses `sub_cmd = 2` (`0x008DAF8C`), which instructs the relay server
    // to include `"public_ip|public_port"` in its `0x02 0x7E` response.
    let sub_cmd: u8 = 2;

    let group_to_ids: Vec<u32> = payload
        .get("toId")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| {
                    v.as_u64()
                        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                        .map(|n| n as u32)
                })
                .filter(|&uid| uid != 0 && uid != from_uid)
                .collect()
        })
        .unwrap_or_default();

    let pkt_init = match group_id {
        Some(gid) => build_zrtp_group_init_packet(from_uid, call_id, gid, sub_cmd, sess_id),
        None => build_zrtp_init_packet(is_caller, from_uid, partner_uid, call_id, sub_cmd, sess_id),
    };
    let pkt_init_v6 = group_id.map(|_| build_zrtp_group_init_packet_v6(from_uid, call_id, sess_id));
    let ts_now = crate::login::unix_now().to_string();

    let t_start = std::time::Instant::now();
    let mut echo_seq: u32 = 1;
    // Send 14 echo probes per server (matching `settings.checkPkgRec = 14`) across 2 quick bursts,
    // plus the RTP InitZRTP packet.
    for _ in 0..2 {
        for (rtp_addr, _rtcp_addr) in &servers {
            let _ = rtp_sock.send_to(&pkt_init, rtp_addr.as_str()).await;
            if let Some(ref p6) = pkt_init_v6 {
                let _ = rtp_sock.send_to(p6, rtp_addr.as_str()).await;
            }
            for _ in 0..7 {
                let pkt_echo = build_zrtp_echo_packet(echo_seq, &ts_now);
                echo_seq = echo_seq.wrapping_add(1);
                let _ = rtp_sock.send_to(&pkt_echo, rtp_addr.as_str()).await;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    let mut recv_buf = [0u8; 1500];
    let mut rtcp_buf = [0u8; 1500];
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(280);
    let mut server_tokens: BTreeMap<String, u32> = BTreeMap::new();
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => break,
            res = rtp_sock.recv_from(&mut recv_buf) => {
                let Ok((n, peer)) = res else { continue; };
                let peer_str = peer.to_string();
                let rtt_ms = (t_start.elapsed().as_millis() as i64).max(1);
                if n >= 21 && recv_buf[0] == 0x01 && recv_buf[1] == 0x01 {
                    let cmd = u16::from_le_bytes([recv_buf[18], recv_buf[19]]);
                    if cmd == 0x0005 {
                        let entry = probe.echo_stats.entry(peer_str).or_insert((0, rtt_ms));
                        entry.0 += 1;
                        entry.1 = (entry.1 + rtt_ms) / 2;
                    }
                } else if let Some((code, ret_call, token, pub_addr)) = parse_zrtp_init_response(&recv_buf[..n]) {
                    trace_line(
                        "ZRTP",
                        format!("RTP init resp from {peer_str}: res={code} call={ret_call} token={token} pub={pub_addr:?}"),
                    );
                    if code == 0 {
                        server_tokens.insert(peer_str.clone(), token);
                        if probe.selected_rtp.is_none() {
                            probe.selected_rtp = Some(peer_str.clone());
                            probe.token = token;
                        }
                        if probe.public_p2p.is_none() && pub_addr.is_some() {
                            probe.public_p2p = pub_addr.clone();
                        }
                        if let Some(gid) = group_id {
                            let pkt_gp =
                                build_zrtp_group_ping_packet(from_uid, token, call_id, gid, sess_id);
                            let _ = rtp_sock.send_to(&pkt_gp, peer_str.as_str()).await;
                            let pkt_lay = build_zrtp_group_video_layers_packet(from_uid, token, 1);
                            let _ = rtp_sock.send_to(&pkt_lay, peer_str.as_str()).await;
                            if !group_to_ids.is_empty() {
                                let pkt_sub = build_zrtp_group_subscribe_video_packet(
                                    from_uid,
                                    token,
                                    2,
                                    &group_to_ids,
                                );
                                let _ = rtp_sock.send_to(&pkt_sub, peer_str.as_str()).await;
                            }
                        } else {
                            let pkt_ping = build_zrtp_ping_packet(from_uid, token, sess_id);
                            let _ = rtp_sock.send_to(&pkt_ping, peer_str.as_str()).await;
                        }
                    }
                }
            }
            res = rtcp_sock.recv_from(&mut rtcp_buf) => {
                let Ok((n, peer)) = res else { continue; };
                let peer_str = peer.to_string();
                if let Some((code, ret_call, token, pub_addr)) = parse_zrtp_init_response(&rtcp_buf[..n]) {
                    trace_line(
                        "ZRTP",
                        format!("RTCP init resp from {peer_str}: res={code} call={ret_call} token={token} pub={pub_addr:?}"),
                    );
                    if code == 0 {
                        server_tokens.entry(peer_str.clone()).or_insert(token);
                        if probe.token == 0 {
                            probe.token = token;
                        }
                        // Only send ping from rtcp_sock when rtcp_addr differs from rtp_addr so a single-port
                        // relay does not overwrite the RTP socket's source port mapping with rtcp_sock's port.
                        if servers.iter().any(|(r, c)| c == &peer_str && r != c) {
                            let pkt_ping = if let Some(gid) = group_id {
                                build_zrtp_group_ping_packet(from_uid, token, call_id, gid, sess_id)
                            } else {
                                build_zrtp_ping_packet(from_uid, token, sess_id)
                            };
                            let _ = rtcp_sock.send_to(&pkt_ping, peer_str.as_str()).await;
                        }
                    }
                }
            }
        }
    }
    probe.server_tokens = server_tokens.clone();

    let (abort_tx, mut abort_rx) = tokio::sync::watch::channel(false);
    let rtp_loop = rtp_sock.clone();
    let rtcp_loop = rtcp_sock.clone();
    let sess_owned = sess_id.to_string();
    let active_token = probe.token;

    tokio::spawn(async move {
        let mut seq: u32 = echo_seq;
        let mut interval = tokio::time::interval(std::time::Duration::from_millis(400));
        let mut buf_rtp = [0u8; 1500];
        let mut buf_rtcp = [0u8; 1500];
        let mut cur_token = active_token;
        loop {
            tokio::select! {
                changed = abort_rx.changed() => {
                    if changed.is_err() || *abort_rx.borrow() {
                        let pkt_end = if group_id.is_some() {
                            build_zrtp_group_end_packet(from_uid, cur_token, call_id)
                        } else {
                            build_zrtp_end_packet(from_uid, call_id, &sess_owned)
                        };
                        for (rtp_addr, _rtcp_addr) in &servers {
                            let _ = rtp_loop.send_to(&pkt_end, rtp_addr.as_str()).await;
                        }
                        break;
                    }
                }
                _ = interval.tick() => {
                    let pkt_e = build_zrtp_echo_packet(seq, &crate::login::unix_now().to_string());
                    seq = seq.wrapping_add(1);
                    if cur_token == 0 {
                        let pkt_init_retry = match group_id {
                            Some(gid) => build_zrtp_group_init_packet(
                                from_uid,
                                call_id,
                                gid,
                                sub_cmd,
                                &sess_owned,
                            ),
                            None => build_zrtp_init_packet(
                                is_caller,
                                from_uid,
                                partner_uid,
                                call_id,
                                sub_cmd,
                                &sess_owned,
                            ),
                        };
                        for (rtp_addr, _rtcp_addr) in &servers {
                            let _ = rtp_loop.send_to(&pkt_init_retry, rtp_addr.as_str()).await;
                            if group_id.is_some() {
                                let p6 = build_zrtp_group_init_packet_v6(
                                    from_uid,
                                    call_id,
                                    &sess_owned,
                                );
                                let _ = rtp_loop.send_to(&p6, rtp_addr.as_str()).await;
                            }
                            let _ = rtp_loop.send_to(&pkt_e, rtp_addr.as_str()).await;
                        }
                    } else {
                        for (rtp_addr, _rtcp_addr) in &servers {
                            let tok =
                                server_tokens.get(rtp_addr).copied().unwrap_or(cur_token);
                            if let Some(gid) = group_id {
                                let pkt_gp = build_zrtp_group_ping_packet(
                                    from_uid,
                                    tok,
                                    call_id,
                                    gid,
                                    &sess_owned,
                                );
                                let _ = rtp_loop.send_to(&pkt_gp, rtp_addr.as_str()).await;
                                if !group_to_ids.is_empty() {
                                    let pkt_sub = build_zrtp_group_subscribe_video_packet(
                                        from_uid,
                                        tok,
                                        seq,
                                        &group_to_ids,
                                    );
                                    let _ = rtp_loop.send_to(&pkt_sub, rtp_addr.as_str()).await;
                                }
                            } else {
                                let pkt_p = build_zrtp_ping_packet(from_uid, tok, &sess_owned);
                                let _ = rtp_loop.send_to(&pkt_p, rtp_addr.as_str()).await;
                            }
                        }
                    }
                }
                Ok((n, peer)) = rtp_loop.recv_from(&mut buf_rtp), if cur_token == 0 => {
                    if let Some((0, _, token, pub_addr)) = parse_zrtp_init_response(&buf_rtp[..n]) {
                        server_tokens.insert(peer.to_string(), token);
                        cur_token = token;
                        trace_line("ZRTP", format!("late RTP init ack from {peer}: token={token} pub={pub_addr:?}"));
                    }
                }
                Ok((n, peer)) = rtcp_loop.recv_from(&mut buf_rtcp) => {
                    if let Some((0, _, token, pub_addr)) = parse_zrtp_init_response(&buf_rtcp[..n]) {
                        server_tokens.entry(peer.to_string()).or_insert(token);
                        if cur_token == 0 {
                            cur_token = token;
                            trace_line("ZRTP", format!("late RTCP init ack from {peer}: token={token} pub={pub_addr:?}"));
                        }
                    } else {
                        // Not a ZRTP init reply: hand it to the media loop (PLI/FIR handling).
                        crate::media::push_rtcp_inbox(&buf_rtcp[..n]);
                    }
                }
            }
        }
    });

    (Some(rtp_sock), Some(rtcp_sock), Some(abort_tx), probe)
}

/// Bind RTP & RTCP UDP sockets, send the ZRTP Init (`cmd=12` / `cmd=11`), Echo (`cmd=5`), and Ping (`cmd=2`)
/// registration burst to all relay servers, and spawn the 400ms UDP keepalive loop.
pub async fn start_zrtp_udp_relay_session(
    payload: &Value,
    from_uid: u32,
    partner_uid: u32,
    call_id: u32,
    is_caller: bool,
    sess_id: &str,
) -> (
    Option<Arc<tokio::net::UdpSocket>>,
    Option<Arc<tokio::net::UdpSocket>>,
    Option<tokio::sync::watch::Sender<bool>>,
    u16,
) {
    let (rtp, rtcp, abort, probe) = start_zrtp_udp_relay_session_with_probe(
        payload,
        from_uid,
        partner_uid,
        call_id,
        is_caller,
        sess_id,
        None,
    )
    .await;
    (rtp, rtcp, abort, probe.local_port)
}

/// Detect local IPv4 address and allocate an ephemeral UDP port for `extendData.p2p`.
fn detect_local_p2p_endpoint(override_port: Option<u16>) -> (String, u16) {
    if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0") {
        let port =
            override_port.unwrap_or_else(|| sock.local_addr().map(|a| a.port()).unwrap_or(60020));
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(local) = sock.local_addr() {
                return (local.ip().to_string(), port);
            }
        }
        return ("127.0.0.1".to_string(), port);
    }
    ("127.0.0.1".to_string(), override_port.unwrap_or(60020))
}

/// Construct the exact `codec` and `extendData` JSON strings expected by `/api/voicecall/request` (`416`)
/// and `/api/voicecall/answer` (`402`) from a `/api/voicecall/requestcall` (`401`) server response.
pub fn build_pure_rust_invite_fields(
    resp_401: &Value,
    is_video: bool,
) -> (String, String, String, String, String) {
    build_pure_rust_invite_fields_with_port(resp_401, is_video, None)
}

/// Official PC `imei` = `uuid_v4()` + `"-"` + `md5(userAgent)` → 69 chars. The desktop sends
/// exactly that (`2820ea6b-8652-403d-b2dd-7fc95213b59f-1e181a64c8e8c99ddc7c7de8cd35931b`), and the
/// voicecall backend reacts to the shape: a 24-hex homegrown value gets a degraded invite
/// (`params.status=5`, `extendData` stripped).
pub fn official_imei() -> String {
    let hex = crate::param_cipher::random_hex(32);
    let variant = ['8', '9', 'a', 'b'][(hex.as_bytes()[16] as usize) % 4];
    let uuid = format!(
        "{}-{}-4{}-{}{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[13..16],
        variant,
        &hex[17..20],
        &hex[20..32]
    );
    let ua = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) \
              Zalo/26.10.11 Chrome/122.0.6261.95 Electron/29.1.5 Safari/537.36";
    format!("{uuid}-{}", crate::crypto::md5_hex(ua))
}

/// `session` for a voice call: 115 random bytes rendered as 154 url-safe base64 chars, which is
/// exactly the shape the official PC client mints for itself (captured sessions are 154 chars).
/// The client owns this value — it is sent in **both** `requestcall` (401) and `request` (416),
/// and the server hands it to the callee as `params.sessId` so the callee can echo it in
/// `answer` (402).
pub fn generate_call_session() -> String {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    let hex = crate::param_cipher::random_hex(230);
    let bytes = hex.as_bytes();
    let mut raw = Vec::with_capacity(114);
    let mut i = 0;
    while i + 1 < bytes.len() {
        let hi = (bytes[i] as char).to_digit(16).unwrap_or(0) as u8;
        let lo = (bytes[i + 1] as char).to_digit(16).unwrap_or(0) as u8;
        raw.push((hi << 4) | lo);
        i += 2;
    }
    URL_SAFE_NO_PAD.encode(raw)
}

pub fn build_pure_rust_invite_fields_with_port(
    resp_401: &Value,
    is_video: bool,
    local_udp_port: Option<u16>,
) -> (String, String, String, String, String) {
    build_pure_rust_invite_fields_with_probe(resp_401, is_video, local_udp_port, None)
}

pub fn build_pure_rust_invite_fields_with_probe(
    resp_401: &Value,
    is_video: bool,
    local_udp_port: Option<u16>,
    probe: Option<&ZrtpProbeResult>,
) -> (String, String, String, String, String) {
    let first_srv = resp_401
        .get("servers")
        .or_else(|| resp_401.pointer("/callSetting/servers"))
        .and_then(Value::as_array)
        .and_then(|arr| arr.first());

    let selected_rtp = probe
        .and_then(|p| p.selected_rtp.as_deref())
        .filter(|s| !s.is_empty());
    let selected_srv = selected_rtp.and_then(|sel| {
        resp_401
            .get("servers")
            .or_else(|| resp_401.pointer("/callSetting/servers"))
            .and_then(Value::as_array)
            .and_then(|arr| {
                arr.iter().find(|s| {
                    s.get("rtpaddr")
                        .or_else(|| s.get("rtp"))
                        .and_then(Value::as_str)
                        == Some(sel)
                })
            })
    });
    let chosen_srv = selected_srv.or(first_srv);

    let rtp_ip = chosen_srv
        .and_then(|s| s.get("rtpaddr").or_else(|| s.get("rtp")))
        .and_then(Value::as_str)
        .or(selected_rtp)
        .or_else(|| {
            resp_401
                .get("rtpIP")
                .or_else(|| resp_401.get("rtpSerIp"))
                .or_else(|| resp_401.get("rtpAddress"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("")
        .to_string();

    let rtcp_ip = chosen_srv
        .and_then(|s| s.get("rtcpaddr").or_else(|| s.get("rtcp")))
        .and_then(Value::as_str)
        .or_else(|| {
            resp_401
                .get("rtcpIP")
                .or_else(|| resp_401.get("rtcpAddress"))
                .or_else(|| resp_401.get("rtpSerIp"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or(&rtp_ip)
        .to_string();

    let rtp_v6 = first_srv
        .and_then(|s| s.get("rtpIPv6"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let rtcp_v6 = first_srv
        .and_then(|s| s.get("rtcpIPv6"))
        .and_then(Value::as_str)
        .unwrap_or(rtp_v6);

    let sess_id = resp_401
        .get("sessId")
        .or_else(|| resp_401.get("session"))
        .or_else(|| resp_401.pointer("/callSetting/session"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            resp_401
                .pointer("/callSetting/session")
                .and_then(Value::as_str)
        })
        .unwrap_or("")
        .to_string();

    let port_hint = local_udp_port.or_else(|| probe.map(|p| p.local_port));
    let (local_ip, local_port) = detect_local_p2p_endpoint(port_hint);

    let mut p2p_entries = vec![json!({
        "ip": local_ip,
        "port": local_port,
        "type": 0
    })];
    if let Some((pub_ip, pub_port)) = probe.and_then(|p| p.public_p2p.as_ref()) {
        if !pub_ip.is_empty() && pub_ip != &local_ip {
            p2p_entries.push(json!({
                "ip": pub_ip,
                "port": *pub_port,
                "type": 1
            }));
        }
    }

    let server_result: Vec<Value> = resp_401
        .get("servers")
        .or_else(|| resp_401.pointer("/callSetting/servers"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|srv| {
                    let rtp_str = srv.get("rtpaddr").and_then(Value::as_str).unwrap_or("");
                    let (recv, rtt) = match probe {
                        Some(p) => p.echo_stats.get(rtp_str).copied().unwrap_or((14, 25)),
                        None => (0, 0),
                    };
                    json!({
                        "recv": recv,
                        "rtcp": srv.get("rtcpaddr").cloned().unwrap_or(json!("")),
                        "rtcpIPv6": srv.get("rtcpIPv6").cloned().unwrap_or(json!("")),
                        "rtp": srv.get("rtpaddr").cloned().unwrap_or(json!("")),
                        "rtpIPv6": srv.get("rtpIPv6").cloned().unwrap_or(json!("")),
                        "rtt": rtt,
                        "spTcp": 1,
                        "tpType": srv.get("tpType").cloned().unwrap_or(json!(0)),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    let server_addr: Vec<Value> = resp_401
        .get("servers")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|srv| {
                    json!({
                        "rtcp": srv.get("rtcpaddr").cloned().unwrap_or(json!("")),
                        "rtcpIPv6": srv.get("rtcpIPv6").cloned().unwrap_or(json!("")),
                        "rtp": srv.get("rtpaddr").cloned().unwrap_or(json!("")),
                        "rtpIPv6": srv.get("rtpIPv6").cloned().unwrap_or(json!("")),
                        "tpType": srv.get("tpType").cloned().unwrap_or(json!(0)),
                    })
                })
                .collect()
        })
        .unwrap_or_else(|| {
            vec![json!({
                "rtcp": rtcp_ip,
                "rtcpIPv6": rtcp_v6,
                "rtp": rtp_ip,
                "rtpIPv6": rtp_v6,
                "tpType": 0
            })]
        });

    let num_servers = if probe.is_some() {
        server_result.len()
    } else {
        0
    };

    let extend_obj = json!({
        "callType": if is_video { 1 } else { 0 },
        "fecTP": 0,
        "gccAudio": 1,
        "gccEarlyCall": 0,
        "gccMode": 1,
        "gccSVLR": 1,
        "maxFT": 60,
        "newZrtc": 1,
        "numServers": num_servers,
        "p2p": p2p_entries,
        "packetMode": 2,
        "platform": 2,
        "sP2P": 0,
        "serverAddr": server_addr,
        "serverResult": server_result,
        "spTcp": 1,
        "srtcp": 0,
        "srtpMode": 0,
        "supportCallBusy": 1,
        "supportHevcDecode": 0,
        "tpType": 0,
        "video": {
            "codec": [
                {
                    "name": "h264",
                    "payload": 97
                }
            ]
        }
    });

    let codec_str =
        "[{\"dynamicFptime\":0,\"frmPtime\":20,\"name\":\"opus/16000/1\",\"payload\":112}]\n"
            .to_string();
    let extend_str = format!("{extend_obj}\n");

    (rtp_ip, rtcp_ip, sess_id, codec_str, extend_str)
}

/// Build the callee-side `extendData` JSON string for `/api/voicecall/answer` (`402`),
/// matching `CallController::getExtendData` (`0x008e1644` in `ZaloCall.exe` when `!is_caller`).
pub fn build_callee_extend_data(
    rtp_ip: &str,
    rtcp_ip: &str,
    is_video: bool,
    local_udp_port: Option<u16>,
    probe: Option<&ZrtpProbeResult>,
) -> String {
    let port_hint = local_udp_port.or_else(|| probe.map(|p| p.local_port));
    let (local_ip, local_port) = detect_local_p2p_endpoint(port_hint);
    let mut p2p_entries = vec![json!({
        "ip": local_ip,
        "port": local_port,
        "type": 0
    })];
    if let Some((pub_ip, pub_port)) = probe.and_then(|p| p.public_p2p.as_ref()) {
        if !pub_ip.is_empty() && pub_ip != &local_ip {
            p2p_entries.push(json!({
                "ip": pub_ip,
                "port": *pub_port,
                "type": 1
            }));
        }
    }
    let rtcp_val = if rtcp_ip.is_empty() { rtp_ip } else { rtcp_ip };
    let extend_obj = json!({
        "callType": if is_video { 1 } else { 0 },
        "fecTP": 0,
        "gccAudio": 1,
        "gccEarlyCall": 0,
        "gccMode": 1,
        "gccSVLR": 1,
        "maxFT": 60,
        "newZrtc": 1,
        "numServers": 0,
        "p2p": p2p_entries,
        "packetMode": 2,
        "platform": 2,
        "sP2P": 0,
        "select2side": 1,
        "serverAddr": [
            {
                "rtcp": rtcp_val,
                "rtcpIPv6": "",
                "rtp": rtp_ip,
                "rtpIPv6": "",
                "tpType": 0
            }
        ],
        "spTcp": 1,
        "srtcp": 0,
        "srtpMode": 0,
        "supportCallBusy": 1,
        "supportHevcDecode": 0,
        "tpType": 0,
        "video": {
            "codec": [
                {
                    "name": "h264",
                    "payload": 97
                }
            ]
        }
    });
    format!("{extend_obj}\n")
}

/// Structured acknowledgement failure for [`CallBridge::make_call_with_reserved_id`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MakeCallAckError {
    Rejected(String),
    TimedOut(String),
}

impl MakeCallAckError {
    /// Return the error text carried by either acknowledgement failure variant.
    pub fn message(&self) -> &str {
        match self {
            Self::Rejected(msg) | Self::TimedOut(msg) => msg.as_str(),
        }
    }
}

impl std::fmt::Display for MakeCallAckError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

/// Structured outcome for [`CallBridge::answer_call_for_ack`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnswerCallOutcome {
    /// Signaling and local state transition completed before the wait deadline.
    Completed,
    /// Signaling is still in flight past the caller ack deadline; caller must reconcile via status.
    Pending(String),
}

/// Progress snapshot across an incoming-call answer signaling sequence.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct AnswerSignalProgress {
    /// Whether group answer (`12436`) has been dispatched.
    pub attempted_12436: bool,
    /// Whether group answer (`12436`) was acknowledged as succeeded by the server.
    pub joined_12436: bool,
    /// Whether group join (`12043`) has been dispatched.
    pub attempted_12043: bool,
    /// Whether group join (`12043`) was acknowledged as succeeded by the server.
    pub joined_12043: bool,
    /// Whether answer signal (`402`) has been dispatched.
    pub attempted_402: bool,
    /// Whether answer signal (`402`) was acknowledged as succeeded by the server.
    pub succeeded_402: bool,
}

/// Determine fail-closed remote teardown command IDs after an answer sequence fails, times out,
/// or loses ownership of the local call invite.
pub fn answer_teardown_commands(
    is_group: bool,
    progress: AnswerSignalProgress,
    indeterminate: bool,
) -> Vec<i64> {
    if is_group {
        if progress.joined_12043 {
            vec![12438]
        } else if progress.attempted_12043 && indeterminate {
            vec![12438, 12437]
        } else if progress.joined_12436 || (progress.attempted_12436 && indeterminate) {
            vec![12437]
        } else {
            Vec::new()
        }
    } else if progress.succeeded_402 {
        vec![409, 406]
    } else if progress.attempted_402 && indeterminate {
        vec![409, 406, 402]
    } else {
        Vec::new()
    }
}

struct AnswerSigError {
    message: String,
    indeterminate: bool,
}

fn check_signal_response(resp: &Result<Value>, cmd: i64) -> Result<(), String> {
    match resp {
        Ok(val) => {
            let status = val
                .get("status")
                .and_then(|v| {
                    v.as_i64()
                        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                })
                .unwrap_or(0);
            if status == 0 {
                Ok(())
            } else {
                let msg = val
                    .get("msg")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Lệnh tín hiệu cuộc gọi bị từ chối");
                Err(format!("{msg} (cmd={cmd}, status={status})"))
            }
        }
        Err(e) => Err(format!("Lỗi gửi tín hiệu {cmd}: {e}")),
    }
}

fn check_answer_signal_response(resp: &Result<Value>, cmd: i64) -> Result<(), AnswerSigError> {
    match resp {
        Ok(val) => {
            let status = val
                .get("status")
                .and_then(|v| {
                    v.as_i64()
                        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                })
                .unwrap_or(0);
            if status == 0 {
                Ok(())
            } else {
                let msg = val
                    .get("msg")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Lệnh tín hiệu cuộc gọi bị từ chối");
                Err(AnswerSigError {
                    message: format!("{msg} (cmd={cmd}, status={status})"),
                    indeterminate: false,
                })
            }
        }
        Err(e) => Err(AnswerSigError {
            message: format!("Lỗi gửi tín hiệu {cmd}: {e}"),
            indeterminate: true,
        }),
    }
}

struct AnswerTeardownParams<'a> {
    s_snap: &'a Session,
    caller_id: &'a str,
    call_id: i64,
    codec_str: &'a str,
    rtcp_ip: &'a str,
    rtp_ip: &'a str,
    sess_id: &'a str,
    group_meta: Option<&'a (String, Value, u8, String)>,
    progress: AnswerSignalProgress,
    indeterminate: bool,
}

async fn send_answer_teardown_signals(p: AnswerTeardownParams<'_>) {
    let AnswerTeardownParams {
        s_snap,
        caller_id,
        call_id,
        codec_str,
        rtcp_ip,
        rtp_ip,
        sess_id,
        group_meta,
        progress,
        indeterminate,
    } = p;
    let cmds = answer_teardown_commands(group_meta.is_some(), progress, indeterminate);
    if cmds.is_empty() {
        return;
    }
    let _ = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        for cmd in cmds {
            match cmd {
                12437 | 12438 => {
                    if let Some((clean_gid, host_val, grp_call_type_wire, partners_val)) =
                        group_meta
                    {
                        let teardown_req = json!({
                            "calleeId": host_val,
                            "callId": call_id,
                            "callType": grp_call_type_wire,
                            "hostCall": host_val,
                            "data": "",
                            "partners": partners_val,
                            "groupId": clean_gid
                        });
                        let _ = dispatch_send_signal(s_snap, cmd, &teardown_req).await;
                    }
                }
                409 => {
                    let req_409 = json!({
                        "toId": caller_id,
                        "callId": call_id
                    });
                    let _ = dispatch_send_signal(s_snap, 409, &req_409).await;
                }
                406 => {
                    let req_406 = json!({
                        "callId": call_id,
                        "partnerId": caller_id,
                        "status": 0,
                        "data": "{}",
                        "duration": 0,
                        "role": 0
                    });
                    let _ = dispatch_send_signal(s_snap, 406, &req_406).await;
                }
                402 => {
                    let req_402 = json!({
                        "callerId": caller_id,
                        "callId": call_id,
                        "status": 3,
                        "codec": codec_str,
                        "rtcpAddress": rtcp_ip,
                        "rtpAddress": rtp_ip,
                        "session_id": sess_id,
                    });
                    let _ = dispatch_send_signal(s_snap, 402, &req_402).await;
                }
                _ => {}
            }
        }
    })
    .await;
}

enum CallEngineCmd {
    MakeCall {
        dial_id: u64,
        partner_id: String,
        partner_name: String,
        is_video: bool,
        is_group: bool,
        ack: Option<oneshot::Sender<Result<u64, String>>>,
    },
    AnswerCall {
        expected_call_id: Option<i64>,
        accept: bool,
        cam_start_off: bool,
        ack: Option<oneshot::Sender<Result<(), String>>>,
    },
    SetMediaState {
        expected_call_id: Option<i64>,
        is_on_mic: Option<bool>,
        is_on_cam: Option<bool>,
        ack: Option<oneshot::Sender<Option<(bool, bool)>>>,
    },
    InviteGroupMembers {
        user_ids: Vec<String>,
    },
    EndCall {
        expected_call_id: Option<i64>,
        expected_dial_id: Option<u64>,
        ack: Option<oneshot::Sender<bool>>,
    },
    ControlEvent(Value),
    ResetForSessionChange {
        ack: oneshot::Sender<()>,
    },
    Shutdown,
}

/// Parameters for seeding an active call state in tests via [`CallBridge::seed_active_call_for_test`].
#[doc(hidden)]
#[derive(Debug, Clone, Copy)]
pub struct SeedActiveCallParams<'a> {
    pub call_id: i64,
    pub partner_id: &'a str,
    pub is_caller: bool,
    pub is_video: bool,
    pub is_group: bool,
    pub mic_enabled: bool,
    pub cam_enabled: bool,
}

/// Domain-level call and decoded video frame events emitted by headless [`CallBridge`] workers.
///
/// Metadata semantics: `call_id: None` or `thread_id: None` means the event either belongs to no
/// active call or the producer had no authoritative call identity. Consumers must NOT assign `None`
/// events onto an unrelated active call.
#[derive(Debug, Clone)]
pub enum CallEvent {
    IncomingCall {
        call_id: i64,
        caller_id: String,
        caller_name: String,
        is_video: bool,
        is_group: bool,
    },
    StateChanged {
        state: String,
        /// Authoritative call ID for this transition, or `None` when not bound to a specific call.
        call_id: Option<i64>,
        /// Target peer/group thread ID for this transition, or `None` when unknown/unbound.
        thread_id: Option<String>,
    },
    Rejected {
        code: i64,
        reason: String,
        /// Call ID of the rejected call, or `None` when rejected before call allocation.
        call_id: Option<i64>,
        /// Peer or group thread ID of the rejected call, or `None` when unknown.
        thread_id: Option<String>,
    },
    VideoFrame {
        /// Call ID that produced the frame, or `None` if no call was active when emitted.
        call_id: Option<i64>,
        key: String,
        width: usize,
        height: usize,
        rgba: Vec<u8>,
    },
    /// Ordered invalidation of a cached video frame stream (e.g. when a remote camera stops).
    VideoFrameCleared {
        /// Call ID whose stream stopped, or `None` if invalidated globally.
        call_id: Option<i64>,
        key: String,
    },
    StatusUpdate {
        message: String,
        /// Call ID associated with this status notice, or `None` if global/pre-allocation.
        call_id: Option<i64>,
        /// Peer or group thread ID associated with this status notice, or `None` if global.
        thread_id: Option<String>,
    },
}

/// Point-in-time snapshot of the currently active call for non-GUI consumers such as MCP.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CallSnapshot {
    pub call_id: i64,
    pub thread_id: String,
    pub partner_id: String,
    pub partner_name: String,
    pub is_video: bool,
    pub is_group: bool,
    pub is_caller: bool,
    pub is_connected: bool,
    pub duration_sec: u64,
    pub group_active_uids: Vec<u32>,
    /// All active call IDs belonging to this call (primary leg plus any fallback/group legs).
    pub leg_call_ids: Vec<i64>,
}

struct PendingDialEntry {
    call_id: Option<i64>,
    cancel_tx: tokio::sync::watch::Sender<bool>,
    handle: Option<tokio::task::JoinHandle<()>>,
}

#[derive(Default)]
struct PendingDials {
    shutdown: bool,
    entries: HashMap<u64, PendingDialEntry>,
    installed_cids: HashMap<u64, i64>,
}

impl PendingDials {
    fn record_installed(&mut self, dial_id: u64, call_id: i64) {
        if self.installed_cids.len() >= 64 {
            self.installed_cids.retain(|&k, _| k + 32 > dial_id);
        }
        self.installed_cids.insert(dial_id, call_id);
    }
}

pub struct CallBridge {
    cmd_tx: mpsc::UnboundedSender<CallEngineCmd>,
    active_call: Arc<Mutex<Option<PureRustCallState>>>,
    shutdown_tx: tokio::sync::watch::Sender<bool>,
    next_dial_id: Arc<AtomicU64>,
    reserved_dials: Arc<std::sync::Mutex<HashSet<u64>>>,
}

impl Drop for CallBridge {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
        let _ = self.cmd_tx.send(CallEngineCmd::Shutdown);
    }
}

impl CallBridge {
    /// Spawn the 100% Pure-Rust VoIP Call Engine (no external `ZaloCall.exe` process).
    pub fn spawn(
        session: Arc<Mutex<Session>>,
        gui_tx: crate::gui::GuiTx,
        egui_ctx: eframe::egui::Context,
    ) -> Self {
        let (cmd_tx, mut cmd_rx) = mpsc::unbounded_channel::<CallEngineCmd>();
        let active_call: Arc<Mutex<Option<PureRustCallState>>> = Arc::new(Mutex::new(None));
        let active_call_handle = active_call.clone();
        let pending_dials: Arc<Mutex<PendingDials>> = Arc::new(Mutex::new(PendingDials::default()));
        let next_dial_id = Arc::new(AtomicU64::new(1));
        let reserved_dials: Arc<std::sync::Mutex<HashSet<u64>>> =
            Arc::new(std::sync::Mutex::new(HashSet::new()));
        let reserved_dials_worker = reserved_dials.clone();
        let cmd_tx_inner = cmd_tx.clone();
        let (shutdown_tx, mut shutdown_rx) = tokio::sync::watch::channel(false);
        let shutdown_tx_worker = shutdown_tx.clone();
        // Call đã dismiss vì thiết bị khác xử lý (nghe/từ chối/kết thúc):
        // decline sau đó chỉ đóng UI local, TUYỆT ĐỐI không gửi 402 lên server
        // (server đã chuyển call cho mobile, 402 lúc này gây -101 + chập chờn).
        let mut dismissed_by_peer: std::collections::HashSet<i64> =
            std::collections::HashSet::new();

        tokio::spawn(async move {
            loop {
                let cmd = tokio::select! {
                    _ = shutdown_rx.changed() => {
                        if *shutdown_rx.borrow() {
                            break;
                        }
                        continue;
                    }
                    maybe_cmd = cmd_rx.recv() => match maybe_cmd {
                        Some(c) => c,
                        None => break,
                    }
                };
                match cmd {
                    CallEngineCmd::Shutdown => break,
                    CallEngineCmd::ResetForSessionChange { ack } => {
                        let active_clone = active_call.clone();
                        let pd_clone = pending_dials.clone();
                        let reserved_clone = reserved_dials_worker.clone();
                        tokio::spawn(async move {
                            let drained_entries: Vec<PendingDialEntry> = {
                                let mut pd = pd_clone.lock().await;
                                pd.installed_cids.clear();
                                pd.entries.drain().map(|(_, entry)| entry).collect()
                            };
                            if let Ok(mut reserved) = reserved_clone.lock() {
                                reserved.clear();
                            }
                            for mut entry in drained_entries {
                                let _ = entry.cancel_tx.send(true);
                                if let Some(handle) = entry.handle.take() {
                                    handle.abort();
                                }
                            }
                            {
                                let mut g = active_clone.lock().await;
                                *g = None;
                            }
                            crate::media::reset_call_audio_buffers();
                            crate::media::set_virtual_video_source(None);
                            crate::media::clear_failed_rx_exports();
                            let _ = ack.send(());
                        });
                    }
                    CallEngineCmd::MakeCall {
                        dial_id,
                        partner_id,
                        partner_name,
                        is_video,
                        is_group,
                        ack,
                    } => {
                        let mut pd = pending_dials.lock().await;
                        let was_reserved = reserved_dials_worker
                            .lock()
                            .ok()
                            .is_some_and(|mut reserved| reserved.remove(&dial_id));
                        if !was_reserved {
                            drop(pd);
                            if let Some(tx) = ack {
                                let _ = tx.send(Err(
                                    "Yêu cầu quay số đã bị hủy trước khi khởi tạo".into(),
                                ));
                            }
                            continue;
                        }
                        if pd.shutdown {
                            drop(pd);
                            if let Some(tx) = ack {
                                let _ = tx.send(Err("Call engine đã tắt".into()));
                            }
                            continue;
                        }
                        if let Err(e) =
                            ensure_call_target_allowed(&partner_id, &partner_name, is_group)
                        {
                            drop(pd);
                            let reason = e.to_string();
                            if let Some(tx) = ack {
                                let _ = tx.send(Err(reason.clone()));
                            }
                            let _ = gui_tx
                                .with_call_meta(None, Some(partner_id))
                                .send(GuiEvent::CallRejected { code: -403, reason });
                            egui_ctx.request_repaint();
                            continue;
                        }

                        let (dial_cancel_tx, dial_cancel_rx) = tokio::sync::watch::channel(false);
                        pd.entries.insert(
                            dial_id,
                            PendingDialEntry {
                                call_id: None,
                                cancel_tx: dial_cancel_tx,
                                handle: None,
                            },
                        );
                        if let Some(tx) = ack {
                            if tx.send(Ok(dial_id)).is_err() {
                                pd.entries.remove(&dial_id);
                                drop(pd);
                                continue;
                            }
                        }

                        let session_clone = session.clone();
                        let gui_tx_clone = gui_tx.clone();
                        let ctx_clone = egui_ctx.clone();
                        let active_clone = active_call.clone();
                        let pd_clone = pending_dials.clone();

                        let dial_handle = tokio::spawn(async move {
                            let pd_finish = pd_clone.clone();
                            let dial_body = async move {
                                if *dial_cancel_rx.borrow() || pd_clone.lock().await.shutdown {
                                    return;
                                }
                                let s_snap = {
                                    let mut s_lock = session_clone.lock().await;
                                    let needs_uid = s_lock
                                        .login
                                        .as_ref()
                                        .map(|l| {
                                            l.uin.is_empty()
                                                || !l.uin.chars().all(|c| c.is_ascii_digit())
                                        })
                                        .unwrap_or(false);
                                    if needs_uid && s_lock.sync_profile_me().await.is_some() {
                                        let _ = s_lock.save_to_file("session.json");
                                    }
                                    s_lock.clone()
                                };
                                if *dial_cancel_rx.borrow() || pd_clone.lock().await.shutdown {
                                    return;
                                }
                                let now_ms = std::time::SystemTime::now()
                                    .duration_since(std::time::UNIX_EPOCH)
                                    .map(|d| d.as_millis() as i64)
                                    .unwrap_or(1_700_000_000_000);
                                let call_id = (now_ms % 1_800_000_000) + 100_000_000;
                                let mut group_candidates: Vec<String> = Vec::new();
                                if is_group {
                                    let clean_gid = partner_id
                                        .trim_start_matches("group_")
                                        .trim_start_matches('g')
                                        .trim_start_matches('G')
                                        .to_string();
                                    let my_uid = s_snap
                                        .login
                                        .as_ref()
                                        .map(|l| l.uin.trim().to_string())
                                        .unwrap_or_default();
                                    let mut partners_vec: Vec<String> = Vec::new();
                                    let mut grp_name = partner_name.clone();
                                    let mut grp_avt = String::new();
                                    let mut max_users: u64 = 8;
                                    if let Ok((info_map, _)) = crate::chat::fetch_group_profiles(
                                        &s_snap,
                                        std::slice::from_ref(&clean_gid),
                                    )
                                    .await
                                    {
                                        if let Some(info) = info_map
                                            .get(&clean_gid)
                                            .or_else(|| info_map.get(&partner_id))
                                        {
                                            if let Some(n) =
                                                info.get("name").and_then(Value::as_str)
                                            {
                                                if !n.is_empty() {
                                                    grp_name = n.to_string();
                                                }
                                            }
                                            if let Some(a) = info
                                                .get("fullAvt")
                                                .or_else(|| info.get("avt"))
                                                .and_then(Value::as_str)
                                            {
                                                grp_avt = a.to_string();
                                            }
                                            if let Some(arr) =
                                                info.get("memVerList").and_then(Value::as_array)
                                            {
                                                for item in arr {
                                                    if let Some(raw) = item.as_str() {
                                                        let uid = raw
                                                            .split('_')
                                                            .next()
                                                            .unwrap_or("")
                                                            .trim();
                                                        if !uid.is_empty()
                                                            && uid != my_uid
                                                            && !partners_vec
                                                                .iter()
                                                                .any(|x| x == uid)
                                                        {
                                                            partners_vec.push(uid.to_string());
                                                        }
                                                    }
                                                }
                                            }
                                            if partners_vec.is_empty() {
                                                if let Some(arr) =
                                                    info.get("memberIds").and_then(Value::as_array)
                                                {
                                                    for item in arr {
                                                        let uid = item
                                                            .as_str()
                                                            .map(str::to_string)
                                                            .or_else(|| {
                                                                item.as_u64().map(|n| n.to_string())
                                                            })
                                                            .unwrap_or_default();
                                                        if !uid.is_empty()
                                                            && uid != my_uid
                                                            && !partners_vec
                                                                .iter()
                                                                .any(|x| x == &uid)
                                                        {
                                                            partners_vec.push(uid);
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }

                                    if *dial_cancel_rx.borrow()
                                        || {
                                            let pd = pd_clone.lock().await;
                                            pd.shutdown || !pd.entries.contains_key(&dial_id)
                                        }
                                    {
                                        return;
                                    }

                                    // `ZaloCall.exe` (`0x0071712c`): Group Voice (5) -> typeRequest=0, Group Video (6) -> typeRequest=1
                                    let grp_call_type_wire: u8 = if is_video { 1 } else { 0 };
                                    let partners_str = serde_json::to_string(&partners_vec)
                                        .unwrap_or_else(|_| "[]".into());
                                    let inner_12433 = json!({
                                        "extraData": "",
                                        "groupAvatar": grp_avt,
                                        "groupId": clean_gid,
                                        "groupName": grp_name,
                                        "maxUsers": max_users,
                                        "noiseId": partners_vec
                                    });
                                    let inner_12433_str =
                                        serde_json::to_string(&inner_12433).unwrap_or_default();

                                    let req_12433 = json!({
                                        "groupId": clean_gid,
                                        "callId": call_id,
                                        "typeRequest": grp_call_type_wire,
                                        "data": inner_12433_str,
                                        "partners": partners_str
                                    });
                                    let mut resp_res =
                                        dispatch_send_signal(&s_snap, 12433, &req_12433).await;
                                    if let Ok(r) = &resp_res {
                                        if r.get("status").and_then(Value::as_i64) == Some(2) {
                                            if *dial_cancel_rx.borrow()
                                                || {
                                                    let pd = pd_clone.lock().await;
                                                    pd.shutdown || !pd.entries.contains_key(&dial_id)
                                                }
                                            {
                                                return;
                                            }
                                            let _ = upgrade_session_for_group_call(&s_snap).await;
                                            if *dial_cancel_rx.borrow()
                                                || {
                                                    let pd = pd_clone.lock().await;
                                                    pd.shutdown || !pd.entries.contains_key(&dial_id)
                                                }
                                            {
                                                return;
                                            }
                                            resp_res =
                                                dispatch_send_signal(&s_snap, 12433, &req_12433)
                                                    .await;
                                        }
                                    }
                                    if let Ok(r) = &resp_res {
                                        if let Some(pids) =
                                            r.get("partnerIds").and_then(Value::as_array)
                                        {
                                            for item in pids {
                                                let uid = item
                                                    .as_str()
                                                    .map(str::to_string)
                                                    .or_else(|| {
                                                        item.as_u64().map(|n| n.to_string())
                                                    })
                                                    .unwrap_or_default();
                                                if !uid.is_empty()
                                                    && uid != my_uid
                                                    && !partners_vec.iter().any(|x| x == &uid)
                                                {
                                                    partners_vec.push(uid);
                                                }
                                            }
                                        }
                                    }
                                    let status_12433 = resp_res
                                        .as_ref()
                                        .ok()
                                        .and_then(|r| {
                                            r.get("status")
                                                .and_then(|v| {
                                                    v.as_i64().or_else(|| {
                                                        v.as_str().and_then(|s| s.parse().ok())
                                                    })
                                                })
                                                .or_else(|| {
                                                    if r.get("params").is_some()
                                                        || r.get("hostCall").is_some()
                                                        || r.get("callId").is_some()
                                                    {
                                                        Some(0)
                                                    } else {
                                                        None
                                                    }
                                                })
                                        })
                                        .unwrap_or(-1);
                                    if status_12433 == 0 {
                                        if let Ok(mut resp) = resp_res {
                                            if let Some(p_str) =
                                                resp.get("params").and_then(Value::as_str)
                                            {
                                                if let Ok(p_obj) =
                                                    serde_json::from_str::<Value>(p_str.trim())
                                                {
                                                    if let (Some(dst), Some(src)) =
                                                        (resp.as_object_mut(), p_obj.as_object())
                                                    {
                                                        for (k, v) in src {
                                                            let should_replace = match dst.get(k) {
                                                                None => true,
                                                                Some(Value::Null) => true,
                                                                Some(Value::String(s)) => {
                                                                    s.is_empty()
                                                                }
                                                                _ => false,
                                                            };
                                                            if should_replace {
                                                                dst.insert(k.clone(), v.clone());
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                            let real_call_id = resp
                                                .get("callId")
                                                .or_else(|| resp.get("id"))
                                                .and_then(|v| {
                                                    v.as_i64().or_else(|| {
                                                        v.as_str().and_then(|s| s.parse().ok())
                                                    })
                                                })
                                                .unwrap_or(call_id);
                                            if let Some(mu) =
                                                resp.get("maxUsers").and_then(Value::as_u64)
                                            {
                                                max_users = mu;
                                            }
                                            let host_call_u64 = resp
                                                .get("hostCall")
                                                .or_else(|| resp.get("fromId"))
                                                .and_then(|v| {
                                                    v.as_u64().or_else(|| {
                                                        v.as_i64()
                                                            .and_then(|n| u64::try_from(n).ok())
                                                            .or_else(|| {
                                                                v.as_str()
                                                                    .and_then(|s| s.parse().ok())
                                                            })
                                                    })
                                                })
                                                .unwrap_or_else(|| uid_str_to_u32(&my_uid) as u64);
                                            let host_call = host_call_u64.to_string();
                                            let partners_str_after_12433 =
                                                serde_json::to_string(&partners_vec)
                                                    .unwrap_or_else(|_| partners_str.clone());
                                            let cancel_req_12437 = json!({
                                                "calleeId": host_call_u64,
                                                "callId": real_call_id,
                                                "callType": grp_call_type_wire,
                                                "hostCall": host_call_u64,
                                                "data": "",
                                                "partners": partners_str_after_12433,
                                                "groupId": clean_gid
                                            });
                                            if *dial_cancel_rx.borrow()
                                                || {
                                                    let pd = pd_clone.lock().await;
                                                    pd.shutdown || !pd.entries.contains_key(&dial_id)
                                                }
                                            {
                                                let _ = dispatch_send_signal(
                                                    &s_snap,
                                                    12437,
                                                    &cancel_req_12437,
                                                )
                                                .await;
                                                return;
                                            }
                                            let group_id_u64 = resp
                                                .get("groupId")
                                                .and_then(|v| {
                                                    v.as_u64().or_else(|| {
                                                        v.as_str().and_then(|s| s.parse().ok())
                                                    })
                                                })
                                                .or_else(|| clean_gid.parse::<u64>().ok())
                                                .unwrap_or(0);
                                            let group_id_u32 = group_id_u64 as u32;
                                            let sess_id_raw = resp
                                                .pointer("/callSetting/session")
                                                .and_then(Value::as_str)
                                                .filter(|s| !s.is_empty())
                                                .or_else(|| {
                                                    resp.get("session")
                                                        .and_then(Value::as_str)
                                                        .filter(|s| !s.is_empty())
                                                })
                                                .or_else(|| {
                                                    resp.get("sessId")
                                                        .and_then(Value::as_str)
                                                        .filter(|s| !s.is_empty())
                                                })
                                                .unwrap_or("")
                                                .to_string();
                                            let from_uid_u32 = s_snap
                                                .zpw_sek
                                                .as_deref()
                                                .and_then(|sek| sek.split('.').nth(1))
                                                .and_then(|x| x.parse::<u32>().ok())
                                                .unwrap_or_else(|| uid_str_to_u32(&my_uid));
                                            let partner_uid_u32 = resp
                                                .get("toId")
                                                .and_then(Value::as_array)
                                                .and_then(|arr| {
                                                    arr.iter()
                                                        .filter_map(|v| {
                                                            v.as_u64()
                                                                .or_else(|| {
                                                                    v.as_str().and_then(|s| {
                                                                        s.parse().ok()
                                                                    })
                                                                })
                                                                .map(|n| n as u32)
                                                        })
                                                        .find(|&uid| {
                                                            uid != 0 && uid != from_uid_u32
                                                        })
                                                })
                                                .unwrap_or(host_call_u64 as u32);
                                            let group_pending_uids: Vec<u32> = resp
                                                .get("toId")
                                                .and_then(Value::as_array)
                                                .map(|arr| {
                                                    arr.iter()
                                                        .filter_map(|v| {
                                                            v.as_u64()
                                                                .or_else(|| {
                                                                    v.as_str().and_then(|s| {
                                                                        s.parse().ok()
                                                                    })
                                                                })
                                                                .map(|n| n as u32)
                                                        })
                                                        .filter(|&uid| {
                                                            uid != 0 && uid != from_uid_u32
                                                        })
                                                        .collect()
                                                })
                                                .unwrap_or_default();
                                            let (
                                                udp_rtp_sock,
                                                udp_rtcp_sock,
                                                keepalive_abort,
                                                zrtp_probe,
                                            ) = start_zrtp_udp_relay_session_with_probe(
                                                &resp,
                                                from_uid_u32,
                                                partner_uid_u32,
                                                real_call_id as u32,
                                                true,
                                                &sess_id_raw,
                                                Some(group_id_u32),
                                            )
                                            .await;
                                            let (
                                                rtp_ip,
                                                rtcp_ip,
                                                mut sess_id,
                                                codec_str,
                                                extend_str,
                                            ) = build_pure_rust_invite_fields_with_probe(
                                                &resp,
                                                is_video,
                                                Some(zrtp_probe.local_port),
                                                Some(&zrtp_probe),
                                            );
                                            if sess_id.is_empty() {
                                                sess_id = sess_id_raw.clone();
                                            }
                                            let partners_str_updated =
                                                serde_json::to_string(&partners_vec)
                                                    .unwrap_or_else(|_| partners_str.clone());
                                            let inner_12434_meta = json!({
                                                "extraData": "",
                                                "groupAvatar": grp_avt,
                                                "groupName": grp_name,
                                                "hostCall": host_call_u64,
                                                "maxUsers": max_users,
                                                "noiseId": partners_vec
                                            });
                                            let outer_12434_data = json!({
                                                "codec": codec_str,
                                                "data": serde_json::to_string(&inner_12434_meta).unwrap_or_default(),
                                                "extendData": extend_str,
                                                "rtcpAddress": rtcp_ip,
                                                "rtcpAddressIPv6": "",
                                                "rtpAddress": rtp_ip,
                                                "rtpAddressIPv6": ""
                                            });
                                            let req_12434 = json!({
                                                "calleeId": host_call_u64,
                                                "callId": real_call_id,
                                                "callType": grp_call_type_wire,
                                                "data": serde_json::to_string(&outer_12434_data).unwrap_or_default(),
                                                "session": sess_id,
                                                "partners": partners_str_updated,
                                                "groupId": clean_gid
                                            });
                                            if *dial_cancel_rx.borrow()
                                                || {
                                                    let pd = pd_clone.lock().await;
                                                    pd.shutdown || !pd.entries.contains_key(&dial_id)
                                                }
                                            {
                                                if let Some(ref tx) = keepalive_abort {
                                                    let _ = tx.send(true);
                                                }
                                                let _ = dispatch_send_signal(
                                                    &s_snap,
                                                    12437,
                                                    &cancel_req_12437,
                                                )
                                                .await;
                                                return;
                                            }
                                            let resp_12434 = dispatch_send_signal(
                                                &s_snap, 12434, &req_12434,
                                            )
                                            .await;
                                            if let Err(err_12434) =
                                                check_signal_response(&resp_12434, 12434)
                                            {
                                                if let Some(ref tx) = keepalive_abort {
                                                    let _ = tx.send(true);
                                                }
                                                let _ = dispatch_send_signal(
                                                    &s_snap,
                                                    12437,
                                                    &cancel_req_12437,
                                                )
                                                .await;
                                                let should_emit = {
                                                    let mut pd = pd_clone.lock().await;
                                                    pd.entries.remove(&dial_id);
                                                    !(pd.shutdown || *dial_cancel_rx.borrow())
                                                };
                                                if should_emit {
                                                    let _ = gui_tx_clone
                                                        .with_call_meta(
                                                            Some(real_call_id),
                                                            Some(partner_id),
                                                        )
                                                        .send(GuiEvent::CallRejected {
                                                            code: -1,
                                                            reason: err_12434,
                                                        });
                                                    ctx_clone.request_repaint();
                                                }
                                                return;
                                            }
                                            if *dial_cancel_rx.borrow()
                                                || {
                                                    let pd = pd_clone.lock().await;
                                                    pd.shutdown || !pd.entries.contains_key(&dial_id)
                                                }
                                            {
                                                if let Some(ref tx) = keepalive_abort {
                                                    let _ = tx.send(true);
                                                }
                                                let _ = dispatch_send_signal(
                                                    &s_snap,
                                                    12437,
                                                    &cancel_req_12437,
                                                )
                                                .await;
                                                return;
                                            }
                                            let req_12098_init = json!({
                                                "callId": real_call_id,
                                                "hostCall": host_call_u64,
                                                "userId": from_uid_u32 as u64,
                                                "callState": 3,
                                                "audioState": 1,
                                                "videoState": if is_video { 1 } else { 0 },
                                                "params": ""
                                            });
                                            let _ = dispatch_send_signal(
                                                &s_snap,
                                                12098,
                                                &req_12098_init,
                                            )
                                            .await;
                                            let mut pd = pd_clone.lock().await;
                                            let mut active_guard = active_clone.lock().await;
                                            let cancelled = pd.shutdown
                                                || *dial_cancel_rx.borrow()
                                                || !pd.entries.contains_key(&dial_id);
                                            if cancelled || active_guard.is_some() {
                                                drop(active_guard);
                                                drop(pd);
                                                let temp_st = PureRustCallState {
                                                    call_id: real_call_id,
                                                    dial_id: Some(dial_id),
                                                    audio_gen: 0,
                                                    thread_id: partner_id.clone(),
                                                    partner_id,
                                                    partner_name: grp_name,
                                                    is_video,
                                                    mic_enabled: true,
                                                    cam_enabled: false,
                                                    is_group: true,
                                                    is_native_group: true,
                                                    is_caller: true,
                                                    is_connected: false,
                                                    answer_in_progress: false,
                                                    started_at: std::time::Instant::now(),
                                                    sess_id,
                                                    rtp_ip,
                                                    rtcp_ip,
                                                    extend_data: extend_str,
                                                    from_uid_u32,
                                                    partner_uid_u32,
                                                    relay_token: zrtp_probe.token,
                                                    group_id_u32,
                                                    group_host_call: host_call,
                                                    group_partners_str: partners_str_updated,
                                                    group_pending_uids,
                                                    group_active_uids: Vec::new(),
                                                    server_tokens: zrtp_probe.server_tokens,
                                                    udp_rtp_sock,
                                                    udp_rtcp_sock,
                                                    keepalive_abort,
                                                    audio: None,
                                                    media: None,
                                                    extra_legs: Vec::new(),
                                                    invite_payload: Value::Null,
                                                    ringing_sent: true,
                                                };
                                                send_hangup_signals_for_state(s_snap, temp_st)
                                                    .await;
                                                return;
                                            }
                                            let audio_gen = next_call_audio_gen();
                                            crate::media::set_active_media_call_owner(
                                                Some(real_call_id),
                                                audio_gen,
                                            );
                                            crate::media::set_group_srtp_key(
                                                Some(sess_id.clone()),
                                                true,
                                            );
                                            let ev_tx = gui_tx_clone.with_call_meta(
                                                Some(real_call_id),
                                                Some(partner_id.clone()),
                                            );
                                            let media_handle =
                                                crate::media::MediaHandle::start_with_sockets(
                                                    rtp_ip.clone(),
                                                    rtcp_ip.clone(),
                                                    from_uid_u32,
                                                    partner_uid_u32,
                                                    true,
                                                    zrtp_probe.token,
                                                    udp_rtp_sock.clone(),
                                                    udp_rtcp_sock.clone(),
                                                    0,
                                                    is_video,
                                                    Some(ev_tx.clone()),
                                                    Some(ctx_clone.clone()),
                                                    audio_gen,
                                                )
                                                .ok();
                                            *active_guard = Some(PureRustCallState {
                                                call_id: real_call_id,
                                                dial_id: Some(dial_id),
                                                audio_gen,
                                                thread_id: partner_id.clone(),
                                                partner_id,
                                                partner_name: grp_name.clone(),
                                                is_video,
                                                mic_enabled: true,
                                                cam_enabled: is_video,
                                                is_group: true,
                                                is_native_group: true,
                                                is_caller: true,
                                                is_connected: false,
                                                answer_in_progress: false,
                                                started_at: std::time::Instant::now(),
                                                sess_id,
                                                rtp_ip,
                                                rtcp_ip,
                                                extend_data: extend_str,
                                                from_uid_u32,
                                                partner_uid_u32,
                                                relay_token: zrtp_probe.token,
                                                group_id_u32,
                                                group_host_call: host_call,
                                                group_partners_str: partners_str_updated,
                                                group_pending_uids,
                                                group_active_uids: Vec::new(),
                                                server_tokens: zrtp_probe.server_tokens,
                                                udp_rtp_sock,
                                                udp_rtcp_sock,
                                                keepalive_abort,
                                                audio: None,
                                                media: media_handle,
                                                extra_legs: Vec::new(),
                                                invite_payload: Value::Null,
                                                ringing_sent: true,
                                            });
                                            if let Some(entry) = pd.entries.get_mut(&dial_id) {
                                                entry.call_id = Some(real_call_id);
                                            }
                                            pd.record_installed(dial_id, real_call_id);
                                            let _ = ev_tx
                                                .send(GuiEvent::CallStateChanged("calling".into()));
                                            drop(active_guard);
                                            drop(pd);
                                            let _ = ev_tx.send(GuiEvent::StatusUpdate(format!(
                                                "🔔 Đang gọi nhóm {grp_name} (ID #{real_call_id})…"
                                            )));
                                            ctx_clone.request_repaint();
                                            return;
                                        }
                                    }
                                    if partners_vec.is_empty() {
                                        if !(*dial_cancel_rx.borrow()
                                            || pd_clone.lock().await.shutdown)
                                        {
                                            let _ = gui_tx_clone
                                            .with_call_meta(None, Some(partner_id))
                                            .send(GuiEvent::CallRejected {
                                                code: status_12433,
                                                reason:
                                                    "Không tìm thấy thành viên khả dụng trong nhóm để gọi"
                                                        .into(),
                                            });
                                            ctx_clone.request_repaint();
                                        }
                                        return;
                                    }
                                    group_candidates = partners_vec;
                                }

                                // Step 1 + 1.5 + 2: Dial all candidates concurrently (`401` -> ZRTP UDP probe -> `416`)
                                // For a 1-1 call `candidates` has 1 UID; for a group call `candidates` has all group members
                                // so every member's phone/Zalo rings at the same time.
                                let candidates = if group_candidates.is_empty() {
                                    vec![partner_id.clone()]
                                } else {
                                    group_candidates.clone()
                                };
                                let mut dialed_legs: Vec<GroupMemberLeg> = Vec::new();
                                let mut last_err_reason =
                                    "Người nhận không thể nhận cuộc gọi lúc này".to_string();
                                let mut last_err_code: i64 = -1;
                                let dial_futs: Vec<_> = candidates
                                    .iter()
                                    .enumerate()
                                    .map(|(c_idx, cand_uid)| {
                                        let cand_uid = cand_uid.clone();
                                        let s_cl = s_snap.clone();
                                        let cancel_rx_leg = dial_cancel_rx.clone();
                                        let pd_leg = pd_clone.clone();
                                        let req_call_id = call_id + (c_idx as i64) * 10;
                                        let req_type = if is_video { 3_u8 } else { 1_u8 };
                                        async move {
                                            if *cancel_rx_leg.borrow()
                                                || pd_leg.lock().await.shutdown
                                            {
                                                return Err((-2_i64, "Đã hủy quay số".to_string()));
                                            }
                                            let req_401 = json!({
                                                "calleeId": cand_uid,
                                                "callId": req_call_id,
                                                "codec": "[]",
                                                "typeRequest": req_type,
                                                "imei": s_cl.imei,
                                            });
                                            let resp_401 =
                                                dispatch_send_signal(&s_cl, 401, &req_401)
                                                    .await
                                                    .map_err(|e| {
                                                        (
                                                            -1_i64,
                                                            format!(
                                                                "Lỗi khởi tạo cuộc gọi (401): {e}"
                                                            ),
                                                        )
                                                    })?;
                                            let status_401 = resp_401
                                                .get("status")
                                                .and_then(|v| {
                                                    v.as_i64().or_else(|| {
                                                        v.as_str().and_then(|s| s.parse().ok())
                                                    })
                                                })
                                                .unwrap_or(0);
                                            if status_401 != 0 {
                                                let msg = resp_401
                                                    .get("msg")
                                                    .and_then(Value::as_str)
                                                    .filter(|m| !m.is_empty())
                                                    .unwrap_or("Không thể khởi tạo cuộc gọi")
                                                    .to_string();
                                                return Err((status_401, msg));
                                            }
                                            let real_call_id = resp_401
                                                .get("id")
                                                .and_then(Value::as_i64)
                                                .unwrap_or(req_call_id);
                                            let from_uid_u32 = resp_401
                                                .get("fromId")
                                                .or_else(|| resp_401.get("callerId"))
                                                .and_then(|v| {
                                                    v.as_u64().or_else(|| {
                                                        v.as_str().and_then(|s| s.parse().ok())
                                                    })
                                                })
                                                .map(|v| v as u32)
                                                .unwrap_or_else(|| {
                                                    s_cl.zpw_sek
                                                        .as_deref()
                                                        .and_then(|sek| sek.split('.').nth(1))
                                                        .and_then(|x| x.parse::<u32>().ok())
                                                        .unwrap_or_else(|| {
                                                            s_cl.login
                                                                .as_ref()
                                                                .map(|l| uid_str_to_u32(&l.uin))
                                                                .unwrap_or(0)
                                                        })
                                                });
                                            let partner_uid_u32 = resp_401
                                                .get("toId")
                                                .or_else(|| resp_401.get("calleeId"))
                                                .and_then(|v| {
                                                    v.as_u64().or_else(|| {
                                                        v.as_str().and_then(|s| s.parse().ok())
                                                    })
                                                })
                                                .map(|v| v as u32)
                                                .unwrap_or_else(|| uid_str_to_u32(&cand_uid));
                                            let sess_id_raw = resp_401
                                                .get("sessId")
                                                .and_then(Value::as_str)
                                                .unwrap_or("")
                                                .to_string();
                                            let (
                                                udp_rtp_sock,
                                                udp_rtcp_sock,
                                                keepalive_abort,
                                                zrtp_probe,
                                            ) = start_zrtp_udp_relay_session_with_probe(
                                                &resp_401,
                                                from_uid_u32,
                                                partner_uid_u32,
                                                real_call_id as u32,
                                                true,
                                                &sess_id_raw,
                                                None,
                                            )
                                            .await;
                                            let (rtp_ip, rtcp_ip, sess_id, codec_str, extend_str) =
                                                build_pure_rust_invite_fields_with_probe(
                                                    &resp_401,
                                                    is_video,
                                                    Some(zrtp_probe.local_port),
                                                    Some(&zrtp_probe),
                                                );
                                            if *cancel_rx_leg.borrow()
                                                || pd_leg.lock().await.shutdown
                                            {
                                                if let Some(tx) = keepalive_abort {
                                                    let _ = tx.send(true);
                                                }
                                                let req_405 = json!({
                                                    "toId": cand_uid,
                                                    "callId": real_call_id,
                                                    "callType": req_type
                                                });
                                                let _ = dispatch_send_signal(&s_cl, 405, &req_405)
                                                    .await;
                                                return Err((-2_i64, "Đã hủy quay số".to_string()));
                                            }
                                            let req_416 = json!({
                                                "callId": real_call_id,
                                                "calleeId": cand_uid,
                                                "codec": codec_str,
                                                "extendData": extend_str,
                                                "rtcpAddress": rtcp_ip,
                                                "rtpAddress": rtp_ip,
                                                "session": sess_id,
                                                "imei": s_cl.imei,
                                            });
                                            match dispatch_send_signal(&s_cl, 416, &req_416).await {
                                                Ok(resp_416) => {
                                                    let st_416 = resp_416
                                                        .get("status")
                                                        .and_then(|v| {
                                                            v.as_i64().or_else(|| {
                                                                v.as_str()
                                                                    .and_then(|s| s.parse().ok())
                                                            })
                                                        })
                                                        .unwrap_or(0);
                                                    if st_416 == 0 {
                                                        Ok(GroupMemberLeg {
                                                            call_id: real_call_id,
                                                            partner_id: cand_uid,
                                                            is_connected: false,
                                                            from_uid_u32,
                                                            partner_uid_u32,
                                                            sess_id,
                                                            rtp_ip,
                                                            rtcp_ip,
                                                            extend_data: extend_str,
                                                            relay_token: zrtp_probe.token,
                                                            server_tokens: zrtp_probe.server_tokens,
                                                            udp_rtp_sock,
                                                            udp_rtcp_sock,
                                                            keepalive_abort,
                                                            media: None,
                                                        })
                                                    } else {
                                                        if let Some(tx) = keepalive_abort {
                                                            let _ = tx.send(true);
                                                        }
                                                        let msg = resp_416
                                                        .get("msg")
                                                        .and_then(Value::as_str)
                                                        .filter(|m| !m.is_empty())
                                                        .unwrap_or(
                                                            "Không thể đổ chuông tới người nhận",
                                                        )
                                                        .to_string();
                                                        Err((st_416, msg))
                                                    }
                                                }
                                                Err(e) => {
                                                    if let Some(tx) = keepalive_abort {
                                                        let _ = tx.send(true);
                                                    }
                                                    Err((
                                                        -1_i64,
                                                        format!(
                                                            "Lỗi gửi tín hiệu đổ chuông (416): {e}"
                                                        ),
                                                    ))
                                                }
                                            }
                                        }
                                    })
                                    .collect();
                                for res in futures_util::future::join_all(dial_futs).await {
                                    match res {
                                        Ok(leg) => dialed_legs.push(leg),
                                        Err((code, reason)) => {
                                            last_err_code = code;
                                            last_err_reason = reason;
                                        }
                                    }
                                }

                                if dialed_legs.is_empty() {
                                    if !(*dial_cancel_rx.borrow() || pd_clone.lock().await.shutdown)
                                    {
                                        let ev_tx = gui_tx_clone
                                            .with_call_meta(None, Some(partner_id.clone()));
                                        let _ = ev_tx.send(GuiEvent::CallRejected {
                                            code: last_err_code,
                                            reason: last_err_reason.clone(),
                                        });
                                        let _ = ev_tx.send(GuiEvent::MessageSent {
                                        client_message_id: String::new(),
                                        thread_id: partner_id,
                                        text: if is_video {
                                            format!(
                                                "📹 Cuộc gọi video đi (0s) — {last_err_reason} (Mã {last_err_code})"
                                            )
                                        } else {
                                            format!(
                                                "📞 Cuộc gọi đi (0s) — {last_err_reason} (Mã {last_err_code})"
                                            )
                                        },
                                        msg_id: format!("call_{}", crate::login::unix_now()),
                                    });
                                        ctx_clone.request_repaint();
                                    }
                                    return;
                                }

                                let n_ringing = dialed_legs.len();
                                let mut primary = dialed_legs.remove(0);
                                let primary_cid = primary.call_id;
                                let mut pd = pd_clone.lock().await;
                                let mut active_guard = active_clone.lock().await;
                                let cancelled = pd.shutdown
                                    || *dial_cancel_rx.borrow()
                                    || !pd.entries.contains_key(&dial_id);
                                if cancelled || active_guard.is_some() {
                                    drop(active_guard);
                                    drop(pd);
                                    let temp_st = PureRustCallState {
                                        call_id: primary.call_id,
                                        dial_id: Some(dial_id),
                                        audio_gen: 0,
                                        thread_id: partner_id.clone(),
                                        partner_id: primary.partner_id.clone(),
                                        partner_name,
                                        is_video,
                                        mic_enabled: true,
                                        cam_enabled: false,
                                        is_group,
                                        is_native_group: false,
                                        is_caller: true,
                                        is_connected: false,
                                        answer_in_progress: false,
                                        started_at: std::time::Instant::now(),
                                        sess_id: std::mem::take(&mut primary.sess_id),
                                        rtp_ip: std::mem::take(&mut primary.rtp_ip),
                                        rtcp_ip: std::mem::take(&mut primary.rtcp_ip),
                                        extend_data: std::mem::take(&mut primary.extend_data),
                                        from_uid_u32: primary.from_uid_u32,
                                        partner_uid_u32: primary.partner_uid_u32,
                                        relay_token: primary.relay_token,
                                        group_id_u32: 0,
                                        group_host_call: String::new(),
                                        group_partners_str: String::new(),
                                        group_pending_uids: Vec::new(),
                                        group_active_uids: Vec::new(),
                                        server_tokens: std::mem::take(&mut primary.server_tokens),
                                        udp_rtp_sock: primary.udp_rtp_sock.take(),
                                        udp_rtcp_sock: primary.udp_rtcp_sock.take(),
                                        keepalive_abort: primary.keepalive_abort.take(),
                                        audio: None,
                                        media: None,
                                        extra_legs: dialed_legs,
                                        invite_payload: Value::Null,
                                        ringing_sent: true,
                                    };
                                    send_hangup_signals_for_state(s_snap, temp_st).await;
                                    return;
                                }
                                let audio_gen = next_call_audio_gen();
                                crate::media::set_active_media_call_owner(
                                    Some(primary_cid),
                                    audio_gen,
                                );
                                let thread_for_ev = partner_id.clone();
                                *active_guard = Some(PureRustCallState {
                                    call_id: primary.call_id,
                                    dial_id: Some(dial_id),
                                    audio_gen,
                                    thread_id: partner_id,
                                    partner_id: primary.partner_id.clone(),
                                    partner_name: partner_name.clone(),
                                    is_video,
                                    mic_enabled: true,
                                    cam_enabled: is_video,
                                    is_group,
                                    is_native_group: false,
                                    is_caller: true,
                                    is_connected: false,
                                    answer_in_progress: false,
                                    started_at: std::time::Instant::now(),
                                    sess_id: std::mem::take(&mut primary.sess_id),
                                    rtp_ip: std::mem::take(&mut primary.rtp_ip),
                                    rtcp_ip: std::mem::take(&mut primary.rtcp_ip),
                                    extend_data: std::mem::take(&mut primary.extend_data),
                                    from_uid_u32: primary.from_uid_u32,
                                    partner_uid_u32: primary.partner_uid_u32,
                                    relay_token: primary.relay_token,
                                    group_id_u32: 0,
                                    group_host_call: String::new(),
                                    group_partners_str: String::new(),
                                    group_pending_uids: Vec::new(),
                                    group_active_uids: Vec::new(),
                                    server_tokens: std::mem::take(&mut primary.server_tokens),
                                    udp_rtp_sock: primary.udp_rtp_sock.take(),
                                    udp_rtcp_sock: primary.udp_rtcp_sock.take(),
                                    keepalive_abort: primary.keepalive_abort.take(),
                                    audio: None,
                                    media: None,
                                    extra_legs: dialed_legs,
                                    invite_payload: Value::Null,
                                    ringing_sent: true,
                                });
                                if let Some(entry) = pd.entries.get_mut(&dial_id) {
                                    entry.call_id = Some(primary_cid);
                                }
                                pd.record_installed(dial_id, primary_cid);
                                let ev_tx = gui_tx_clone
                                    .with_call_meta(Some(primary_cid), Some(thread_for_ev));
                                let _ = ev_tx.send(GuiEvent::CallStateChanged("calling".into()));
                                drop(active_guard);
                                drop(pd);
                                let status_txt = if n_ringing > 1 {
                                    format!(
                                    "🔔 Đang đổ chuông tới {n_ringing} thành viên trong {partner_name}…"
                                )
                                } else {
                                    format!(
                                    "🔔 Đang gọi tới {partner_name} (ID cuộc gọi #{primary_cid})…"
                                )
                                };
                                let _ = ev_tx.send(GuiEvent::StatusUpdate(status_txt));
                                ctx_clone.request_repaint();
                            };
                            dial_body.await;
                            pd_finish.lock().await.entries.remove(&dial_id);
                        });
                        if let Some(entry) = pd.entries.get_mut(&dial_id) {
                            entry.handle = Some(dial_handle);
                        }
                        drop(pd);
                    }

                    CallEngineCmd::AnswerCall {
                        expected_call_id,
                        accept,
                        cam_start_off,
                        ack,
                    } => {
                        let s_snap = session.lock().await.clone();
                        let active_clone = active_call.clone();
                        let gui_tx_clone = gui_tx.clone();
                        let ctx_clone = egui_ctx.clone();
                        tokio::spawn(async move {
                            struct ProbeInputs {
                                cid: i64,
                                audio_gen: u64,
                                caller: String,
                                grp: bool,
                                gid: u32,
                                host: String,
                                relay_src: Value,
                                from_u: u32,
                                part_u: u32,
                                is_vid: bool,
                                sess_raw: String,
                                need_probe: bool,
                            }
                            let probe_res = {
                                let mut g = active_clone.lock().await;
                                match g.as_mut() {
                                    Some(s)
                                        if expected_call_id.is_none_or(|exp| s.call_id == exp) =>
                                    {
                                        if s.is_caller {
                                            Err("Cuộc gọi hiện tại là cuộc gọi đi, không thể trả lời như cuộc gọi đến".to_string())
                                        } else if s.is_connected {
                                            Err("Cuộc gọi đã được kết nối".to_string())
                                        } else if s.answer_in_progress {
                                            Err("Đang xử lý yêu cầu trả lời cuộc gọi này"
                                                .to_string())
                                        } else {
                                            let need_probe = accept && !s.ringing_sent;
                                            s.answer_in_progress = true;
                                            Ok(ProbeInputs {
                                                cid: s.call_id,
                                                audio_gen: s.audio_gen,
                                                caller: s.partner_id.clone(),
                                                grp: s.is_native_group,
                                                gid: s.group_id_u32,
                                                host: s.group_host_call.clone(),
                                                relay_src: s.invite_payload.clone(),
                                                from_u: s.from_uid_u32,
                                                part_u: s.partner_uid_u32,
                                                is_vid: s.is_video,
                                                sess_raw: s.sess_id.clone(),
                                                need_probe,
                                            })
                                        }
                                    }
                                    _ => {
                                        Err("Cuộc gọi không còn hoạt động hoặc call_id không khớp"
                                            .to_string())
                                    }
                                }
                            };
                            let probe_in = match probe_res {
                                Ok(p) => p,
                                Err(msg) => {
                                    if let Some(tx) = ack {
                                        let _ = tx.send(Err(msg));
                                    }
                                    return;
                                }
                            };

                            let probe_out = if probe_in.need_probe {
                                let imei = s_snap.imei.clone();
                                if probe_in.grp && probe_in.gid != 0 {
                                    let host_val: Value = probe_in
                                        .host
                                        .parse::<u64>()
                                        .map(|n| json!(n))
                                        .unwrap_or_else(|_| json!(probe_in.host));
                                    let req_12439 = json!({
                                        "calleeId": host_val,
                                        "hostCall": host_val,
                                        "callId": probe_in.cid,
                                        "groupId": probe_in.gid.to_string(),
                                        "status": 0,
                                        "imei": imei,
                                    });
                                    let _ = dispatch_send_signal(&s_snap, 12439, &req_12439).await;
                                }
                                let req_407 = json!({
                                    "callerId": probe_in.caller,
                                    "callId": probe_in.cid,
                                    "status": 0,
                                    "imei": imei,
                                });
                                let _ = dispatch_send_signal(&s_snap, 407, &req_407).await;
                                let (udp_rtp_sock, udp_rtcp_sock, keepalive_abort, zrtp_probe) =
                                    start_zrtp_udp_relay_session_with_probe(
                                        &probe_in.relay_src,
                                        probe_in.from_u,
                                        probe_in.part_u,
                                        probe_in.cid as u32,
                                        false,
                                        &probe_in.sess_raw,
                                        if probe_in.grp && probe_in.gid != 0 {
                                            Some(probe_in.gid)
                                        } else {
                                            None
                                        },
                                    )
                                    .await;
                                let (mut rtp_ip, mut rtcp_ip, sess_from_inv, _codec, _caller_ext) =
                                    build_pure_rust_invite_fields_with_probe(
                                        &probe_in.relay_src,
                                        probe_in.is_vid,
                                        Some(zrtp_probe.local_port),
                                        Some(&zrtp_probe),
                                    );
                                if rtp_ip.is_empty() {
                                    if let Some(sel) = &zrtp_probe.selected_rtp {
                                        rtp_ip = sel.clone();
                                        rtcp_ip = sel.clone();
                                    }
                                }
                                let sess_id = if !probe_in.sess_raw.is_empty() {
                                    probe_in.sess_raw
                                } else {
                                    sess_from_inv
                                };
                                let extend_str = build_callee_extend_data(
                                    &rtp_ip,
                                    &rtcp_ip,
                                    probe_in.is_vid,
                                    Some(zrtp_probe.local_port),
                                    Some(&zrtp_probe),
                                );
                                Some((
                                    sess_id,
                                    rtp_ip,
                                    rtcp_ip,
                                    extend_str,
                                    zrtp_probe,
                                    udp_rtp_sock,
                                    udp_rtcp_sock,
                                    keepalive_abort,
                                ))
                            } else {
                                None
                            };

                            let mut guard = active_clone.lock().await;
                            eprintln!(
                                "[call] AnswerCall accept={} expected={:?} guard={}",
                                accept,
                                expected_call_id,
                                guard
                                    .as_ref()
                                    .map(|st| format!(
                                        "call_id={} connected={} ringing_sent={}",
                                        st.call_id, st.is_connected, st.ringing_sent
                                    ))
                                    .unwrap_or_else(|| "None".into())
                            );
                            let Some(ref mut st) = *guard else {
                                if let Some((_, _, _, _, _, _, _, Some(tx))) = probe_out {
                                    let _ = tx.send(true);
                                }
                                if let Some(tx) = ack {
                                    let _ =
                                        tx.send(Err("Cuộc gọi đã kết thúc trước khi xử lý".into()));
                                }
                                return;
                            };
                            if st.call_id != probe_in.cid
                                || st.audio_gen != probe_in.audio_gen
                                || expected_call_id.is_some_and(|exp| st.call_id != exp)
                                || st.is_caller
                                || st.is_connected
                            {
                                if let Some((_, _, _, _, _, _, _, Some(tx))) = probe_out {
                                    let _ = tx.send(true);
                                }
                                if let Some(tx) = ack {
                                    let _ = tx
                                        .send(Err("Cuộc gọi đã thay đổi trước khi trả lời".into()));
                                }
                                return;
                            }
                            if let Some((
                                sess_id,
                                rtp_ip,
                                rtcp_ip,
                                extend_str,
                                zrtp_probe,
                                udp_rtp_sock,
                                udp_rtcp_sock,
                                keepalive_abort,
                            )) = probe_out
                            {
                                st.sess_id = sess_id;
                                if !rtp_ip.is_empty() {
                                    st.rtp_ip = rtp_ip;
                                    st.rtcp_ip = rtcp_ip;
                                }
                                st.extend_data = extend_str;
                                st.relay_token = zrtp_probe.token;
                                st.server_tokens = zrtp_probe.server_tokens;
                                st.udp_rtp_sock = udp_rtp_sock;
                                st.udp_rtcp_sock = udp_rtcp_sock;
                                st.keepalive_abort = keepalive_abort;
                                st.ringing_sent = true;
                            }

                            let call_id = st.call_id;
                            let audio_gen = st.audio_gen;
                            let caller_id = st.partner_id.clone();
                            let thread_id = st.thread_id.clone();
                            let ev_tid = if thread_id.is_empty() {
                                caller_id.clone()
                            } else {
                                thread_id.clone()
                            };
                            let ev_tx = gui_tx_clone.with_call_meta(Some(call_id), Some(ev_tid));
                            let rtp_ip = st.rtp_ip.clone();
                            let rtcp_ip = st.rtcp_ip.clone();
                            let sess_id = st.sess_id.clone();
                            let ext = st.extend_data.clone();
                            let is_group = st.is_native_group;
                            let is_video = st.is_video;
                            let group_host_call = st.group_host_call.clone();
                            let group_partners_str = st.group_partners_str.clone();
                            let codec_str = "[{\"dynamicFptime\":0,\"frmPtime\":20,\"name\":\"opus/16000/1\",\"payload\":112}]\n";

                            if !accept {
                                let partner_id = st.thread_id.clone();
                                let was_video = st.is_video;
                                let declined = guard.take();
                                drop(guard);
                                drop(declined);
                                let _ = ev_tx.send(GuiEvent::CallStateChanged("free".into()));
                                let _ = ev_tx.send(GuiEvent::MessageSent {
                                    client_message_id: String::new(),
                                    thread_id: partner_id,
                                    text: if was_video {
                                        "📹 Cuộc gọi video đến (Đã từ chối)".into()
                                    } else {
                                        "📞 Cuộc gọi đến (Đã từ chối)".into()
                                    },
                                    msg_id: format!("call_{}", crate::login::unix_now()),
                                });
                                ctx_clone.request_repaint();
                                let decline_res: Result<(), String> = match tokio::time::timeout(
                                    std::time::Duration::from_secs(40),
                                    async {
                                        let group_res = if is_group {
                                            let clean_gid = thread_id
                                                .trim_start_matches("group_")
                                                .trim_start_matches('g')
                                                .trim_start_matches('G')
                                                .to_string();
                                            let host_val: Value = group_host_call
                                                .parse::<u64>()
                                                .map(|n| json!(n))
                                                .unwrap_or_else(|_| json!(caller_id));
                                            let grp_call_type_wire: u8 =
                                                if is_video { 1 } else { 0 };
                                            let partners_val = if group_partners_str.is_empty() {
                                                "[]".to_string()
                                            } else {
                                                group_partners_str.clone()
                                            };
                                            let req_12437 = json!({
                                                "calleeId": host_val,
                                                "callId": call_id,
                                                "callType": grp_call_type_wire,
                                                "hostCall": host_val,
                                                "status": 3,
                                                "data": "",
                                                "partners": partners_val,
                                                "groupId": clean_gid
                                            });
                                            check_signal_response(
                                                &dispatch_send_signal(&s_snap, 12437, &req_12437)
                                                    .await,
                                                12437,
                                            )
                                        } else {
                                            Ok(())
                                        };
                                        let req_402 = json!({
                                            "callerId": caller_id,
                                            "callId": call_id,
                                            "status": 3,
                                            "codec": codec_str,
                                            "rtcpAddress": rtcp_ip,
                                            "rtpAddress": rtp_ip,
                                            "session_id": sess_id,
                                        });
                                        let res_402 = check_signal_response(
                                            &dispatch_send_signal(&s_snap, 402, &req_402).await,
                                            402,
                                        );
                                        group_res.and(res_402)
                                    },
                                )
                                .await
                                {
                                    Ok(res) => res,
                                    Err(_) => {
                                        Err("Quá thời gian gửi tín hiệu từ chối cuộc gọi (40s)"
                                            .into())
                                    }
                                };
                                if let Some(tx) = ack {
                                    let _ = tx.send(decline_res);
                                }
                                return;
                            }

                            drop(guard);

                            let group_meta = if is_group {
                                let clean_gid = thread_id
                                    .trim_start_matches("group_")
                                    .trim_start_matches('g')
                                    .trim_start_matches('G')
                                    .to_string();
                                let host_val: Value = group_host_call
                                    .parse::<u64>()
                                    .map(|n| json!(n))
                                    .unwrap_or_else(|_| json!(caller_id));
                                let grp_call_type_wire: u8 = if is_video { 1 } else { 0 };
                                let partners_val = if group_partners_str.is_empty() {
                                    "[]".to_string()
                                } else {
                                    group_partners_str.clone()
                                };
                                Some((clean_gid, host_val, grp_call_type_wire, partners_val))
                            } else {
                                None
                            };

                            let still_owns_invite = || async {
                                let g = active_clone.lock().await;
                                g.as_ref().is_some_and(|st| {
                                    st.call_id == call_id
                                        && st.audio_gen == audio_gen
                                        && !st.is_caller
                                        && !st.is_connected
                                })
                            };

                            let progress_state = std::sync::Arc::new(std::sync::Mutex::new(
                                AnswerSignalProgress::default(),
                            ));
                            let progress_in = progress_state.clone();
                            let sig_res: Result<(), AnswerSigError> = match tokio::time::timeout(
                                std::time::Duration::from_secs(40),
                                async {
                                    if let Some((
                                        ref clean_gid,
                                        ref host_val,
                                        grp_call_type_wire,
                                        ref partners_val,
                                    )) = group_meta
                                    {
                                        let ans_extra = json!({
                                            "codec": codec_str,
                                            "extendData": ext,
                                            "rtcpAddress": rtcp_ip,
                                            "rtpAddress": rtp_ip,
                                            "status": 0
                                        });
                                        let req_12436 = json!({
                                            "calleeId": host_val,
                                            "callId": call_id,
                                            "callType": grp_call_type_wire,
                                            "hostCall": host_val,
                                            "status": 0,
                                            "session": sess_id,
                                            "partners": partners_val,
                                            "groupId": clean_gid,
                                            "data": serde_json::to_string(&ans_extra).unwrap_or_default()
                                        });
                                        if let Ok(mut p) = progress_in.lock() {
                                            p.attempted_12436 = true;
                                        }
                                        check_answer_signal_response(
                                            &dispatch_send_signal(&s_snap, 12436, &req_12436)
                                                .await,
                                            12436,
                                        )?;
                                        if let Ok(mut p) = progress_in.lock() {
                                            p.joined_12436 = true;
                                        }
                                        if !still_owns_invite().await {
                                            return Err(AnswerSigError {
                                                message: "Cuộc gọi đã kết thúc hoặc bị thay thế trong khi trả lời"
                                                    .into(),
                                                indeterminate: false,
                                            });
                                        }
                                        let req_12043 = json!({
                                            "callId": call_id,
                                            "groupId": clean_gid,
                                            "hostCall": host_val,
                                            "status": 0,
                                            "session": sess_id
                                        });
                                        if let Ok(mut p) = progress_in.lock() {
                                            p.attempted_12043 = true;
                                        }
                                        check_answer_signal_response(
                                            &dispatch_send_signal(&s_snap, 12043, &req_12043)
                                                .await,
                                            12043,
                                        )?;
                                        if let Ok(mut p) = progress_in.lock() {
                                            p.joined_12043 = true;
                                        }
                                        if !still_owns_invite().await {
                                            return Err(AnswerSigError {
                                                message: "Cuộc gọi đã kết thúc hoặc bị thay thế trong khi trả lời"
                                                    .into(),
                                                indeterminate: false,
                                            });
                                        }
                                        let req_12098 = json!({
                                            "callId": call_id,
                                            "hostCall": host_val,
                                            "callState": 3,
                                            "audioState": 1,
                                            "videoState": if is_video && !cam_start_off { 1 } else { 0 },
                                            "params": ""
                                        });
                                        check_answer_signal_response(
                                            &dispatch_send_signal(&s_snap, 12098, &req_12098)
                                                .await,
                                            12098,
                                        )?;
                                        if !still_owns_invite().await {
                                            return Err(AnswerSigError {
                                                message: "Cuộc gọi đã kết thúc hoặc bị thay thế trong khi trả lời"
                                                    .into(),
                                                indeterminate: false,
                                            });
                                        }
                                    } else if !still_owns_invite().await {
                                        return Err(AnswerSigError {
                                            message: "Cuộc gọi đã kết thúc hoặc bị thay thế trong khi trả lời"
                                                .into(),
                                            indeterminate: false,
                                        });
                                    }
                                    let mut req_402 = json!({
                                        "callerId": caller_id,
                                        "callId": call_id,
                                        "status": 0,
                                        "codec": codec_str,
                                        "rtcpAddress": rtcp_ip,
                                        "rtpAddress": rtp_ip,
                                        "session_id": sess_id,
                                    });
                                    if !ext.is_empty() {
                                        req_402["extendData"] = json!(ext);
                                        req_402["subCommand"] = json!(3);
                                    }
                                    if let Ok(mut p) = progress_in.lock() {
                                        p.attempted_402 = true;
                                    }
                                    check_answer_signal_response(
                                        &dispatch_send_signal(&s_snap, 402, &req_402).await,
                                        402,
                                    )?;
                                    if let Ok(mut p) = progress_in.lock() {
                                        p.succeeded_402 = true;
                                    }
                                    Ok(())
                                },
                            )
                            .await
                            {
                                Ok(res) => res,
                                Err(_) => Err(AnswerSigError {
                                    message: "Quá thời gian gửi tín hiệu trả lời cuộc gọi (40s)"
                                        .into(),
                                    indeterminate: true,
                                }),
                            };
                            let progress = progress_state.lock().map(|p| *p).unwrap_or_default();

                            let mut guard = active_clone.lock().await;
                            let matches_call = guard.as_ref().is_some_and(|st| {
                                st.call_id == call_id
                                    && st.audio_gen == audio_gen
                                    && !st.is_caller
                                    && !st.is_connected
                            });
                            if !matches_call {
                                drop(guard);
                                let teardown_indeterminate =
                                    sig_res.as_ref().err().is_some_and(|e| e.indeterminate);
                                send_answer_teardown_signals(AnswerTeardownParams {
                                    s_snap: &s_snap,
                                    caller_id: &caller_id,
                                    call_id,
                                    codec_str,
                                    rtcp_ip: &rtcp_ip,
                                    rtp_ip: &rtp_ip,
                                    sess_id: &sess_id,
                                    group_meta: group_meta.as_ref(),
                                    progress,
                                    indeterminate: teardown_indeterminate,
                                })
                                .await;
                                if let Some(tx) = ack {
                                    let _ = tx.send(Err(
                                        "Cuộc gọi đã kết thúc hoặc bị thay thế trong khi trả lời"
                                            .into(),
                                    ));
                                }
                                return;
                            }
                            if let Err(sig_err) = sig_res {
                                let abandoned = guard.take();
                                drop(guard);
                                send_answer_teardown_signals(AnswerTeardownParams {
                                    s_snap: &s_snap,
                                    caller_id: &caller_id,
                                    call_id,
                                    codec_str,
                                    rtcp_ip: &rtcp_ip,
                                    rtp_ip: &rtp_ip,
                                    sess_id: &sess_id,
                                    group_meta: group_meta.as_ref(),
                                    progress,
                                    indeterminate: sig_err.indeterminate,
                                })
                                .await;
                                drop(abandoned);
                                let _ = ev_tx.send(GuiEvent::CallStateChanged("free".into()));
                                let _ = ev_tx.send(GuiEvent::CallRejected {
                                    code: -1,
                                    reason: sig_err.message.clone(),
                                });
                                ctx_clone.request_repaint();
                                if let Some(tx) = ack {
                                    let _ = tx.send(Err(sig_err.message));
                                }
                                return;
                            }

                            if let Some(ref mut st) = *guard {
                                st.is_connected = true;
                                st.answer_in_progress = false;
                                st.started_at = std::time::Instant::now();
                                if cam_start_off {
                                    st.cam_enabled = false;
                                }
                                crate::media::set_active_media_call_owner(
                                    Some(call_id),
                                    st.audio_gen,
                                );
                                if let (Some(rsock), Ok(target)) =
                                    (&st.udp_rtp_sock, st.rtp_ip.parse::<std::net::SocketAddr>())
                                {
                                    if st.is_native_group {
                                        let pkt_gp = build_zrtp_group_ping_packet(
                                            st.from_uid_u32,
                                            st.relay_token,
                                            st.call_id as u32,
                                            st.group_id_u32,
                                            &st.sess_id,
                                        );
                                        let _ = rsock.try_send_to(&pkt_gp, target);
                                        let pkt_lay = build_zrtp_group_video_layers_packet(
                                            st.from_uid_u32,
                                            st.relay_token,
                                            if st.cam_enabled { 1 } else { 0 },
                                        );
                                        let _ = rsock.try_send_to(&pkt_lay, target);
                                        let mut sub_uids = st.group_active_uids.clone();
                                        if st.partner_uid_u32 != 0
                                            && !sub_uids.contains(&st.partner_uid_u32)
                                        {
                                            sub_uids.push(st.partner_uid_u32);
                                        }
                                        if !sub_uids.is_empty() {
                                            let pkt_sub = build_zrtp_group_subscribe_video_packet(
                                                st.from_uid_u32,
                                                st.relay_token,
                                                1,
                                                &sub_uids,
                                            );
                                            let _ = rsock.try_send_to(&pkt_sub, target);
                                        }
                                    } else {
                                        let pkt_p = build_zrtp_ping_packet(
                                            st.from_uid_u32,
                                            st.relay_token,
                                            &st.sess_id,
                                        );
                                        let _ = rsock.try_send_to(&pkt_p, target);
                                    }
                                }
                                if st.is_native_group {
                                    crate::media::set_group_srtp_key(
                                        Some(st.sess_id.clone()),
                                        true,
                                    );
                                } else {
                                    crate::media::set_group_srtp_key(None, false);
                                }
                                match crate::media::MediaHandle::start_with_sockets(
                                    st.rtp_ip.clone(),
                                    st.rtcp_ip.clone(),
                                    st.from_uid_u32,
                                    st.partner_uid_u32,
                                    st.is_caller,
                                    st.relay_token,
                                    st.udp_rtp_sock.clone(),
                                    st.udp_rtcp_sock.clone(),
                                    0,
                                    st.is_video,
                                    Some(ev_tx.clone()),
                                    Some(ctx_clone.clone()),
                                    st.audio_gen,
                                ) {
                                    Ok(m) => {
                                        m.set_mic_muted(!st.mic_enabled);
                                        if !st.cam_enabled {
                                            m.set_cam_enabled(false);
                                        }
                                        st.media = Some(m);
                                    }
                                    Err(e) => {
                                        eprintln!("media start failed: {e}");
                                        if let Ok(sess) = crate::audio::AudioHandle::start() {
                                            st.audio = Some(sess);
                                        }
                                    }
                                }
                                let _ = ev_tx.send(GuiEvent::CallStateChanged("connected".into()));
                                let _ = ev_tx.send(GuiEvent::StatusUpdate(format!(
                                    "🟢 Đang trong cuộc gọi với {}",
                                    st.partner_name
                                )));
                            }
                            drop(guard);
                            ctx_clone.request_repaint();
                            if let Some(tx) = ack {
                                let _ = tx.send(Ok(()));
                            }
                        });
                    }

                    CallEngineCmd::SetMediaState {
                        expected_call_id,
                        is_on_mic,
                        is_on_cam,
                        ack,
                    } => {
                        let s_snap = session.lock().await.clone();
                        let mut guard = active_call.lock().await;
                        let matched = guard
                            .as_ref()
                            .is_some_and(|st| expected_call_id.is_none_or(|exp| st.call_id == exp));
                        if !matched {
                            if let Some(tx) = ack {
                                let _ = tx.send(None);
                            }
                            continue;
                        }
                        if let Some(ref mut st) = *guard {
                            let next_mic = is_on_mic.unwrap_or(st.mic_enabled);
                            let next_cam = is_on_cam.unwrap_or(st.cam_enabled);
                            st.mic_enabled = next_mic;
                            st.is_video = st.is_video || next_cam;
                            st.cam_enabled = next_cam;
                            if st.media.is_none() && next_cam && can_upgrade_call_media(st) {
                                let rtcp_addr = if st.rtcp_ip.trim().is_empty() {
                                    st.rtp_ip.clone()
                                } else {
                                    st.rtcp_ip.clone()
                                };
                                let ev_tid = if st.thread_id.is_empty() {
                                    st.partner_id.clone()
                                } else {
                                    st.thread_id.clone()
                                };
                                st.media = crate::media::MediaHandle::start_with_sockets(
                                    st.rtp_ip.clone(),
                                    rtcp_addr,
                                    st.from_uid_u32,
                                    st.partner_uid_u32,
                                    st.is_caller,
                                    st.relay_token,
                                    st.udp_rtp_sock.clone(),
                                    st.udp_rtcp_sock.clone(),
                                    0,
                                    true,
                                    Some(gui_tx.with_call_meta(Some(st.call_id), Some(ev_tid))),
                                    Some(egui_ctx.clone()),
                                    st.audio_gen,
                                )
                                .ok();
                            }
                            if let Some(media) = &st.media {
                                media.set_mic_muted(!next_mic);
                                media.set_cam_enabled(next_cam);
                            }
                            for leg in &st.extra_legs {
                                if let Some(media) = &leg.media {
                                    media.set_mic_muted(!next_mic);
                                    media.set_cam_enabled(next_cam);
                                }
                            }
                            let is_native_group = st.is_native_group;
                            let group_tid = st.thread_id.clone();
                            let group_host = st.group_host_call.clone();
                            let self_uid32 = st.from_uid_u32;
                            let group_cid = st.call_id;
                            if is_native_group {
                                if let (Some(rsock), Ok(target)) =
                                    (&st.udp_rtp_sock, st.rtp_ip.parse::<std::net::SocketAddr>())
                                {
                                    let pkt_lay = build_zrtp_group_video_layers_packet(
                                        st.from_uid_u32,
                                        st.relay_token,
                                        if next_cam { 1 } else { 0 },
                                    );
                                    let _ = rsock.try_send_to(&pkt_lay, target);
                                }
                            }
                            let mut targets = vec![(st.partner_id.clone(), st.call_id)];
                            for leg in &st.extra_legs {
                                targets.push((leg.partner_id.clone(), leg.call_id));
                            }
                            drop(guard);
                            if let Some(tx) = ack {
                                let _ = tx.send(Some((next_mic, next_cam)));
                            }
                            if s_snap.login.is_some() {
                                tokio::spawn(async move {
                                    if is_native_group {
                                        let clean_gid = group_tid
                                            .trim_start_matches("group_")
                                            .trim_start_matches('g')
                                            .trim_start_matches('G')
                                            .to_string();
                                        let host_val: Value = group_host
                                            .parse::<u64>()
                                            .or_else(|_| clean_gid.parse::<u64>())
                                            .map(|n| json!(n))
                                            .unwrap_or_else(|_| json!(clean_gid));
                                        let req_12098 = json!({
                                            "callId": group_cid,
                                            "hostCall": host_val,
                                            "userId": self_uid32 as u64,
                                            "callState": 3,
                                            "audioState": if next_mic { 1 } else { 0 },
                                            "videoState": if next_cam { 1 } else { 0 },
                                            "params": ""
                                        });
                                        let _ =
                                            dispatch_send_signal(&s_snap, 12098, &req_12098).await;
                                    }
                                    for (pid, cid) in targets {
                                        let req_12006 = json!({
                                            "calleeId": pid,
                                            "callId": cid,
                                            "isOnCam": if next_cam { 1 } else { 0 },
                                            "isOnMic": if next_mic { 1 } else { 0 },
                                            "data": ""
                                        });
                                        let _ =
                                            dispatch_send_signal(&s_snap, 12006, &req_12006).await;
                                    }
                                });
                            }
                        }
                    }

                    CallEngineCmd::InviteGroupMembers { user_ids } => {
                        if user_ids.is_empty() {
                            continue;
                        }
                        let s_snap = session.lock().await.clone();
                        let mut guard = active_call.lock().await;
                        if let Some(ref mut st) = *guard {
                            let call_id = st.call_id;
                            let thread_id = st.thread_id.clone();
                            let grp_name = st.partner_name.clone();
                            let is_video = st.is_video;
                            let sess_id = st.sess_id.clone();
                            let rtp_ip = st.rtp_ip.clone();
                            let rtcp_ip = st.rtcp_ip.clone();
                            let extend_str = st.extend_data.clone();
                            let host_call = st.group_host_call.clone();
                            let mut existing_partners: Vec<String> =
                                serde_json::from_str(&st.group_partners_str).unwrap_or_default();
                            for uid in &user_ids {
                                if !uid.is_empty() && !existing_partners.contains(uid) {
                                    existing_partners.push(uid.clone());
                                }
                                let u32_id = uid_str_to_u32(uid);
                                if u32_id != 0
                                    && u32_id != st.from_uid_u32
                                    && !st.group_pending_uids.contains(&u32_id)
                                    && !st.group_active_uids.contains(&u32_id)
                                {
                                    st.group_pending_uids.push(u32_id);
                                }
                            }
                            st.group_partners_str = serde_json::to_string(&existing_partners)
                                .unwrap_or_else(|_| "[]".into());
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            drop(guard);

                            tokio::spawn(async move {
                                let clean_gid = thread_id
                                    .trim_start_matches("group_")
                                    .trim_start_matches('g')
                                    .trim_start_matches('G')
                                    .to_string();
                                let grp_call_type_wire: u8 = if is_video { 1 } else { 0 };
                                let host_u64 = host_call
                                    .parse::<u64>()
                                    .unwrap_or_else(|_| uid_str_to_u32(&host_call) as u64);
                                let codec_str = "[{\"dynamicFptime\":0,\"frmPtime\":20,\"name\":\"opus/16000/1\",\"payload\":112}]\n";
                                let inner_meta = json!({
                                    "extraData": "",
                                    "groupAvatar": "",
                                    "groupName": grp_name,
                                    "hostCall": host_u64,
                                    "maxUsers": 8,
                                    "noiseId": user_ids
                                });
                                let outer_data = json!({
                                    "codec": codec_str,
                                    "data": serde_json::to_string(&inner_meta).unwrap_or_default(),
                                    "extendData": extend_str,
                                    "rtcpAddress": rtcp_ip,
                                    "rtcpAddressIPv6": "",
                                    "rtpAddress": rtp_ip,
                                    "rtpAddressIPv6": ""
                                });
                                let partners_new_str = serde_json::to_string(&user_ids)
                                    .unwrap_or_else(|_| "[]".into());
                                let req_12435 = json!({
                                    "calleeId": host_u64,
                                    "callId": call_id,
                                    "callType": grp_call_type_wire,
                                    "hostCall": host_u64,
                                    "data": serde_json::to_string(&outer_data).unwrap_or_default(),
                                    "session": sess_id,
                                    "partners": partners_new_str,
                                    "groupId": clean_gid
                                });
                                let _ = dispatch_send_signal(&s_snap, 12435, &req_12435).await;
                                let _ = gui_tx_clone
                                    .with_call_meta(Some(call_id), Some(thread_id))
                                    .send(GuiEvent::StatusUpdate(format!(
                                        "📨 Đã mời thêm {} thành viên vào cuộc gọi nhóm",
                                        user_ids.len()
                                    )));
                                ctx_clone.request_repaint();
                            });
                        }
                    }

                    CallEngineCmd::EndCall {
                        expected_call_id,
                        expected_dial_id,
                        ack,
                    } => {
                        let session_clone = session.clone();
                        let active_clone = active_call.clone();
                        let pd_clone = pending_dials.clone();
                        let reserved_clone = reserved_dials_worker.clone();
                        let gui_tx_clone = gui_tx.clone();
                        let ctx_clone = egui_ctx.clone();
                        tokio::spawn(async move {
                            let s_snap = session_clone.lock().await.clone();
                            let (taken, dial_cancelled) = if let Some(dial_id) = expected_dial_id {
                                let (mut entry_opt, installed_cid, reserved_cancelled) = {
                                    let mut pd = pd_clone.lock().await;
                                    let entry_opt = pd.entries.remove(&dial_id);
                                    let installed_cid = pd.installed_cids.remove(&dial_id);
                                    let reserved_cancelled =
                                        if entry_opt.is_none() && installed_cid.is_none() {
                                            reserved_clone
                                                .lock()
                                                .ok()
                                                .is_some_and(|mut r| r.remove(&dial_id))
                                        } else {
                                            false
                                        };
                                    (entry_opt, installed_cid, reserved_cancelled)
                                };
                                let mut had_dial = false;
                                if let Some(mut entry) = entry_opt.take() {
                                    had_dial = true;
                                    let _ = entry.cancel_tx.send(true);
                                    if let Some(handle) = entry.handle.take() {
                                        let _ = tokio::time::timeout(
                                            std::time::Duration::from_secs(2),
                                            handle,
                                        )
                                        .await;
                                    }
                                    let _ = pd_clone.lock().await.installed_cids.remove(&dial_id);
                                }
                                let taken_active = {
                                    let mut g = active_clone.lock().await;
                                    if g.as_ref().is_some_and(|st| {
                                        st.dial_id == Some(dial_id)
                                            && expected_call_id.is_none_or(|exp| st.call_id == exp)
                                    }) {
                                        g.take()
                                    } else {
                                        None
                                    }
                                };
                                (
                                    taken_active,
                                    had_dial || installed_cid.is_some() || reserved_cancelled,
                                )
                            } else {
                                let mut g = active_clone.lock().await;
                                let taken_active = match (expected_call_id, g.as_ref()) {
                                    (Some(exp), Some(st)) if st.call_id == exp => g.take(),
                                    (Some(_), _) => None,
                                    (None, Some(_)) => g.take(),
                                    (None, None) => None,
                                };
                                (taken_active, false)
                            };

                            if let Some(st) = taken {
                                let duration_sec = if st.is_connected {
                                    st.started_at.elapsed().as_secs()
                                } else {
                                    0
                                };
                                let thread_id = st.thread_id.clone();
                                let ev_tid = if thread_id.is_empty() {
                                    st.partner_id.clone()
                                } else {
                                    thread_id.clone()
                                };
                                let call_id = st.call_id;
                                let call_type =
                                    CallType::from_flags(st.is_video, st.is_group) as u8;
                                let ev_tx =
                                    gui_tx_clone.with_call_meta(Some(call_id), Some(ev_tid));
                                if !thread_id.is_empty() {
                                    let is_vid_call = matches!(
                                        call_type,
                                        x if x == CallType::DirectVideo as u8 || x == CallType::GroupVideo as u8
                                    );
                                    let label = match (st.is_caller, is_vid_call) {
                                        (true, true) => {
                                            format!("📹 Cuộc gọi video đi ({duration_sec}s)")
                                        }
                                        (true, false) => {
                                            format!("📞 Cuộc gọi đi ({duration_sec}s)")
                                        }
                                        (false, true) => {
                                            format!("📹 Cuộc gọi video đến ({duration_sec}s)")
                                        }
                                        (false, false) => {
                                            format!("📞 Cuộc gọi đến ({duration_sec}s)")
                                        }
                                    };
                                    let _ = ev_tx.send(GuiEvent::MessageSent {
                                        client_message_id: String::new(),
                                        thread_id,
                                        text: label,
                                        msg_id: format!("call_{}", crate::login::unix_now()),
                                    });
                                }
                                let _ = ev_tx.send(GuiEvent::CallStateChanged("free".into()));
                                ctx_clone.request_repaint();
                                if let Some(tx) = ack {
                                    let _ = tx.send(true);
                                }
                                send_hangup_signals_for_state(s_snap, st).await;
                            } else if let Some(tx) = ack {
                                let _ = tx.send(dial_cancelled);
                            }
                        });
                    }

                    CallEngineCmd::ControlEvent(voip_ctrl) => {
                        let act = voip_ctrl.get("act").and_then(Value::as_str).unwrap_or("");
                        let data = voip_ctrl.get("data").cloned().unwrap_or(Value::Null);
                        trace_line(
                            "EVT",
                            format!(
                                "act={act} ts={}",
                                voip_ctrl
                                    .get("data")
                                    .and_then(|d| d.get("ts"))
                                    .cloned()
                                    .unwrap_or(Value::Null)
                            ),
                        );
                        trace_line("EVT", format!("act={act} data={data}"));
                        crate::voip_log::log_signal_media(act, &event_media_params(&data));
                        let ev_call_id = data
                            .get("callId")
                            .or_else(|| data.get("id"))
                            .and_then(|v| {
                                v.as_i64()
                                    .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                            })
                            .unwrap_or(0);
                        let s_snap = session.lock().await.clone();

                        match act {
                            "ring_ring" | "group_ring_ring" => {
                                let mut guard = active_call.lock().await;
                                let Some(st) = guard.as_mut() else {
                                    continue;
                                };
                                let matches_leg = ev_call_id == 0
                                    || ev_call_id == st.call_id
                                    || st.extra_legs.iter().any(|l| l.call_id == ev_call_id);
                                if !matches_leg {
                                    continue;
                                }
                                if st.is_caller && !st.is_connected {
                                    let ev_tid = if st.thread_id.is_empty() {
                                        st.partner_id.clone()
                                    } else {
                                        st.thread_id.clone()
                                    };
                                    let ev_tx =
                                        gui_tx.with_call_meta(Some(st.call_id), Some(ev_tid));
                                    let _ =
                                        ev_tx.send(GuiEvent::CallStateChanged("ringing".into()));
                                    let _ = ev_tx.send(GuiEvent::StatusUpdate(
                                        "🔔 Thiết bị của người nhận đang đổ chuông…".into(),
                                    ));
                                    egui_ctx.request_repaint();
                                }
                            }
                            "answer" | "group_answer" => {
                                eprintln!("[call] ctrl answer raw: {}", voip_ctrl);
                                let status = data
                                    .get("status")
                                    .and_then(|v| {
                                        v.as_i64().or_else(|| {
                                            v.as_str().and_then(|s| s.trim().parse::<i64>().ok())
                                        })
                                    })
                                    .unwrap_or(0);
                                let mut guard = active_call.lock().await;
                                eprintln!(
                                    "[call] answer evt: ev_call_id={} status={} state={}",
                                    ev_call_id,
                                    status,
                                    guard
                                        .as_ref()
                                        .map(|st| format!(
                                            "call_id={} connected={} caller={}",
                                            st.call_id, st.is_connected, st.is_caller
                                        ))
                                        .unwrap_or_else(|| "None".into())
                                );
                                if guard.is_none() {
                                    let self_uin = s_snap
                                        .login
                                        .as_ref()
                                        .map(|l| l.uin.clone())
                                        .unwrap_or_default();
                                    let self_uid32 = s_snap
                                        .zpw_sek
                                        .as_deref()
                                        .and_then(|sek| sek.split('.').nth(1))
                                        .unwrap_or("");
                                    let uid_n =
                                        data.get("uidN").and_then(Value::as_str).unwrap_or("");
                                    let uid_from = data
                                        .get("uidFrom")
                                        .and_then(|v| match v {
                                            Value::String(s) => Some(s.to_string()),
                                            Value::Number(n) => Some(n.to_string()),
                                            _ => None,
                                        })
                                        .unwrap_or_default();
                                    let is_from_peer = (!uid_n.is_empty() && uid_n != self_uin)
                                        || (!uid_from.is_empty() && uid_from != self_uid32);
                                    let media_p = event_media_params(&data);
                                    let has_invite_media = !media_p
                                        .get("sessId")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .is_empty()
                                        || !media_p
                                            .get("extendData")
                                            .and_then(Value::as_str)
                                            .unwrap_or("")
                                            .is_empty();
                                    if ev_call_id != 0
                                        && is_from_peer
                                        && (status == 5
                                            || (matches!(status, 0 | 3) && has_invite_media))
                                    {
                                        drop(guard);
                                        let mut synth = voip_ctrl.clone();
                                        if let Some(obj) = synth.as_object_mut() {
                                            obj.insert(
                                                "act".into(),
                                                json!(if act == "group_answer" {
                                                    "group_request"
                                                } else {
                                                    "request"
                                                }),
                                            );
                                        }
                                        let _ =
                                            cmd_tx_inner.send(CallEngineCmd::ControlEvent(synth));
                                    }
                                    continue;
                                }
                                let Some(st_check) = guard.as_ref() else {
                                    continue;
                                };
                                let is_primary_leg =
                                    ev_call_id == 0 || ev_call_id == st_check.call_id;
                                let extra_leg_idx = st_check
                                    .extra_legs
                                    .iter()
                                    .position(|l| l.call_id == ev_call_id);
                                if !is_primary_leg && extra_leg_idx.is_none() {
                                    continue;
                                }
                                if is_primary_leg && st_check.is_connected {
                                    if st_check.is_group {
                                        let ans_status = data
                                            .get("extraData")
                                            .and_then(Value::as_str)
                                            .and_then(|s| serde_json::from_str::<Value>(s).ok())
                                            .and_then(|v| v.get("status").and_then(Value::as_i64))
                                            .unwrap_or(status);
                                        if let Some(fid) = data
                                            .get("fromId")
                                            .and_then(|v| {
                                                v.as_u64().or_else(|| {
                                                    v.as_str().and_then(|s| s.parse().ok())
                                                })
                                            })
                                            .map(|v| v as u32)
                                        {
                                            if fid != 0 && fid != st_check.from_uid_u32 {
                                                if let Some(st) = guard.as_mut() {
                                                    st.group_pending_uids.retain(|&u| u != fid);
                                                    if ans_status == 0 {
                                                        if !st.group_active_uids.contains(&fid) {
                                                            st.group_active_uids.push(fid);
                                                        }
                                                        if let (Some(rsock), Ok(target)) = (
                                                            &st.udp_rtp_sock,
                                                            st.rtp_ip
                                                                .parse::<std::net::SocketAddr>(),
                                                        ) {
                                                            let pkt_sub =
                                                                build_zrtp_group_subscribe_video_packet(
                                                                    st.from_uid_u32,
                                                                    st.relay_token,
                                                                    1,
                                                                    &st.group_active_uids,
                                                                );
                                                            let _ =
                                                                rsock.try_send_to(&pkt_sub, target);
                                                        }
                                                    } else {
                                                        st.group_active_uids.retain(|&u| u != fid);
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    continue;
                                }
                                if let Some(idx) = extra_leg_idx {
                                    if st_check.extra_legs[idx].is_connected {
                                        continue;
                                    }
                                }

                                let eff_status = if act == "group_answer" {
                                    data.get("extraData")
                                        .and_then(Value::as_str)
                                        .and_then(|s| serde_json::from_str::<Value>(s).ok())
                                        .and_then(|v| v.get("status").and_then(Value::as_i64))
                                        .unwrap_or(status)
                                } else {
                                    status
                                };

                                if !st_check.is_caller {
                                    // Callee receiving an answer event before accepting locally:
                                    // 1) Group call: if from another member, record them in active list and keep ringing.
                                    if st_check.is_group {
                                        let fid = data
                                            .get("fromId")
                                            .and_then(|v| {
                                                v.as_u64().or_else(|| {
                                                    v.as_str().and_then(|s| s.parse().ok())
                                                })
                                            })
                                            .map(|v| v as u32)
                                            .unwrap_or(0);
                                        if fid != 0 && fid != st_check.from_uid_u32 {
                                            if let Some(st) = guard.as_mut() {
                                                st.group_pending_uids.retain(|&u| u != fid);
                                                if eff_status == 0
                                                    && !st.group_active_uids.contains(&fid)
                                                {
                                                    st.group_active_uids.push(fid);
                                                }
                                            }
                                            continue;
                                        }
                                    }

                                    // 2) Native Zalo callee benign status=5 packet ~0–1s into incoming call.
                                    if status == 5 {
                                        continue;
                                    }

                                    // 3) Call was answered on another device (e.g. mobile phone, eff_status == 0)
                                    //    or rejected/ended on another device (eff_status != 0).
                                    // Dismiss ringing on this desktop client and clean up active call resources.
                                    let is_group = st_check.is_group;
                                    let ev_cid = st_check.call_id;
                                    let ev_tid = if st_check.thread_id.is_empty() {
                                        st_check.partner_id.clone()
                                    } else {
                                        st_check.thread_id.clone()
                                    };
                                    eprintln!(
                                        "[call] dismiss: mobile handled call {}, eff_status={}",
                                        ev_call_id, eff_status
                                    );
                                    let _taken = guard.take();
                                    dismissed_by_peer.insert(ev_call_id);
                                    let ev_tx = gui_tx.with_call_meta(Some(ev_cid), Some(ev_tid));
                                    let _ = ev_tx.send(GuiEvent::CallStateChanged("free".into()));
                                    let msg = if eff_status == 0 {
                                        if is_group {
                                            "Cuộc gọi nhóm đã được trả lời trên thiết bị khác"
                                        } else {
                                            "Cuộc gọi đã được trả lời trên thiết bị khác"
                                        }
                                    } else {
                                        "Cuộc gọi đã kết thúc từ thiết bị khác"
                                    };
                                    let _ = ev_tx.send(GuiEvent::StatusUpdate(msg.into()));
                                    egui_ctx.request_repaint();
                                    continue;
                                }

                                if eff_status == 0 {
                                    let mut conn_ev_meta: Option<(i64, String)> = None;
                                    if let Some(st) = guard.as_mut() {
                                        // If an extra leg answered first before primary connected, promote it to primary!
                                        if let Some(idx) = extra_leg_idx {
                                            if !st.is_connected {
                                                st.swap_with_extra_leg(idx);
                                            } else {
                                                // Primary is already connected; connect this additional member leg in parallel!
                                                let is_vid = st.is_video;
                                                let audio_gen = st.audio_gen;
                                                let mic_on = st.mic_enabled;
                                                let cam_on = st.cam_enabled;
                                                let ev_tid = if st.thread_id.is_empty() {
                                                    st.partner_id.clone()
                                                } else {
                                                    st.thread_id.clone()
                                                };
                                                let leg = &mut st.extra_legs[idx];
                                                leg.is_connected = true;
                                                let ans_media = event_media_params(&data);
                                                if let Some(sel_srv) = ans_media
                                                    .get("rtpSerIp")
                                                    .or_else(|| ans_media.get("rtpIP"))
                                                    .and_then(Value::as_str)
                                                    .map(str::trim)
                                                    .filter(|s| !s.is_empty())
                                                {
                                                    leg.rtp_ip = sel_srv.to_string();
                                                    leg.rtcp_ip = sel_srv.to_string();
                                                    if let Some(&tok) =
                                                        leg.server_tokens.get(sel_srv)
                                                    {
                                                        leg.relay_token = tok;
                                                    }
                                                }
                                                if let (Some(rsock), Ok(target)) = (
                                                    &leg.udp_rtp_sock,
                                                    leg.rtp_ip.parse::<std::net::SocketAddr>(),
                                                ) {
                                                    let pkt_p = build_zrtp_ping_packet(
                                                        leg.from_uid_u32,
                                                        leg.relay_token,
                                                        &leg.sess_id,
                                                    );
                                                    let _ = rsock.try_send_to(&pkt_p, target);
                                                }
                                                leg.media =
                                                    crate::media::MediaHandle::start_with_sockets(
                                                        leg.rtp_ip.clone(),
                                                        leg.rtcp_ip.clone(),
                                                        leg.from_uid_u32,
                                                        leg.partner_uid_u32,
                                                        true,
                                                        leg.relay_token,
                                                        leg.udp_rtp_sock.clone(),
                                                        leg.udp_rtcp_sock.clone(),
                                                        (idx as u16) + 1,
                                                        is_vid,
                                                        Some(gui_tx.with_call_meta(
                                                            Some(leg.call_id),
                                                            Some(ev_tid),
                                                        )),
                                                        Some(egui_ctx.clone()),
                                                        audio_gen,
                                                    )
                                                    .ok()
                                                    .inspect(|m| {
                                                        m.set_mic_muted(!mic_on);
                                                        if !cam_on {
                                                            m.set_cam_enabled(false);
                                                        }
                                                    });
                                                let l_cid = leg.call_id;
                                                let l_pid = leg.partner_id.clone();
                                                let s_cl = s_snap.clone();
                                                tokio::spawn(async move {
                                                    let req_408 = json!({
                                                        "calleeId": l_pid,
                                                        "callId": l_cid
                                                    });
                                                    let _ =
                                                        dispatch_send_signal(&s_cl, 408, &req_408)
                                                            .await;
                                                });
                                                egui_ctx.request_repaint();
                                                continue;
                                            }
                                        }

                                        st.is_connected = true;
                                        st.started_at = std::time::Instant::now();
                                        if act == "group_answer" {
                                            if let Some(fid) = data
                                                .get("fromId")
                                                .and_then(|v| {
                                                    v.as_u64().or_else(|| {
                                                        v.as_str().and_then(|s| s.parse().ok())
                                                    })
                                                })
                                                .map(|v| v as u32)
                                            {
                                                if fid != 0 && fid != st.from_uid_u32 {
                                                    st.partner_uid_u32 = fid;
                                                    st.group_pending_uids.retain(|&u| u != fid);
                                                    if !st.group_active_uids.contains(&fid) {
                                                        st.group_active_uids.push(fid);
                                                    }
                                                }
                                            }
                                        }
                                        let ans_media = event_media_params(&data);
                                        if let Some(sel_srv) = ans_media
                                            .get("rtpSerIp")
                                            .or_else(|| ans_media.get("rtpIP"))
                                            .and_then(Value::as_str)
                                            .map(str::trim)
                                            .filter(|s| !s.is_empty())
                                        {
                                            st.rtp_ip = sel_srv.to_string();
                                            st.rtcp_ip = sel_srv.to_string();
                                            if let Some(&tok) = st.server_tokens.get(sel_srv) {
                                                st.relay_token = tok;
                                            }
                                        }
                                        trace_line(
                                            "MEDIA",
                                            format!(
                                                "start caller=true rtp={} token={} video={}",
                                                st.rtp_ip, st.relay_token, st.is_video
                                            ),
                                        );
                                        if let (Some(rsock), Ok(target)) = (
                                            &st.udp_rtp_sock,
                                            st.rtp_ip.parse::<std::net::SocketAddr>(),
                                        ) {
                                            if st.is_native_group {
                                                let pkt_gp = build_zrtp_group_ping_packet(
                                                    st.from_uid_u32,
                                                    st.relay_token,
                                                    st.call_id as u32,
                                                    st.group_id_u32,
                                                    &st.sess_id,
                                                );
                                                let _ = rsock.try_send_to(&pkt_gp, target);
                                                let pkt_lay = build_zrtp_group_video_layers_packet(
                                                    st.from_uid_u32,
                                                    st.relay_token,
                                                    1,
                                                );
                                                let _ = rsock.try_send_to(&pkt_lay, target);
                                                let pkt_sub =
                                                    build_zrtp_group_subscribe_video_packet(
                                                        st.from_uid_u32,
                                                        st.relay_token,
                                                        2,
                                                        &[st.partner_uid_u32],
                                                    );
                                                let _ = rsock.try_send_to(&pkt_sub, target);
                                            } else {
                                                let pkt_p = build_zrtp_ping_packet(
                                                    st.from_uid_u32,
                                                    st.relay_token,
                                                    &st.sess_id,
                                                );
                                                let _ = rsock.try_send_to(&pkt_p, target);
                                            }
                                        }
                                        let is_native_group_call = st.is_native_group;
                                        let ev_tid = if st.thread_id.is_empty() {
                                            st.partner_id.clone()
                                        } else {
                                            st.thread_id.clone()
                                        };
                                        conn_ev_meta = Some((st.call_id, ev_tid.clone()));
                                        if !(is_native_group_call
                                            && st.media.is_some()
                                            && st.relay_token != 0)
                                        {
                                            st.media = None;
                                            crate::media::set_active_media_call_owner(
                                                Some(st.call_id),
                                                st.audio_gen,
                                            );
                                            if st.is_native_group {
                                                crate::media::set_group_srtp_key(
                                                    Some(st.sess_id.clone()),
                                                    true,
                                                );
                                            } else {
                                                crate::media::set_group_srtp_key(None, false);
                                            }
                                            match crate::media::MediaHandle::start_with_sockets(
                                                st.rtp_ip.clone(),
                                                st.rtcp_ip.clone(),
                                                st.from_uid_u32,
                                                st.partner_uid_u32,
                                                st.is_caller,
                                                st.relay_token,
                                                st.udp_rtp_sock.clone(),
                                                st.udp_rtcp_sock.clone(),
                                                0,
                                                st.is_video,
                                                Some(gui_tx.with_call_meta(
                                                    Some(st.call_id),
                                                    Some(ev_tid),
                                                )),
                                                Some(egui_ctx.clone()),
                                                st.audio_gen,
                                            ) {
                                                Ok(m) => {
                                                    m.set_mic_muted(!st.mic_enabled);
                                                    if !st.cam_enabled {
                                                        m.set_cam_enabled(false);
                                                    }
                                                    st.media = Some(m);
                                                }
                                                Err(e) => {
                                                    eprintln!("media start failed: {e}");
                                                    if let Ok(sess) =
                                                        crate::audio::AudioHandle::start()
                                                    {
                                                        st.audio = Some(sess);
                                                    }
                                                }
                                            }
                                        }
                                        let call_id = st.call_id;
                                        let callee_id = st.partner_id.clone();
                                        let is_vid_now = st.is_video;
                                        let cam_now = st.cam_enabled;
                                        let group_host_now = st.group_host_call.clone();
                                        let self_uid32_now = st.from_uid_u32;
                                        if is_native_group_call {
                                            tokio::spawn(async move {
                                                let host_val: Value = group_host_now
                                                    .parse::<u64>()
                                                    .map(|n| json!(n))
                                                    .unwrap_or_else(|_| json!(group_host_now));
                                                let req_12098 = json!({
                                                    "callId": call_id,
                                                    "hostCall": host_val,
                                                    "userId": self_uid32_now as u64,
                                                    "callState": 3,
                                                    "audioState": 1,
                                                    "videoState": if is_vid_now && cam_now { 1 } else { 0 },
                                                    "params": ""
                                                });
                                                let _ = dispatch_send_signal(
                                                    &s_snap, 12098, &req_12098,
                                                )
                                                .await;
                                            });
                                        } else {
                                            tokio::spawn(async move {
                                                let req_408 = json!({
                                                    "calleeId": callee_id,
                                                    "callId": call_id
                                                });
                                                let _ =
                                                    dispatch_send_signal(&s_snap, 408, &req_408)
                                                        .await;
                                                if is_vid_now {
                                                    let req_12006 = json!({
                                                        "calleeId": callee_id,
                                                        "callId": call_id,
                                                        "isOnCam": if cam_now { 1 } else { 0 },
                                                        "isOnMic": 1,
                                                        "data": ""
                                                    });
                                                    let _ = dispatch_send_signal(
                                                        &s_snap, 12006, &req_12006,
                                                    )
                                                    .await;
                                                }
                                            });
                                        }
                                    }
                                    let ev_tx = match conn_ev_meta {
                                        Some((cid, tid)) => {
                                            gui_tx.with_call_meta(Some(cid), Some(tid))
                                        }
                                        None => gui_tx.clone(),
                                    };
                                    let _ =
                                        ev_tx.send(GuiEvent::CallStateChanged("connected".into()));
                                    let _ = ev_tx.send(GuiEvent::StatusUpdate(
                                        "🟢 Người nhận đã bắt máy — Đang trong cuộc gọi".into(),
                                    ));
                                } else if status == 5
                                    && st_check.started_at.elapsed()
                                        < std::time::Duration::from_secs(8)
                                    && !event_media_params(&data)
                                        .get("extendData")
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .is_empty()
                                {
                                    continue;
                                } else {
                                    if let Some(idx) = extra_leg_idx {
                                        if let Some(st) = guard.as_mut() {
                                            st.extra_legs.remove(idx);
                                        }
                                        continue;
                                    }
                                    if let Some(st) = guard.as_mut() {
                                        if !st.extra_legs.is_empty() {
                                            st.swap_with_extra_leg(0);
                                            st.extra_legs.remove(0);
                                            continue;
                                        }
                                        if st.is_group {
                                            if let Some(fid) = data
                                                .get("fromId")
                                                .and_then(|v| {
                                                    v.as_u64().or_else(|| {
                                                        v.as_str().and_then(|s| s.parse().ok())
                                                    })
                                                })
                                                .map(|v| v as u32)
                                            {
                                                st.group_pending_uids.retain(|&u| u != fid);
                                                st.group_active_uids.retain(|&u| u != fid);
                                            }
                                            if !st.group_active_uids.is_empty()
                                                || !st.group_pending_uids.is_empty()
                                            {
                                                continue;
                                            }
                                        }
                                    }
                                    let taken = guard.take();
                                    let reason = match status {
                                        1 | 2 | 3 | 4 => {
                                            "Người nhận đang bận hoặc đã từ chối cuộc gọi"
                                        }
                                        5 => "Kết nối thoại bị gián đoạn hoặc người nhận từ chối",
                                        _ => "Người nhận không trả lời cuộc gọi",
                                    };
                                    let (rej_cid, rej_tid) = match taken.as_ref() {
                                        Some(st) => {
                                            let tid = if st.thread_id.is_empty() {
                                                st.partner_id.clone()
                                            } else {
                                                st.thread_id.clone()
                                            };
                                            (Some(st.call_id), Some(tid))
                                        }
                                        None => (None, None),
                                    };
                                    let ev_tx = gui_tx.with_call_meta(rej_cid, rej_tid);
                                    let _ = ev_tx.send(GuiEvent::CallRejected {
                                        code: status,
                                        reason: reason.into(),
                                    });
                                    if let Some(st) = taken {
                                        let _ = ev_tx.send(GuiEvent::MessageSent {
                                            client_message_id: String::new(),
                                            thread_id: st.thread_id.clone(),
                                            text: if st.is_video {
                                                format!("📹 Cuộc gọi video đi (0s) — {reason}")
                                            } else {
                                                format!("📞 Cuộc gọi đi (0s) — {reason}")
                                            },
                                            msg_id: format!("call_{}", crate::login::unix_now()),
                                        });
                                    }
                                }
                                egui_ctx.request_repaint();
                            }
                            "group_broadcast" => {
                                let mut guard = active_call.lock().await;
                                let Some(st) = guard.as_mut() else {
                                    continue;
                                };
                                if ev_call_id != 0 && ev_call_id != st.call_id {
                                    continue;
                                }
                                let call_state =
                                    data.get("callState").and_then(Value::as_i64).unwrap_or(0);
                                if let Some(uid) =
                                    data.get("userId").and_then(Value::as_u64).map(|v| v as u32)
                                {
                                    if uid != 0 && uid != st.from_uid_u32 {
                                        st.group_pending_uids.retain(|&u| u != uid);
                                        if call_state == 3 && !st.group_active_uids.contains(&uid) {
                                            st.group_active_uids.push(uid);
                                        }
                                        if st.partner_uid_u32 == 0
                                            || st.partner_uid_u32 == st.from_uid_u32
                                        {
                                            st.partner_uid_u32 = uid;
                                        }
                                        if let (Some(rsock), Ok(target)) = (
                                            &st.udp_rtp_sock,
                                            st.rtp_ip.parse::<std::net::SocketAddr>(),
                                        ) {
                                            let sub_list = if st.group_active_uids.is_empty() {
                                                vec![uid, st.partner_uid_u32]
                                            } else {
                                                st.group_active_uids.clone()
                                            };
                                            let pkt_sub = build_zrtp_group_subscribe_video_packet(
                                                st.from_uid_u32,
                                                st.relay_token,
                                                1,
                                                &sub_list,
                                            );
                                            let _ = rsock.try_send_to(&pkt_sub, target);
                                        }
                                    }
                                }
                                if call_state == 3 && st.is_caller && !st.is_connected {
                                    st.is_connected = true;
                                    st.started_at = std::time::Instant::now();
                                    let ev_tid = if st.thread_id.is_empty() {
                                        st.partner_id.clone()
                                    } else {
                                        st.thread_id.clone()
                                    };
                                    let ev_tx =
                                        gui_tx.with_call_meta(Some(st.call_id), Some(ev_tid));
                                    let _ =
                                        ev_tx.send(GuiEvent::CallStateChanged("connected".into()));
                                    let _ = ev_tx.send(GuiEvent::StatusUpdate(format!(
                                        "🟢 Đang trong cuộc gọi nhóm {}",
                                        st.partner_name
                                    )));
                                    egui_ctx.request_repaint();
                                }
                            }
                            "end_call" | "cancel" | "group_end_call" | "group_cancel" => {
                                let mut guard = active_call.lock().await;
                                let Some(ref st_check) = *guard else {
                                    continue;
                                };
                                let is_primary_leg =
                                    ev_call_id == 0 || ev_call_id == st_check.call_id;
                                let extra_leg_idx = st_check
                                    .extra_legs
                                    .iter()
                                    .position(|l| l.call_id == ev_call_id);
                                if !is_primary_leg && extra_leg_idx.is_none() {
                                    continue;
                                }
                                if let Some(idx) = extra_leg_idx {
                                    if let Some(st) = guard.as_mut() {
                                        st.extra_legs.remove(idx);
                                    }
                                    continue;
                                }
                                if let Some(st) = guard.as_mut() {
                                    if !st.extra_legs.is_empty() {
                                        st.swap_with_extra_leg(0);
                                        st.extra_legs.remove(0);
                                        continue;
                                    }
                                    if st.is_group && act == "group_end_call" {
                                        let leaver_uid = data
                                            .get("fromId")
                                            .and_then(|v| {
                                                v.as_u64().or_else(|| {
                                                    v.as_str().and_then(|s| s.parse().ok())
                                                })
                                            })
                                            .map(|v| v as u32)
                                            .unwrap_or(0);
                                        if leaver_uid != 0 && leaver_uid != st.from_uid_u32 {
                                            st.group_pending_uids.retain(|&u| u != leaver_uid);
                                            st.group_active_uids.retain(|&u| u != leaver_uid);
                                            // Keep the group call open while other members are active or still ringing,
                                            // or if we are the host of the group call room (`ZaloCall.exe` `0x0092BE79`).
                                            let we_are_host = st
                                                .group_host_call
                                                .parse::<u32>()
                                                .map(|h| h == st.from_uid_u32)
                                                .unwrap_or(st.is_caller);
                                            if !st.group_active_uids.is_empty()
                                                || !st.group_pending_uids.is_empty()
                                                || we_are_host
                                            {
                                                if let Some(&next_uid) =
                                                    st.group_active_uids.first()
                                                {
                                                    st.partner_uid_u32 = next_uid;
                                                }
                                                let ev_tid = if st.thread_id.is_empty() {
                                                    st.partner_id.clone()
                                                } else {
                                                    st.thread_id.clone()
                                                };
                                                let _ = gui_tx
                                                    .with_call_meta(
                                                        Some(st.call_id),
                                                        Some(ev_tid),
                                                    )
                                                    .send(GuiEvent::StatusUpdate(format!(
                                                        "🟢 Thành viên #{leaver_uid} đã rời — Cuộc gọi nhóm vẫn tiếp tục"
                                                    )));
                                                egui_ctx.request_repaint();
                                                continue;
                                            }
                                        }
                                    }
                                }
                                let mut end_meta: (Option<i64>, Option<String>) = (None, None);
                                if let Some(st) = guard.take() {
                                    let tid = if st.thread_id.is_empty() {
                                        st.partner_id.clone()
                                    } else {
                                        st.thread_id.clone()
                                    };
                                    end_meta = (Some(st.call_id), Some(tid.clone()));
                                    let duration_sec = if st.is_connected {
                                        st.started_at.elapsed().as_secs()
                                    } else {
                                        0
                                    };
                                    let label = match (st.is_caller, st.is_connected, st.is_video) {
                                        (true, _, true) => {
                                            format!("📹 Cuộc gọi video đi ({duration_sec}s)")
                                        }
                                        (true, _, false) => {
                                            format!("📞 Cuộc gọi đi ({duration_sec}s)")
                                        }
                                        (false, true, true) => {
                                            format!("📹 Cuộc gọi video đến ({duration_sec}s)")
                                        }
                                        (false, true, false) => {
                                            format!("📞 Cuộc gọi đến ({duration_sec}s)")
                                        }
                                        (false, false, true) => "📹 Cuộc gọi video nhỡ".to_string(),
                                        (false, false, false) => "📞 Cuộc gọi nhỡ".to_string(),
                                    };
                                    let _ = gui_tx
                                        .with_call_meta(Some(st.call_id), Some(tid))
                                        .send(GuiEvent::MessageSent {
                                            client_message_id: String::new(),
                                            thread_id: st.thread_id.clone(),
                                            text: label,
                                            msg_id: format!("call_{}", crate::login::unix_now()),
                                        });
                                }
                                let ev_tx = gui_tx.with_call_meta(end_meta.0, end_meta.1);
                                let _ = ev_tx.send(GuiEvent::CallStateChanged("free".into()));
                                let _ = ev_tx.send(GuiEvent::StatusUpdate(
                                    "Cuộc gọi đã kết thúc từ phía đối phương".into(),
                                ));
                                egui_ctx.request_repaint();
                            }
                            "request" | "group_request" => {
                                // Skip if already handling this call with a full extendData
                                let mut is_upgrade = false;
                                {
                                    let g = active_call.lock().await;
                                    if let Some(st) = g.as_ref() {
                                        if st.call_id == ev_call_id {
                                            if !st.extend_data.is_empty() || st.is_connected {
                                                continue;
                                            }
                                            is_upgrade = true;
                                        }
                                    }
                                }
                                // Reject historical replays (> 90 seconds old), tolerating PC/phone clock skew
                                if let Some(ev_ts) = data.get("ts").and_then(|v| {
                                    v.as_i64()
                                        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                                }) {
                                    let now_ms = (crate::login::unix_now() * 1000) as i64;
                                    let ev_ms = if ev_ts < 10_000_000_000 {
                                        ev_ts * 1000
                                    } else {
                                        ev_ts
                                    };
                                    if now_ms.saturating_sub(ev_ms) > 90_000 {
                                        continue;
                                    }
                                }
                                let call_id = ev_call_id;
                                let media = event_media_params(&data);
                                let ext_parsed: Value = media
                                    .get("extendData")
                                    .or_else(|| data.get("extendData"))
                                    .and_then(Value::as_str)
                                    .and_then(|s| serde_json::from_str::<Value>(s.trim()).ok())
                                    .unwrap_or(Value::Null);
                                // `callerId` in 407/402 must be the 19-digit `uidN` in our id space;
                                // the 32-bit `uidFrom` is rejected with `114`.
                                let caller_id = data
                                    .get("uidN")
                                    .or_else(|| data.get("uidFrom"))
                                    .and_then(|v| match v {
                                        Value::String(s) if !s.is_empty() => Some(s.clone()),
                                        Value::Number(n) => Some(n.to_string()),
                                        _ => None,
                                    })
                                    .unwrap_or_default();
                                eprintln!(
                                    "[call] incoming request call_id={} caller={} data={}",
                                    ev_call_id, caller_id, data
                                );
                                let caller_name = media
                                    .get("Dname")
                                    .or_else(|| data.get("Dname"))
                                    .or_else(|| data.get("groupName"))
                                    .and_then(Value::as_str)
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or("Người dùng Zalo")
                                    .to_string();
                                let call_type = media
                                    .get("zrtc_config")
                                    .and_then(|z| z.get("callType"))
                                    .or_else(|| data.get("callType"))
                                    .and_then(Value::as_u64)
                                    .unwrap_or(1);
                                let ext_call_type = ext_parsed
                                    .get("callType")
                                    .and_then(Value::as_i64)
                                    .unwrap_or(-1);
                                let is_video = call_type == 3
                                    || call_type == 6
                                    || ext_call_type == 1
                                    || ext_parsed.get("video").is_some()
                                    || media
                                        .get("zrtc_config")
                                        .and_then(|z| z.get("video"))
                                        .and_then(|v| v.get("enable"))
                                        .and_then(Value::as_i64)
                                        == Some(1)
                                    || data
                                        .get("video")
                                        .and_then(|v| v.get("enable"))
                                        .and_then(Value::as_i64)
                                        == Some(1);
                                let is_group = act == "group_request" || call_type >= 5;
                                let group_id_str = data
                                    .get("groupId")
                                    .or_else(|| media.get("groupId"))
                                    .and_then(|v| match v {
                                        Value::String(s) if !s.is_empty() => Some(s.clone()),
                                        Value::Number(n) => Some(n.to_string()),
                                        _ => None,
                                    })
                                    .unwrap_or_default();
                                let group_id_u32 = group_id_str
                                    .trim_start_matches("group_")
                                    .trim_start_matches('g')
                                    .trim_start_matches('G')
                                    .parse::<u64>()
                                    .map(|n| n as u32)
                                    .unwrap_or(0);
                                let group_host_call = data
                                    .get("hostCall")
                                    .or_else(|| media.get("hostCall"))
                                    .or_else(|| data.get("fromId"))
                                    .and_then(|v| match v {
                                        Value::String(s) if !s.is_empty() => Some(s.clone()),
                                        Value::Number(n) => Some(n.to_string()),
                                        _ => None,
                                    })
                                    .unwrap_or_else(|| caller_id.clone());
                                let group_partners_str = data
                                    .get("partners")
                                    .and_then(Value::as_str)
                                    .map(str::to_string)
                                    .or_else(|| {
                                        media
                                            .get("noiseId")
                                            .and_then(|v| serde_json::to_string(v).ok())
                                    })
                                    .unwrap_or_default();
                                let effective_thread_id = if is_group && !group_id_str.is_empty() {
                                    group_id_str.clone()
                                } else {
                                    caller_id.clone()
                                };

                                let from_uid_u32 = data
                                    .get("uidTo")
                                    .or_else(|| data.get("toId"))
                                    .or_else(|| data.get("calleeId"))
                                    .or_else(|| media.get("reveiverId"))
                                    .or_else(|| media.get("receiverId"))
                                    .and_then(|v| {
                                        v.as_u64()
                                            .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                                    })
                                    .map(|v| v as u32)
                                    .unwrap_or_else(|| {
                                        s_snap
                                            .zpw_sek
                                            .as_deref()
                                            .and_then(|sek| sek.split('.').nth(1))
                                            .and_then(|x| x.parse::<u32>().ok())
                                            .unwrap_or(0)
                                    });
                                let partner_uid_u32 = data
                                    .get("uidFrom")
                                    .or_else(|| data.get("fromId"))
                                    .or_else(|| data.get("callerId"))
                                    .and_then(|v| {
                                        v.as_u64()
                                            .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                                    })
                                    .map(|v| v as u32)
                                    .unwrap_or_else(|| uid_str_to_u32(&caller_id));
                                let sess_id_raw = media
                                    .get("sessId")
                                    .or_else(|| media.get("session"))
                                    .or_else(|| data.get("session"))
                                    .or_else(|| data.get("sessId"))
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string();

                                let gui_tx_clone = gui_tx.clone();
                                let ctx_clone = egui_ctx.clone();
                                let relay_source = if media.is_object() {
                                    media.clone()
                                } else {
                                    data.clone()
                                };

                                // Passive ringing: chỉ tạo state + hiện chuông, KHÔNG gửi
                                // 407/12439, KHÔNG probe UDP — tránh chiếm relay khiến
                                // mobile không vào được call. Probe + answer chỉ chạy khi
                                // user bấm Nghe trên chính PC này.
                                let init_rtp = collect_relay_servers(&relay_source)
                                    .into_iter()
                                    .next()
                                    .map(|(r, _)| r)
                                    .unwrap_or_default();
                                let mut became_pending = false;
                                {
                                    let mut g = active_call.lock().await;
                                    if g.is_none() {
                                        became_pending = true;
                                        *g = Some(PureRustCallState {
                                            call_id,
                                            dial_id: None,
                                            audio_gen: next_call_audio_gen(),
                                            thread_id: effective_thread_id.clone(),
                                            partner_id: caller_id.clone(),
                                            partner_name: caller_name.clone(),
                                            is_video,
                                            mic_enabled: true,
                                            cam_enabled: is_video,
                                            is_group,
                                            is_native_group: is_group,
                                            is_caller: false,
                                            is_connected: false,
                                            answer_in_progress: false,
                                            started_at: std::time::Instant::now(),
                                            sess_id: sess_id_raw.clone(),
                                            rtp_ip: init_rtp.clone(),
                                            rtcp_ip: init_rtp,
                                            extend_data: String::new(),
                                            from_uid_u32,
                                            partner_uid_u32,
                                            relay_token: 0,
                                            group_id_u32,
                                            group_host_call: group_host_call.clone(),
                                            group_partners_str: group_partners_str.clone(),
                                            group_pending_uids: Vec::new(),
                                            group_active_uids: if is_group && partner_uid_u32 != 0 {
                                                vec![partner_uid_u32]
                                            } else {
                                                Vec::new()
                                            },
                                            server_tokens: BTreeMap::new(),
                                            udp_rtp_sock: None,
                                            udp_rtcp_sock: None,
                                            keepalive_abort: None,
                                            audio: None,
                                            media: None,
                                            extra_legs: Vec::new(),
                                            invite_payload: relay_source.clone(),
                                            ringing_sent: false,
                                        });
                                    } else if let Some(st) = g.as_mut() {
                                        if st.call_id == call_id {
                                            st.invite_payload = relay_source.clone();
                                        }
                                    }
                                }

                                if !is_upgrade && became_pending {
                                    let _ = gui_tx_clone
                                        .with_call_meta(
                                            Some(call_id),
                                            Some(effective_thread_id.clone()),
                                        )
                                        .send(GuiEvent::IncomingCall {
                                            call_id,
                                            caller_id: effective_thread_id.clone(),
                                            caller_name: caller_name.clone(),
                                            is_video,
                                            is_group,
                                        });
                                    ctx_clone.request_repaint();
                                }

                                if became_pending {
                                    let active_timeout = active_call.clone();
                                    let gui_tx_timeout = gui_tx.clone();
                                    let ctx_timeout = egui_ctx.clone();
                                    let mut shut_timeout = shutdown_tx_worker.subscribe();
                                    tokio::spawn(async move {
                                        if *shut_timeout.borrow() {
                                            return;
                                        }
                                        tokio::select! {
                                            _ = shut_timeout.changed() => {
                                                if *shut_timeout.borrow() {
                                                    return;
                                                }
                                            }
                                            _ = tokio::time::sleep(std::time::Duration::from_secs(60)) => {}
                                        }
                                        let mut g = active_timeout.lock().await;
                                        if let Some(st) = g.as_ref() {
                                            if st.call_id == call_id
                                                && !st.is_connected
                                                && !st.is_caller
                                                && !st.ringing_sent
                                            {
                                                let ev_cid = st.call_id;
                                                let ev_tid = if st.thread_id.is_empty() {
                                                    st.partner_id.clone()
                                                } else {
                                                    st.thread_id.clone()
                                                };
                                                *g = None;
                                                drop(g);
                                                let ev_tx = gui_tx_timeout
                                                    .with_call_meta(Some(ev_cid), Some(ev_tid));
                                                let _ = ev_tx.send(GuiEvent::CallStateChanged(
                                                    "free".into(),
                                                ));
                                                let _ = ev_tx.send(GuiEvent::StatusUpdate(
                                                    "Cuộc gọi đến đã kết thúc (hết chuông)".into(),
                                                ));
                                                ctx_timeout.request_repaint();
                                            }
                                        }
                                    });
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            let drained = {
                let mut pd = pending_dials.lock().await;
                pd.shutdown = true;
                pd.entries.drain().map(|(_, v)| v).collect::<Vec<_>>()
            };
            let mut dial_handles = Vec::new();
            for mut entry in drained {
                let _ = entry.cancel_tx.send(true);
                if let Some(h) = entry.handle.take() {
                    dial_handles.push(h);
                }
            }
            if !dial_handles.is_empty() {
                let _ = tokio::time::timeout(
                    std::time::Duration::from_secs(2),
                    futures_util::future::join_all(dial_handles),
                )
                .await;
            }
            let taken = active_call.lock().await.take();
            if let Some(st) = taken {
                let s_snap = session.lock().await.clone();
                let _ = tokio::time::timeout(
                    std::time::Duration::from_secs(3),
                    send_hangup_signals_for_state(s_snap, st),
                )
                .await;
            }
        });

        Self {
            cmd_tx,
            active_call: active_call_handle,
            shutdown_tx,
            next_dial_id,
            reserved_dials,
        }
    }

    /// Spawn a headless `CallBridge` decoupled from GUI types, forwarding call events on a bounded `event_tx`.
    pub fn spawn_headless(session: Arc<Mutex<Session>>, event_tx: mpsc::Sender<CallEvent>) -> Self {
        let (ctrl_tx, ctrl_rx) =
            std::sync::mpsc::channel::<(GuiEvent, Option<i64>, Option<String>)>();
        let frames_map = Arc::new(std::sync::Mutex::new(HashMap::new()));
        let frame_notify = Arc::new(tokio::sync::Notify::new());
        let bridge = Self::spawn(
            session,
            crate::gui::GuiTx::headless_with_meta_and_frames(
                ctrl_tx,
                Arc::clone(&frames_map),
                Arc::clone(&frame_notify),
            ),
            eframe::egui::Context::default(),
        );
        let shut_bridge = bridge.shutdown_tx.subscribe();
        let event_tx_ctrl = event_tx.clone();
        let _ = std::thread::Builder::new()
            .name("mcp-call-event-bridge".into())
            .spawn(move || loop {
                let (ev, meta_cid, meta_tid) =
                    match ctrl_rx.recv_timeout(std::time::Duration::from_millis(100)) {
                        Ok(item) => item,
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                            if *shut_bridge.borrow() {
                                break;
                            }
                            continue;
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    };
                let mapped = match ev {
                    GuiEvent::IncomingCall {
                        call_id,
                        caller_id,
                        caller_name,
                        is_video,
                        is_group,
                    } => Some(CallEvent::IncomingCall {
                        call_id,
                        caller_id,
                        caller_name,
                        is_video,
                        is_group,
                    }),
                    GuiEvent::CallStateChanged(state) => Some(CallEvent::StateChanged {
                        state,
                        call_id: meta_cid,
                        thread_id: meta_tid,
                    }),
                    GuiEvent::CallRejected { code, reason } => Some(CallEvent::Rejected {
                        code,
                        reason,
                        call_id: meta_cid,
                        thread_id: meta_tid,
                    }),
                    GuiEvent::StatusUpdate(message) => Some(CallEvent::StatusUpdate {
                        message,
                        call_id: meta_cid,
                        thread_id: meta_tid,
                    }),
                    _ => None,
                };
                if let Some(call_ev) = mapped {
                    if event_tx_ctrl.blocking_send(call_ev).is_err() {
                        break;
                    }
                }
            });

        let mut shut_frames = bridge.shutdown_tx.subscribe();
        tokio::spawn(async move {
            loop {
                if *shut_frames.borrow() {
                    break;
                }
                tokio::select! {
                    _ = shut_frames.changed() => {
                        if *shut_frames.borrow() {
                            break;
                        }
                    }
                    _ = frame_notify.notified() => {
                        let batch = if let Ok(mut guard) = frames_map.lock() {
                            std::mem::take(&mut *guard)
                        } else {
                            continue;
                        };
                        for (key, slot) in batch {
                            if let Some(clear_cid) = slot.pending_clear {
                                let ev = CallEvent::VideoFrameCleared {
                                    call_id: clear_cid,
                                    key: key.clone(),
                                };
                                tokio::select! {
                                    _ = shut_frames.changed() => {
                                        if *shut_frames.borrow() {
                                            return;
                                        }
                                    }
                                    res = event_tx.send(ev) => {
                                        if res.is_err() {
                                            return;
                                        }
                                    }
                                }
                            }
                            if let Some((frame_cid, image)) = slot.latest_frame {
                                let mut rgba = Vec::with_capacity(image.pixels.len() * 4);
                                for px in &image.pixels {
                                    rgba.extend_from_slice(&px.to_array());
                                }
                                let ev = CallEvent::VideoFrame {
                                    call_id: frame_cid,
                                    key,
                                    width: image.size[0],
                                    height: image.size[1],
                                    rgba,
                                };
                                match event_tx.try_send(ev) {
                                    Ok(()) | Err(mpsc::error::TrySendError::Full(_)) => {}
                                    Err(mpsc::error::TrySendError::Closed(_)) => return,
                                }
                            }
                        }
                    }
                }
            }
        });

        bridge
    }

    /// Gracefully stop the call engine command loop and headless adapter tasks.
    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
        let _ = self.cmd_tx.send(CallEngineCmd::Shutdown);
    }

    /// Return a point-in-time snapshot of the current active call, if any.
    pub async fn snapshot(&self) -> Option<CallSnapshot> {
        let guard = self.active_call.lock().await;
        guard.as_ref().map(|st| {
            let mut leg_call_ids = Vec::with_capacity(1 + st.extra_legs.len());
            leg_call_ids.push(st.call_id);
            for leg in &st.extra_legs {
                if !leg_call_ids.contains(&leg.call_id) {
                    leg_call_ids.push(leg.call_id);
                }
            }
            CallSnapshot {
                call_id: st.call_id,
                thread_id: st.thread_id.clone(),
                partner_id: st.partner_id.clone(),
                partner_name: st.partner_name.clone(),
                is_video: st.is_video,
                is_group: st.is_group,
                is_caller: st.is_caller,
                is_connected: st.is_connected,
                duration_sec: if st.is_connected {
                    st.started_at.elapsed().as_secs()
                } else {
                    0
                },
                group_active_uids: st.group_active_uids.clone(),
                leg_call_ids,
            }
        })
    }

    /// Pre-allocate a cancellable outbound `dial_id` before queueing `MakeCall`.
    pub fn reserve_dial_id(&self) -> u64 {
        let mut id = self.next_dial_id.fetch_add(1, Ordering::Relaxed);
        if id == 0 {
            id = self.next_dial_id.fetch_add(1, Ordering::Relaxed);
        }
        if let Ok(mut reserved) = self.reserved_dials.lock() {
            reserved.insert(id);
        }
        id
    }

    /// Release an unused reserved `dial_id` before any `MakeCall` command was sent.
    pub fn release_reserved_dial_id(&self, dial_id: u64) {
        if let Ok(mut reserved) = self.reserved_dials.lock() {
            reserved.remove(&dial_id);
        }
    }

    /// Initiate an outgoing voice or video call (1-on-1 or Group) 100% in pure Rust.
    pub fn make_call(
        &self,
        partner_id: &str,
        partner_name: &str,
        _partner_avatar: Option<&str>,
        is_video: bool,
        is_group: bool,
    ) {
        let dial_id = self.reserve_dial_id();
        if self
            .cmd_tx
            .send(CallEngineCmd::MakeCall {
                dial_id,
                partner_id: partner_id.to_string(),
                partner_name: partner_name.to_string(),
                is_video,
                is_group,
                ack: None,
            })
            .is_err()
        {
            self.release_reserved_dial_id(dial_id);
        }
    }

    /// Initiate an outgoing call using a caller-reserved `dial_id` and wait for acknowledgement.
    ///
    /// # Errors
    /// Returns [`MakeCallAckError::Rejected`] if the target/engine rejected the call or channel
    /// closed, or [`MakeCallAckError::TimedOut`] if the acknowledgement timed out (reservation stays active).
    pub async fn make_call_with_reserved_id(
        &self,
        dial_id: u64,
        partner_id: &str,
        partner_name: &str,
        _partner_avatar: Option<&str>,
        is_video: bool,
        is_group: bool,
    ) -> Result<u64, MakeCallAckError> {
        let (tx, rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(CallEngineCmd::MakeCall {
                dial_id,
                partner_id: partner_id.to_string(),
                partner_name: partner_name.to_string(),
                is_video,
                is_group,
                ack: Some(tx),
            })
            .is_err()
        {
            self.release_reserved_dial_id(dial_id);
            return Err(MakeCallAckError::Rejected("Call engine đã tắt".into()));
        }
        match tokio::time::timeout(std::time::Duration::from_secs(10), rx).await {
            Ok(Ok(Ok(id))) => Ok(id),
            Ok(Ok(Err(e))) => Err(MakeCallAckError::Rejected(e)),
            Ok(Err(_)) => Err(MakeCallAckError::Rejected(
                "Call engine đã ngắt trước khi xác nhận cuộc gọi".into(),
            )),
            Err(_) => Err(MakeCallAckError::TimedOut(
                "Quá thời gian chờ xác nhận khởi tạo cuộc gọi".into(),
            )),
        }
    }

    /// Initiate an outgoing call and wait until the call engine accepts and assigns a `dial_id`.
    ///
    /// # Errors
    /// Returns an error if the target is disallowed, the engine shut down, or timed out.
    pub async fn make_call_with_ack(
        &self,
        partner_id: &str,
        partner_name: &str,
        partner_avatar: Option<&str>,
        is_video: bool,
        is_group: bool,
    ) -> Result<u64, String> {
        let dial_id = self.reserve_dial_id();
        self.make_call_with_reserved_id(
            dial_id,
            partner_id,
            partner_name,
            partner_avatar,
            is_video,
            is_group,
        )
        .await
        .map_err(|e| e.message().to_string())
    }

    /// Accept (`true`) or decline (`false`) an incoming VoIP call.
    pub fn answer_call(&self, accept: bool, cam_start_off: bool) {
        let _ = self.cmd_tx.send(CallEngineCmd::AnswerCall {
            expected_call_id: None,
            accept,
            cam_start_off,
            ack: None,
        });
    }

    /// Accept (`true`) or decline (`false`) a specific incoming VoIP call matching `call_id`.
    pub fn answer_call_for(&self, call_id: i64, accept: bool, cam_start_off: bool) {
        let _ = self.cmd_tx.send(CallEngineCmd::AnswerCall {
            expected_call_id: Some(call_id),
            accept,
            cam_start_off,
            ack: None,
        });
    }

    /// Accept (`true`) or decline (`false`) incoming call `call_id`, waiting up to the local ack deadline.
    /// Returns [`AnswerCallOutcome::Pending`] if signaling is still running remotely when the wait expires.
    ///
    /// # Errors
    /// Returns an error if `call_id` changed, remote signaling failed, or the engine stopped.
    pub async fn answer_call_for_ack(
        &self,
        call_id: i64,
        accept: bool,
        cam_start_off: bool,
    ) -> Result<AnswerCallOutcome, String> {
        let (tx, rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(CallEngineCmd::AnswerCall {
                expected_call_id: Some(call_id),
                accept,
                cam_start_off,
                ack: Some(tx),
            })
            .is_err()
        {
            return Err("Call engine đã tắt".into());
        }
        match tokio::time::timeout(std::time::Duration::from_secs(10), rx).await {
            Ok(Ok(Ok(()))) => Ok(AnswerCallOutcome::Completed),
            Ok(Ok(Err(e))) => Err(e),
            Ok(Err(_)) => Err("Call engine đã ngắt trước khi xác nhận trả lời".into()),
            Err(_) => Ok(AnswerCallOutcome::Pending(if accept {
                "Yêu cầu nhận cuộc gọi đang chờ máy chủ Zalo xác nhận; hãy kiểm tra lại zalo_call_status để đối chiếu."
                    .into()
            } else {
                "Yêu cầu từ chối cuộc gọi đang chờ máy chủ Zalo xác nhận; hãy kiểm tra lại zalo_call_status để đối chiếu."
                    .into()
            })),
        }
    }

    /// Update microphone/camera state (`12006` `/api/voicecall/conf`) during an active call.
    pub fn set_media_state(&self, is_on_mic: bool, is_on_cam: bool) {
        let _ = self.cmd_tx.send(CallEngineCmd::SetMediaState {
            expected_call_id: None,
            is_on_mic: Some(is_on_mic),
            is_on_cam: Some(is_on_cam),
            ack: None,
        });
    }

    /// Update requested microphone/camera fields atomically inside the call engine if
    /// `expected_call_id` (if set) matches the active call, returning `Some((eff_mic, eff_cam))`.
    ///
    /// # Errors
    /// Returns an error if the call engine stopped or timed out before responding.
    pub async fn set_media_state_for_ack(
        &self,
        expected_call_id: Option<i64>,
        is_on_mic: Option<bool>,
        is_on_cam: Option<bool>,
    ) -> Result<Option<(bool, bool)>, String> {
        let (tx, rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(CallEngineCmd::SetMediaState {
                expected_call_id,
                is_on_mic,
                is_on_cam,
                ack: Some(tx),
            })
            .is_err()
        {
            return Err("Call engine đã tắt".into());
        }
        match tokio::time::timeout(std::time::Duration::from_secs(10), rx).await {
            Ok(Ok(state_opt)) => Ok(state_opt),
            Ok(Err(_)) => Err("Call engine đã ngắt trước khi cập nhật media".into()),
            Err(_) => Err("Quá thời gian chờ xác nhận cập nhật media".into()),
        }
    }

    /// Invite additional group members (`12435` `/api/voicecall/group/adduser`) into an active group call.
    pub fn invite_group_members(&self, user_ids: Vec<String>) {
        let _ = self
            .cmd_tx
            .send(CallEngineCmd::InviteGroupMembers { user_ids });
    }

    /// Process an incoming VoIP control event (`act_type == "voip"`) in pure Rust.
    pub fn handle_control_event(&self, voip_ctrl: Value) {
        let _ = self.cmd_tx.send(CallEngineCmd::ControlEvent(voip_ctrl));
    }

    /// Hang up or cancel the current active call in pure Rust (`405` cancel or `409` endcall).
    pub fn end_call(&self) {
        let _ = self.cmd_tx.send(CallEngineCmd::EndCall {
            expected_call_id: None,
            expected_dial_id: None,
            ack: None,
        });
    }

    /// Hang up or cancel the current active call only if it matches `call_id`.
    pub fn end_call_for(&self, call_id: i64) {
        let _ = self.cmd_tx.send(CallEngineCmd::EndCall {
            expected_call_id: Some(call_id),
            expected_dial_id: None,
            ack: None,
        });
    }

    /// Hang up or cancel `call_id` and wait for confirmation that that exact call was torn down.
    ///
    /// # Errors
    /// Returns an error if the call engine stopped or timed out before responding.
    pub async fn end_call_for_ack(&self, call_id: i64) -> Result<bool, String> {
        let (tx, rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(CallEngineCmd::EndCall {
                expected_call_id: Some(call_id),
                expected_dial_id: None,
                ack: Some(tx),
            })
            .is_err()
        {
            return Err("Call engine đã tắt".into());
        }
        match tokio::time::timeout(std::time::Duration::from_secs(10), rx).await {
            Ok(Ok(ended)) => Ok(ended),
            Ok(Err(_)) => Err("Call engine đã ngắt trước khi xác nhận kết thúc".into()),
            Err(_) => Err("Quá thời gian chờ xác nhận kết thúc cuộc gọi".into()),
        }
    }

    /// Cancel an in-flight outbound dial identified by `dial_id` (and hang up if already placed).
    ///
    /// # Errors
    /// Returns an error if the call engine stopped or timed out before responding.
    pub async fn cancel_dial_ack(&self, dial_id: u64) -> Result<bool, String> {
        let (tx, rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(CallEngineCmd::EndCall {
                expected_call_id: None,
                expected_dial_id: Some(dial_id),
                ack: Some(tx),
            })
            .is_err()
        {
            return Err("Call engine đã tắt".into());
        }
        match tokio::time::timeout(std::time::Duration::from_secs(10), rx).await {
            Ok(Ok(cancelled)) => Ok(cancelled),
            Ok(Err(_)) => Err("Call engine đã ngắt trước khi xác nhận hủy quay số".into()),
            Err(_) => Err("Quá thời gian chờ xác nhận hủy quay số".into()),
        }
    }

    /// Reset call engine state (pending dials, active call, and local media buffers) on session change
    /// without locking `session` or transmitting network signaling under a replaced account.
    pub async fn reset_for_session_change(&self) {
        let (tx, rx) = oneshot::channel();
        if self
            .cmd_tx
            .send(CallEngineCmd::ResetForSessionChange { ack: tx })
            .is_ok()
        {
            let _ = tokio::time::timeout(std::time::Duration::from_secs(2), rx).await;
            return;
        }
        let mut g = self.active_call.lock().await;
        *g = None;
        if let Ok(mut reserved) = self.reserved_dials.lock() {
            reserved.clear();
        }
        crate::media::reset_call_audio_buffers();
        crate::media::set_virtual_video_source(None);
        crate::media::clear_failed_rx_exports();
    }

    /// Seed an active call state in tests without dialing over the network.
    #[doc(hidden)]
    pub async fn seed_active_call_for_test(&self, params: SeedActiveCallParams<'_>) {
        let audio_gen = next_call_audio_gen();
        crate::media::set_active_media_call_owner(Some(params.call_id), audio_gen);
        let mut g = self.active_call.lock().await;
        *g = Some(PureRustCallState {
            call_id: params.call_id,
            dial_id: None,
            audio_gen,
            thread_id: params.partner_id.to_string(),
            partner_id: params.partner_id.to_string(),
            partner_name: params.partner_id.to_string(),
            is_video: params.is_video,
            mic_enabled: params.mic_enabled,
            cam_enabled: params.cam_enabled,
            is_group: params.is_group,
            is_native_group: params.is_group,
            is_caller: params.is_caller,
            is_connected: false,
            answer_in_progress: false,
            started_at: std::time::Instant::now(),
            sess_id: String::new(),
            rtp_ip: String::new(),
            rtcp_ip: String::new(),
            extend_data: String::new(),
            from_uid_u32: 0,
            partner_uid_u32: 0,
            relay_token: 0,
            group_id_u32: 0,
            group_host_call: String::new(),
            group_partners_str: String::new(),
            group_pending_uids: Vec::new(),
            group_active_uids: Vec::new(),
            server_tokens: BTreeMap::new(),
            udp_rtp_sock: None,
            udp_rtcp_sock: None,
            keepalive_abort: None,
            audio: None,
            media: None,
            extra_legs: Vec::new(),
            invite_payload: Value::Null,
            ringing_sent: false,
        });
    }

    /// Clear any seeded call state and active live media buffers after a test.
    #[doc(hidden)]
    pub async fn clear_active_call_for_test(&self) {
        let mut g = self.active_call.lock().await;
        *g = None;
        crate::media::reset_call_audio_buffers();
    }
}
