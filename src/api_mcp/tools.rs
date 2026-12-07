//! Catalog and execution handlers for all `ctdozlite` MCP tools.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use image::ImageEncoder;
use serde_json::{json, Value};

use crate::account_manager;
use crate::audio;
use crate::call;
use crate::chat::{self, ChatMessage, Thread};
use crate::data_dir;
use crate::history_sync;
use crate::login;
use crate::media;
use crate::media_resources;
use crate::qr;
use crate::scheduler;
use crate::session::SessionStatus;
use crate::store::{self, SearchFilter, StoredMessage, StoredThread, ThreadKeyResolution};

use super::config::{is_group_thread_alias, normalize_thread_key};
use super::runtime::{
    edit_autoreply_rules_at, is_profile_access_denied_err, load_account_threads_on_store,
    load_autoreply_rules_strict_from, replace_autoreply_rules_at, validate_autoreply_rule,
    AutoReplyRule, HistoryAccess, McpRuntime, SessionContext, PROFILE_ACCESS_ERROR,
};

static AUTOREPLY_SEQ: AtomicU64 = AtomicU64::new(1);

/// Result returned by [`execute_tool`], supporting mixed MCP `text` and `image` blocks.
#[derive(Debug, Clone)]
pub struct ToolResult {
    pub is_error: bool,
    pub profile_access_denied: bool,
    pub http_status_override: Option<u16>,
    pub content: Vec<Value>,
    pub json_payload: Value,
}

impl ToolResult {
    pub fn ok_json(payload: Value) -> Self {
        let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string());
        Self {
            is_error: false,
            profile_access_denied: false,
            http_status_override: None,
            content: vec![json!({ "type": "text", "text": text })],
            json_payload: payload,
        }
    }

    pub fn ok_with_image(payload: Value, b64_data: String, mime_type: &str) -> Self {
        let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string());
        Self {
            is_error: false,
            profile_access_denied: false,
            http_status_override: None,
            content: vec![
                json!({ "type": "text", "text": text }),
                json!({
                    "type": "image",
                    "data": b64_data,
                    "mimeType": mime_type,
                }),
            ],
            json_payload: payload,
        }
    }

    pub fn err(msg: impl Into<String>) -> Self {
        let m = msg.into();
        let profile_denied = m == PROFILE_ACCESS_ERROR;
        let payload = json!({ "error": m });
        let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string());
        Self {
            is_error: true,
            profile_access_denied: profile_denied,
            http_status_override: if profile_denied { Some(403) } else { None },
            content: vec![json!({ "type": "text", "text": text })],
            json_payload: payload,
        }
    }

    pub fn profile_access_denied() -> Self {
        Self::err(PROFILE_ACCESS_ERROR)
    }

    pub fn operational_err(msg: impl Into<String>) -> Self {
        let payload = json!({ "ok": false, "error": msg.into() });
        let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string());
        Self {
            is_error: true,
            profile_access_denied: false,
            http_status_override: Some(500),
            content: vec![json!({ "type": "text", "text": text })],
            json_payload: payload,
        }
    }

    pub(crate) fn from_history_err(err: anyhow::Error, context: Option<&str>) -> Self {
        if is_profile_access_denied_err(&err) {
            Self::profile_access_denied()
        } else if let Some(prefix) = context {
            Self::err(format!("{prefix}: {err}"))
        } else {
            Self::err(err.to_string())
        }
    }
}

fn tool_def(name: &str, description: &str, input_schema: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": input_schema,
    })
}

/// Return the full MCP `tools/list` specification array.
pub fn list_tool_definitions() -> Vec<Value> {
    vec![
        tool_def(
            "zalo_status",
            "Kiểm tra trạng thái đăng nhập, thống kê cơ sở dữ liệu cục bộ và cấu hình bảo vệ MCP",
            json!({ "type": "object", "properties": {} }),
        ),
        tool_def(
            "zalo_validate_session",
            "Xác thực phiên Zalo hiện tại trực tiếp với máy chủ (Valid / Expired / Unreachable)",
            json!({ "type": "object", "properties": {} }),
        ),
        tool_def(
            "zalo_login_qr_start",
            "Tạo mã QR đăng nhập Zalo mới và trả về ảnh PNG (MCP image block) để quét trên điện thoại",
            json!({
                "type": "object",
                "properties": {
                    "language": { "type": "string", "description": "Ngôn ngữ QR (mặc định 'vi')" }
                }
            }),
        ),
        tool_def(
            "zalo_login_qr_complete",
            "Chờ quét và xác nhận mã QR đã tạo từ zalo_login_qr_start để hoàn tất đăng nhập và lưu session.json",
            json!({ "type": "object", "properties": {} }),
        ),
        tool_def(
            "zalo_accounts",
            "Liệt kê các tài khoản đã lưu hoặc chuyển đổi tài khoản đang hoạt động",
            json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "switch"], "description": "'list' hoặc 'switch' (mặc định 'list')" },
                    "target_uin": { "type": "string", "description": "UIN tài khoản đích khi action='switch'" }
                }
            }),
        ),
        tool_def(
            "zalo_list_threads",
            "Liệt kê và lọc danh sách hội thoại (cá nhân, nhóm, Cloud của tôi), hỗ trợ tìm không dấu và làm mới từ máy chủ",
            json!({
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["all", "direct", "group"], "description": "Lọc loại hội thoại (mặc định 'all')" },
                    "name_query": { "type": "string", "description": "Lọc theo tên hoặc ID hội thoại (không dấu)" },
                    "limit": { "type": "integer", "description": "Số hội thoại tối đa (mặc định 50, tối đa 500)" },
                    "offset": { "type": "integer", "description": "Vị trí bắt đầu phân trang (mặc định 0)" },
                    "refresh": { "type": "boolean", "description": "true để đồng bộ danh sách bạn bè/nhóm mới nhất từ Zalo" }
                }
            }),
        ),
        tool_def(
            "zalo_list_friends",
            "Liệt kê danh sách bạn bè Zalo (có thể lọc theo tên và làm mới từ máy chủ)",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Từ khóa lọc tên hoặc ID (không dấu)" },
                    "limit": { "type": "integer", "description": "Số lượng tối đa (mặc định 100)" },
                    "refresh": { "type": "boolean", "description": "true để tải mới từ máy chủ (mặc định true)" }
                }
            }),
        ),
        tool_def(
            "zalo_list_groups",
            "Liệt kê các nhóm chat Zalo đang tham gia",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Từ khóa lọc tên nhóm (không dấu)" },
                    "limit": { "type": "integer", "description": "Số nhóm tối đa (mặc định 100)" },
                    "refresh": { "type": "boolean", "description": "true để tải mới từ máy chủ (mặc định true)" }
                }
            }),
        ),
        tool_def(
            "zalo_get_group_info",
            "Lấy thông tin chi tiết của một nhóm chat (tên, trưởng nhóm, phó nhóm, số thành viên, danh sách UID)",
            json!({
                "type": "object",
                "properties": {
                    "group_id": { "type": "string", "description": "ID nhóm Zalo" }
                },
                "required": ["group_id"]
            }),
        ),
        tool_def(
            "zalo_find_user_by_phone",
            "Tìm tài khoản Zalo theo số điện thoại",
            json!({
                "type": "object",
                "properties": {
                    "phone": { "type": "string", "description": "Số điện thoại (ví dụ 0912345678 hoặc 84912345678)" }
                },
                "required": ["phone"]
            }),
        ),
        tool_def(
            "zalo_get_user_status",
            "Kiểm tra trạng thái kết bạn và hoạt động trực tuyến gần đây của một người dùng",
            json!({
                "type": "object",
                "properties": {
                    "user_id": { "type": "string", "description": "ID người dùng Zalo" }
                },
                "required": ["user_id"]
            }),
        ),
        tool_def(
            "zalo_manage_friend",
            "Gửi, chấp nhận, từ chối hoặc hủy lời mời kết bạn",
            json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["send_request", "accept", "reject", "undo"], "description": "Hành động kết bạn" },
                    "user_id": { "type": "string", "description": "ID người dùng mục tiêu" },
                    "message": { "type": "string", "description": "Lời chào khi gửi lời mời kết bạn" }
                },
                "required": ["action", "user_id"]
            }),
        ),
        tool_def(
            "zalo_get_messages",
            "Đọc lịch sử tin nhắn của một hội thoại (hỗ trợ phân trang theo thời gian và đồng bộ thêm từ máy chủ), kèm thông tin file đính kèm",
            json!({
                "type": "object",
                "properties": {
                    "thread_id": { "type": "string", "description": "ID hội thoại hoặc nhóm" },
                    "limit": { "type": "integer", "description": "Số tin nhắn tối đa (mặc định 50, tối đa 500)" },
                    "before_ts": { "type": "integer", "description": "Chỉ lấy tin nhắn cũ hơn mốc ts này" },
                    "after_ts": { "type": "integer", "description": "Chỉ lấy tin nhắn mới hơn mốc ts này" },
                    "sync_remote": { "type": "boolean", "description": "true để kéo thêm tin gần nhất từ máy chủ trước khi đọc (nhóm/Cloud)" },
                    "is_group": { "type": "boolean", "description": "true nếu là nhóm (tùy chọn khi sync_remote=true)" }
                },
                "required": ["thread_id"]
            }),
        ),
        tool_def(
            "zalo_sync_messages",
            "Đồng bộ tin nhắn mới nhất từ máy chủ Zalo (hoặc lịch sử sâu hơn cho một hội thoại cụ thể) vào cơ sở dữ liệu cục bộ",
            json!({
                "type": "object",
                "properties": {
                    "thread_id": { "type": "string", "description": "Tùy chọn: chỉ đồng bộ sâu cho một hội thoại" },
                    "is_group": { "type": "boolean", "description": "true nếu thread_id là nhóm" }
                }
            }),
        ),
        tool_def(
            "zalo_get_events",
            "Đọc các sự kiện thời gian thực (tin nhắn đến/đi, tệp, lịch hẹn, thay đổi trạng thái) kể từ con trỏ cursor",
            json!({
                "type": "object",
                "properties": {
                    "since_cursor": { "type": "integer", "description": "Chỉ lấy sự kiện có cursor > since_cursor (mặc định 0)" },
                    "kinds": { "type": "array", "items": { "type": "string" }, "description": "Lọc theo loại sự kiện (ví dụ ['message_received', 'message_sent'])" },
                    "thread_id": { "type": "string", "description": "Lọc theo hội thoại" },
                    "is_group": { "type": "boolean", "description": "Lọc theo loại hội thoại (true = nhóm, false = cá nhân)" },
                    "limit": { "type": "integer", "description": "Số sự kiện tối đa (mặc định 50)" }
                }
            }),
        ),
        tool_def(
            "zalo_wait_for_events",
            "Long-poll chờ tới khi có sự kiện mới (tin nhắn đến, tệp, lịch hẹn, ...) hoặc hết timeout_ms",
            json!({
                "type": "object",
                "properties": {
                    "since_cursor": { "type": "integer", "description": "Con trỏ sự kiện đã xử lý trước đó" },
                    "kinds": { "type": "array", "items": { "type": "string" }, "description": "Lọc theo loại sự kiện" },
                    "thread_id": { "type": "string", "description": "Lọc theo hội thoại" },
                    "is_group": { "type": "boolean", "description": "Lọc theo loại hội thoại (true = nhóm, false = cá nhân)" },
                    "limit": { "type": "integer", "description": "Số sự kiện tối đa (mặc định 20)" },
                    "timeout_ms": { "type": "integer", "description": "Thời gian chờ tối đa tính bằng ms (mặc định 15000, tối đa 30000)" }
                }
            }),
        ),
        tool_def(
            "zalo_manage_thread",
            "Ghim, tắt thông báo, ẩn, đánh dấu chưa đọc/đã xem, gửi trạng thái đang nhập hoặc xóa lịch sử hội thoại",
            json!({
                "type": "object",
                "properties": {
                    "thread_id": { "type": "string", "description": "ID hội thoại hoặc nhóm" },
                    "is_group": { "type": "boolean", "description": "true nếu là nhóm" },
                    "action": {
                        "type": "string",
                        "enum": ["pin", "unpin", "mute", "unmute", "hide", "unhide", "unread", "read", "seen", "typing", "delete"],
                        "description": "Thao tác trên hội thoại"
                    },
                    "duration_sec": { "type": "integer", "description": "Thời lượng tắt thông báo tính bằng giây khi action='mute' (-1 nếu vô thời hạn)" },
                    "last_msg_id": { "type": "string", "description": "ID tin nhắn cuối khi action='seen' hoặc 'delete'" }
                },
                "required": ["thread_id", "action"]
            }),
        ),
        tool_def(
            "zalo_send_message",
            "Gửi tin nhắn văn bản, trả lời trích dẫn (quote) hoặc tin nhắn kèm liên kết tới người dùng hoặc nhóm Zalo",
            json!({
                "type": "object",
                "properties": {
                    "to_id": { "type": "string", "description": "ID người nhận hoặc nhóm" },
                    "text": { "type": "string", "description": "Nội dung tin nhắn" },
                    "is_group": { "type": "boolean", "description": "true nếu gửi vào nhóm" },
                    "reply_to_msg_id": { "type": "string", "description": "ID tin nhắn muốn trích dẫn trả lời (tùy chọn)" },
                    "link_url": { "type": "string", "description": "URL muốn đính kèm xem trước liên kết (tùy chọn)" }
                },
                "required": ["to_id", "text"]
            }),
        ),
        tool_def(
            "zalo_forward_message",
            "Chuyển tiếp một tin nhắn hoặc nhãn dán đã lưu sang hội thoại khác",
            json!({
                "type": "object",
                "properties": {
                    "msg_id": { "type": "string", "description": "ID tin nhắn gốc trong lịch sử" },
                    "target_id": { "type": "string", "description": "ID hội thoại đích" },
                    "target_is_group": { "type": "boolean", "description": "true nếu đích là nhóm" }
                },
                "required": ["msg_id", "target_id"]
            }),
        ),
        tool_def(
            "zalo_react_message",
            "Thả cảm xúc (👍, ❤️, 😆, 😮, 😢, 😠) vào một tin nhắn",
            json!({
                "type": "object",
                "properties": {
                    "thread_id": { "type": "string", "description": "ID hội thoại" },
                    "msg_id": { "type": "string", "description": "ID tin nhắn" },
                    "reaction": { "type": "string", "description": "Biểu tượng cảm xúc (👍, ❤️, 😆, 😮, 😢, 😠) hoặc mã Zalo" },
                    "is_group": { "type": "boolean", "description": "true nếu là nhóm" }
                },
                "required": ["thread_id", "msg_id", "reaction"]
            }),
        ),
        tool_def(
            "zalo_recall_message",
            "Thu hồi một tin nhắn đã gửi cho tất cả mọi người",
            json!({
                "type": "object",
                "properties": {
                    "thread_id": { "type": "string", "description": "ID hội thoại" },
                    "msg_id": { "type": "string", "description": "ID tin nhắn cần thu hồi" },
                    "is_group": { "type": "boolean", "description": "true nếu là nhóm" }
                },
                "required": ["thread_id", "msg_id"]
            }),
        ),
        tool_def(
            "zalo_delete_message",
            "Xóa tin nhắn ở phía tôi (trên máy chủ Zalo và/hoặc cơ sở dữ liệu cục bộ)",
            json!({
                "type": "object",
                "properties": {
                    "thread_id": { "type": "string", "description": "ID hội thoại" },
                    "msg_id": { "type": "string", "description": "ID tin nhắn cần xóa" },
                    "is_group": { "type": "boolean", "description": "true nếu là nhóm" },
                    "local_only": { "type": "boolean", "description": "true nếu chỉ xóa trong SQLite cục bộ" }
                },
                "required": ["thread_id", "msg_id"]
            }),
        ),
        tool_def(
            "zalo_search_stickers",
            "Tìm kiếm nhãn dán (sticker) Zalo theo từ khóa tiếng Việt, tiếng Anh hoặc emoji",
            json!({
                "type": "object",
                "properties": {
                    "keyword": { "type": "string", "description": "Từ khóa tìm kiếm sticker" },
                    "limit": { "type": "integer", "description": "Số kết quả tối đa (mặc định 12)" }
                },
                "required": ["keyword"]
            }),
        ),
        tool_def(
            "zalo_send_sticker",
            "Gửi một nhãn dán (sticker) tới người dùng hoặc nhóm Zalo",
            json!({
                "type": "object",
                "properties": {
                    "to_id": { "type": "string", "description": "ID người nhận hoặc nhóm" },
                    "sticker_id": { "type": "integer", "description": "ID sticker" },
                    "cate_id": { "type": "integer", "description": "ID bộ sticker (cateId)" },
                    "sticker_type": { "type": "integer", "description": "Loại sticker (mặc định 7)" },
                    "is_group": { "type": "boolean", "description": "true nếu gửi vào nhóm" }
                },
                "required": ["to_id", "sticker_id", "cate_id"]
            }),
        ),
        tool_def(
            "zalo_send_file",
            "Gửi hình ảnh, video hoặc tập tin đính kèm tới người dùng/nhóm Zalo từ đường dẫn tệp cục bộ hoặc dữ liệu base64",
            json!({
                "type": "object",
                "properties": {
                    "to_id": { "type": "string", "description": "ID người nhận hoặc nhóm" },
                    "is_group": { "type": "boolean", "description": "true nếu gửi vào nhóm" },
                    "file_path": { "type": "string", "description": "Đường dẫn tệp trên máy cục bộ" },
                    "content_base64": { "type": "string", "description": "Nội dung tệp dạng base64 (dùng khi không truyền file_path)" },
                    "file_name": { "type": "string", "description": "Tên tệp khi dùng content_base64 (ví dụ bao_cao.pdf)" },
                    "caption": { "type": "string", "description": "Chú thích gửi kèm (tùy chọn)" }
                },
                "required": ["to_id"]
            }),
        ),
        tool_def(
            "zalo_list_attachments",
            "Liệt kê hình ảnh, tập tin, video, tin nhắn thoại và liên kết đã nhận/gửi trong lịch sử lưu trữ",
            json!({
                "type": "object",
                "properties": {
                    "thread_id": { "type": "string", "description": "Lọc theo hội thoại (tùy chọn)" },
                    "is_group": { "type": "boolean", "description": "Lọc theo loại hội thoại (true = nhóm, false = cá nhân)" },
                    "kind": { "type": "string", "enum": ["all", "image", "file", "video", "voice", "link"], "description": "Loại đính kèm" },
                    "limit": { "type": "integer", "description": "Số kết quả tối đa (mặc định 50)" },
                    "offset": { "type": "integer", "description": "Vị trí bắt đầu phân trang (mặc định 0)" }
                }
            }),
        ),
        tool_def(
            "zalo_download_file",
            "Tải tập tin hoặc hình ảnh đính kèm về thư mục an toàn (giữ nguyên tên tệp gốc) và tùy chọn trả về khối ảnh MCP cho AI vision",
            json!({
                "type": "object",
                "properties": {
                    "msg_id": { "type": "string", "description": "ID tin nhắn chứa tập tin/ảnh trong lịch sử" },
                    "url": { "type": "string", "description": "URL trực tiếp (khi không dùng msg_id)" },
                    "file_name": { "type": "string", "description": "Tên tệp gợi ý khi lưu" },
                    "return_image": { "type": "boolean", "description": "true để đính kèm khối MCP image nếu tệp là ảnh (<= 4 MiB)" },
                    "include_base64": { "type": "boolean", "description": "true để kèm chuỗi base64 trong JSON (<= 4 MiB)" }
                }
            }),
        ),
        tool_def(
            "zalo_search_messages",
            "Tìm kiếm tin nhắn nâng cao hỗ trợ tiếng Việt không dấu, lọc theo hội thoại, người gửi, loại tin/file, thời gian và lấy ngữ cảnh trước/sau",
            json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Từ khóa tìm kiếm (hỗ trợ không dấu, tên người gửi, tên file đính kèm)" },
                    "thread_id": { "type": "string", "description": "Chỉ tìm trong một hội thoại" },
                    "sender": { "type": "string", "description": "Lọc theo tên hoặc ID người gửi" },
                    "msg_type": { "type": "string", "enum": ["text", "image", "file", "video", "voice", "sticker", "link"], "description": "Lọc theo loại tin nhắn" },
                    "is_outgoing": { "type": "boolean", "description": "true chỉ lấy tin mình gửi, false chỉ lấy tin nhận" },
                    "from_ts": { "type": "integer", "description": "Mốc thời gian bắt đầu (cùng đơn vị ts trong DB)" },
                    "to_ts": { "type": "integer", "description": "Mốc thời gian kết thúc" },
                    "diacritic_insensitive": { "type": "boolean", "description": "Tìm kiếm không phân biệt dấu tiếng Việt (mặc định true)" },
                    "context_before": { "type": "integer", "description": "Số tin nhắn ngữ cảnh trước mỗi kết quả (0..10)" },
                    "context_after": { "type": "integer", "description": "Số tin nhắn ngữ cảnh sau mỗi kết quả (0..10)" },
                    "limit": { "type": "integer", "description": "Số kết quả tối đa (mặc định 50, tối đa 200)" },
                    "offset": { "type": "integer", "description": "Vị trí bắt đầu phân trang (mặc định 0)" }
                }
            }),
        ),
        tool_def(
            "zalo_call_start",
            "Bắt đầu cuộc gọi thoại hoặc video (1-1 hoặc nhóm) qua bộ máy VoIP Pure-Rust của ctdozlite",
            json!({
                "type": "object",
                "properties": {
                    "partner_id": { "type": "string", "description": "ID người nhận hoặc ID nhóm" },
                    "partner_name": { "type": "string", "description": "Tên hiển thị của đối phương hoặc nhóm" },
                    "is_video": { "type": "boolean", "description": "true nếu là cuộc gọi video (mặc định false)" },
                    "is_group": { "type": "boolean", "description": "true nếu gọi nhóm (mặc định false)" },
                    "virtual_audio_only": { "type": "boolean", "description": "true để chạy chế độ âm thanh ảo headless không dùng mic/loa vật lý" }
                },
                "required": ["partner_id"]
            }),
        ),
        tool_def(
            "zalo_call_answer",
            "Chấp nhận hoặc từ chối cuộc gọi VoIP/Video đang đến",
            json!({
                "type": "object",
                "properties": {
                    "accept": { "type": "boolean", "description": "true để nghe máy, false để từ chối" },
                    "cam_start_off": { "type": "boolean", "description": "true để tắt camera khi bắt đầu nhận cuộc gọi video" },
                    "virtual_audio_only": { "type": "boolean", "description": "true để chạy chế độ âm thanh ảo headless" }
                },
                "required": ["accept"]
            }),
        ),
        tool_def(
            "zalo_call_end",
            "Kết thúc hoặc hủy cuộc gọi đang diễn ra",
            json!({ "type": "object", "properties": {} }),
        ),
        tool_def(
            "zalo_call_status",
            "Xem trạng thái cuộc gọi hiện tại, mức âm thanh, hàng đợi phát WAV, ghi âm STT và các khung hình video sẵn có",
            json!({ "type": "object", "properties": {} }),
        ),
        tool_def(
            "zalo_call_set_media",
            "Điều khiển mic, camera, gain, thiết bị âm thanh/hình ảnh hoặc nguồn video ảo (ảnh/video) trong cuộc gọi",
            json!({
                "type": "object",
                "properties": {
                    "is_on_mic": { "type": "boolean", "description": "Bật/tắt micro" },
                    "is_on_cam": { "type": "boolean", "description": "Bật/tắt camera" },
                    "mic_gain_percent": { "type": "integer", "description": "Độ nhạy micro (0..200%)" },
                    "mic_device": { "type": "string", "description": "Tên thiết bị micro" },
                    "camera_device": { "type": "string", "description": "Tên thiết bị camera" },
                    "virtual_audio_only": { "type": "boolean", "description": "Bật/tắt chế độ âm thanh ảo headless" },
                    "virtual_video_path": { "type": "string", "description": "Đường dẫn ảnh hoặc video làm camera ảo (truyền chuỗi rỗng để xóa)" }
                }
            }),
        ),
        tool_def(
            "zalo_call_list_devices",
            "Liệt kê danh sách thiết bị micro, loa, camera trên máy và kiểm tra trạng thái ffmpeg",
            json!({
                "type": "object",
                "properties": {
                    "refresh": { "type": "boolean", "description": "true để quét lại phần cứng" }
                }
            }),
        ),
        tool_def(
            "zalo_call_send_audio",
            "Phát âm thanh (tệp WAV hoặc audio base64 từ TTS) vào luồng thoại đi của cuộc gọi hoặc xóa hàng đợi phát",
            json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["play", "clear"], "description": "'play' để xếp hàng phát hoặc 'clear' để xóa hàng đợi" },
                    "file_path": { "type": "string", "description": "Đường dẫn tệp âm thanh (WAV dùng Pure-Rust; định dạng khác qua ffmpeg)" },
                    "audio_base64": { "type": "string", "description": "Nội dung âm thanh dạng base64 (WAV hoặc codec hỗ trợ bởi ffmpeg)" }
                },
                "required": ["action"]
            }),
        ),
        tool_def(
            "zalo_call_record_audio",
            "Ghi âm giọng nói từ đầu bên kia cuộc gọi ra tệp WAV 16 kHz mono để AI Agent nhận diện giọng nói (STT)",
            json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["start", "snapshot", "stop", "status", "retry"], "description": "Điều khiển phiên ghi âm cuộc gọi (dùng 'retry' để lưu lại bản ghi lỗi sau khi kết thúc cuộc gọi)" },
                    "call_id": { "type": "integer", "description": "Tùy chọn: call_id của bản ghi lỗi cần lưu lại khi action='retry'" },
                    "file_name": { "type": "string", "description": "Tên tệp WAV đầu ra khi snapshot/stop/retry" },
                    "clear": { "type": "boolean", "description": "Khi action='snapshot', true để xóa bộ đệm sau khi xuất WAV" },
                    "include_base64": { "type": "boolean", "description": "true để trả về dữ liệu WAV dạng base64 (<= 4 MiB)" }
                },
                "required": ["action"]
            }),
        ),
        tool_def(
            "zalo_call_capture_frame",
            "Chụp khung hình video hiện tại từ cuộc gọi (remote hoặc local) và trả về ảnh PNG (MCP image block)",
            json!({
                "type": "object",
                "properties": {
                    "source": { "type": "string", "enum": ["remote", "remote_1", "local"], "description": "Nguồn khung hình (mặc định 'remote')" },
                    "save_to_disk": { "type": "boolean", "description": "true để lưu ảnh PNG vào thư mục tải xuống" },
                    "file_name": { "type": "string", "description": "Tên tệp PNG khi save_to_disk=true" }
                }
            }),
        ),
        tool_def(
            "zalo_schedule_message",
            "Hẹn giờ gửi tin nhắn vào một thời điểm trong tương lai",
            json!({
                "type": "object",
                "properties": {
                    "to_id": { "type": "string", "description": "ID người nhận hoặc nhóm" },
                    "thread_name": { "type": "string", "description": "Tên hiển thị của hội thoại" },
                    "text": { "type": "string", "description": "Nội dung tin nhắn" },
                    "when": { "type": "string", "description": "Thời điểm phát tin: +15m, +2h, HH:MM, YYYY-MM-DD HH:MM, hoặc Unix timestamp" },
                    "is_group": { "type": "boolean", "description": "true nếu gửi vào nhóm" }
                },
                "required": ["to_id", "text", "when"]
            }),
        ),
        tool_def(
            "zalo_manage_scheduled",
            "Xem danh sách hoặc hủy tin nhắn đang chờ gửi theo lịch hẹn",
            json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "cancel"], "description": "'list' hoặc 'cancel'" },
                    "thread_id": { "type": "string", "description": "Lọc theo hội thoại khi action='list'" },
                    "is_group": { "type": "boolean", "description": "Lọc theo loại hội thoại khi action='list'" },
                    "id": { "type": "integer", "description": "ID lịch hẹn cần hủy khi action='cancel'" }
                },
                "required": ["action"]
            }),
        ),
        tool_def(
            "zalo_privacy",
            "Xem hoặc bật/tắt quyền LLM đọc ảnh/file của 1 thread (mặc định TẮT)",
            json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["status", "on", "off"], "description": "'status', 'on', hoặc 'off'" },
                    "thread_id": { "type": "string", "description": "ID hội thoại" },
                    "is_group": { "type": "boolean", "description": "true nếu là nhóm, false nếu là chat cá nhân" }
                },
                "required": ["action", "thread_id"]
            }),
        ),
        tool_def(
            "zalo_configure_autoreply",
            "Xem, thêm, xóa hoặc đặt lại các quy tắc tự động trả lời tin nhắn theo từ khóa",
            json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "add", "remove", "clear"], "description": "'list', 'add', 'remove', hoặc 'clear'" },
                    "id": { "type": "string", "description": "ID quy tắc cần xóa khi action='remove'" },
                    "keyword": { "type": "string", "description": "Từ khóa kích hoạt (khi action='add')" },
                    "reply_text": { "type": "string", "description": "Nội dung tự động trả lời (khi action='add')" },
                    "match_mode": { "type": "string", "enum": ["contains", "exact", "prefix"], "description": "Kiểu khớp từ khóa" },
                    "scope": { "type": "string", "enum": ["all", "direct", "group"], "description": "Phạm vi áp dụng" },
                    "enabled": { "type": "boolean", "description": "Bật hoặc tắt quy tắc (mặc định true)" }
                },
                "required": ["action"]
            }),
        ),
    ]
}

fn str_arg<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn bool_arg(args: &Value, key: &str, default: bool) -> bool {
    args.get(key).and_then(Value::as_bool).unwrap_or(default)
}

fn u64_arg(args: &Value, key: &str, default: u64) -> u64 {
    args.get(key).and_then(Value::as_u64).unwrap_or(default)
}

fn i64_arg(args: &Value, key: &str) -> Option<i64> {
    args.get(key).and_then(|v| {
        v.as_i64()
            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
    })
}

fn extract_resp_msg_id(resp: &Value) -> String {
    resp.get("data")
        .and_then(|d| d.get("msgId"))
        .and_then(|v| match v {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
        .unwrap_or_default()
}

fn encode_qr_png_b64(payload: &str) -> anyhow::Result<(String, u32)> {
    let code = qrcode::QrCode::new(payload.as_bytes())?;
    let mods = code.width();
    let quiet = 4usize;
    let scale = 6usize;
    let side = (mods + quiet * 2) * scale;
    let mut luma = vec![255u8; side * side];
    for y in 0..mods {
        for x in 0..mods {
            if code[(x, y)] == qrcode::Color::Dark {
                let py0 = (y + quiet) * scale;
                let px0 = (x + quiet) * scale;
                for dy in 0..scale {
                    let row = (py0 + dy) * side;
                    for dx in 0..scale {
                        luma[row + px0 + dx] = 0;
                    }
                }
            }
        }
    }
    let mut png_bytes = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut png_bytes);
    encoder.write_image(
        &luma,
        side as u32,
        side as u32,
        image::ExtendedColorType::L8,
    )?;
    Ok((B64.encode(png_bytes), side as u32))
}

fn is_valid_http_url(url: &str) -> bool {
    let trimmed = url.trim().to_ascii_lowercase();
    trimmed.starts_with("https://") || trimmed.starts_with("http://")
}

fn infer_mime_type(filename: &str, bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    let ext = std::path::Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        _ => None,
    }
}

fn resolve_is_group_arg(args: &Value, key: &str, raw_tid: Option<&str>) -> bool {
    args.get(key)
        .and_then(Value::as_bool)
        .unwrap_or_else(|| raw_tid.is_some_and(is_group_thread_alias))
}

async fn check_bound_thread_typed_for_ctx(
    runtime: &Arc<McpRuntime>,
    ctx: &SessionContext,
    tool: &str,
    got: Option<&str>,
    is_group: bool,
) -> Result<(), String> {
    if runtime.config.bound_thread.is_none() {
        return Ok(());
    }
    runtime.config.check_thread_bound(tool, got)?;
    let hint = runtime.resolve_bound_thread_is_group_for_ctx(ctx).await?;
    runtime
        .config
        .check_thread_bound_typed_with_hint(tool, got, is_group, hint)
}

async fn check_bound_thread_typed(
    runtime: &Arc<McpRuntime>,
    tool: &str,
    got: Option<&str>,
    is_group: bool,
) -> Result<(), String> {
    if runtime.config.bound_thread.is_none() {
        return Ok(());
    }
    runtime.config.check_thread_bound(tool, got)?;
    let hint = runtime.resolve_bound_thread_is_group().await?;
    runtime
        .config
        .check_thread_bound_typed_with_hint(tool, got, is_group, hint)
}

async fn authorize_active_call_with_meta(
    runtime: &Arc<McpRuntime>,
    tool: &str,
) -> Result<Option<(i64, Option<String>, bool)>, String> {
    if let Some(snap) = runtime.call_bridge.snapshot().await {
        let tid = if snap.thread_id.is_empty() {
            snap.partner_id.clone()
        } else {
            snap.thread_id.clone()
        };
        check_bound_thread_typed(runtime, tool, Some(&tid), snap.is_group).await?;
        runtime.config.check_thread_allowed(&tid)?;
        return Ok(Some((snap.call_id, Some(tid), snap.is_group)));
    }
    let cs_snap = runtime
        .call_state
        .read()
        .map(|cs| (cs.call_id, cs.partner_id.clone(), cs.is_group))
        .unwrap_or((None, None, false));
    if let Some(ref pid) = cs_snap.1 {
        check_bound_thread_typed(runtime, tool, Some(pid), cs_snap.2).await?;
        runtime.config.check_thread_allowed(pid)?;
    }
    Ok(cs_snap.0.map(|cid| (cid, cs_snap.1, cs_snap.2)))
}

async fn authorize_active_call(
    runtime: &Arc<McpRuntime>,
    tool: &str,
) -> Result<Option<i64>, String> {
    Ok(authorize_active_call_with_meta(runtime, tool)
        .await?
        .map(|(cid, _, _)| cid))
}

fn is_recording_meta_authorized_sync(
    cfg: &super::config::McpConfig,
    tool: &str,
    bound_hint: Option<bool>,
    thread_id: Option<&str>,
    is_group: bool,
) -> bool {
    let restricted = cfg.bound_thread.is_some() || cfg.allowed_threads.is_some();
    let Some(tid) = thread_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return !restricted;
    };
    cfg.check_thread_bound_typed_with_hint(tool, Some(tid), is_group, bound_hint)
        .is_ok()
        && cfg.check_thread_allowed(tid).is_ok()
}

async fn is_recording_meta_authorized(
    runtime: &Arc<McpRuntime>,
    tool: &str,
    thread_id: Option<&str>,
    is_group: bool,
) -> bool {
    let Ok(bound_hint) = runtime.resolve_bound_thread_is_group().await else {
        return false;
    };
    is_recording_meta_authorized_sync(&runtime.config, tool, bound_hint, thread_id, is_group)
}

struct OutgoingMessagePersist<'a> {
    thread_id: &'a str,
    is_group: bool,
    msg_id: String,
    text: String,
    msg_type: &'a str,
    raw_json: String,
}

async fn persist_outgoing_message(
    runtime: &Arc<McpRuntime>,
    ctx: &SessionContext,
    msg: OutgoingMessagePersist<'_>,
) {
    if ctx.db_path.is_none() {
        return;
    }
    let tid = msg.thread_id.to_string();
    let mtype = msg.msg_type.to_string();
    let is_group = msg.is_group;
    let now_ms = crate::login::unix_now() * 1000;
    let final_id = if msg.msg_id.is_empty() {
        format!("out_{now_ms}")
    } else {
        msg.msg_id
    };
    let text = msg.text;
    let raw_json = msg.raw_json;
    let _ = runtime
        .with_history_for_ctx(ctx, HistoryAccess::WriteMessages, move |store, _| {
            let _ = store.upsert_thread(&StoredThread {
                thread_id: tid.clone(),
                name: tid.clone(),
                is_group,
                last_ts: now_ms,
                ..Default::default()
            });
            let _ = store.upsert_message(&StoredMessage {
                msg_id: final_id,
                thread_id: tid,
                sender_id: "0".into(),
                sender_name: "Tôi".into(),
                text,
                msg_type: mtype,
                ts: now_ms,
                is_outgoing: true,
                raw_json,
            });
            Ok(())
        })
        .await;
}

/// Execute an MCP tool call against the shared [`McpRuntime`].
pub async fn execute_tool(runtime: &Arc<McpRuntime>, name: &str, args: &Value) -> ToolResult {
    if let Err(e) = runtime.check_app_unlocked() {
        return ToolResult::err(e);
    }
    match name {
        "zalo_status"
        | "zalo_validate_session"
        | "zalo_login_qr_start"
        | "zalo_login_qr_complete"
        | "zalo_accounts" => Box::pin(exec_session_tool(runtime, name, args)).await,
        "zalo_list_threads"
        | "zalo_list_friends"
        | "zalo_list_groups"
        | "zalo_get_group_info"
        | "zalo_find_user_by_phone"
        | "zalo_get_user_status"
        | "zalo_manage_friend" => Box::pin(exec_thread_contact_tool(runtime, name, args)).await,
        "zalo_get_messages"
        | "zalo_sync_messages"
        | "zalo_get_events"
        | "zalo_wait_for_events"
        | "zalo_manage_thread" => Box::pin(exec_read_events_tool(runtime, name, args)).await,
        "zalo_send_message"
        | "zalo_forward_message"
        | "zalo_react_message"
        | "zalo_recall_message"
        | "zalo_delete_message"
        | "zalo_search_stickers"
        | "zalo_send_sticker" => Box::pin(exec_message_send_tool(runtime, name, args)).await,
        "zalo_send_file" | "zalo_list_attachments" | "zalo_download_file" => {
            Box::pin(exec_file_media_tool(runtime, name, args)).await
        }
        "zalo_search_messages" => Box::pin(exec_search_tool(runtime, name, args)).await,
        "zalo_call_start"
        | "zalo_call_answer"
        | "zalo_call_end"
        | "zalo_call_status"
        | "zalo_call_set_media"
        | "zalo_call_list_devices"
        | "zalo_call_send_audio"
        | "zalo_call_record_audio"
        | "zalo_call_capture_frame" => Box::pin(exec_call_tool(runtime, name, args)).await,
        "zalo_schedule_message"
        | "zalo_manage_scheduled"
        | "zalo_privacy"
        | "zalo_configure_autoreply" => Box::pin(exec_automation_tool(runtime, name, args)).await,
        _ => ToolResult::err(format!("Unknown tool: {name}")),
    }
}

async fn exec_session_tool(runtime: &Arc<McpRuntime>, name: &str, args: &Value) -> ToolResult {
    match name {
        "zalo_status" => {
            let ctx = runtime.snapshot_session_context().await;
            let bound_hint = if runtime.config.bound_thread.is_some() {
                match runtime.resolve_bound_thread_is_group_for_ctx(&ctx).await {
                    Ok(h) => h,
                    Err(e) => return ToolResult::err(e),
                }
            } else {
                None
            };
            let logged_in = ctx.session.login.is_some() && ctx.session.zpw_sek.is_some();
            let display_name = ctx
                .session
                .login
                .as_ref()
                .map(|l| l.display_name.clone())
                .unwrap_or_default();
            let has_session_key =
                ctx.session.session_key.is_some() || ctx.session.secret_key.is_some();
            let proxy_configured = ctx.session.proxy_url.is_some();

            let cfg_allow = Arc::clone(&runtime.config);
            let counts = runtime
                .with_history_for_ctx(&ctx, HistoryAccess::ReadMessages, move |st, _| {
                    let threads = st
                        .all_threads()
                        .map(|v| {
                            v.into_iter()
                                .filter(|t| {
                                    cfg_allow.is_thread_allowed_typed(
                                        &t.thread_id,
                                        t.is_group,
                                        bound_hint,
                                    )
                                })
                                .count()
                        })
                        .unwrap_or(0);
                    let sched = scheduler::list_pending_scheduled_on(&st.conn, None)
                        .map(|v| {
                            v.into_iter()
                                .filter(|s| {
                                    cfg_allow.is_thread_allowed_typed(
                                        &s.thread_id,
                                        s.is_group,
                                        bound_hint,
                                    )
                                })
                                .count()
                        })
                        .unwrap_or(0);
                    Ok((threads, sched))
                })
                .await;
            let (thread_count, scheduled_count) = match counts {
                Ok(Some(v)) => v,
                Ok(None) => (0, 0),
                Err(e) if is_profile_access_denied_err(&e) => {
                    return ToolResult::profile_access_denied();
                }
                Err(_) => (0, 0),
            };

            let live_snap = runtime.call_bridge.snapshot().await;
            let (call_state, live_snap, _, _) =
                runtime.filtered_call_view_redacted_with_hint(live_snap, bound_hint);
            let allowed_threads_count = runtime.config.allowed_threads.as_ref().map(HashSet::len);

            ToolResult::ok_json(json!({
                "ok": true,
                "app": "ctdozlite",
                "version": env!("CARGO_PKG_VERSION"),
                "logged_in": logged_in,
                "uin": ctx.uin,
                "display_name": display_name,
                "has_session_key": has_session_key,
                "proxy_configured": proxy_configured,
                "threads_in_db": thread_count,
                "pending_scheduled": scheduled_count,
                "latest_event_cursor": runtime.events.latest_cursor(),
                "call_state": call_state,
                "active_call_snapshot": live_snap,
                "guardrails": {
                    "read_only": runtime.config.read_only,
                    "bound_thread": runtime.config.bound_thread,
                    "allowed_threads_restricted": allowed_threads_count.is_some(),
                    "allowed_threads_count": allowed_threads_count,
                    "download_dir": runtime.config.download_dir.display().to_string(),
                    "upload_restricted": runtime.config.upload_roots.is_some(),
                    "background_sync": runtime.config.enable_background_sync,
                }
            }))
        }
        "zalo_validate_session" => {
            let ctx = runtime.snapshot_session_context().await;
            let mut s = ctx.session;
            let status = s.session_status().await;
            let status_str = match status {
                SessionStatus::Valid => {
                    if let Ok(resp) = login::get_server_info(&s).await {
                        if let Some(d) = resp.get("data") {
                            s.apply_server_info(d);
                            let mut lock = runtime.session.lock().await;
                            if runtime.current_session_gen() == ctx.gen {
                                lock.domains = s.domains;
                            }
                        }
                    }
                    "valid"
                }
                SessionStatus::Expired => "expired",
                SessionStatus::Unreachable => "unreachable",
            };
            ToolResult::ok_json(json!({
                "ok": status.is_valid(),
                "status": status_str,
            }))
        }
        "zalo_login_qr_start" => {
            if runtime.config.bound_thread.is_some() {
                return ToolResult::err(
                    "wrong_thread: zalo_login_qr_start disabled in bound mode (run unbound --mcp)",
                );
            }
            if runtime.config.single_request {
                return ToolResult::err(
                    "Đăng nhập QR 2 bước không khả dụng ở chế độ single-request; hãy dùng MCP server/REST liên tục hoặc đăng nhập trước qua TUI",
                );
            }
            if let Err(e) = runtime.config.check_write_allowed("zalo_login_qr_start") {
                return ToolResult::err(e);
            }
            let lang = str_arg(args, "language").unwrap_or("vi");
            let s = runtime.session.lock().await.clone();
            match qr::request_qr(&s, lang).await {
                Ok(q) => {
                    *runtime.pending_qr.lock().await = Some(q.clone());
                    let img_res = if let Some(payload) = q.payload().map(str::to_string) {
                        tokio::task::spawn_blocking(move || encode_qr_png_b64(&payload))
                            .await
                            .ok()
                            .and_then(Result::ok)
                    } else {
                        q.base64_png.as_ref().map(|b64| (b64.clone(), 0))
                    };
                    let meta = json!({
                        "ok": true,
                        "qr_timeout_secs": q.qr_timeout,
                        "qr_payload": q.qr_payload,
                        "message": "Quét mã QR bằng ứng dụng Zalo trên điện thoại rồi gọi zalo_login_qr_complete."
                    });
                    if let Some((b64, side)) = img_res {
                        let mut full_meta = meta;
                        if side > 0 {
                            full_meta["image_size_px"] = json!(side);
                        }
                        ToolResult::ok_with_image(full_meta, b64, "image/png")
                    } else {
                        ToolResult::ok_json(meta)
                    }
                }
                Err(e) => ToolResult::err(format!("Không thể tạo mã QR: {e}")),
            }
        }
        "zalo_login_qr_complete" => {
            if runtime.config.bound_thread.is_some() {
                return ToolResult::err(
                    "wrong_thread: zalo_login_qr_complete disabled in bound mode (run unbound --mcp)",
                );
            }
            if runtime.config.single_request {
                return ToolResult::err(
                    "Đăng nhập QR 2 bước không khả dụng ở chế độ single-request; hãy dùng MCP server/REST liên tục hoặc đăng nhập trước qua TUI",
                );
            }
            if let Err(e) = runtime.config.check_write_allowed("zalo_login_qr_complete") {
                return ToolResult::err(e);
            }
            let Some(q) = runtime.pending_qr.lock().await.clone() else {
                return ToolResult::err(
                    "Chưa có mã QR nào được tạo — hãy gọi zalo_login_qr_start trước",
                );
            };
            let mut s = runtime.session.lock().await.clone();
            let scanned = match qr::wait_for_scan(&s, &q).await {
                Ok(v) => v,
                Err(e) => return ToolResult::err(format!("Chờ quét QR thất bại: {e}")),
            };
            let confirmed = match qr::confirm(&s, &q).await {
                Ok(v) => v,
                Err(e) => return ToolResult::err(format!("Xác nhận đăng nhập QR thất bại: {e}")),
            };
            if let Some(sek) = qr::extract_zpw_sek(&confirmed) {
                s.set_zpw_sek(sek);
            }
            let info = match login::get_login_info(&s).await {
                Ok(v) => v,
                Err(e) => return ToolResult::err(format!("Lỗi lấy thông tin phiên sau QR: {e}")),
            };
            if let Some(sek) = qr::extract_zpw_sek(&info) {
                s.set_zpw_sek(sek);
            }
            if let Some(cfg) = info.get("data") {
                login::apply_login_config(&mut s, cfg);
                s.apply_server_info(cfg);
            } else {
                return ToolResult::err("getLoginInfo không trả về dữ liệu phiên");
            }
            let save_res = {
                let s_save = s.clone();
                tokio::task::spawn_blocking(move || s_save.save_to_file("session.json")).await
            };
            if let Ok(Err(e)) = save_res {
                return ToolResult::err(format!(
                    "Đăng nhập thành công nhưng lỗi lưu session.json: {e}"
                ));
            }
            let uin = s.login.as_ref().map(|l| l.uin.clone()).unwrap_or_default();
            if !uin.is_empty() {
                account_manager::set_active_uin(&uin);
            }
            let display_name = s
                .login
                .as_ref()
                .map(|l| l.display_name.clone())
                .unwrap_or_default();
            let scanned_name = scanned
                .get("display_name")
                .or_else(|| scanned.get("displayName"))
                .and_then(Value::as_str)
                .unwrap_or(&display_name)
                .to_string();
            runtime.replace_session(s).await;
            *runtime.pending_qr.lock().await = None;
            runtime.events.publish(
                "session_logged_in",
                None,
                json!({ "uin": uin, "display_name": display_name }),
            );
            ToolResult::ok_json(json!({
                "ok": true,
                "uin": uin,
                "display_name": display_name,
                "scanned_name": scanned_name,
            }))
        }
        "zalo_accounts" => {
            if runtime.config.bound_thread.is_some() {
                return ToolResult::err(
                    "wrong_thread: zalo_accounts disabled in bound mode (run unbound --mcp)",
                );
            }
            let action = str_arg(args, "action").unwrap_or("list");
            let current_uin = {
                let s = runtime.session.lock().await;
                s.login.as_ref().map(|l| l.uin.clone()).unwrap_or_default()
            };
            match action {
                "list" => {
                    let accounts = tokio::task::spawn_blocking(move || {
                        account_manager::list_saved_accounts(&current_uin)
                    })
                    .await
                    .unwrap_or_default();
                    ToolResult::ok_json(json!({ "ok": true, "accounts": accounts }))
                }
                "switch" => {
                    if let Err(e) = runtime.config.check_write_allowed("zalo_accounts:switch") {
                        return ToolResult::err(e);
                    }
                    let Some(target) = str_arg(args, "target_uin").map(str::to_string) else {
                        return ToolResult::err("Thiếu tham số bắt buộc: target_uin");
                    };
                    let cur = current_uin.clone();
                    let tgt = target.clone();
                    let switch_res = tokio::task::spawn_blocking(move || {
                        account_manager::switch_to_account(&cur, &tgt)
                    })
                    .await;
                    match switch_res {
                        Ok(Ok(())) => {
                            let mut fresh = {
                                let s = runtime.session.lock().await;
                                crate::session::Session::new(s.verbose, s.dump, s.dump_raw)
                                    .unwrap_or_else(|_| s.clone())
                            };
                            if let Err(e) = fresh.load_from_file("session.json") {
                                return ToolResult::err(format!(
                                    "Không nạp được session sau khi chuyển tài khoản: {e}"
                                ));
                            }
                            let uin = fresh
                                .login
                                .as_ref()
                                .map(|l| l.uin.clone())
                                .unwrap_or_default();
                            if !uin.is_empty() {
                                account_manager::set_active_uin(&uin);
                            }
                            let name = fresh
                                .login
                                .as_ref()
                                .map(|l| l.display_name.clone())
                                .unwrap_or_default();
                            runtime.replace_session(fresh).await;
                            runtime.events.publish(
                                "account_switched",
                                None,
                                json!({ "uin": uin, "display_name": name }),
                            );
                            ToolResult::ok_json(json!({
                                "ok": true,
                                "switched_to": uin,
                                "display_name": name,
                            }))
                        }
                        Ok(Err(e)) => ToolResult::err(e.to_string()),
                        Err(e) => ToolResult::err(format!("Lỗi tác vụ chuyển tài khoản: {e}")),
                    }
                }
                other => ToolResult::err(format!("Hành động không hợp lệ: {other}")),
            }
        }
        _ => ToolResult::err(format!("Unknown tool: {name}")),
    }
}

async fn exec_thread_contact_tool(
    runtime: &Arc<McpRuntime>,
    name: &str,
    args: &Value,
) -> ToolResult {
    match name {
        "zalo_list_threads" => {
            let kind = str_arg(args, "kind").unwrap_or("all");
            let name_query = str_arg(args, "name_query").unwrap_or("");
            let limit = u64_arg(args, "limit", 50).clamp(1, 500) as usize;
            let offset = u64_arg(args, "offset", 0) as usize;
            let refresh = bool_arg(args, "refresh", false);

            let ctx = runtime.snapshot_session_context().await;
            let bound_hint = if runtime.config.bound_thread.is_some() {
                match runtime.resolve_bound_thread_is_group_for_ctx(&ctx).await {
                    Ok(h) => h,
                    Err(e) => return ToolResult::err(e),
                }
            } else {
                None
            };
            let mut threads: Vec<Thread> = match runtime
                .with_history_for_ctx(&ctx, HistoryAccess::ReadMessages, |st, uin| {
                    Ok(load_account_threads_on_store(uin, st, 5))
                })
                .await
            {
                Ok(opt) => opt.unwrap_or_default(),
                Err(e) => return ToolResult::from_history_err(e, None),
            };

            if refresh && ctx.session.login.is_some() {
                if let Ok(friends) = chat::get_friends(&ctx.session).await {
                    for ft in friends {
                        if let Some(ex) = threads.iter_mut().find(|t| t.id == ft.id) {
                            chat::merge_thread_into(ex, ft, true);
                        } else {
                            threads.push(ft);
                        }
                    }
                }
                if let Ok(groups) = chat::get_groups(&ctx.session).await {
                    for gt in groups {
                        if let Some(ex) = threads.iter_mut().find(|t| t.id == gt.id) {
                            chat::merge_thread_into(ex, gt, true);
                        } else {
                            threads.push(gt);
                        }
                    }
                }
            }

            let q_norm = chat::strip_vn_for_sticker_kw(name_query);
            let items: Vec<Value> = threads
                .into_iter()
                .filter(|t| {
                    runtime
                        .config
                        .is_thread_allowed_typed(&t.id, t.is_group, bound_hint)
                })
                .filter(|t| match kind {
                    "direct" => !t.is_group,
                    "group" => t.is_group,
                    _ => true,
                })
                .filter(|t| {
                    if q_norm.is_empty() {
                        return true;
                    }
                    chat::strip_vn_for_sticker_kw(&t.name).contains(&q_norm)
                        || t.id.to_ascii_lowercase().contains(&q_norm)
                })
                .skip(offset)
                .take(limit)
                .map(|t| {
                    let last_ts = t.messages.iter().map(|m| m.ts).max().unwrap_or(0);
                    json!({
                        "id": t.id,
                        "name": t.name,
                        "is_group": t.is_group,
                        "preview": t.preview,
                        "time": t.time,
                        "last_ts": last_ts,
                        "unread_count": t.unread.count(),
                        "is_muted": t.unread.is_muted(),
                        "message_count": t.messages.len(),
                    })
                })
                .collect();
            ToolResult::ok_json(json!({ "threads": items, "count": items.len() }))
        }
        "zalo_list_friends" => {
            let query = str_arg(args, "query").unwrap_or("");
            let limit = u64_arg(args, "limit", 100).clamp(1, 500) as usize;
            let refresh = bool_arg(args, "refresh", true);

            let ctx = runtime.snapshot_session_context().await;
            let bound_hint = if runtime.config.bound_thread.is_some() {
                match runtime.resolve_bound_thread_is_group_for_ctx(&ctx).await {
                    Ok(h) => h,
                    Err(e) => return ToolResult::err(e),
                }
            } else {
                None
            };
            let mut list: Vec<Thread> = if refresh {
                match chat::get_friends(&ctx.session).await {
                    Ok(v) => v,
                    Err(e) => {
                        return ToolResult::err(format!("Không tải được danh bạ bạn bè: {e}"))
                    }
                }
            } else {
                match runtime
                    .with_history_for_ctx(&ctx, HistoryAccess::ReadMessages, |st, uin| {
                        Ok(load_account_threads_on_store(uin, st, 1))
                    })
                    .await
                {
                    Ok(opt) => opt.unwrap_or_default(),
                    Err(e) => return ToolResult::from_history_err(e, None),
                }
            };

            let q_norm = chat::strip_vn_for_sticker_kw(query);
            list.retain(|t| {
                !t.is_group
                    && runtime
                        .config
                        .is_thread_allowed_typed(&t.id, false, bound_hint)
            });
            if !q_norm.is_empty() {
                list.retain(|t| {
                    chat::strip_vn_for_sticker_kw(&t.name).contains(&q_norm)
                        || t.id.to_ascii_lowercase().contains(&q_norm)
                });
            }
            let friends: Vec<Value> = list
                .into_iter()
                .take(limit)
                .map(|t| {
                    json!({
                        "id": t.id,
                        "name": t.name,
                        "avatar": t.avatar,
                        "preview": t.preview,
                        "time": t.time,
                    })
                })
                .collect();
            ToolResult::ok_json(json!({ "friends": friends, "count": friends.len() }))
        }
        "zalo_list_groups" => {
            let query = str_arg(args, "query").unwrap_or("");
            let limit = u64_arg(args, "limit", 100).clamp(1, 500) as usize;
            let refresh = bool_arg(args, "refresh", true);

            let ctx = runtime.snapshot_session_context().await;
            let bound_hint = if runtime.config.bound_thread.is_some() {
                match runtime.resolve_bound_thread_is_group_for_ctx(&ctx).await {
                    Ok(h) => h,
                    Err(e) => return ToolResult::err(e),
                }
            } else {
                None
            };
            let mut list: Vec<Thread> = if refresh {
                match chat::get_groups(&ctx.session).await {
                    Ok(v) => v,
                    Err(e) => {
                        return ToolResult::err(format!("Không tải được danh sách nhóm: {e}"))
                    }
                }
            } else {
                match runtime
                    .with_history_for_ctx(&ctx, HistoryAccess::ReadMessages, |st, uin| {
                        Ok(load_account_threads_on_store(uin, st, 1))
                    })
                    .await
                {
                    Ok(opt) => opt.unwrap_or_default(),
                    Err(e) => return ToolResult::from_history_err(e, None),
                }
            };

            let q_norm = chat::strip_vn_for_sticker_kw(query);
            list.retain(|t| {
                t.is_group
                    && runtime
                        .config
                        .is_thread_allowed_typed(&t.id, true, bound_hint)
            });
            if !q_norm.is_empty() {
                list.retain(|t| {
                    chat::strip_vn_for_sticker_kw(&t.name).contains(&q_norm)
                        || t.id.to_ascii_lowercase().contains(&q_norm)
                });
            }
            let groups: Vec<Value> = list
                .into_iter()
                .take(limit)
                .map(|t| {
                    json!({
                        "id": t.id,
                        "name": t.name,
                        "avatar": t.avatar,
                        "preview": t.preview,
                        "time": t.time,
                    })
                })
                .collect();
            ToolResult::ok_json(json!({ "groups": groups, "count": groups.len() }))
        }
        "zalo_get_group_info" => {
            if let Err(e) = check_bound_thread_typed(
                runtime,
                "zalo_get_group_info",
                str_arg(args, "group_id"),
                true,
            )
            .await
            {
                return ToolResult::err(e);
            }
            let Some(gid) = str_arg(args, "group_id") else {
                return ToolResult::err("Thiếu tham số bắt buộc: group_id");
            };
            if let Err(e) = runtime.config.check_thread_allowed(gid) {
                return ToolResult::err(e);
            }
            let clean = normalize_thread_key(gid);
            let s = runtime.session.lock().await.clone();
            match chat::fetch_group_profiles(&s, std::slice::from_ref(&clean)).await {
                Ok((info_map, removed)) => {
                    if removed.contains(&clean) {
                        return ToolResult::err(format!(
                            "Nhóm {clean} đã bị giải tán hoặc bạn không còn là thành viên"
                        ));
                    }
                    let info = info_map
                        .get(&clean)
                        .or_else(|| info_map.get(gid))
                        .cloned()
                        .unwrap_or(Value::Null);
                    ToolResult::ok_json(json!({
                        "ok": !info.is_null(),
                        "group_id": clean,
                        "info": info,
                    }))
                }
                Err(e) => ToolResult::err(format!("Lỗi lấy thông tin nhóm: {e}")),
            }
        }
        "zalo_find_user_by_phone" => {
            if runtime.config.bound_thread.is_some() {
                return ToolResult::err(
                    "wrong_thread: zalo_find_user_by_phone disabled in bound mode",
                );
            }
            let Some(phone) = str_arg(args, "phone") else {
                return ToolResult::err("Thiếu tham số bắt buộc: phone");
            };
            let s = runtime.session.lock().await.clone();
            match chat::find_user_by_phone(&s, phone).await {
                Ok(res) => ToolResult::ok_json(json!({ "ok": true, "user": res })),
                Err(e) => ToolResult::err(e.to_string()),
            }
        }
        "zalo_get_user_status" => {
            if let Err(e) = check_bound_thread_typed(
                runtime,
                "zalo_get_user_status",
                str_arg(args, "user_id"),
                false,
            )
            .await
            {
                return ToolResult::err(e);
            }
            let Some(uid) = str_arg(args, "user_id") else {
                return ToolResult::err("Thiếu tham số bắt buộc: user_id");
            };
            if let Err(e) = runtime.config.check_thread_allowed(uid) {
                return ToolResult::err(e);
            }
            let s = runtime.session.lock().await.clone();
            let friendship = chat::check_friendship_status(&s, uid)
                .await
                .unwrap_or(chat::FriendshipStatus::Unknown);
            let online = chat::get_user_online_status(&s, uid).await.ok();
            ToolResult::ok_json(json!({
                "ok": true,
                "user_id": uid,
                "friendship": friendship,
                "is_online": online.as_ref().map(|(on, _)| *on),
                "online_label": online.as_ref().map(|(_, lbl)| lbl.as_str()),
            }))
        }
        "zalo_manage_friend" => {
            if let Err(e) = runtime.config.check_write_allowed("zalo_manage_friend") {
                return ToolResult::err(e);
            }
            if let Err(e) = check_bound_thread_typed(
                runtime,
                "zalo_manage_friend",
                str_arg(args, "user_id"),
                false,
            )
            .await
            {
                return ToolResult::err(e);
            }
            let Some(action) = str_arg(args, "action") else {
                return ToolResult::err("Thiếu tham số bắt buộc: action");
            };
            let Some(uid) = str_arg(args, "user_id") else {
                return ToolResult::err("Thiếu tham số bắt buộc: user_id");
            };
            if let Err(e) = runtime.config.check_thread_allowed(uid) {
                return ToolResult::err(e);
            }
            let msg = str_arg(args, "message").unwrap_or("Xin chào, kết bạn với mình nhé!");
            let s = runtime.session.lock().await.clone();
            let res = match action {
                "send_request" => chat::send_friend_request(&s, uid, msg).await,
                "accept" => chat::accept_friend_request(&s, uid).await,
                "reject" => chat::reject_friend_request(&s, uid).await,
                "undo" => chat::undo_friend_request(&s, uid).await,
                other => {
                    return ToolResult::err(format!("Hành động kết bạn không hỗ trợ: {other}"))
                }
            };
            match res {
                Ok(resp) => ToolResult::ok_json(json!({
                    "ok": true,
                    "action": action,
                    "user_id": uid,
                    "response": resp,
                })),
                Err(e) => ToolResult::err(e.to_string()),
            }
        }
        _ => ToolResult::err(format!("Unknown tool: {name}")),
    }
}

async fn exec_read_events_tool(runtime: &Arc<McpRuntime>, name: &str, args: &Value) -> ToolResult {
    match name {
        "zalo_get_messages" => {
            let raw_tid = str_arg(args, "thread_id");
            if let Err(e) = runtime
                .config
                .check_thread_bound("zalo_get_messages", raw_tid)
            {
                return ToolResult::err(e);
            }
            let Some(tid) = raw_tid else {
                return ToolResult::err("Thiếu tham số bắt buộc: thread_id");
            };
            if let Err(e) = runtime.config.check_thread_allowed(tid) {
                return ToolResult::err(e);
            }
            let ctx = runtime.snapshot_session_context().await;
            let bound_hint = if runtime.config.bound_thread.is_some() {
                match runtime.resolve_bound_thread_is_group_for_ctx(&ctx).await {
                    Ok(hint) => hint,
                    Err(e) => return ToolResult::err(e),
                }
            } else {
                None
            };
            let bound_is_explicit_group_prefix = runtime
                .config
                .bound_thread
                .as_deref()
                .is_some_and(is_group_thread_alias);
            let is_group = if args.get("is_group").is_some() || is_group_thread_alias(tid) {
                resolve_is_group_arg(args, "is_group", Some(tid))
            } else if bound_is_explicit_group_prefix {
                false
            } else if let Some(latched) = bound_hint {
                latched
            } else if ctx.db_path.is_some() {
                let tid_inf = tid.to_string();
                match runtime
                    .with_history_for_ctx(&ctx, HistoryAccess::ReadMessages, move |st, _| {
                        st.infer_unambiguous_thread_type(&tid_inf)
                    })
                    .await
                {
                    Ok(Some(crate::store::InferredThreadType::Direct))
                    | Ok(Some(crate::store::InferredThreadType::Unknown))
                    | Ok(None) => false,
                    Ok(Some(crate::store::InferredThreadType::Group)) => true,
                    Ok(Some(crate::store::InferredThreadType::Ambiguous)) => {
                        return ToolResult::err(format!(
                            "Hội thoại '{tid}' trùng ID giữa cá nhân và nhóm; vui lòng truyền rõ is_group (true/false)"
                        ));
                    }
                    Err(e) => return ToolResult::from_history_err(e, None),
                }
            } else {
                false
            };
            if let Err(e) = runtime.config.check_thread_bound_typed_with_hint(
                "zalo_get_messages",
                Some(tid),
                is_group,
                bound_hint,
            ) {
                return ToolResult::err(e);
            }
            let limit = u64_arg(args, "limit", 50).clamp(1, 500) as usize;
            let before_ts = i64_arg(args, "before_ts");
            let after_ts = i64_arg(args, "after_ts");
            let sync_remote = bool_arg(args, "sync_remote", false);

            if sync_remote {
                if let Err(e) = runtime
                    .config
                    .check_write_allowed("zalo_get_messages(sync_remote=true)")
                {
                    return ToolResult::err(e);
                }
                if ctx.session.login.is_none() {
                    return ToolResult::err(
                        "Chưa đăng nhập phiên Zalo — không thể sync_remote từ máy chủ",
                    );
                }
                let is_cloud = ctx
                    .session
                    .login
                    .as_ref()
                    .is_some_and(|l| !l.send2me_id.is_empty() && l.send2me_id == tid);
                let mut threads_to_persist: Vec<Thread> = Vec::new();
                if is_group || is_cloud {
                    let storage_tid = if is_group {
                        if ctx.db_path.is_some() {
                            let tid_key = tid.to_string();
                            match runtime
                                .with_history_for_ctx(
                                    &ctx,
                                    HistoryAccess::ReadMessages,
                                    move |st, _| st.canonical_storage_thread_id(&tid_key, true),
                                )
                                .await
                            {
                                Ok(Some(key)) => key,
                                Ok(None) => format!("group_{}", normalize_thread_key(tid)),
                                Err(e) => {
                                    return ToolResult::from_history_err(
                                        e,
                                        Some("Lỗi xác định khóa lưu trữ nhóm"),
                                    );
                                }
                            }
                        } else {
                            format!("group_{}", normalize_thread_key(tid))
                        }
                    } else {
                        tid.to_string()
                    };
                    let mut thread = Thread {
                        id: storage_tid,
                        name: tid.to_string(),
                        is_group,
                        ..Default::default()
                    };
                    let mut any_ok = false;
                    let mut last_err = String::new();
                    let mut fallback_err: Option<String> = None;
                    match chat::get_cloud_messages(
                        &ctx.session,
                        tid,
                        "0",
                        false,
                        limit.min(100) as u32,
                    )
                    .await
                    {
                        Ok(resp) => {
                            any_ok = true;
                            chat::merge_group_history(&mut thread, &resp);
                        }
                        Err(e) => last_err = e.to_string(),
                    }
                    if is_group && thread.messages.is_empty() {
                        match chat::get_group_history(&ctx.session, tid, limit.min(100) as u32)
                            .await
                        {
                            Ok(resp) => {
                                any_ok = true;
                                chat::merge_group_history(&mut thread, &resp);
                            }
                            Err(e) => {
                                let err_s = e.to_string();
                                if last_err.is_empty() {
                                    last_err = err_s.clone();
                                }
                                fallback_err = Some(err_s);
                            }
                        }
                    }
                    if let Some(fb_err) = fallback_err {
                        return ToolResult::err(format!(
                            "Không thể đồng bộ lịch sử nhóm từ máy chủ: {fb_err}"
                        ));
                    }
                    if !any_ok {
                        return ToolResult::err(format!(
                            "Không thể đồng bộ lịch sử từ máy chủ: {last_err}"
                        ));
                    }
                    if !thread.messages.is_empty() {
                        threads_to_persist.push(thread);
                    }
                } else {
                    let resp = match chat::get_last_msgs(&ctx.session, &[tid.to_string()]).await {
                        Ok(r) => r,
                        Err(e) => {
                            return ToolResult::err(format!(
                                "Không thể đồng bộ tin nhắn 1-1 từ máy chủ: {e}"
                            ));
                        }
                    };
                    let mut direct_threads = Vec::new();
                    chat::merge_previews(&mut direct_threads, &resp);
                    let target_norm = normalize_thread_key(tid);
                    direct_threads.retain(|t| {
                        normalize_thread_key(&t.id) == target_norm
                            && !t.is_group
                            && !t.messages.is_empty()
                    });
                    threads_to_persist = direct_threads;
                }
                if !threads_to_persist.is_empty() && ctx.db_path.is_some() {
                    if let Err(e) = runtime
                        .with_history_for_ctx(
                            &ctx,
                            HistoryAccess::WriteMessages,
                            move |store, _| {
                                store::persist_threads_returning_new_preserving_local(
                                    store,
                                    &threads_to_persist,
                                )
                                .map(|_| ())
                            },
                        )
                        .await
                    {
                        return ToolResult::from_history_err(e, Some("Lỗi lưu lịch sử đồng bộ"));
                    }
                }
            }

            if ctx.db_path.is_none() {
                return ToolResult::ok_json(json!({
                    "thread_id": tid,
                    "count": 0,
                    "messages": [],
                }));
            }
            let tid_owned = tid.to_string();
            let res =
                runtime
                    .with_history_for_ctx(&ctx, HistoryAccess::ReadMessages, move |store, _| {
                        match store.resolve_thread_id_typed(&tid_owned, Some(is_group))? {
                            ThreadKeyResolution::Matched(lookup_tid) => {
                                store.messages_for_window(&lookup_tid, before_ts, after_ts, limit)
                            }
                            ThreadKeyResolution::TypeMismatch { .. }
                            | ThreadKeyResolution::NotFound => Ok(Vec::new()),
                        }
                    })
                    .await;

            match res {
                Ok(Some(msgs)) => {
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
                    ToolResult::ok_json(json!({
                        "thread_id": tid,
                        "count": enriched.len(),
                        "messages": enriched,
                    }))
                }
                Ok(None) => ToolResult::ok_json(json!({
                    "thread_id": tid,
                    "count": 0,
                    "messages": [],
                })),
                Err(e) => ToolResult::from_history_err(e, None),
            }
        }
        "zalo_sync_messages" => {
            if let Err(e) = runtime.config.check_write_allowed("zalo_sync_messages") {
                return ToolResult::err(e);
            }
            let raw_tid = str_arg(args, "thread_id");
            let is_group = resolve_is_group_arg(args, "is_group", raw_tid);
            if runtime.config.bound_thread.is_some() {
                if let Err(e) =
                    check_bound_thread_typed(runtime, "zalo_sync_messages", raw_tid, is_group).await
                {
                    return ToolResult::err(e);
                }
            }
            if let Some(tid) = raw_tid {
                if let Err(e) = runtime.config.check_thread_allowed(tid) {
                    return ToolResult::err(e);
                }
                let ctx = runtime.snapshot_session_context().await;
                if ctx.session.login.is_none() {
                    return ToolResult::err("Chưa đăng nhập phiên Zalo");
                }
                let Some(db) = ctx.db_path.clone() else {
                    return ToolResult::err("Chưa xác định được cơ sở dữ liệu tài khoản");
                };
                if let Err(e) = runtime
                    .with_history_for_ctx(&ctx, HistoryAccess::WriteMessages, |_, _| Ok(()))
                    .await
                {
                    return ToolResult::from_history_err(
                        e,
                        Some(&format!("Lỗi đồng bộ hội thoại {tid}")),
                    );
                }
                let mut t = Thread {
                    id: tid.to_string(),
                    name: tid.to_string(),
                    is_group,
                    ..Default::default()
                };
                match history_sync::sync_thread_with_db(&ctx.session, &mut t, &db).await {
                    Ok(added) => ToolResult::ok_json(json!({
                        "ok": true,
                        "thread_id": tid,
                        "added": added,
                    })),
                    Err(e) => ToolResult::err(format!("Lỗi đồng bộ hội thoại {tid}: {e}")),
                }
            } else {
                match runtime.poll_sync_once(false).await {
                    Ok((done_ctx, outcome)) => {
                        let bound_hint = if runtime.config.bound_thread.is_some() {
                            match runtime
                                .resolve_bound_thread_is_group_for_ctx(&done_ctx)
                                .await
                            {
                                Ok(h) => h,
                                Err(e) => return ToolResult::err(e),
                            }
                        } else {
                            None
                        };
                        let allowed_added = outcome
                            .inserted
                            .iter()
                            .filter(|(tid, _, is_grp, _)| {
                                runtime
                                    .config
                                    .is_thread_allowed_typed(tid, *is_grp, bound_hint)
                            })
                            .count();
                        ToolResult::ok_json(json!({
                            "ok": true,
                            "added": allowed_added,
                            "threads_count": outcome.thread_count,
                        }))
                    }
                    Err(e) => ToolResult::from_history_err(e, Some("Lỗi đồng bộ tin nhắn")),
                }
            }
        }
        "zalo_get_events" => {
            let since_cursor = u64_arg(args, "since_cursor", 0);
            let limit = u64_arg(args, "limit", 50).clamp(1, 200) as usize;
            let thread_id = str_arg(args, "thread_id");
            let explicit_is_group = match args.get("is_group") {
                None | Some(Value::Null) => None,
                Some(Value::Bool(b)) => Some(*b),
                Some(_) => return ToolResult::err("Tham số is_group phải là boolean"),
            };
            if let Some(tid) = thread_id {
                if let Err(e) = runtime.config.check_thread_allowed(tid) {
                    return ToolResult::err(e);
                }
            }
            let bound_hint = if runtime.config.bound_thread.is_some() {
                match runtime.resolve_bound_thread_is_group().await {
                    Ok(h) => h,
                    Err(e) => return ToolResult::err(e),
                }
            } else {
                None
            };
            if let Some(tid) = thread_id {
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
                    if let Err(e) = runtime.config.check_thread_bound_typed_with_hint(
                        "zalo_get_events",
                        Some(tid),
                        eff,
                        bound_hint,
                    ) {
                        return ToolResult::err(e);
                    }
                }
            }
            let kinds: Option<Vec<String>> =
                args.get("kinds").and_then(Value::as_array).map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                });
            let (events, latest_cursor) = runtime.events.events_since_filtered(
                since_cursor,
                kinds.as_deref(),
                thread_id,
                limit,
                |ev| {
                    runtime.is_event_permitted(ev, bound_hint)
                        && explicit_is_group.is_none_or(|g| ev.is_group == Some(g))
                },
            );
            let next_cursor = events
                .last()
                .map(|ev| ev.cursor)
                .unwrap_or_else(|| since_cursor.max(latest_cursor));
            ToolResult::ok_json(json!({
                "ok": true,
                "latest_cursor": latest_cursor,
                "next_cursor": next_cursor,
                "events": events,
            }))
        }
        "zalo_wait_for_events" => {
            let since_cursor = u64_arg(args, "since_cursor", 0);
            let limit = u64_arg(args, "limit", 20).clamp(1, 200) as usize;
            let timeout_ms = u64_arg(args, "timeout_ms", 15_000).min(30_000);
            let thread_id = str_arg(args, "thread_id");
            let explicit_is_group = match args.get("is_group") {
                None | Some(Value::Null) => None,
                Some(Value::Bool(b)) => Some(*b),
                Some(_) => return ToolResult::err("Tham số is_group phải là boolean"),
            };
            if let Some(tid) = thread_id {
                if let Err(e) = runtime.config.check_thread_allowed(tid) {
                    return ToolResult::err(e);
                }
            }
            let bound_hint = if runtime.config.bound_thread.is_some() {
                match runtime.resolve_bound_thread_is_group().await {
                    Ok(h) => h,
                    Err(e) => return ToolResult::err(e),
                }
            } else {
                None
            };
            if let Some(tid) = thread_id {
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
                    if let Err(e) = runtime.config.check_thread_bound_typed_with_hint(
                        "zalo_wait_for_events",
                        Some(tid),
                        eff,
                        bound_hint,
                    ) {
                        return ToolResult::err(e);
                    }
                }
            }
            let kinds: Option<Vec<String>> =
                args.get("kinds").and_then(Value::as_array).map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                });
            let (events, latest_cursor) = runtime
                .events
                .wait_for_events_filtered(
                    since_cursor,
                    kinds.as_deref(),
                    thread_id,
                    limit,
                    timeout_ms,
                    |ev| {
                        runtime.is_event_permitted(ev, bound_hint)
                            && explicit_is_group.is_none_or(|g| ev.is_group == Some(g))
                    },
                )
                .await;
            if let Err(e) = runtime.check_app_unlocked() {
                return ToolResult::err(e);
            }
            let next_cursor = events
                .last()
                .map(|ev| ev.cursor)
                .unwrap_or_else(|| since_cursor.max(latest_cursor));
            ToolResult::ok_json(json!({
                "ok": true,
                "latest_cursor": latest_cursor,
                "next_cursor": next_cursor,
                "timed_out": events.is_empty(),
                "events": events,
            }))
        }
        "zalo_manage_thread" => {
            if let Err(e) = runtime.config.check_write_allowed("zalo_manage_thread") {
                return ToolResult::err(e);
            }
            let raw_tid = str_arg(args, "thread_id");
            let is_group = resolve_is_group_arg(args, "is_group", raw_tid);
            if let Err(e) =
                check_bound_thread_typed(runtime, "zalo_manage_thread", raw_tid, is_group).await
            {
                return ToolResult::err(e);
            }
            let Some(tid) = raw_tid else {
                return ToolResult::err("Thiếu tham số bắt buộc: thread_id");
            };
            if let Err(e) = runtime.config.check_thread_allowed(tid) {
                return ToolResult::err(e);
            }
            let Some(action) = str_arg(args, "action") else {
                return ToolResult::err("Thiếu tham số bắt buộc: action");
            };
            let ctx = runtime.snapshot_session_context().await;
            let res = match action {
                "pin" => chat::update_pinned_conversation(&ctx.session, tid, is_group, true).await,
                "unpin" => {
                    chat::update_pinned_conversation(&ctx.session, tid, is_group, false).await
                }
                "mute" => {
                    let dur = i64_arg(args, "duration_sec").unwrap_or(-1);
                    chat::set_mute_conversation(&ctx.session, tid, is_group, dur, true).await
                }
                "unmute" => {
                    chat::set_mute_conversation(&ctx.session, tid, is_group, 0, false).await
                }
                "hide" => chat::set_hidden_conversation(&ctx.session, tid, is_group, true).await,
                "unhide" => chat::set_hidden_conversation(&ctx.session, tid, is_group, false).await,
                "unread" => chat::set_unread_mark(&ctx.session, tid, is_group, true).await,
                "read" => chat::set_unread_mark(&ctx.session, tid, is_group, false).await,
                "seen" => {
                    let last_id = str_arg(args, "last_msg_id").unwrap_or("");
                    chat::send_seen_v2(&ctx.session, tid, is_group, last_id).await
                }
                "typing" => chat::send_typing_indicator(&ctx.session, tid, is_group).await,
                "delete" => {
                    let last_id = str_arg(args, "last_msg_id").unwrap_or("");
                    let del_res =
                        chat::delete_conversation(&ctx.session, tid, is_group, last_id).await;
                    if del_res.is_ok() && ctx.db_path.is_some() {
                        let tid_owned = tid.to_string();
                        let db_res = runtime
                            .with_history_for_ctx(
                                &ctx,
                                HistoryAccess::WriteMessages,
                                move |store, _| match store
                                    .resolve_thread_id_typed(&tid_owned, Some(is_group))?
                                {
                                    ThreadKeyResolution::Matched(delete_key) => {
                                        store.delete_thread(&delete_key)
                                    }
                                    ThreadKeyResolution::TypeMismatch { .. }
                                    | ThreadKeyResolution::NotFound => Ok(()),
                                },
                            )
                            .await;
                        if let Err(e) = db_res {
                            if is_profile_access_denied_err(&e) {
                                return ToolResult::profile_access_denied();
                            }
                            return ToolResult::err(format!(
                                "Đã xóa hội thoại trên máy chủ nhưng lỗi cập nhật SQLite cục bộ: {e}"
                            ));
                        }
                    }
                    del_res
                }
                other => {
                    return ToolResult::err(format!("Thao tác hội thoại không hợp lệ: {other}"))
                }
            };
            match res {
                Ok(resp) => ToolResult::ok_json(json!({
                    "ok": true,
                    "thread_id": tid,
                    "action": action,
                    "response": resp,
                })),
                Err(e) => ToolResult::err(e.to_string()),
            }
        }
        _ => ToolResult::err(format!("Unknown tool: {name}")),
    }
}

async fn exec_message_send_tool(runtime: &Arc<McpRuntime>, name: &str, args: &Value) -> ToolResult {
    match name {
        "zalo_send_message" => {
            if let Err(e) = runtime.config.check_write_allowed("zalo_send_message") {
                return ToolResult::err(e);
            }
            let raw_to = str_arg(args, "to_id");
            let is_group = resolve_is_group_arg(args, "is_group", raw_to);
            if let Err(e) =
                check_bound_thread_typed(runtime, "zalo_send_message", raw_to, is_group).await
            {
                return ToolResult::err(e);
            }
            let Some(to_id) = raw_to else {
                return ToolResult::err("Thiếu tham số bắt buộc: to_id");
            };
            if let Err(e) = runtime.config.check_thread_allowed(to_id) {
                return ToolResult::err(e);
            }
            let Some(text) = args.get("text").and_then(Value::as_str) else {
                return ToolResult::err("Thiếu tham số bắt buộc: text");
            };
            if text.trim().is_empty() {
                return ToolResult::err("Nội dung tin nhắn không được để trống");
            }
            let reply_to_id = str_arg(args, "reply_to_msg_id");
            let link_url = str_arg(args, "link_url");

            let ctx = runtime.snapshot_session_context().await;
            let mut msg_type = "chat.text";
            let mut raw_json = String::new();

            let res = if let Some(qid) = reply_to_id {
                if ctx.db_path.is_none() {
                    return ToolResult::err("Chưa đăng nhập phiên Zalo");
                }
                let qid_owned = qid.to_string();
                let quoted_opt = match runtime
                    .with_history_for_ctx(&ctx, HistoryAccess::ReadMessages, move |st, _| {
                        let Some(sm) = st.get_message_by_id(&qid_owned)? else {
                            return Ok(None);
                        };
                        let q_is_group = st.get_thread_is_group(&sm.thread_id)?;
                        Ok(Some((sm, q_is_group)))
                    })
                    .await
                {
                    Ok(res) => res.flatten(),
                    Err(e) => return ToolResult::from_history_err(e, None),
                };
                let Some((quoted_sm, q_is_group_opt)) = quoted_opt else {
                    return ToolResult::err(format!(
                        "Không tìm thấy tin nhắn gốc để trích dẫn: {qid}"
                    ));
                };
                let q_is_group =
                    q_is_group_opt.unwrap_or_else(|| is_group_thread_alias(&quoted_sm.thread_id));
                if let Err(e) = check_bound_thread_typed_for_ctx(
                    runtime,
                    &ctx,
                    "zalo_send_message",
                    Some(&quoted_sm.thread_id),
                    q_is_group,
                )
                .await
                {
                    return ToolResult::err(e);
                }
                if let Err(e) = runtime.config.check_thread_allowed(&quoted_sm.thread_id) {
                    return ToolResult::err(e);
                }
                if normalize_thread_key(&quoted_sm.thread_id) != normalize_thread_key(to_id)
                    || q_is_group_opt.is_some_and(|qg| qg != is_group)
                    || (is_group_thread_alias(&quoted_sm.thread_id) && !is_group)
                {
                    return ToolResult::err("Tin nhắn trích dẫn không thuộc hội thoại đích");
                }
                let quoted_cm = store::stored_message_to_chat_message(&quoted_sm);
                raw_json = json!({
                    "reply_to_id": quoted_sm.msg_id,
                    "reply_to_sender": quoted_sm.sender_name,
                    "reply_to_text": quoted_sm.text,
                })
                .to_string();
                chat::send_quote_message(&ctx.session, to_id, text, &quoted_cm, is_group).await
            } else if let Some(url) = link_url {
                if !is_valid_http_url(url) {
                    return ToolResult::err("link_url phải bắt đầu bằng http:// hoặc https://");
                }
                msg_type = "chat.link";
                let meta = match chat::parse_link_metadata(&ctx.session, url).await {
                    Ok(m) => m,
                    Err(_) => chat::LinkMetadata {
                        url: url.to_string(),
                        title: url.to_string(),
                        ..Default::default()
                    },
                };
                raw_json = json!({
                    "link_url": meta.url,
                    "link_title": meta.title,
                    "link_desc": meta.desc,
                    "link_thumb": meta.thumb,
                    "link_src": meta.src,
                })
                .to_string();
                chat::send_link_message(&ctx.session, to_id, text, &meta, is_group).await
            } else if is_group {
                chat::send_group_message(&ctx.session, to_id, text).await
            } else {
                chat::send_message(&ctx.session, to_id, text).await
            };

            match res {
                Ok(resp) => {
                    let msg_id = extract_resp_msg_id(&resp);
                    persist_outgoing_message(
                        runtime,
                        &ctx,
                        OutgoingMessagePersist {
                            thread_id: to_id,
                            is_group,
                            msg_id: msg_id.clone(),
                            text: text.to_string(),
                            msg_type,
                            raw_json,
                        },
                    )
                    .await;
                    runtime.events.publish(
                        "message_sent",
                        Some(to_id.to_string()),
                        json!({
                            "msg_id": msg_id,
                            "thread_id": to_id,
                            "is_group": is_group,
                            "text": text,
                        }),
                    );
                    ToolResult::ok_json(json!({
                        "ok": true,
                        "to_id": to_id,
                        "msg_id": msg_id,
                        "response": resp,
                    }))
                }
                Err(e) => ToolResult::err(e.to_string()),
            }
        }
        "zalo_forward_message" => {
            if let Err(e) = runtime.config.check_write_allowed("zalo_forward_message") {
                return ToolResult::err(e);
            }
            let raw_target = str_arg(args, "target_id");
            let target_is_group = resolve_is_group_arg(args, "target_is_group", raw_target);
            if let Err(e) = check_bound_thread_typed(
                runtime,
                "zalo_forward_message",
                raw_target,
                target_is_group,
            )
            .await
            {
                return ToolResult::err(e);
            }
            let Some(msg_id) = str_arg(args, "msg_id") else {
                return ToolResult::err("Thiếu tham số bắt buộc: msg_id");
            };
            let Some(target_id) = raw_target else {
                return ToolResult::err("Thiếu tham số bắt buộc: target_id");
            };
            if let Err(e) = runtime.config.check_thread_allowed(target_id) {
                return ToolResult::err(e);
            }
            let ctx = runtime.snapshot_session_context().await;
            if ctx.db_path.is_none() {
                return ToolResult::err("Chưa đăng nhập phiên Zalo");
            }
            let mid = msg_id.to_string();
            let sm_opt = match runtime
                .with_history_for_ctx(&ctx, HistoryAccess::ReadMessages, move |st, _| {
                    let Some(sm) = st.get_message_by_id(&mid)? else {
                        return Ok(None);
                    };
                    let src_is_group = st.get_thread_is_group(&sm.thread_id)?;
                    Ok(Some((sm, src_is_group)))
                })
                .await
            {
                Ok(res) => res.flatten(),
                Err(e) => return ToolResult::from_history_err(e, None),
            };
            let Some((sm, src_is_group_opt)) = sm_opt else {
                return ToolResult::err(format!("Không tìm thấy tin nhắn {msg_id} trong lịch sử"));
            };
            let src_is_group =
                src_is_group_opt.unwrap_or_else(|| is_group_thread_alias(&sm.thread_id));
            if let Err(e) = check_bound_thread_typed_for_ctx(
                runtime,
                &ctx,
                "zalo_forward_message",
                Some(&sm.thread_id),
                src_is_group,
            )
            .await
            {
                return ToolResult::err(e);
            }
            if let Err(e) = runtime.config.check_thread_allowed(&sm.thread_id) {
                return ToolResult::err(e);
            }
            let cm = store::stored_message_to_chat_message(&sm);
            match chat::forward_message(&ctx.session, target_id, target_is_group, &cm).await {
                Ok(resp) => {
                    let new_id = extract_resp_msg_id(&resp);
                    persist_outgoing_message(
                        runtime,
                        &ctx,
                        OutgoingMessagePersist {
                            thread_id: target_id,
                            is_group: target_is_group,
                            msg_id: new_id.clone(),
                            text: sm.text.clone(),
                            msg_type: &sm.msg_type,
                            raw_json: sm.raw_json.clone(),
                        },
                    )
                    .await;
                    ToolResult::ok_json(json!({
                        "ok": true,
                        "target_id": target_id,
                        "msg_id": new_id,
                        "response": resp,
                    }))
                }
                Err(e) => ToolResult::err(e.to_string()),
            }
        }
        "zalo_react_message" => {
            if let Err(e) = runtime.config.check_write_allowed("zalo_react_message") {
                return ToolResult::err(e);
            }
            let raw_tid = str_arg(args, "thread_id");
            let is_group = resolve_is_group_arg(args, "is_group", raw_tid);
            if let Err(e) =
                check_bound_thread_typed(runtime, "zalo_react_message", raw_tid, is_group).await
            {
                return ToolResult::err(e);
            }
            let Some(tid) = raw_tid else {
                return ToolResult::err("Thiếu tham số bắt buộc: thread_id");
            };
            if let Err(e) = runtime.config.check_thread_allowed(tid) {
                return ToolResult::err(e);
            }
            let Some(msg_id) = str_arg(args, "msg_id") else {
                return ToolResult::err("Thiếu tham số bắt buộc: msg_id");
            };
            let Some(reaction) = str_arg(args, "reaction") else {
                return ToolResult::err("Thiếu tham số bắt buộc: reaction");
            };
            let ctx = runtime.snapshot_session_context().await;
            let loaded_opt = if ctx.db_path.is_some() {
                let mid = msg_id.to_string();
                match runtime
                    .with_history_for_ctx(&ctx, HistoryAccess::ReadMessages, move |st, _| {
                        let Some(sm) = st.get_message_by_id(&mid)? else {
                            return Ok(None);
                        };
                        let sm_is_group = st.get_thread_is_group(&sm.thread_id)?;
                        Ok(Some((sm, sm_is_group)))
                    })
                    .await
                {
                    Ok(res) => res.flatten(),
                    Err(e) => return ToolResult::from_history_err(e, None),
                }
            } else {
                None
            };
            let sm_opt = if let Some((sm, sm_is_group_opt)) = loaded_opt {
                let sm_is_group =
                    sm_is_group_opt.unwrap_or_else(|| is_group_thread_alias(&sm.thread_id));
                if let Err(e) = check_bound_thread_typed_for_ctx(
                    runtime,
                    &ctx,
                    "zalo_react_message",
                    Some(&sm.thread_id),
                    sm_is_group,
                )
                .await
                {
                    return ToolResult::err(e);
                }
                if let Err(e) = runtime.config.check_thread_allowed(&sm.thread_id) {
                    return ToolResult::err(e);
                }
                if normalize_thread_key(&sm.thread_id) == normalize_thread_key(tid)
                    && sm_is_group_opt.is_none_or(|actual| actual == is_group)
                    && !(is_group_thread_alias(&sm.thread_id) && !is_group)
                {
                    Some(sm)
                } else {
                    return ToolResult::err(
                        "Tin nhắn không thuộc hội thoại hoặc loại hội thoại được chỉ định",
                    );
                }
            } else {
                None
            };
            let cm = sm_opt
                .as_ref()
                .map(store::stored_message_to_chat_message)
                .unwrap_or_else(|| ChatMessage {
                    id: msg_id.to_string(),
                    ..Default::default()
                });
            match chat::send_reaction(&ctx.session, tid, is_group, &cm, reaction).await {
                Ok(resp) => ToolResult::ok_json(json!({
                    "ok": true,
                    "thread_id": tid,
                    "msg_id": msg_id,
                    "reaction": reaction,
                    "response": resp,
                })),
                Err(e) => ToolResult::err(e.to_string()),
            }
        }
        "zalo_recall_message" => {
            if let Err(e) = runtime.config.check_write_allowed("zalo_recall_message") {
                return ToolResult::err(e);
            }
            let raw_tid = str_arg(args, "thread_id");
            let is_group = resolve_is_group_arg(args, "is_group", raw_tid);
            if let Err(e) =
                check_bound_thread_typed(runtime, "zalo_recall_message", raw_tid, is_group).await
            {
                return ToolResult::err(e);
            }
            let Some(tid) = raw_tid else {
                return ToolResult::err("Thiếu tham số bắt buộc: thread_id");
            };
            if let Err(e) = runtime.config.check_thread_allowed(tid) {
                return ToolResult::err(e);
            }
            let Some(msg_id) = str_arg(args, "msg_id") else {
                return ToolResult::err("Thiếu tham số bắt buộc: msg_id");
            };
            let ctx = runtime.snapshot_session_context().await;
            let loaded_opt = if ctx.db_path.is_some() {
                let mid = msg_id.to_string();
                match runtime
                    .with_history_for_ctx(&ctx, HistoryAccess::ReadMessages, move |st, _| {
                        let Some(sm) = st.get_message_by_id(&mid)? else {
                            return Ok(None);
                        };
                        let sm_is_group = st.get_thread_is_group(&sm.thread_id)?;
                        Ok(Some((sm, sm_is_group)))
                    })
                    .await
                {
                    Ok(res) => res.flatten(),
                    Err(e) => return ToolResult::from_history_err(e, None),
                }
            } else {
                None
            };
            let sm_opt = if let Some((sm, sm_is_group_opt)) = loaded_opt {
                let sm_is_group =
                    sm_is_group_opt.unwrap_or_else(|| is_group_thread_alias(&sm.thread_id));
                if let Err(e) = check_bound_thread_typed_for_ctx(
                    runtime,
                    &ctx,
                    "zalo_recall_message",
                    Some(&sm.thread_id),
                    sm_is_group,
                )
                .await
                {
                    return ToolResult::err(e);
                }
                if let Err(e) = runtime.config.check_thread_allowed(&sm.thread_id) {
                    return ToolResult::err(e);
                }
                if normalize_thread_key(&sm.thread_id) == normalize_thread_key(tid)
                    && sm_is_group_opt.is_none_or(|actual| actual == is_group)
                    && !(is_group_thread_alias(&sm.thread_id) && !is_group)
                {
                    Some(sm)
                } else {
                    return ToolResult::err(
                        "Tin nhắn không thuộc hội thoại hoặc loại hội thoại được chỉ định",
                    );
                }
            } else {
                None
            };
            let cm = sm_opt
                .as_ref()
                .map(store::stored_message_to_chat_message)
                .unwrap_or_else(|| ChatMessage {
                    id: msg_id.to_string(),
                    is_outgoing: true,
                    ..Default::default()
                });
            match chat::recall_message(&ctx.session, tid, is_group, &cm).await {
                Ok(resp) => {
                    if let Some(mut sm) = sm_opt {
                        sm.text = "[Tin nhắn đã thu hồi]".into();
                        sm.msg_type = "chat.undo".into();
                        sm.raw_json = "{\"recalled\":true}".into();
                        let _ = runtime
                            .with_history_for_ctx(
                                &ctx,
                                HistoryAccess::WriteMessages,
                                move |store, _| {
                                    let _ = store.upsert_message(&sm);
                                    Ok(())
                                },
                            )
                            .await;
                    }
                    ToolResult::ok_json(json!({
                        "ok": true,
                        "thread_id": tid,
                        "msg_id": msg_id,
                        "response": resp,
                    }))
                }
                Err(e) => ToolResult::err(e.to_string()),
            }
        }
        "zalo_delete_message" => {
            if let Err(e) = runtime.config.check_write_allowed("zalo_delete_message") {
                return ToolResult::err(e);
            }
            let raw_tid = str_arg(args, "thread_id");
            let is_group = resolve_is_group_arg(args, "is_group", raw_tid);
            if let Err(e) =
                check_bound_thread_typed(runtime, "zalo_delete_message", raw_tid, is_group).await
            {
                return ToolResult::err(e);
            }
            let Some(tid) = raw_tid else {
                return ToolResult::err("Thiếu tham số bắt buộc: thread_id");
            };
            if let Err(e) = runtime.config.check_thread_allowed(tid) {
                return ToolResult::err(e);
            }
            let Some(msg_id) = str_arg(args, "msg_id") else {
                return ToolResult::err("Thiếu tham số bắt buộc: msg_id");
            };
            let local_only = bool_arg(args, "local_only", false);

            let ctx = runtime.snapshot_session_context().await;
            if local_only && ctx.db_path.is_none() {
                return ToolResult::err("Chưa có cơ sở dữ liệu cục bộ để xóa tin nhắn");
            }
            let loaded_opt = if ctx.db_path.is_some() {
                let mid = msg_id.to_string();
                match runtime
                    .with_history_for_ctx(&ctx, HistoryAccess::ReadMessages, move |st, _| {
                        let Some(sm) = st.get_message_by_id(&mid)? else {
                            return Ok(None);
                        };
                        let sm_is_group = st.get_thread_is_group(&sm.thread_id)?;
                        Ok(Some((sm, sm_is_group)))
                    })
                    .await
                {
                    Ok(res) => res.flatten().filter(|(sm, _)| {
                        normalize_thread_key(&sm.thread_id) == normalize_thread_key(tid)
                    }),
                    Err(e) => return ToolResult::from_history_err(e, None),
                }
            } else {
                None
            };
            if let Some((ref sm, sm_is_group_opt)) = loaded_opt {
                let sm_is_group =
                    sm_is_group_opt.unwrap_or_else(|| is_group_thread_alias(&sm.thread_id));
                if let Err(e) = check_bound_thread_typed_for_ctx(
                    runtime,
                    &ctx,
                    "zalo_delete_message",
                    Some(&sm.thread_id),
                    sm_is_group,
                )
                .await
                {
                    return ToolResult::err(e);
                }
                if sm_is_group_opt.is_some_and(|actual| actual != is_group)
                    || (is_group_thread_alias(&sm.thread_id) && !is_group)
                {
                    return ToolResult::err(
                        "Loại hội thoại (is_group) không khớp với tin nhắn trong cơ sở dữ liệu",
                    );
                }
            }
            let sm_opt = loaded_opt.map(|(sm, _)| sm);

            let mut server_resp = Value::Null;
            if !local_only {
                let cm = sm_opt
                    .as_ref()
                    .map(store::stored_message_to_chat_message)
                    .unwrap_or_else(|| ChatMessage {
                        id: msg_id.to_string(),
                        ..Default::default()
                    });
                match chat::delete_message_for_me(&ctx.session, tid, is_group, &cm).await {
                    Ok(resp) => server_resp = resp,
                    Err(e) => return ToolResult::err(e.to_string()),
                }
            }

            let mut local_deleted = 0usize;
            if ctx.db_path.is_some() {
                let tid_owned = tid.to_string();
                let mid_owned = msg_id.to_string();
                let sm_tid_opt = sm_opt.as_ref().map(|sm| sm.thread_id.clone());
                let del_res = runtime
                    .with_history_for_ctx(&ctx, HistoryAccess::WriteMessages, move |store, _| {
                        match store.resolve_thread_id_typed(&tid_owned, Some(is_group))? {
                            ThreadKeyResolution::Matched(canonical_tid) => {
                                store.delete_message_exact(&canonical_tid, &mid_owned)
                            }
                            ThreadKeyResolution::TypeMismatch { .. } => Ok(0),
                            ThreadKeyResolution::NotFound => match sm_tid_opt {
                                Some(sm_tid) => store.delete_message_exact(&sm_tid, &mid_owned),
                                None => Ok(0),
                            },
                        }
                    })
                    .await;
                match del_res {
                    Ok(Some(n)) => local_deleted = n,
                    Ok(None) => {}
                    Err(e) => {
                        if is_profile_access_denied_err(&e) {
                            return ToolResult::profile_access_denied();
                        }
                        return ToolResult::err(if local_only {
                            format!("Lỗi xóa tin nhắn trong SQLite cục bộ: {e}")
                        } else {
                            format!("Đã xóa trên máy chủ nhưng lỗi xóa SQLite cục bộ: {e}")
                        });
                    }
                }
                if local_deleted == 0 && (local_only || sm_opt.is_some()) {
                    return ToolResult::err(if local_only {
                        format!(
                            "Không tìm thấy tin nhắn {msg_id} trong hội thoại {tid} để xóa cục bộ"
                        )
                    } else {
                        format!(
                            "Đã xóa trên máy chủ nhưng không xóa được bản ghi cục bộ cho tin nhắn {msg_id}"
                        )
                    });
                }
            }

            ToolResult::ok_json(json!({
                "ok": true,
                "thread_id": tid,
                "msg_id": msg_id,
                "local_only": local_only,
                "local_deleted": local_deleted,
                "response": server_resp,
            }))
        }
        "zalo_search_stickers" => {
            let Some(kw) = str_arg(args, "keyword") else {
                return ToolResult::err("Thiếu tham số bắt buộc: keyword");
            };
            let limit = u64_arg(args, "limit", 12).clamp(1, 50) as usize;
            let s = runtime.session.lock().await.clone();
            match chat::search_stickers_by_keyword(&s, kw).await {
                Ok(mut items) => {
                    items.truncate(limit);
                    ToolResult::ok_json(json!({ "ok": true, "keyword": kw, "stickers": items }))
                }
                Err(e) => ToolResult::err(e.to_string()),
            }
        }
        "zalo_send_sticker" => {
            if let Err(e) = runtime.config.check_write_allowed("zalo_send_sticker") {
                return ToolResult::err(e);
            }
            let raw_to = str_arg(args, "to_id");
            let is_group = resolve_is_group_arg(args, "is_group", raw_to);
            if let Err(e) =
                check_bound_thread_typed(runtime, "zalo_send_sticker", raw_to, is_group).await
            {
                return ToolResult::err(e);
            }
            let Some(to_id) = raw_to else {
                return ToolResult::err("Thiếu tham số bắt buộc: to_id");
            };
            if let Err(e) = runtime.config.check_thread_allowed(to_id) {
                return ToolResult::err(e);
            }
            let Some(sticker_id) = args.get("sticker_id").and_then(Value::as_u64) else {
                return ToolResult::err("Thiếu tham số bắt buộc: sticker_id");
            };
            let Some(cate_id) = args.get("cate_id").and_then(Value::as_u64) else {
                return ToolResult::err("Thiếu tham số bắt buộc: cate_id");
            };
            let sticker_type = u64_arg(args, "sticker_type", 7) as u32;
            let ctx = runtime.snapshot_session_context().await;
            match chat::send_sticker(
                &ctx.session,
                to_id,
                sticker_id,
                cate_id,
                sticker_type,
                is_group,
            )
            .await
            {
                Ok(resp) => {
                    let msg_id = extract_resp_msg_id(&resp);
                    persist_outgoing_message(
                        runtime,
                        &ctx,
                        OutgoingMessagePersist {
                            thread_id: to_id,
                            is_group,
                            msg_id: msg_id.clone(),
                            text: "[Nhãn dán]".into(),
                            msg_type: "chat.sticker",
                            raw_json: json!({
                                "stickerId": sticker_id,
                                "cateId": cate_id,
                                "type": sticker_type,
                            })
                            .to_string(),
                        },
                    )
                    .await;
                    ToolResult::ok_json(json!({
                        "ok": true,
                        "to_id": to_id,
                        "msg_id": msg_id,
                        "response": resp,
                    }))
                }
                Err(e) => ToolResult::err(e.to_string()),
            }
        }
        _ => ToolResult::err(format!("Unknown tool: {name}")),
    }
}

async fn exec_file_media_tool(runtime: &Arc<McpRuntime>, name: &str, args: &Value) -> ToolResult {
    match name {
        "zalo_send_file" => {
            if let Err(e) = runtime.config.check_write_allowed("zalo_send_file") {
                return ToolResult::err(e);
            }
            let raw_to = str_arg(args, "to_id");
            let is_group = resolve_is_group_arg(args, "is_group", raw_to);
            if let Err(e) =
                check_bound_thread_typed(runtime, "zalo_send_file", raw_to, is_group).await
            {
                return ToolResult::err(e);
            }
            let Some(to_id) = raw_to else {
                return ToolResult::err("Thiếu tham số bắt buộc: to_id");
            };
            if let Err(e) = runtime.config.check_thread_allowed(to_id) {
                return ToolResult::err(e);
            }
            let caption = str_arg(args, "caption").unwrap_or("");

            let mut temp_dir_guard: Option<PathBuf> = None;
            let target_path: PathBuf = if let Some(raw_path) = str_arg(args, "file_path") {
                match runtime.config.validate_upload_path(raw_path) {
                    Ok(p) => p,
                    Err(e) => return ToolResult::err(e),
                }
            } else if let Some(b64) = str_arg(args, "content_base64") {
                let decoded = match B64.decode(b64.trim()) {
                    Ok(b) => b,
                    Err(e) => return ToolResult::err(format!("content_base64 không hợp lệ: {e}")),
                };
                if decoded.is_empty() {
                    return ToolResult::err("Tệp base64 rỗng (0 byte)");
                }
                if decoded.len() as u64 > runtime.config.max_upload_bytes {
                    return ToolResult::err(format!(
                        "Tệp base64 vượt quá giới hạn {} byte",
                        runtime.config.max_upload_bytes
                    ));
                }
                let raw_name = str_arg(args, "file_name").unwrap_or("attachment.bin");
                let safe_name = chat::resolve_attachment_file_name(Some(raw_name), raw_name, "");
                let nonce = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0);
                let tmp_dir = std::env::temp_dir().join(format!(
                    "ctdozlite-mcp-upload-{}-{nonce}",
                    std::process::id()
                ));
                let tmp_file = tmp_dir.join(&safe_name);
                let dir_clone = tmp_dir.clone();
                let file_clone = tmp_file.clone();
                let write_res = tokio::task::spawn_blocking(move || {
                    std::fs::create_dir_all(&dir_clone)?;
                    data_dir::write_private_atomic(&file_clone, &decoded)
                })
                .await;
                if let Err(e) = write_res.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}"))) {
                    let _ = std::fs::remove_dir_all(&tmp_dir);
                    return ToolResult::err(format!("Không tạo được tệp tạm để gửi: {e}"));
                }
                temp_dir_guard = Some(tmp_dir);
                tmp_file
            } else {
                return ToolResult::err("Cần cung cấp file_path hoặc content_base64");
            };

            let ctx = runtime.snapshot_session_context().await;
            let send_res =
                chat::send_attachment(&ctx.session, to_id, is_group, &target_path, caption).await;
            if let Some(ref tmp) = temp_dir_guard {
                let _ = std::fs::remove_dir_all(tmp);
            }

            match send_res {
                Ok((resp, cm)) => {
                    let mut sm = StoredMessage::from(&cm);
                    sm.thread_id = to_id.to_string();
                    let sm_clone = sm.clone();
                    let _ = runtime
                        .with_history_for_ctx(
                            &ctx,
                            HistoryAccess::WriteMessages,
                            move |store, _| {
                                let _ = store.upsert_thread(&StoredThread {
                                    thread_id: sm_clone.thread_id.clone(),
                                    name: sm_clone.thread_id.clone(),
                                    is_group,
                                    last_ts: sm_clone.ts,
                                    ..Default::default()
                                });
                                let _ = store.upsert_message(&sm_clone);
                                Ok(())
                            },
                        )
                        .await;
                    runtime.events.publish(
                        "message_sent",
                        Some(to_id.to_string()),
                        json!({
                            "msg_id": cm.id,
                            "thread_id": to_id,
                            "is_group": is_group,
                            "text": cm.text,
                            "link_url": cm.link_url,
                            "link_title": cm.link_title,
                        }),
                    );
                    ToolResult::ok_json(json!({
                        "ok": true,
                        "to_id": to_id,
                        "msg_id": cm.id,
                        "text": cm.text,
                        "file_url": cm.link_url,
                        "file_title": cm.link_title,
                        "response": resp,
                    }))
                }
                Err(e) => ToolResult::err(e.to_string()),
            }
        }
        "zalo_list_attachments" => {
            let thread_id = str_arg(args, "thread_id");
            let explicit_is_group = match args.get("is_group") {
                None | Some(Value::Null) => None,
                Some(Value::Bool(b)) => Some(*b),
                Some(_) => return ToolResult::err("Tham số is_group phải là boolean"),
            };
            if let Some(tid) = thread_id {
                if let Err(e) = runtime.config.check_thread_allowed(tid) {
                    return ToolResult::err(e);
                }
            }
            let ctx = runtime.snapshot_session_context().await;
            let bound_hint = if runtime.config.bound_thread.is_some() {
                match runtime.resolve_bound_thread_is_group_for_ctx(&ctx).await {
                    Ok(h) => h,
                    Err(e) => return ToolResult::err(e),
                }
            } else {
                None
            };
            let expected_is_group = if runtime.config.bound_thread.is_some() {
                let bound_is_explicit_group = runtime
                    .config
                    .bound_thread
                    .as_deref()
                    .is_some_and(is_group_thread_alias);
                let eff = explicit_is_group.unwrap_or_else(|| {
                    if thread_id.is_some_and(is_group_thread_alias) {
                        true
                    } else if bound_is_explicit_group {
                        false
                    } else {
                        bound_hint.unwrap_or(false)
                    }
                });
                if let Err(e) = runtime.config.check_thread_bound_typed_with_hint(
                    "zalo_list_attachments",
                    thread_id,
                    eff,
                    bound_hint,
                ) {
                    return ToolResult::err(e);
                }
                Some(eff)
            } else if thread_id.is_some_and(is_group_thread_alias) {
                if explicit_is_group == Some(false) {
                    return ToolResult::err("Tham số is_group=false xung đột với tiền tố group_");
                }
                Some(true)
            } else {
                explicit_is_group
            };
            let kind = str_arg(args, "kind").map(str::to_string);
            let limit = u64_arg(args, "limit", 50).clamp(1, 200) as usize;
            let offset = u64_arg(args, "offset", 0) as usize;
            if ctx.db_path.is_none() {
                return ToolResult::ok_json(json!({
                    "ok": true,
                    "count": 0,
                    "attachments": [],
                }));
            }
            let tid_owned = thread_id.map(str::to_string);
            let cfg = Arc::clone(&runtime.config);
            let res = runtime
                .with_history_for_ctx(&ctx, HistoryAccess::ReadMessages, move |store, _| {
                    store.list_attachments_scoped_typed(
                        tid_owned.as_deref(),
                        expected_is_group,
                        kind.as_deref(),
                        limit,
                        offset,
                        |tid, is_group| cfg.is_thread_allowed_typed(tid, is_group, bound_hint),
                    )
                })
                .await;
            match res {
                Ok(Some(list)) => ToolResult::ok_json(json!({
                    "ok": true,
                    "count": list.len(),
                    "attachments": list,
                })),
                Ok(None) => ToolResult::ok_json(json!({
                    "ok": true,
                    "count": 0,
                    "attachments": [],
                })),
                Err(e) => ToolResult::from_history_err(e, Some("Lỗi truy vấn tệp đính kèm")),
            }
        }
        "zalo_download_file" => {
            if let Err(e) = runtime.config.check_write_allowed("zalo_download_file") {
                return ToolResult::err(e);
            }
            let msg_id = str_arg(args, "msg_id");
            let mut target_url = str_arg(args, "url").map(str::to_string);
            let mut suggested_name = str_arg(args, "file_name").map(str::to_string);
            let return_image = bool_arg(args, "return_image", false);
            let include_base64 = bool_arg(args, "include_base64", false);
            let inline_consent: bool;

            if let Some(mid) = msg_id {
                let ctx = runtime.snapshot_session_context().await;
                if ctx.db_path.is_none() {
                    return ToolResult::err("Chưa đăng nhập phiên Zalo");
                }
                let mid_owned = mid.to_string();
                let loaded = match runtime
                    .with_history_for_ctx(&ctx, HistoryAccess::ReadMessages, move |st, _| {
                        let Some(sm) = st.get_message_by_id(&mid_owned)? else {
                            return Ok(None);
                        };
                        let allowed_read = crate::thread_script::privacy_allowed(st, &sm.thread_id);
                        let sm_is_group = st.get_thread_is_group(&sm.thread_id)?;
                        Ok(Some((sm, allowed_read, sm_is_group)))
                    })
                    .await
                {
                    Ok(res) => res.flatten(),
                    Err(e) => return ToolResult::from_history_err(e, None),
                };
                let Some((sm, allowed_read, sm_is_group_opt)) = loaded else {
                    return ToolResult::err(format!("Không tìm thấy tin nhắn {mid} trong lịch sử"));
                };
                let sm_is_group =
                    sm_is_group_opt.unwrap_or_else(|| is_group_thread_alias(&sm.thread_id));
                if let Err(e) = check_bound_thread_typed_for_ctx(
                    runtime,
                    &ctx,
                    "zalo_download_file",
                    Some(&sm.thread_id),
                    sm_is_group,
                )
                .await
                {
                    return ToolResult::err(e);
                }
                if let Err(e) = runtime.config.check_thread_allowed(&sm.thread_id) {
                    return ToolResult::err(e);
                }
                let att_opt = store::extract_attachment_info(&sm);
                let url_overridden = target_url.as_deref().is_some_and(|req_url| {
                    att_opt.as_ref().is_none_or(|att| {
                        att.url.trim().is_empty() || att.url.trim() != req_url.trim()
                    })
                });
                if url_overridden && runtime.config.bound_thread.is_some() {
                    return ToolResult::err(
                        "wrong_thread: zalo_download_file không cho phép ghi đè url khác tệp đính kèm trong chế độ bound",
                    );
                }
                inline_consent = !url_overridden && allowed_read;
                if let Some(att) = att_opt {
                    if target_url.is_none() && !att.url.is_empty() {
                        target_url = Some(att.url);
                    }
                    if suggested_name.is_none() {
                        suggested_name = Some(att.file_name);
                    }
                }
            } else if runtime.config.bound_thread.is_some() {
                return ToolResult::err(
                    "wrong_thread: zalo_download_file requires msg_id in bound mode",
                );
            } else {
                inline_consent = false;
            }

            let Some(url) = target_url.filter(|u| !u.is_empty()) else {
                return ToolResult::err(
                    "Thiếu URL tải tệp (không tìm thấy url trong tham số hoặc tin nhắn)",
                );
            };
            if let Err(e) = validate_download_url_static(&url) {
                return ToolResult::err(e);
            }
            let file_name = chat::resolve_attachment_file_name(
                suggested_name.as_deref(),
                suggested_name.as_deref().unwrap_or(""),
                &url,
            );
            let hook = runtime.download_hook.read().ok().and_then(|g| g.clone());
            let bytes = if let Some(h) = hook {
                match h(url.to_string()).await {
                    Ok(b) => {
                        if b.len() > runtime.config.max_download_bytes as usize {
                            return ToolResult::err(format!(
                                "Tải tệp thất bại: kích thước {} bytes vượt quá giới hạn {} bytes",
                                b.len(),
                                runtime.config.max_download_bytes
                            ));
                        }
                        b
                    }
                    Err(e) => return ToolResult::err(format!("Tải tệp thất bại: {e}")),
                }
            } else {
                let sess = { runtime.session.lock().await.clone() };
                match download_bytes_ssrf_safe(
                    &sess,
                    &url,
                    runtime.config.max_download_bytes as usize,
                )
                .await
                {
                    Ok(b) => b,
                    Err(e) => return ToolResult::err(e),
                }
            };

            let cfg = Arc::clone(&runtime.config);
            let fname_clone = file_name.clone();
            let bytes_clone = bytes.clone();
            let save_res = tokio::task::spawn_blocking(move || {
                cfg.write_unique_download_bytes(&fname_clone, &bytes_clone)
            })
            .await;

            let dest_path = match save_res {
                Ok(Ok(p)) => p,
                Ok(Err(e)) => return ToolResult::err(e),
                Err(e) => return ToolResult::err(format!("Lỗi tác vụ lưu tệp: {e}")),
            };

            let mime_opt = infer_mime_type(&file_name, &bytes);
            let mut payload = json!({
                "ok": true,
                "file_name": dest_path.file_name().and_then(|n| n.to_str()).unwrap_or(&file_name),
                "saved_path": dest_path.display().to_string(),
                "bytes": bytes.len(),
                "mime_type": mime_opt,
                "llm_read_attachments": inline_consent,
            });
            if !inline_consent && (include_base64 || return_image) {
                payload["inline_omitted_reason"] = json!(
                    "Quyền riêng tư (llm_read_attachments) đang tắt hoặc không có ngữ cảnh hội thoại; tệp chỉ được lưu vào đĩa"
                );
            }
            const MAX_INLINE_BYTES: usize = 4 * 1024 * 1024;
            if inline_consent && include_base64 && bytes.len() <= MAX_INLINE_BYTES {
                payload["base64"] = json!(B64.encode(&bytes));
            }
            if inline_consent && return_image && bytes.len() <= MAX_INLINE_BYTES {
                if let Some(mime) = mime_opt {
                    return ToolResult::ok_with_image(payload, B64.encode(&bytes), mime);
                }
            }
            ToolResult::ok_json(payload)
        }
        _ => ToolResult::err(format!("Unknown tool: {name}")),
    }
}

fn is_forbidden_ipv4(v4: std::net::Ipv4Addr) -> bool {
    let oct = v4.octets();
    v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_unspecified()
        || v4.is_broadcast()
        || v4.is_multicast()
        || v4.is_documentation()
        || oct[0] == 0
        || (oct[0] == 100 && (64..=127).contains(&oct[1]))
        || (oct[0] == 192 && oct[1] == 0 && oct[2] == 0)
        || (oct[0] == 198 && (18..=19).contains(&oct[1]))
        || oct[0] >= 240
}

/// Return `true` when `ip` targets loopback, RFC1918, link-local/metadata, CGNAT, ULA, or special-use ranges.
pub fn is_forbidden_ssrf_ip(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => is_forbidden_ipv4(v4),
        std::net::IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped().or_else(|| v6.to_ipv4()) {
                return is_forbidden_ipv4(mapped);
            }
            let segs = v6.segments();
            if segs[0] == 0x2002 {
                let embedded =
                    std::net::Ipv4Addr::from(((u32::from(segs[1])) << 16) | u32::from(segs[2]));
                if is_forbidden_ipv4(embedded) {
                    return true;
                }
            }
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (segs[0] & 0xfe00) == 0xfc00
                || (segs[0] & 0xffc0) == 0xfe80
                || (segs[0] & 0xffc0) == 0xfec0
                || (segs[0] == 0x2001 && segs[1] == 0x0db8)
                || (segs[0] == 0x0064
                    && segs[1] == 0xff9b
                    && segs[2] == 0
                    && segs[3] == 0
                    && segs[4] == 0
                    && segs[5] == 0)
                || (segs[0] == 0x0064 && segs[1] == 0xff9b && segs[2] == 0x0001)
        }
    }
}

/// Parse and statically validate an outbound download URL before any network resolution.
///
/// # Errors
/// Returns a Vietnamese error message when the scheme, credentials, hostname, or literal IP is disallowed.
pub fn validate_download_url_static(raw: &str) -> Result<reqwest::Url, String> {
    let parsed =
        reqwest::Url::parse(raw.trim()).map_err(|e| format!("URL tải tệp không hợp lệ: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("Chỉ hỗ trợ URL http:// hoặc https://".into());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("URL tải tệp không được chứa thông tin đăng nhập (userinfo)".into());
    }
    let Some(host_raw) = parsed.host_str() else {
        return Err("URL tải tệp thiếu tên máy chủ".into());
    };
    let host_clean = host_raw
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host_clean.is_empty() {
        return Err("URL tải tệp thiếu tên máy chủ hợp lệ".into());
    }
    if host_clean == "localhost"
        || host_clean.ends_with(".localhost")
        || host_clean.ends_with(".local")
        || host_clean.ends_with(".internal")
        || host_clean.ends_with(".home.arpa")
    {
        return Err(format!(
            "Từ chối URL nội bộ (SSRF protection): {host_clean}"
        ));
    }
    if let Ok(ip) = host_clean.parse::<std::net::IpAddr>() {
        if is_forbidden_ssrf_ip(ip) {
            return Err(format!(
                "Từ chối địa chỉ IP nội bộ/đặc biệt (SSRF protection): {ip}"
            ));
        }
    }
    Ok(parsed)
}

/// Return `true` only when `url` is HTTPS on a trusted Zalo CDN/app host eligible for cookies and Referer/Origin.
pub fn should_attach_zalo_download_auth(url: &reqwest::Url) -> bool {
    url.scheme() == "https"
        && url
            .host_str()
            .map(|h| h.trim_start_matches('[').trim_end_matches(']'))
            .is_some_and(crate::endpoints::is_zalo_trusted_host)
}

/// Resolve an HTTP `Location` header relative to `current` and apply full SSRF static validation.
///
/// # Errors
/// Returns a Vietnamese error message when the redirect target is missing, invalid, or points at an internal host/IP.
pub fn resolve_redirect_target(
    current: &reqwest::Url,
    location: &str,
) -> Result<reqwest::Url, String> {
    let loc = location.trim();
    if loc.is_empty() {
        return Err("Phản hồi chuyển hướng thiếu Location header".into());
    }
    let next = current
        .join(loc)
        .map_err(|e| format!("URL chuyển hướng không hợp lệ: {e}"))?;
    validate_download_url_static(next.as_str())
}

async fn download_bytes_ssrf_safe(
    session: &crate::session::Session,
    initial_url: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    const MAX_REDIRECTS: usize = 5;
    let mut current = validate_download_url_static(initial_url)?;

    for hop in 0..=MAX_REDIRECTS {
        let host_clean = current
            .host_str()
            .unwrap_or("")
            .trim()
            .trim_start_matches('[')
            .trim_end_matches(']')
            .trim_end_matches('.')
            .to_string();
        let port = current.port_or_known_default().unwrap_or(80);
        let resolve_pin = if host_clean.parse::<std::net::IpAddr>().is_ok() {
            None
        } else {
            let addrs: Vec<std::net::SocketAddr> = match tokio::time::timeout(
                std::time::Duration::from_secs(15),
                tokio::net::lookup_host((host_clean.as_str(), port)),
            )
            .await
            {
                Ok(Ok(iter)) => iter.collect(),
                Ok(Err(e)) => {
                    return Err(format!(
                        "Không phân giải được tên miền tải tệp ({host_clean}): {e}"
                    ));
                }
                Err(_) => {
                    return Err(format!("Quá thời gian phân giải DNS cho '{host_clean}'"));
                }
            };
            if addrs.is_empty() {
                return Err(format!("Không tìm thấy địa chỉ IP nào cho '{host_clean}'"));
            }
            for addr in &addrs {
                if is_forbidden_ssrf_ip(addr.ip()) {
                    return Err(format!(
                        "Từ chối tải tệp vì '{host_clean}' phân giải tới IP nội bộ/đặc biệt: {}",
                        addr.ip()
                    ));
                }
            }
            Some((host_clean.as_str(), addrs))
        };

        let include_auth = should_attach_zalo_download_auth(&current);
        let client = session
            .build_safe_download_client(
                include_auth,
                resolve_pin.as_ref().map(|(h, a)| (*h, a.as_slice())),
            )
            .map_err(|e| format!("Không tạo được HTTP client an toàn: {e}"))?;
        let resp = client
            .get(current.as_str())
            .send()
            .await
            .map_err(|e| format!("Không thể tải tệp: {e}"))?;

        if resp.status().is_redirection() {
            if hop >= MAX_REDIRECTS {
                return Err(format!(
                    "Quá số lần chuyển hướng tối đa ({MAX_REDIRECTS}) khi tải tệp"
                ));
            }
            let Some(loc_val) = resp.headers().get(reqwest::header::LOCATION) else {
                return Err("Phản hồi chuyển hướng thiếu Location header".into());
            };
            let loc_str = loc_val
                .to_str()
                .map_err(|_| "Location header chứa ký tự không hợp lệ".to_string())?;
            current = resolve_redirect_target(&current, loc_str)?;
            continue;
        }

        return media_resources::read_bounded_response(resp, max_bytes)
            .await
            .map_err(|e| format!("Tải tệp thất bại: {e}"));
    }

    Err(format!(
        "Quá số lần chuyển hướng tối đa ({MAX_REDIRECTS}) khi tải tệp"
    ))
}

async fn exec_search_tool(runtime: &Arc<McpRuntime>, name: &str, args: &Value) -> ToolResult {
    match name {
        "zalo_search_messages" => {
            if runtime.config.bound_thread.is_some() {
                return ToolResult::err(
                    "wrong_thread: global search disabled in bound mode (run unbound --mcp)",
                );
            }
            let thread_id = str_arg(args, "thread_id").map(str::to_string);
            if let Some(ref tid) = thread_id {
                if let Err(e) = runtime.config.check_thread_allowed(tid) {
                    return ToolResult::err(e);
                }
            }
            let filter = SearchFilter {
                query: str_arg(args, "query").unwrap_or("").to_string(),
                thread_id,
                sender: str_arg(args, "sender").map(str::to_string),
                msg_type: str_arg(args, "msg_type").map(str::to_string),
                is_outgoing: args.get("is_outgoing").and_then(Value::as_bool),
                from_ts: i64_arg(args, "from_ts"),
                to_ts: i64_arg(args, "to_ts"),
                diacritic_insensitive: bool_arg(args, "diacritic_insensitive", true),
                context_before: u64_arg(args, "context_before", 0).min(10) as usize,
                context_after: u64_arg(args, "context_after", 0).min(10) as usize,
                limit: u64_arg(args, "limit", 50).clamp(1, 200) as usize,
                offset: u64_arg(args, "offset", 0) as usize,
            };
            let q_echo = filter.query.clone();
            let ctx = runtime.snapshot_session_context().await;
            if ctx.db_path.is_none() {
                return ToolResult::ok_json(json!({
                    "query": q_echo,
                    "count": 0,
                    "results": [],
                }));
            }
            let cfg = Arc::clone(&runtime.config);
            let res = runtime
                .with_history_for_ctx(&ctx, HistoryAccess::ReadMessages, move |store, _| {
                    store.search_messages_filtered_scoped(&filter, |tid| cfg.is_thread_allowed(tid))
                })
                .await;
            match res {
                Ok(Some(hits)) => ToolResult::ok_json(json!({
                    "query": q_echo,
                    "count": hits.len(),
                    "results": hits,
                })),
                Ok(None) => ToolResult::ok_json(json!({
                    "query": q_echo,
                    "count": 0,
                    "results": [],
                })),
                Err(e) => ToolResult::from_history_err(e, None),
            }
        }
        _ => ToolResult::err(format!("Unknown tool: {name}")),
    }
}

async fn exec_automation_tool(runtime: &Arc<McpRuntime>, name: &str, args: &Value) -> ToolResult {
    match name {
        "zalo_schedule_message" => {
            if let Err(e) = runtime.config.check_write_allowed("zalo_schedule_message") {
                return ToolResult::err(e);
            }
            let raw_to = str_arg(args, "to_id");
            let is_group = resolve_is_group_arg(args, "is_group", raw_to);
            if let Err(e) =
                check_bound_thread_typed(runtime, "zalo_schedule_message", raw_to, is_group).await
            {
                return ToolResult::err(e);
            }
            let Some(to_id) = raw_to else {
                return ToolResult::err("Thiếu tham số bắt buộc: to_id");
            };
            if let Err(e) = runtime.config.check_thread_allowed(to_id) {
                return ToolResult::err(e);
            }
            let Some(text) = str_arg(args, "text") else {
                return ToolResult::err("Thiếu tham số bắt buộc: text");
            };
            let Some(when) = str_arg(args, "when") else {
                return ToolResult::err("Thiếu tham số bắt buộc: when");
            };
            let thread_name = str_arg(args, "thread_name").unwrap_or(to_id).to_string();
            let now_ts = login::unix_now();
            let deliver_at = match when.parse::<i64>() {
                Ok(ts) if ts > now_ts => ts,
                _ => match scheduler::parse_custom_schedule_input(when, now_ts) {
                    Ok(ts) => ts,
                    Err(e) => return ToolResult::err(e),
                },
            };
            if let Err(e) = scheduler::validate_scheduled_message(to_id, text, deliver_at, now_ts) {
                return ToolResult::err(e.to_string());
            }
            let ctx = runtime.snapshot_session_context().await;
            if ctx.db_path.is_none() {
                return ToolResult::err("Chưa đăng nhập phiên Zalo");
            }
            let to_owned = to_id.to_string();
            let text_owned = text.to_string();
            let res = runtime
                .with_history_for_ctx(&ctx, HistoryAccess::WriteScheduled, move |store, _| {
                    scheduler::insert_scheduled_message(
                        &store.conn,
                        &to_owned,
                        &thread_name,
                        is_group,
                        &text_owned,
                        deliver_at,
                        now_ts,
                    )
                })
                .await;
            match res {
                Ok(Some(item)) => {
                    runtime.events.publish(
                        "scheduled_updated",
                        Some(to_id.to_string()),
                        json!({
                            "id": item.id,
                            "is_group": item.is_group,
                            "status": "pending",
                        }),
                    );
                    ToolResult::ok_json(json!({ "ok": true, "scheduled": item }))
                }
                Ok(None) => ToolResult::err("Chưa đăng nhập phiên Zalo"),
                Err(e) => ToolResult::from_history_err(e, Some("Lỗi đặt lịch gửi tin")),
            }
        }
        "zalo_manage_scheduled" => {
            let Some(action) = str_arg(args, "action") else {
                return ToolResult::err("Thiếu tham số bắt buộc: action");
            };
            match action {
                "list" => {
                    let tid = str_arg(args, "thread_id").map(str::to_string);
                    let explicit_is_group = match args.get("is_group") {
                        None | Some(Value::Null) => None,
                        Some(Value::Bool(b)) => Some(*b),
                        Some(_) => return ToolResult::err("Tham số is_group phải là boolean"),
                    };
                    let ctx = runtime.snapshot_session_context().await;
                    let bound_hint = if runtime.config.bound_thread.is_some() {
                        match runtime.resolve_bound_thread_is_group_for_ctx(&ctx).await {
                            Ok(h) => h,
                            Err(e) => return ToolResult::err(e),
                        }
                    } else {
                        None
                    };
                    if let Some(ref t) = tid {
                        if let Err(e) = runtime.config.check_thread_allowed(t) {
                            return ToolResult::err(e);
                        }
                        if runtime.config.bound_thread.is_some() {
                            let bound_is_explicit_group = runtime
                                .config
                                .bound_thread
                                .as_deref()
                                .is_some_and(is_group_thread_alias);
                            let eff = explicit_is_group.unwrap_or_else(|| {
                                if is_group_thread_alias(t) {
                                    true
                                } else if bound_is_explicit_group {
                                    false
                                } else {
                                    bound_hint.unwrap_or(false)
                                }
                            });
                            if let Err(e) = runtime.config.check_thread_bound_typed_with_hint(
                                "zalo_manage_scheduled",
                                Some(t),
                                eff,
                                bound_hint,
                            ) {
                                return ToolResult::err(e);
                            }
                        }
                    }
                    let tid_query = tid.clone();
                    let res = runtime
                        .with_history_for_ctx(&ctx, HistoryAccess::ReadScheduled, move |st, _| {
                            scheduler::list_pending_scheduled_on(&st.conn, tid_query.as_deref())
                        })
                        .await;
                    match res {
                        Ok(Some(mut list)) => {
                            list.retain(|item| {
                                runtime.config.is_thread_allowed_typed(
                                    &item.thread_id,
                                    item.is_group,
                                    bound_hint,
                                ) && explicit_is_group.is_none_or(|g| item.is_group == g)
                            });
                            ToolResult::ok_json(json!({ "ok": true, "scheduled": list }))
                        }
                        Ok(None) => ToolResult::ok_json(json!({ "ok": true, "scheduled": [] })),
                        Err(e) if is_profile_access_denied_err(&e) => {
                            ToolResult::profile_access_denied()
                        }
                        Err(e) => ToolResult::operational_err(e.to_string()),
                    }
                }
                "cancel" => {
                    if let Err(e) = runtime
                        .config
                        .check_write_allowed("zalo_manage_scheduled:cancel")
                    {
                        return ToolResult::err(e);
                    }
                    let Some(id) = i64_arg(args, "id") else {
                        return ToolResult::err("Thiếu tham số bắt buộc: id");
                    };
                    let ctx = runtime.snapshot_session_context().await;
                    let bound_hint = if runtime.config.bound_thread.is_some() {
                        match runtime.resolve_bound_thread_is_group_for_ctx(&ctx).await {
                            Ok(h) => h,
                            Err(e) => return ToolResult::err(e),
                        }
                    } else {
                        None
                    };
                    if ctx.db_path.is_none() {
                        return ToolResult::err("Chưa đăng nhập phiên Zalo");
                    }
                    let cfg = Arc::clone(&runtime.config);
                    let res = runtime
                        .with_history_for_ctx(&ctx, HistoryAccess::WriteScheduled, move |st, _| {
                            let mut matched_is_group = false;
                            let outcome = scheduler::cancel_scheduled_message_scoped_typed_on(
                                &st.conn,
                                id,
                                |tid, is_grp| {
                                    let ok = cfg.is_thread_allowed_typed(tid, is_grp, bound_hint);
                                    if ok {
                                        matched_is_group = is_grp;
                                    }
                                    ok
                                },
                            )?;
                            Ok((outcome, matched_is_group))
                        })
                        .await;
                    match res {
                        Ok(Some((
                            scheduler::CancelScheduledOutcome::Cancelled(cancelled_tid),
                            cancelled_is_group,
                        ))) => {
                            runtime.events.publish(
                                "scheduled_updated",
                                Some(cancelled_tid),
                                json!({
                                    "id": id,
                                    "is_group": cancelled_is_group,
                                    "status": "cancelled",
                                }),
                            );
                            ToolResult::ok_json(json!({
                                "ok": true,
                                "id": id,
                                "cancelled": true,
                            }))
                        }
                        Ok(Some((
                            scheduler::CancelScheduledOutcome::NotFound
                            | scheduler::CancelScheduledOutcome::Disallowed(_),
                            _,
                        ))) => ToolResult::ok_json(json!({
                            "ok": true,
                            "id": id,
                            "cancelled": false,
                        })),
                        Ok(Some((scheduler::CancelScheduledOutcome::AlreadyInFlightOrSent, _))) => {
                            ToolResult::err(format!(
                                "Lịch hẹn {id} đang được gửi hoặc đã hoàn tất, không thể hủy"
                            ))
                        }
                        Ok(None) => ToolResult::err("Chưa đăng nhập phiên Zalo"),
                        Err(e) => ToolResult::from_history_err(e, Some("Lỗi hủy lịch hẹn")),
                    }
                }
                other => ToolResult::err(format!("Hành động lịch hẹn không hợp lệ: {other}")),
            }
        }
        "zalo_privacy" => {
            let Some(tid) = str_arg(args, "thread_id") else {
                return ToolResult::err("Thiếu tham số bắt buộc: thread_id");
            };
            if let Err(e) = runtime.config.check_thread_allowed(tid) {
                return ToolResult::err(e);
            }
            let explicit_is_group = match args.get("is_group") {
                None | Some(Value::Null) => None,
                Some(Value::Bool(b)) => Some(*b),
                Some(_) => return ToolResult::err("Tham số is_group phải là boolean"),
            };
            let action = str_arg(args, "action").unwrap_or("status");
            if matches!(action, "on" | "off") {
                if let Err(e) = runtime.config.check_write_allowed("zalo_privacy") {
                    return ToolResult::err(e);
                }
            }
            let ctx = runtime.snapshot_session_context().await;
            if ctx.db_path.is_none() {
                return ToolResult::err("Chưa đăng nhập phiên Zalo");
            }
            let bound_hint = if runtime.config.bound_thread.is_some() {
                match runtime.resolve_bound_thread_is_group_for_ctx(&ctx).await {
                    Ok(h) => h,
                    Err(e) => return ToolResult::err(e),
                }
            } else {
                None
            };
            let is_group = if runtime.config.bound_thread.is_some() {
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
                if let Err(e) = runtime.config.check_thread_bound_typed_with_hint(
                    "zalo_privacy",
                    Some(tid),
                    eff,
                    bound_hint,
                ) {
                    return ToolResult::err(e);
                }
                eff
            } else if is_group_thread_alias(tid) {
                if explicit_is_group == Some(false) {
                    return ToolResult::err("Tham số is_group=false xung đột với tiền tố group_");
                }
                true
            } else if let Some(b) = explicit_is_group {
                b
            } else {
                let tid_inf = tid.to_string();
                match runtime
                    .with_history_for_ctx(&ctx, HistoryAccess::ReadMessages, move |st, _| {
                        st.infer_unambiguous_thread_type(&tid_inf)
                    })
                    .await
                {
                    Ok(Some(crate::store::InferredThreadType::Direct))
                    | Ok(Some(crate::store::InferredThreadType::Unknown))
                    | Ok(None) => false,
                    Ok(Some(crate::store::InferredThreadType::Group)) => true,
                    Ok(Some(crate::store::InferredThreadType::Ambiguous)) => {
                        return ToolResult::err(format!(
                            "Hội thoại '{tid}' trùng ID giữa cá nhân và nhóm; vui lòng truyền rõ is_group (true/false)"
                        ));
                    }
                    Err(e) => return ToolResult::from_history_err(e, Some("Lỗi truy vấn SQLite")),
                }
            };
            let tid_owned = tid.to_string();
            let action_owned = action.to_string();
            let access = if matches!(action, "on" | "off") {
                HistoryAccess::WriteMessages
            } else {
                HistoryAccess::ReadMessages
            };
            let res = runtime
                .with_history_for_ctx(&ctx, access, move |st, _| -> anyhow::Result<Value> {
                    let storage_tid = st.canonical_storage_thread_id(&tid_owned, is_group)?;
                    match action_owned.as_str() {
                        "on" | "off" => {
                            let val = if action_owned == "on" {
                                "true"
                            } else {
                                "false"
                            };
                            st.thread_kv_set(&storage_tid, crate::thread_script::PRIVACY_KEY, val)?;
                            let _ = st.push_script_log(
                                &storage_tid,
                                "privacy",
                                "info",
                                &format!("MCP set llm_read_attachments={val}"),
                            );
                            Ok(json!({
                                "thread_id": storage_tid,
                                "is_group": is_group,
                                "llm_read_attachments": action_owned == "on",
                            }))
                        }
                        _ => {
                            let on = crate::thread_script::privacy_allowed(st, &storage_tid);
                            Ok(json!({
                                "thread_id": storage_tid,
                                "is_group": is_group,
                                "llm_read_attachments": on,
                            }))
                        }
                    }
                })
                .await;
            match res {
                Ok(Some(val)) => ToolResult::ok_json(val),
                Ok(None) => ToolResult::err("Chưa đăng nhập phiên Zalo"),
                Err(e) => ToolResult::from_history_err(e, Some("Lỗi cấu hình quyền riêng tư")),
            }
        }
        "zalo_configure_autoreply" => {
            if runtime.config.bound_thread.is_some() {
                return ToolResult::err(
                    "wrong_thread: autoreply is global-only (run unbound --mcp)",
                );
            }
            let ctx = runtime.snapshot_session_context().await;
            let rules_path = runtime.config.autoreply_rules_file_path_for_uin(&ctx.uin);
            let action = str_arg(args, "action").unwrap_or("list");
            match action {
                "list" => match tokio::task::spawn_blocking(move || {
                    load_autoreply_rules_strict_from(&rules_path)
                })
                .await
                {
                    Ok(Ok(rules)) => ToolResult::ok_json(json!({ "rules": rules })),
                    Ok(Err(e)) => ToolResult::err(format!("Lỗi đọc quy tắc auto-reply: {e}")),
                    Err(e) => ToolResult::err(format!("Lỗi tác vụ đọc auto-reply: {e}")),
                },
                "clear" => {
                    if let Err(e) = runtime
                        .config
                        .check_write_allowed("zalo_configure_autoreply:clear")
                    {
                        return ToolResult::err(e);
                    }
                    let res = tokio::task::spawn_blocking(move || {
                        replace_autoreply_rules_at(&rules_path, &[])
                    })
                    .await;
                    match res {
                        Ok(Ok(())) => {
                            runtime.events.publish(
                                "autoreply_updated",
                                None,
                                json!({ "action": "clear", "count": 0 }),
                            );
                            ToolResult::ok_json(json!({ "ok": true, "rules": [] }))
                        }
                        Ok(Err(e)) => ToolResult::err(e.to_string()),
                        Err(e) => ToolResult::err(format!("Lỗi xóa quy tắc auto-reply: {e}")),
                    }
                }
                "remove" => {
                    if let Err(e) = runtime
                        .config
                        .check_write_allowed("zalo_configure_autoreply:remove")
                    {
                        return ToolResult::err(e);
                    }
                    let Some(target_id) = str_arg(args, "id").map(str::to_string) else {
                        return ToolResult::err("Thiếu tham số bắt buộc: id");
                    };
                    let res = tokio::task::spawn_blocking(
                        move || -> anyhow::Result<(bool, Vec<AutoReplyRule>)> {
                            edit_autoreply_rules_at(&rules_path, |rules| {
                                let before = rules.len();
                                rules.retain(|r| r.id != target_id);
                                Ok((rules.len() != before, rules.clone()))
                            })
                        },
                    )
                    .await;
                    match res {
                        Ok(Ok((removed, rules))) => {
                            if removed {
                                runtime.events.publish(
                                    "autoreply_updated",
                                    None,
                                    json!({ "action": "remove", "count": rules.len() }),
                                );
                            }
                            ToolResult::ok_json(json!({
                                "ok": true,
                                "removed": removed,
                                "rules": rules,
                            }))
                        }
                        Ok(Err(e)) => ToolResult::err(e.to_string()),
                        Err(e) => ToolResult::err(format!("Lỗi xóa quy tắc auto-reply: {e}")),
                    }
                }
                "add" => {
                    if let Err(e) = runtime
                        .config
                        .check_write_allowed("zalo_configure_autoreply:add")
                    {
                        return ToolResult::err(e);
                    }
                    let kw = str_arg(args, "keyword").unwrap_or("").to_string();
                    let reply = str_arg(args, "reply_text").unwrap_or("").to_string();
                    let match_mode = str_arg(args, "match_mode")
                        .unwrap_or("contains")
                        .to_string();
                    let scope = str_arg(args, "scope").unwrap_or("all").to_string();
                    let enabled = bool_arg(args, "enabled", true);
                    let custom_id = str_arg(args, "id").map(str::to_string);
                    let candidate = AutoReplyRule {
                        id: custom_id.clone().unwrap_or_else(|| "probe".into()),
                        keyword: kw,
                        match_mode,
                        reply_text: reply,
                        enabled,
                        scope,
                    };
                    if let Err(e) = validate_autoreply_rule(&candidate) {
                        return ToolResult::err(e);
                    }
                    let res = tokio::task::spawn_blocking(
                        move || -> anyhow::Result<Vec<AutoReplyRule>> {
                            edit_autoreply_rules_at(&rules_path, |rules| {
                                let id = if let Some(cid) = custom_id {
                                    if rules.iter().any(|r| r.id == cid) {
                                        anyhow::bail!("ID quy tắc auto-reply '{cid}' đã tồn tại");
                                    }
                                    cid
                                } else {
                                    let ts = login::unix_now();
                                    loop {
                                        let seq = AUTOREPLY_SEQ.fetch_add(1, Ordering::Relaxed);
                                        let gen_id = format!("rule_{ts}_{seq}");
                                        if !rules.iter().any(|r| r.id == gen_id) {
                                            break gen_id;
                                        }
                                    }
                                };
                                let mut rule = candidate;
                                rule.id = id;
                                rules.push(rule);
                                Ok(rules.clone())
                            })
                        },
                    )
                    .await;
                    match res {
                        Ok(Ok(rules)) => {
                            runtime.events.publish(
                                "autoreply_updated",
                                None,
                                json!({ "action": "add", "count": rules.len() }),
                            );
                            ToolResult::ok_json(json!({ "ok": true, "rules": rules }))
                        }
                        Ok(Err(e)) => ToolResult::err(e.to_string()),
                        Err(e) => ToolResult::err(format!("Lỗi lưu quy tắc auto-reply: {e}")),
                    }
                }
                other => ToolResult::err(format!("Unsupported action: {other}")),
            }
        }
        _ => ToolResult::err(format!("Unknown tool: {name}")),
    }
}

async fn exec_call_tool(runtime: &Arc<McpRuntime>, name: &str, args: &Value) -> ToolResult {
    match name {
        "zalo_call_start" => {
            if let Err(e) = runtime.config.check_write_allowed("zalo_call_start") {
                return ToolResult::err(e);
            }
            if runtime.config.single_request {
                return ToolResult::err(
                    "Không thể bắt đầu cuộc gọi ở chế độ single-request; hãy dùng MCP server hoặc REST liên tục",
                );
            }
            let raw_partner = str_arg(args, "partner_id");
            let is_group = resolve_is_group_arg(args, "is_group", raw_partner);
            if let Err(e) =
                check_bound_thread_typed(runtime, "zalo_call_start", raw_partner, is_group).await
            {
                return ToolResult::err(e);
            }
            let Some(partner_id) = raw_partner else {
                return ToolResult::err("Thiếu tham số bắt buộc: partner_id");
            };
            if let Err(e) = runtime.config.check_thread_allowed(partner_id) {
                return ToolResult::err(e);
            }
            let partner_name = str_arg(args, "partner_name").unwrap_or(partner_id);
            let is_video = bool_arg(args, "is_video", false);
            if let Err(e) = call::ensure_call_target_allowed(partner_id, partner_name, is_group) {
                return ToolResult::err(e.to_string());
            }
            if !call::call_target_allowed(partner_id, partner_name, is_group) {
                return ToolResult::err("Đối tượng cuộc gọi không hợp lệ");
            }
            if runtime.call_bridge.snapshot().await.is_some() {
                return ToolResult::err("Đã có cuộc gọi khác đang hoạt động");
            }
            let dial_id = runtime.call_bridge.reserve_dial_id();
            {
                let mut cs = match runtime.call_state.write() {
                    Ok(g) => g,
                    Err(_) => {
                        runtime.call_bridge.release_reserved_dial_id(dial_id);
                        return ToolResult::err("Lỗi đồng bộ trạng thái cuộc gọi");
                    }
                };
                if cs.state != "free" || cs.call_id.is_some() || cs.pending_dial_id.is_some() {
                    drop(cs);
                    runtime.call_bridge.release_reserved_dial_id(dial_id);
                    return ToolResult::err("Đã có cuộc gọi hoặc yêu cầu quay số đang xử lý");
                }
                cs.state = "calling".into();
                cs.call_id = None;
                cs.pending_dial_id = Some(dial_id);
                cs.partner_id = Some(partner_id.to_string());
                cs.partner_name = Some(partner_name.to_string());
                cs.is_video = is_video;
                cs.is_group = is_group;
                cs.mic_on = true;
                cs.cam_on = is_video;
                cs.started_at_ms = Some(super::runtime::unix_now_ms());
                cs.last_reject_code = None;
                cs.last_reject_reason = None;
            }
            if let Some(va) = args.get("virtual_audio_only").and_then(Value::as_bool) {
                media::set_virtual_audio_only(va);
            }
            let dial_id = match runtime
                .call_bridge
                .make_call_with_reserved_id(
                    dial_id,
                    partner_id,
                    partner_name,
                    None,
                    is_video,
                    is_group,
                )
                .await
            {
                Ok(id) => id,
                Err(crate::call::MakeCallAckError::Rejected(msg)) => {
                    runtime.call_bridge.release_reserved_dial_id(dial_id);
                    if let Ok(mut cs) = runtime.call_state.write() {
                        if cs.state == "calling"
                            && cs.call_id.is_none()
                            && cs.pending_dial_id == Some(dial_id)
                            && cs.partner_id.as_deref() == Some(partner_id)
                        {
                            cs.state = "free".into();
                            cs.pending_dial_id = None;
                            cs.partner_id = None;
                            cs.partner_name = None;
                            cs.is_video = false;
                            cs.is_group = false;
                            cs.cam_on = false;
                            cs.started_at_ms = None;
                        }
                    }
                    return ToolResult::err(msg);
                }
                Err(crate::call::MakeCallAckError::TimedOut(msg)) => {
                    let cancelled = runtime
                        .call_bridge
                        .cancel_dial_ack(dial_id)
                        .await
                        .unwrap_or(false);
                    if cancelled {
                        runtime.call_bridge.release_reserved_dial_id(dial_id);
                        if let Ok(mut cs) = runtime.call_state.write() {
                            if cs.state == "calling"
                                && cs.call_id.is_none()
                                && cs.pending_dial_id == Some(dial_id)
                                && cs.partner_id.as_deref() == Some(partner_id)
                            {
                                cs.state = "free".into();
                                cs.pending_dial_id = None;
                                cs.partner_id = None;
                                cs.partner_name = None;
                                cs.is_video = false;
                                cs.is_group = false;
                                cs.cam_on = false;
                                cs.started_at_ms = None;
                            }
                        }
                    }
                    return ToolResult::err(msg);
                }
            };
            if let Ok(mut cs) = runtime.call_state.write() {
                if cs.state == "calling"
                    && cs.call_id.is_none()
                    && cs.pending_dial_id == Some(dial_id)
                    && cs.partner_id.as_deref() == Some(partner_id)
                {
                    cs.pending_dial_id = Some(dial_id);
                }
            }
            if let Ok(mut frames) = runtime.video_frames.write() {
                frames.clear();
            }
            ToolResult::ok_json(json!({
                "ok": true,
                "state": "calling",
                "dial_id": dial_id,
                "partner_id": partner_id,
                "partner_name": partner_name,
                "is_video": is_video,
                "is_group": is_group,
                "virtual_audio_only": media::is_virtual_audio_only(),
            }))
        }
        "zalo_call_answer" => {
            if let Err(e) = runtime.config.check_write_allowed("zalo_call_answer") {
                return ToolResult::err(e);
            }
            let call_id = match authorize_active_call(runtime, "zalo_call_answer").await {
                Ok(Some(cid)) => cid,
                Ok(None) => return ToolResult::err("Không có cuộc gọi đến nào đang chờ trả lời"),
                Err(e) => return ToolResult::err(e),
            };
            let Some(accept) = args.get("accept").and_then(Value::as_bool) else {
                return ToolResult::err("Thiếu tham số bắt buộc: accept");
            };
            let cam_start_off = bool_arg(args, "cam_start_off", false);
            if let Some(va) = args.get("virtual_audio_only").and_then(Value::as_bool) {
                media::set_virtual_audio_only(va);
            }
            match runtime
                .call_bridge
                .answer_call_for_ack(call_id, accept, cam_start_off)
                .await
            {
                Ok(call::AnswerCallOutcome::Completed) => ToolResult::ok_json(json!({
                    "ok": true,
                    "call_id": call_id,
                    "accepted": accept,
                    "cam_start_off": cam_start_off,
                    "virtual_audio_only": media::is_virtual_audio_only(),
                })),
                Ok(call::AnswerCallOutcome::Pending(msg)) => ToolResult::ok_json(json!({
                    "ok": true,
                    "pending": true,
                    "status": "pending",
                    "call_id": call_id,
                    "accepted": accept,
                    "cam_start_off": cam_start_off,
                    "virtual_audio_only": media::is_virtual_audio_only(),
                    "message": msg,
                })),
                Err(e) => ToolResult::err(e),
            }
        }
        "zalo_call_end" => {
            if let Err(e) = runtime.config.check_write_allowed("zalo_call_end") {
                return ToolResult::err(e);
            }
            let call_id_opt = match authorize_active_call(runtime, "zalo_call_end").await {
                Ok(cid_opt) => cid_opt,
                Err(e) => return ToolResult::err(e),
            };
            let pending_dial_id = runtime
                .call_state
                .read()
                .ok()
                .and_then(|cs| cs.pending_dial_id);
            let ended_cid = if let Some(cid) = call_id_opt {
                match runtime.call_bridge.end_call_for_ack(cid).await {
                    Ok(true) => Some(cid),
                    Ok(false) => {
                        return ToolResult::err(format!(
                            "Không tìm thấy cuộc gọi khớp call_id={cid} để kết thúc"
                        ));
                    }
                    Err(e) => return ToolResult::err(e),
                }
            } else if let Some(dial_id) = pending_dial_id {
                match runtime.call_bridge.cancel_dial_ack(dial_id).await {
                    Ok(true) => None,
                    Ok(false) => match authorize_active_call(runtime, "zalo_call_end").await {
                        Ok(Some(cid)) => match runtime.call_bridge.end_call_for_ack(cid).await {
                            Ok(true) => Some(cid),
                            Ok(false) => {
                                return ToolResult::err(
                                    "Không thể hủy quay số hoặc kết thúc cuộc gọi hiện tại",
                                );
                            }
                            Err(e) => return ToolResult::err(e),
                        },
                        Ok(None) => {
                            return ToolResult::err(format!(
                                "Không tìm thấy phiên quay số dial_id={dial_id} đang chờ để hủy"
                            ));
                        }
                        Err(e) => return ToolResult::err(e),
                    },
                    Err(e) => return ToolResult::err(e),
                }
            } else {
                return ToolResult::err("Không có cuộc gọi hoặc phiên quay số nào đang hoạt động");
            };
            if let Ok(mut frames) = runtime.video_frames.write() {
                if let Some(cid) = ended_cid {
                    frames.retain(|_, f| f.call_id != Some(cid));
                } else {
                    frames.clear();
                }
            }
            if let Ok(mut cs) = runtime.call_state.write() {
                if (ended_cid.is_some() && cs.call_id == ended_cid)
                    || (ended_cid.is_none() && cs.pending_dial_id == pending_dial_id)
                {
                    cs.state = "free".into();
                    cs.call_id = None;
                    cs.pending_dial_id = None;
                    cs.partner_id = None;
                    cs.partner_name = None;
                    cs.is_video = false;
                    cs.is_group = false;
                    cs.cam_on = false;
                    cs.started_at_ms = None;
                }
            }
            ToolResult::ok_json(json!({ "ok": true, "state": "free" }))
        }
        "zalo_call_status" => {
            let bound_hint = if runtime.config.bound_thread.is_some() {
                match runtime.resolve_bound_thread_is_group().await {
                    Ok(h) => h,
                    Err(e) => return ToolResult::err(e),
                }
            } else {
                None
            };
            let live = runtime.call_bridge.snapshot().await;
            let (state, live, frame_keys, call_redacted) =
                runtime.filtered_call_view_redacted_with_hint(live, bound_hint);
            let active_cid = live.as_ref().map(|s| s.call_id).or(state.call_id);
            let (rec_active, rec_ms) = media::call_audio_recording_status_for_call(active_cid);
            let export_summary = media::failed_rx_export_summary();
            let mut failed_exports = Vec::new();
            for item in &export_summary.retained {
                if is_recording_meta_authorized(
                    runtime,
                    "zalo_call_status",
                    item.thread_id.as_deref(),
                    item.is_group,
                )
                .await
                {
                    failed_exports.push(json!({
                        "call_id": item.call_id,
                        "thread_id": item.thread_id,
                        "is_group": item.is_group,
                        "duration_ms": item.duration_ms,
                    }));
                }
            }
            let mut evicted_failed_exports = Vec::new();
            for item in &export_summary.evicted {
                if is_recording_meta_authorized(
                    runtime,
                    "zalo_call_status",
                    item.thread_id.as_deref(),
                    item.is_group,
                )
                .await
                {
                    evicted_failed_exports.push(json!({
                        "call_id": item.call_id,
                        "thread_id": item.thread_id,
                        "is_group": item.is_group,
                    }));
                }
            }
            let restricted =
                runtime.config.bound_thread.is_some() || runtime.config.allowed_threads.is_some();
            let mut audio_json = json!({
                "mic_level_permille": media::mic_level_permille(),
                "mic_gain_percent": media::mic_gain_percent(),
                "is_remote_speaking": if call_redacted { false } else { media::is_remote_speaking() },
                "tx_queue_ms": if call_redacted { 0 } else { media::call_audio_queue_ms() },
                "rx_recording": rec_active,
                "rx_recorded_ms": rec_ms,
                "virtual_audio_only": media::is_virtual_audio_only(),
                "failed_exports": failed_exports,
                "evicted_failed_exports": evicted_failed_exports,
            });
            if !restricted {
                audio_json["global_failed_exports_ms"] = json!(export_summary.total_retained_ms);
            }
            ToolResult::ok_json(json!({
                "ok": true,
                "call_state": state,
                "active_call": live,
                "audio": audio_json,
                "video": {
                    "ffmpeg_available": media::is_ffmpeg_available(),
                    "virtual_video_source": media::virtual_video_source(),
                    "available_frames": frame_keys,
                }
            }))
        }
        "zalo_call_set_media" => {
            if let Err(e) = runtime.config.check_write_allowed("zalo_call_set_media") {
                return ToolResult::err(e);
            }
            let authorized_cid = match authorize_active_call(runtime, "zalo_call_set_media").await {
                Ok(cid_opt) => cid_opt,
                Err(e) => return ToolResult::err(e),
            };
            let has_media_toggle =
                args.get("is_on_mic").is_some() || args.get("is_on_cam").is_some();
            let toggle_cid = if has_media_toggle {
                match authorized_cid {
                    Some(cid) => Some(cid),
                    None => {
                        return ToolResult::err(
                            "Không có cuộc gọi đang hoạt động (call_id) để điều chỉnh mic/camera",
                        );
                    }
                }
            } else {
                None
            };
            if let Some(gain) = args.get("mic_gain_percent").and_then(Value::as_u64) {
                media::set_mic_gain_percent(gain as u32);
            }
            if let Some(mic_dev) = args.get("mic_device").and_then(Value::as_str) {
                media::set_selected_mic_device(mic_dev);
            }
            if let Some(cam_dev) = args.get("camera_device").and_then(Value::as_str) {
                media::set_selected_camera_device(cam_dev);
            }
            if let Some(va) = args.get("virtual_audio_only").and_then(Value::as_bool) {
                media::set_virtual_audio_only(va);
            }
            if let Some(vv) = args.get("virtual_video_path").and_then(Value::as_str) {
                let trimmed = vv.trim();
                if trimmed.is_empty() {
                    media::set_virtual_video_source(None);
                } else {
                    match runtime.config.validate_upload_path(trimmed) {
                        Ok(canon) => {
                            let s_path = canon.display().to_string();
                            media::set_virtual_video_source(Some(&s_path));
                        }
                        Err(e) => return ToolResult::err(e),
                    }
                }
            }
            let (is_on_mic, is_on_cam) = if let Some(cid) = toggle_cid {
                let req_mic = args.get("is_on_mic").and_then(Value::as_bool);
                let req_cam = args.get("is_on_cam").and_then(Value::as_bool);
                match runtime
                    .call_bridge
                    .set_media_state_for_ack(Some(cid), req_mic, req_cam)
                    .await
                {
                    Ok(Some((eff_mic, eff_cam))) => {
                        runtime.record_acked_media_state(cid, eff_mic, eff_cam);
                        (eff_mic, eff_cam)
                    }
                    Ok(None) => {
                        return ToolResult::err(format!(
                            "Cuộc gọi call_id={cid} không còn khớp cuộc gọi đang hoạt động"
                        ));
                    }
                    Err(e) => return ToolResult::err(e),
                }
            } else {
                match runtime.call_state.read() {
                    Ok(cs) => (cs.mic_on, cs.cam_on),
                    Err(_) => return ToolResult::err("Lỗi đồng bộ trạng thái media"),
                }
            };
            ToolResult::ok_json(json!({
                "ok": true,
                "is_on_mic": is_on_mic,
                "is_on_cam": is_on_cam,
                "mic_gain_percent": media::mic_gain_percent(),
                "selected_mic_device": media::selected_mic_device(),
                "selected_camera_device": media::selected_camera_device(),
                "virtual_audio_only": media::is_virtual_audio_only(),
                "virtual_video_source": media::virtual_video_source(),
            }))
        }
        "zalo_call_list_devices" => {
            let refresh = bool_arg(args, "refresh", false);
            let (mics, cams, cpal_in, cpal_out, ffmpeg_ok) =
                tokio::task::spawn_blocking(move || {
                    let (mics, cams) = media::list_media_devices(refresh);
                    let cpal_in = audio::list_input_devices().unwrap_or_default();
                    let cpal_out = audio::list_output_devices().unwrap_or_default();
                    let ffmpeg_ok = media::is_ffmpeg_available();
                    (mics, cams, cpal_in, cpal_out, ffmpeg_ok)
                })
                .await
                .unwrap_or_default();
            ToolResult::ok_json(json!({
                "ok": true,
                "microphones": mics,
                "cameras": cams,
                "cpal_inputs": cpal_in,
                "cpal_outputs": cpal_out,
                "ffmpeg_available": ffmpeg_ok,
            }))
        }
        "zalo_call_send_audio" => {
            if let Err(e) = runtime.config.check_write_allowed("zalo_call_send_audio") {
                return ToolResult::err(e);
            }
            let authorized_cid = match authorize_active_call(runtime, "zalo_call_send_audio").await
            {
                Ok(Some(cid)) => cid,
                Ok(None) => {
                    return ToolResult::err("Không có cuộc gọi nào đang hoạt động để phát âm thanh")
                }
                Err(e) => return ToolResult::err(e),
            };
            let Some(action) = str_arg(args, "action") else {
                return ToolResult::err("Thiếu tham số bắt buộc: action");
            };
            match action {
                "clear" => {
                    if let Err(e) = media::clear_call_audio_queue_for_call(authorized_cid) {
                        return ToolResult::err(e.to_string());
                    }
                    ToolResult::ok_json(json!({
                        "ok": true,
                        "action": "clear",
                        "tx_queue_ms": 0,
                    }))
                }
                "play" => {
                    if let Some(raw_path) = str_arg(args, "file_path") {
                        let valid_path = match runtime.config.validate_upload_path(raw_path) {
                            Ok(p) => p,
                            Err(e) => return ToolResult::err(e),
                        };
                        let res = tokio::task::spawn_blocking(move || {
                            media::enqueue_call_audio_file_for_call(authorized_cid, &valid_path)
                        })
                        .await;
                        match res {
                            Ok(Ok(ms)) => ToolResult::ok_json(json!({
                                "ok": true,
                                "enqueued_ms": ms,
                                "tx_queue_ms": media::call_audio_queue_ms(),
                            })),
                            Ok(Err(e)) => ToolResult::err(e.to_string()),
                            Err(e) => ToolResult::err(format!("Lỗi nạp âm thanh: {e}")),
                        }
                    } else if let Some(b64) = str_arg(args, "audio_base64") {
                        let decoded = match B64.decode(b64.trim()) {
                            Ok(b) => b,
                            Err(e) => {
                                return ToolResult::err(format!("audio_base64 không hợp lệ: {e}"))
                            }
                        };
                        if decoded.len() as u64 > runtime.config.max_upload_bytes {
                            return ToolResult::err("Dữ liệu âm thanh base64 vượt quá giới hạn");
                        }
                        let res = tokio::task::spawn_blocking(move || -> anyhow::Result<u64> {
                            let pcm = if decoded.len() >= 12
                                && &decoded[0..4] == b"RIFF"
                                && &decoded[8..12] == b"WAVE"
                            {
                                media::decode_wav_bytes_to_pcm_16k(&decoded)?
                            } else {
                                let nonce = std::time::SystemTime::now()
                                    .duration_since(std::time::UNIX_EPOCH)
                                    .map(|d| d.as_nanos())
                                    .unwrap_or(0);
                                let tmp = std::env::temp_dir().join(format!(
                                    "ctdozlite-mcp-aud-{}-{nonce}.bin",
                                    std::process::id()
                                ));
                                data_dir::write_private_atomic(&tmp, &decoded)?;
                                let out = media::decode_audio_file_to_pcm_16k(&tmp);
                                let _ = std::fs::remove_file(&tmp);
                                out?
                            };
                            let accepted =
                                media::enqueue_call_audio_pcm_for_call(authorized_cid, &pcm)?;
                            Ok((accepted as u64 * 1000) / 16_000)
                        })
                        .await;
                        match res {
                            Ok(Ok(ms)) => ToolResult::ok_json(json!({
                                "ok": true,
                                "enqueued_ms": ms,
                                "tx_queue_ms": media::call_audio_queue_ms(),
                            })),
                            Ok(Err(e)) => ToolResult::err(e.to_string()),
                            Err(e) => ToolResult::err(format!("Lỗi giải mã âm thanh base64: {e}")),
                        }
                    } else {
                        ToolResult::err(
                            "Cần cung cấp file_path hoặc audio_base64 khi action='play'",
                        )
                    }
                }
                other => ToolResult::err(format!("Hành động âm thanh không hỗ trợ: {other}")),
            }
        }
        "zalo_call_record_audio" => {
            let Some(action) = str_arg(args, "action") else {
                return ToolResult::err("Thiếu tham số bắt buộc: action");
            };
            match action {
                "status" => {
                    let active_cid =
                        match authorize_active_call_with_meta(runtime, "zalo_call_record_audio")
                            .await
                        {
                            Ok(meta) => meta.map(|(cid, _, _)| cid),
                            Err(e) => return ToolResult::err(e),
                        };
                    let (active, ms) = media::call_audio_recording_status_for_call(active_cid);
                    let export_summary = media::failed_rx_export_summary();
                    let mut failed_exports = Vec::new();
                    for item in &export_summary.retained {
                        if is_recording_meta_authorized(
                            runtime,
                            "zalo_call_record_audio",
                            item.thread_id.as_deref(),
                            item.is_group,
                        )
                        .await
                        {
                            failed_exports.push(json!({
                                "call_id": item.call_id,
                                "thread_id": item.thread_id,
                                "is_group": item.is_group,
                                "duration_ms": item.duration_ms,
                            }));
                        }
                    }
                    let mut evicted_failed_exports = Vec::new();
                    for item in &export_summary.evicted {
                        if is_recording_meta_authorized(
                            runtime,
                            "zalo_call_record_audio",
                            item.thread_id.as_deref(),
                            item.is_group,
                        )
                        .await
                        {
                            evicted_failed_exports.push(json!({
                                "call_id": item.call_id,
                                "thread_id": item.thread_id,
                                "is_group": item.is_group,
                            }));
                        }
                    }
                    let restricted = runtime.config.bound_thread.is_some()
                        || runtime.config.allowed_threads.is_some();
                    let mut resp = json!({
                        "ok": true,
                        "recording": active,
                        "duration_ms": ms,
                        "failed_exports": failed_exports,
                        "evicted_failed_exports": evicted_failed_exports,
                    });
                    if !restricted {
                        resp["global_failed_exports_ms"] = json!(export_summary.total_retained_ms);
                    }
                    ToolResult::ok_json(resp)
                }
                "start" => {
                    if let Err(e) = runtime
                        .config
                        .check_write_allowed("zalo_call_record_audio:start")
                    {
                        return ToolResult::err(e);
                    }
                    let (cid, tid, is_group) =
                        match authorize_active_call_with_meta(runtime, "zalo_call_record_audio")
                            .await
                        {
                            Ok(Some(meta)) => meta,
                            Ok(None) => {
                                return ToolResult::err(
                                    "Không có cuộc gọi được phép đang hoạt động để ghi âm",
                                );
                            }
                            Err(e) => return ToolResult::err(e),
                        };
                    if let Err(e) = media::start_call_audio_recording_for_call(cid, tid, is_group) {
                        return ToolResult::err(e.to_string());
                    }
                    ToolResult::ok_json(json!({
                        "ok": true,
                        "call_id": cid,
                        "recording": true,
                        "duration_ms": 0,
                    }))
                }
                "snapshot" | "stop" => {
                    if let Err(e) = runtime
                        .config
                        .check_write_allowed("zalo_call_record_audio:save")
                    {
                        return ToolResult::err(e);
                    }
                    let meta =
                        match authorize_active_call_with_meta(runtime, "zalo_call_record_audio")
                            .await
                        {
                            Ok(m) => m,
                            Err(e) => return ToolResult::err(e),
                        };
                    if meta.is_none()
                        && (runtime.config.bound_thread.is_some()
                            || runtime.config.allowed_threads.is_some())
                    {
                        return ToolResult::err(
                            "Không có cuộc gọi được phép đang hoạt động để ghi âm trong phạm vi hiện tại",
                        );
                    }
                    let (expected_cid, tid, is_group) = match meta {
                        Some((cid, tid, is_group)) => (Some(cid), tid, is_group),
                        None => (None, None, false),
                    };
                    let default_name = format!("call_recording_{}.wav", login::unix_now());
                    let fname = str_arg(args, "file_name")
                        .unwrap_or(&default_name)
                        .to_string();
                    let clear = bool_arg(args, "clear", false);
                    let include_b64 = bool_arg(args, "include_base64", false);
                    let is_stop = action == "stop";
                    let cfg = Arc::clone(&runtime.config);

                    let res = tokio::task::spawn_blocking(
                        move || -> Result<(media::RecordedAudioInfo, Option<String>), String> {
                            let (dest, mut file) = cfg.create_unique_download_file(&fname)?;
                            let info =
                                match media::write_call_audio_recording_to_file_for_call_with_meta(
                                    expected_cid,
                                    tid,
                                    is_group,
                                    &mut file,
                                    &dest,
                                    clear,
                                    is_stop,
                                ) {
                                    Ok(info) => info,
                                    Err(e) => {
                                        drop(file);
                                        let _ = std::fs::remove_file(&dest);
                                        return Err(e.to_string());
                                    }
                                };
                            let b64 = if include_b64 && info.bytes <= 4 * 1024 * 1024 {
                                std::fs::read(&dest).ok().map(|b| B64.encode(b))
                            } else {
                                None
                            };
                            Ok((info, b64))
                        },
                    )
                    .await;

                    match res {
                        Ok(Ok((info, b64_opt))) => {
                            let mut payload = json!({
                                "ok": true,
                                "action": action,
                                "recording": !is_stop && media::call_audio_recording_status_for_call(expected_cid).0,
                                "file": info,
                            });
                            if let Some(b64) = b64_opt {
                                payload["audio_base64"] = json!(b64);
                            }
                            ToolResult::ok_json(payload)
                        }
                        Ok(Err(e)) => ToolResult::err(e),
                        Err(e) => ToolResult::err(format!("Lỗi lưu tệp ghi âm: {e}")),
                    }
                }
                "retry" => {
                    if let Err(e) = runtime
                        .config
                        .check_write_allowed("zalo_call_record_audio:retry")
                    {
                        return ToolResult::err(e);
                    }
                    let req_cid = i64_arg(args, "call_id");
                    let bound_hint = match runtime.resolve_bound_thread_is_group().await {
                        Ok(hint) => hint,
                        Err(e) => return ToolResult::err(e),
                    };
                    let default_name = match req_cid {
                        Some(cid) => {
                            format!("call_recording_{cid}_{}.wav", login::unix_now())
                        }
                        None => format!("call_recording_retry_{}.wav", login::unix_now()),
                    };
                    let fname = str_arg(args, "file_name")
                        .unwrap_or(&default_name)
                        .to_string();
                    let include_b64 = bool_arg(args, "include_base64", false);
                    let cfg = Arc::clone(&runtime.config);

                    let res = tokio::task::spawn_blocking(
                        move || -> Result<(media::RecordedAudioInfo, Option<i64>, Option<String>), String> {
                            let (dest, mut file) = cfg.create_unique_download_file(&fname)?;
                            let cfg_auth = Arc::clone(&cfg);
                            let (info, exported_cid) =
                                match media::retry_failed_call_audio_export_to_file_checked(
                                    req_cid,
                                    &mut file,
                                    &dest,
                                    |tid_opt, is_grp| {
                                        is_recording_meta_authorized_sync(
                                            &cfg_auth,
                                            "zalo_call_record_audio:retry",
                                            bound_hint,
                                            tid_opt,
                                            is_grp,
                                        )
                                    },
                                ) {
                                    Ok(res) => res,
                                    Err(e) => {
                                        drop(file);
                                        let _ = std::fs::remove_file(&dest);
                                        return Err(e.to_string());
                                    }
                                };
                            let b64 = if include_b64 && info.bytes <= 4 * 1024 * 1024 {
                                std::fs::read(&dest).ok().map(|b| B64.encode(b))
                            } else {
                                None
                            };
                            Ok((info, exported_cid, b64))
                        },
                    )
                    .await;

                    match res {
                        Ok(Ok((info, exported_cid, b64_opt))) => {
                            let mut payload = json!({
                                "ok": true,
                                "action": "retry",
                                "call_id": exported_cid,
                                "recording": media::call_audio_recording_status_for_call(exported_cid).0,
                                "file": info,
                            });
                            if let Some(b64) = b64_opt {
                                payload["audio_base64"] = json!(b64);
                            }
                            ToolResult::ok_json(payload)
                        }
                        Ok(Err(e)) => ToolResult::err(e),
                        Err(e) => ToolResult::err(format!("Lỗi xuất lại tệp ghi âm: {e}")),
                    }
                }
                other => ToolResult::err(format!("Hành động ghi âm không hỗ trợ: {other}")),
            }
        }
        "zalo_call_capture_frame" => {
            let save_to_disk = bool_arg(args, "save_to_disk", false);
            if save_to_disk {
                if let Err(e) = runtime
                    .config
                    .check_write_allowed("zalo_call_capture_frame")
                {
                    return ToolResult::err(e);
                }
            }
            let expected_cid = match authorize_active_call(runtime, "zalo_call_capture_frame").await
            {
                Ok(Some(cid)) => cid,
                Ok(None) => {
                    return ToolResult::err(
                        "Không có cuộc gọi nào đang hoạt động để chụp khung hình",
                    )
                }
                Err(e) => return ToolResult::err(e),
            };
            let source = str_arg(args, "source").unwrap_or("remote");
            let frame_key = match source {
                "remote" => "call_remote_video",
                "remote_1" => "call_remote_video_1",
                "local" => "call_local_video",
                other => return ToolResult::err(format!("Nguồn video không hợp lệ: {other}")),
            };
            let allowed_cids: Vec<i64> = match runtime.call_bridge.snapshot().await {
                Some(live) if live.call_id == expected_cid && !live.leg_call_ids.is_empty() => {
                    let mut cids = live.leg_call_ids;
                    if !cids.contains(&expected_cid) {
                        cids.push(expected_cid);
                    }
                    cids
                }
                _ => vec![expected_cid],
            };
            let started_ms = runtime
                .call_state
                .read()
                .ok()
                .and_then(|cs| cs.started_at_ms);
            let frame_opt = runtime
                .video_frames
                .read()
                .ok()
                .and_then(|m| m.get(frame_key).cloned())
                .filter(|f| {
                    f.call_id.is_some_and(|cid| allowed_cids.contains(&cid))
                        && started_ms.is_none_or(|start| f.captured_at_ms >= start)
                });
            let Some(frame) = frame_opt else {
                return ToolResult::err(format!(
                    "Chưa có khung hình video nào cho '{source}' (ffmpeg_available={})",
                    media::is_ffmpeg_available()
                ));
            };
            let default_name = format!("{frame_key}_{}.png", frame.captured_at_unix);
            let fname = str_arg(args, "file_name")
                .unwrap_or(&default_name)
                .to_string();
            let cfg = Arc::clone(&runtime.config);

            let width = frame.width;
            let height = frame.height;
            let captured_at = frame.captured_at_unix;
            let frame_cid = frame.call_id.unwrap_or(expected_cid);
            let encode_res = tokio::task::spawn_blocking(
                move || -> Result<(String, Option<String>, usize), String> {
                    let mut png_bytes = Vec::new();
                    let encoder = image::codecs::png::PngEncoder::new(&mut png_bytes);
                    encoder
                        .write_image(
                            &frame.rgba,
                            frame.width as u32,
                            frame.height as u32,
                            image::ExtendedColorType::Rgba8,
                        )
                        .map_err(|e| format!("Lỗi nén PNG: {e}"))?;
                    let saved = if save_to_disk {
                        let dest = cfg.write_unique_download_bytes(&fname, &png_bytes)?;
                        Some(dest.display().to_string())
                    } else {
                        None
                    };
                    let len = png_bytes.len();
                    Ok((B64.encode(png_bytes), saved, len))
                },
            )
            .await;

            match encode_res {
                Ok(Ok((b64, saved_path, bytes_len))) => ToolResult::ok_with_image(
                    json!({
                        "ok": true,
                        "call_id": frame_cid,
                        "source": source,
                        "width": width,
                        "height": height,
                        "captured_at_unix": captured_at,
                        "bytes": bytes_len,
                        "saved_path": saved_path,
                    }),
                    b64,
                    "image/png",
                ),
                Ok(Err(e)) => ToolResult::err(e),
                Err(e) => ToolResult::err(format!("Lỗi xử lý khung hình: {e}")),
            }
        }
        _ => ToolResult::err(format!("Unknown tool: {name}")),
    }
}
