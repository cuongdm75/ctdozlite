# Hướng dẫn MCP Server & REST API cho AI Agent (`ctdozlite`)

`ctdozlite` tích hợp sẵn một máy chủ **Model Context Protocol (MCP)** hoàn chỉnh bằng Pure-Rust, hỗ trợ cả **stdio JSON-RPC 2.0** (`--mcp`, kèm chế độ khóa từng hội thoại `--thread <ID>`) và **Streamable HTTP / SSE / Local REST API** (`--api-port <PORT>` + `--api-only`). AI Agent (Claude Desktop, Cursor, Claude Code hoặc agent tự xây dựng) có thể sử dụng đầy đủ chức năng Zalo: đăng nhập QR, đọc/nhận/gửi tin nhắn thời gian thực, tìm kiếm tiếng Việt không dấu kèm ngữ cảnh, gửi/tải tệp và hình ảnh (có MCP image vision với bảo vệ SSRF/sandbox), gọi thoại/video (phát TTS, thu âm STT, chụp khung hình PNG), hẹn giờ và auto-reply theo từng tài khoản — đồng thời tuân thủ khóa ứng dụng (**App Lock**).

---

## 1. Tổng quan kiến trúc

```
  AI Agent (Claude Desktop / Cursor / Claude Code / Custom Agent)
       │
       ├──[Stdio JSON-RPC 2.0]──► ctdozlite --mcp [--thread <THREAD_ID>] [--data-dir ...]
       │     (stdout: chỉ JSON-RPC thuần; toàn bộ log đi qua stderr)
       │
       └──[HTTP / Streamable HTTP / SSE / REST 127.0.0.1:<PORT>]
             CTDOZLITE_API_TOKEN=... ctdozlite --api-port 17890 --api-only
             ├── POST/DELETE /mcp, /api/v1/mcp      (JSON-RPC 2.0 + CSPRNG Mcp-Session-Id)
             ├── GET /mcp, /api/v1/mcp/events       (Server-Sent Events thời gian thực)
             └── /api/v1/*                          (REST endpoints cho tích hợp HTTP)
                    │
                    ▼
             McpRuntime (Headless Pure-Rust, tách biệt hoàn toàn khỏi lớp GUI)
             ├── Session & Zalo WebSocket (zpw_ws) + Long-Poll Control (lp_control)
             ├── SQLite MessageStore (WAL mode, tìm kiếm không dấu, tệp đính kèm, thread KV)
             ├── Scheduler & Auto-Reply (tách theo tài khoản: accounts/<uin>_autoreply_rules.json)
             ├── App Lock Guard (app_lock.json + GUI lock state)
             └── McpEventBus (ring buffer 1000 sự kiện + wake-up bus + Guardrails)
```

---

## 2. Cấu hình nhanh cho AI Clients

### Claude Desktop (`claude_desktop_config.json`)

```json
{
  "mcpServers": {
    "ctdozlite": {
      "command": "/duong/dan/toi/ctdozlite",
      "args": [
        "--data-dir",
        "/duong/dan/du/lieu/ctdozlite",
        "--mcp"
      ]
    }
  }
}
```

### Cursor (`.cursor/mcp.json`)

```json
{
  "mcpServers": {
    "zalo-ctdozlite": {
      "command": "/duong/dan/toi/ctdozlite",
      "args": [
        "--data-dir",
        "/duong/dan/du/lieu/ctdozlite",
        "--mcp",
        "--mcp-download-dir",
        "/tmp/zalo_ai_downloads"
      ]
    }
  }
}
```

### Claude Code (`claude mcp add`)

```bash
claude mcp add ctdozlite -- /duong/dan/toi/ctdozlite --data-dir ~/.local/share/ctdozlite --mcp
```

Để giới hạn phạm vi hội thoại của phiên MCP vào một `thread_id` duy nhất:

```bash
ctdozlite --data-dir ~/.local/share/ctdozlite --mcp --thread <THREAD_ID>
```

> **Lưu ý về `--thread <THREAD_ID>`:** Cờ này khóa toàn bộ tool/resource/prompt nhắm tới hội thoại, kết bạn (`zalo_manage_friend`, `zalo_get_user_status`), tải tệp theo tin nhắn, tìm kiếm toàn cục (`zalo_search_messages`, `zalo_find_user_by_phone`), quản lý tài khoản (`zalo_accounts`), đăng nhập QR (`zalo_login_qr_start`, `zalo_login_qr_complete`) và auto-reply vào đúng hội thoại đó (so khớp có phân biệt kiểu cá nhân/nhóm `is_group` và chuẩn hóa `g<ID>` / `group_<ID>`). Các công cụ cấp trạng thái/chẩn đoán (`zalo_status`, `zalo_validate_session`, tìm sticker) vẫn khả dụng trừ khi bật thêm `--mcp-read-only` hoặc khi App Lock đang khóa.

> **Lưu ý đăng nhập ban đầu:** Nếu chưa có `session.json` trong `--data-dir`, AI Agent có thể gọi trực tiếp công cụ `zalo_login_qr_start` (trả về ảnh QR chuẩn MCP để quét trên điện thoại) rồi gọi `zalo_login_qr_complete`, hoặc người dùng đăng nhập trước một lần bằng `ctdozlite --data-dir <DIR> --tui --qr`. Khi bật `--mcp-read-only` hoặc `--thread <ID>`, cả hai công cụ đăng nhập QR đều bị chặn — hãy đăng nhập trước khi bật chế độ giới hạn.

---

## 3. Chế độ HTTP, Streamable HTTP (`/mcp`) & SSE

Chạy máy chủ headless độc lập trên `127.0.0.1` (**bắt buộc đặt `--api-port <PORT>` hoặc `CTDOZLITE_API_PORT` cùng `CTDOZLITE_API_TOKEN`** trước khi khởi chạy, nếu thiếu server sẽ từ chối khởi động):

```bash
export CTDOZLITE_API_TOKEN="mat-khau-api-cua-ban"
ctdozlite --data-dir ~/.local/share/ctdozlite --api-port 17890 --api-only
```

- **Streamable HTTP (`POST /mcp`, `POST /api/v1/mcp`, `DELETE /mcp`):** Yêu cầu `initialize` trước để nhận header `Mcp-Session-Id` ngẫu nhiên (CSPRNG 48 ký tự hex) theo từng phiên; các request `POST`/`GET`/`DELETE /mcp` tiếp theo bắt buộc kèm `Mcp-Session-Id` hợp lệ (`400`/`404` nếu thiếu hoặc không tồn tại); notification trả mã `202 Accepted`; `DELETE /mcp` thu hồi phiên (`204 No Content`) và tự ngắt luồng SSE đang mở của phiên đó.
- **SSE (`GET /mcp`, `GET /api/v1/mcp/events`):** Đẩy sự kiện thời gian thực (`notifications/zalo/event` kèm `notifications/resources/updated` cho các URI đã `resources/subscribe`) và heartbeat `: keepalive` mỗi 15 giây.
- **Thực thi App Lock (`app_lock.json` & khóa GUI):** Khi ứng dụng đang bị khóa (hoặc tệp `app_lock.json` bị hỏng), mọi tool/resource/subscription/prompt MCP trả về lỗi JSON-RPC `-32001`, mọi route REST trả về `423 Locked`, SSE từ chối mở mới với `423` (và tự ngắt các luồng SSE đang chạy nếu App Lock kích hoạt giữa chừng), đồng thời scheduler & auto-reply tạm dừng.
- **Bảo vệ DNS rebinding, `Origin` & HTTP parser nghiêm ngặt:** Từ chối ngay mọi request có header `Host` không thuộc `127.0.0.1`, `localhost` hoặc `[::1]` với cổng hợp lệ (`403`), từ chối `Origin` không phải `http(s)://localhost|127.0.0.1|[::1][:port]` (`403`), từ chối `Transfer-Encoding` (`501`), từ chối byte điều khiển/CR-LF trần/obs-fold/trùng lặp header nhạy cảm (`400`). Preflight `OPTIONS` hợp lệ trả `204` trước bước Bearer (không phát `Mcp-Session-Id`).
- **Xác thực Bearer Token:** Bắt buộc qua biến môi trường `CTDOZLITE_API_TOKEN` (không rỗng); mọi endpoint HTTP (trừ `OPTIONS`) yêu cầu `Authorization: Bearer <token>` với so sánh constant-time (`401 Unauthorized` nếu sai/thiếu).
- **Local REST API (`/api/v1/*`):**
  - `GET /health`, `GET /api/v1/status`, `GET /api/v1/health`
  - `GET /api/v1/threads`, `GET /api/v1/threads/{id}/messages` *(mặc định `limit=100` nếu bỏ trống)*
  - `GET /api/v1/search?q=...`
  - `POST /api/v1/messages/send` (hoặc `/api/v1/send`)
  - `POST /api/v1/files/send`, `GET /api/v1/attachments`, `POST /api/v1/files/download`
  - `GET /api/v1/events` *(hỗ trợ `?since_cursor=...&timeout_ms=...`; trả về `next_cursor` an toàn để phân trang)*
  - `GET /api/v1/calls/status`, `POST /api/v1/calls/start`, `POST /api/v1/calls/answer`, `POST /api/v1/calls/end`
  - `POST /api/v1/messages/schedule`, `GET /api/v1/scheduled`, `DELETE /api/v1/scheduled/{id}`
  - `GET/POST/DELETE /api/v1/autoreply` *(lưu riêng theo từng UIN tại `accounts/<uin>_autoreply_rules.json`)*, `GET/POST /api/v1/export` *(truyền `thread_id` + `format=json|md` + `limit` — mặc định `500`, tối đa `5000` tin nhắn mới nhất, không hỗ trợ phân trang lịch sử hay gắn cờ cắt bớt nên không dùng làm bản sao lưu đầy đủ cho hội thoại >5.000 tin; để xuất cấp tài khoản, hãy bỏ qua `thread_id` (ví dụ `GET /api/v1/export`) hoặc truyền `"thread_id": null` trong JSON body — không truyền `?thread_id=` hay chuỗi rỗng vì sẽ trả về `400`; khi đó endpoint xuất tối đa 50 hội thoại gần nhất kèm tối đa 50 tin nhắn mới nhất cho mỗi hội thoại, lịch hẹn chờ và auto-reply — không gồm toàn bộ lịch sử tin nhắn; khi bật `--thread`, xuất cấp tài khoản lọc danh sách hội thoại và tin hẹn chờ về đúng hội thoại đã gắn và luôn trả về mảng `autoreply_rules` rỗng ngay cả khi có rule trên đĩa)*

---

## 4. Cờ CLI & Biến môi trường bảo mật (Guardrails)

Mặc định các thao tác ghi vào hội thoại có thể chạy trừ khi bật `--mcp-read-only`, nhưng đọc tệp cục bộ qua `--mcp-upload-dir` mặc định **khóa an toàn (fail-closed)**. Khi chạy tự động hoặc cấp quyền cho agent bên ngoài, hãy cấu hình rõ các lớp bảo vệ sau:

| Cờ CLI | Biến môi trường | Mặc định | Tác dụng |
|---|---|---|---|
| `--mcp` | — | Tắt | Chạy MCP JSON-RPC 2.0 qua `stdin`/`stdout` (toàn bộ log đẩy sang `stderr`) |
| `--thread <ID>` | — | Không giới hạn | Giới hạn phạm vi `--mcp` vào một `thread_id` có kiểm tra kiểu `is_group` (tắt tìm kiếm toàn cục, tra cứu SĐT, `zalo_accounts`, QR login, auto-reply; ẩn/lọc sự kiện và trạng thái cuộc gọi khác hội thoại) |
| `--mcp-no-bg-sync` | `CTDOZLITE_MCP_NO_BG_SYNC` | `false` | Tắt vòng đồng bộ nền WebSocket/VoIP/polling/scheduler khi chạy headless (`--mcp` / `--api-only`) |
| `--api-port <PORT>` | `CTDOZLITE_API_PORT` | Tắt | Mở HTTP REST + Streamable HTTP (`/mcp`) + SSE tại `127.0.0.1:<PORT>` |
| `--api-only` | — | Tắt | Chạy chế độ daemon headless không mở GUI/TUI, kích hoạt đồng bộ nền WebSocket/VoIP/Scheduler |
| `--mcp-read-only` | `CTDOZLITE_MCP_READ_ONLY` | `false` | Chặn toàn bộ thao tác ghi/gọi/đồng bộ mạng (`zalo_send_*`, `zalo_get_messages(sync_remote=true)`, `zalo_sync_messages`, `zalo_download_file`, `zalo_call_start`/`answer`/`end`/`set_media`/`send_audio`/`record_audio(start\|snapshot\|stop\|retry)`, `zalo_call_capture_frame(save_to_disk=true)`, hẹn giờ, auto-reply, quyền riêng tư, xóa/thu hồi) |
| `--mcp-allow-threads <CSV>` | `CTDOZLITE_MCP_ALLOW_THREADS` | Không giới hạn | Giới hạn danh sách `thread_id` được phép đọc/ghi/gọi/tìm kiếm (chuẩn hóa `g123` / `group_123` theo `is_group`; từ chối chuỗi rỗng) |
| `--mcp-download-dir <PATH>` | `CTDOZLITE_MCP_DOWNLOAD_DIR` | `~/Downloads/Zalo Received Files` | Thư mục sandbox bắt buộc cho tải tệp (`zalo_download_file` chặn SSRF IP nội bộ/loopback/metadata, không tự follow redirect, chỉ gắn cookie/Referer cho host Zalo HTTPS tin cậy), ảnh chụp `zalo_call_capture_frame(save_to_disk=true)` và tệp WAV `zalo_call_record_audio` |
| `--mcp-upload-dir <PATHS>` | `CTDOZLITE_MCP_UPLOAD_DIRS` | **Rỗng (Fail-closed)** | Danh sách thư mục gốc được phép đọc `file_path` cho `zalo_send_file`, `zalo_call_send_audio(file_path)` và `virtual_video_path` (Windows tách bằng `;`, POSIX tách bằng `,`; mặc định từ chối mọi `file_path`; luôn chặn `session.json`, `accounts/`, `*.db*`, `app_lock.json`, `*autoreply_rules*.json`; decoder FFmpeg ép `-protocol_whitelist file`) |
| — | `CTDOZLITE_API_TOKEN` | Bắt buộc cho HTTP | Token Bearer bắt buộc trên máy chủ HTTP REST/MCP/SSE |

---

## 5. Danh mục 41 MCP Tools

### Phiên & Tài khoản (5 tools)
| Tool | Mô tả |
|---|---|
| `zalo_status` | Trạng thái đăng nhập, số lượng hội thoại SQLite, lịch hẹn chờ và cấu hình guardrails (gồm `app_locked`) |
| `zalo_validate_session` | Kiểm tra phiên trực tiếp với máy chủ Zalo (`valid` / `expired` / `unreachable`) |
| `zalo_login_qr_start` | Tạo mã QR đăng nhập mới và trả ảnh PNG qua MCP `image` content block *(bị tắt khi `--thread` hoặc `--mcp-read-only`)* |
| `zalo_login_qr_complete` | Chờ người dùng quét & xác nhận QR để lưu `session.json` *(bị tắt khi `--thread` hoặc `--mcp-read-only`)* |
| `zalo_accounts` | Liệt kê tài khoản đã lưu hoặc chuyển đổi tài khoản đang hoạt động (`list` / `switch`; bị tắt khi `--thread`) |

### Hội thoại, Bạn bè & Nhóm (7 tools)
| Tool | Mô tả |
|---|---|
| `zalo_list_threads` | Liệt kê/lọc hội thoại cá nhân, nhóm, Cloud; hỗ trợ tìm không dấu và làm mới |
| `zalo_list_friends` | Liệt kê danh bạ bạn bè và tìm theo tên/ID không dấu |
| `zalo_list_groups` | Liệt kê các nhóm Zalo đang tham gia |
| `zalo_get_group_info` | Xem chi tiết nhóm (trưởng/phó nhóm, số thành viên, danh sách UID) |
| `zalo_find_user_by_phone` | Tìm tài khoản Zalo theo số điện thoại |
| `zalo_get_user_status` | Kiểm tra trạng thái kết bạn và hoạt động trực tuyến gần đây |
| `zalo_manage_friend` | Gửi, chấp nhận, từ chối hoặc hủy lời mời kết bạn |

### Đọc Tin Nhắn & Sự Kiện Thời Gian Thực (5 tools)
| Tool | Mô tả |
|---|---|
| `zalo_get_messages` | Đọc cửa sổ tin nhắn theo `before_ts`/`after_ts`, tùy chọn đồng bộ `sync_remote` *(yêu cầu quyền ghi)* và đính kèm metadata tệp |
| `zalo_sync_messages` | Kéo tin nhắn mới toàn cục hoặc đồng bộ lịch sử sâu hơn cho một hội thoại cụ thể *(yêu cầu quyền ghi)* |
| `zalo_get_events` | Đọc các sự kiện mới từ bộ đệm vòng theo con trỏ `since_cursor` (kèm `next_cursor`) |
| `zalo_wait_for_events` | Long-poll không bận chờ tới khi có tin nhắn mới / sự kiện mới (tối đa 30 giây) |
| `zalo_manage_thread` | Ghim, tắt thông báo, ẩn, đánh dấu đã xem/chưa đọc, gửi trạng thái đang gõ hoặc xóa hội thoại |

### Gửi & Quản Lý Tin Nhắn (7 tools)
| Tool | Mô tả |
|---|---|
| `zalo_send_message` | Gửi tin nhắn văn bản, trả lời trích dẫn (`reply_to_msg_id`) hoặc kèm liên kết (`link_url`) |
| `zalo_forward_message` | Chuyển tiếp tin nhắn hoặc sticker từ lịch sử sang hội thoại khác |
| `zalo_react_message` | Thả cảm xúc (`👍`, `❤️`, `😆`, `😮`, `😢`, `😠`) vào tin nhắn |
| `zalo_recall_message` | Thu hồi tin nhắn đã gửi |
| `zalo_delete_message` | Xóa tin nhắn phía tôi (máy chủ và/hoặc SQLite cục bộ) |
| `zalo_search_stickers` | Tìm sticker Zalo theo từ khóa tiếng Việt, tiếng Anh hoặc emoji |
| `zalo_send_sticker` | Gửi sticker theo `sticker_id` và `cate_id` |

### Tập Tin & Đa Phương Tiện (3 tools)
| Tool | Mô tả |
|---|---|
| `zalo_send_file` | Gửi ảnh, video hoặc tập tin bất kỳ từ `file_path` *(yêu cầu `--mcp-upload-dir`)* hoặc `content_base64` |
| `zalo_list_attachments` | Liệt kê ảnh, tài liệu, video, tin nhắn thoại và liên kết đã nhận/gửi trong SQLite |
| `zalo_download_file` | Tải tệp/ảnh vào thư mục sandbox với bảo vệ SSRF/redirect *(yêu cầu quyền ghi)*; chỉ trả `base64` / khối `image` cho AI Vision khi hội thoại bật `zalo_privacy` |

### Tìm Kiếm Nâng Cao (1 tool)
| Tool | Mô tả |
|---|---|
| `zalo_search_messages` | Tìm kiếm toàn văn **tiếng Việt không dấu** (cả nội dung, người gửi, tên tệp), lọc `thread_id`/`sender`/`msg_type`/`is_outgoing`/`from_ts`/`to_ts`, kèm ngữ cảnh `context_before`/`context_after` và phân trang |

### Cuộc Gọi Thoại / Video & AI Media I/O (9 tools)
| Tool | Mô tả |
|---|---|
| `zalo_call_start` | Bắt đầu cuộc gọi thoại hoặc video (1-1 hoặc nhóm), hỗ trợ `virtual_audio_only=true` chạy headless |
| `zalo_call_answer` | Nghe máy hoặc từ chối cuộc gọi đến (`accept=true/false`, `virtual_audio_only`) |
| `zalo_call_end` | Kết thúc hoặc hủy cuộc gọi hiện tại |
| `zalo_call_status` | Trạng thái cuộc gọi, độ dài hàng đợi phát TTS (`tx_queue_ms`), bộ đệm ghi STT và các luồng video sẵn có |
| `zalo_call_set_media` | Bật/tắt mic/camera, chỉnh gain, đổi thiết bị, bật/tắt `virtual_audio_only`, đặt nguồn camera ảo `virtual_video_path` *(yêu cầu `--mcp-upload-dir`)* |
| `zalo_call_list_devices` | Liệt kê thiết bị mic/loa/camera hệ thống và trạng thái `ffmpeg` |
| `zalo_call_send_audio` | Xếp hàng phát tệp WAV/`file_path` *(yêu cầu `--mcp-upload-dir`)* hoặc `audio_base64` từ TTS vào luồng thoại đi của cuộc gọi (`play` / `clear`) |
| `zalo_call_record_audio` | Thu âm thanh nhận từ đầu bên kia ra WAV 16 kHz mono cho STT (`start` / `snapshot` / `stop` / `retry` / `status`) |
| `zalo_call_capture_frame` | Chụp khung hình video `remote`/`remote_1`/`local` dạng PNG (trả khối MCP `image`, tùy chọn `save_to_disk=true` yêu cầu quyền ghi) |

### Tự Động Hóa & Quyền Riêng Tư (4 tools)
| Tool | Mô tả |
|---|---|
| `zalo_schedule_message` | Hẹn giờ gửi tin nhắn (`+15m`, `+2h`, `HH:MM`, `YYYY-MM-DD HH:MM`, Unix timestamp) |
| `zalo_manage_scheduled` | Xem danh sách (`list`) hoặc hủy (`cancel`) tin nhắn đang chờ gửi |
| `zalo_privacy` | Xem (`status`) hoặc bật/tắt (`on` / `off`) quyền cho LLM đọc ảnh/file của từng hội thoại (mặc định tắt) |
| `zalo_configure_autoreply` | Quản lý quy tắc tự động trả lời theo từ khóa (`list` / `add` / `remove` / `clear`, tách riêng theo UIN) |

---

## 6. MCP Resources, Resource Templates & Prompts

### Resources tĩnh (`resources/list`) & Subscriptions
- `zalo://status` — Trạng thái đăng nhập, DB, cuộc gọi, guardrails
- `zalo://threads` — Danh sách hội thoại đã lưu (mảng JSON; trả `[]` khi chưa đăng nhập)
- `zalo://inbox/events` — Bộ đệm sự kiện gần nhất
- `zalo://calls/active` — Trạng thái cuộc gọi và hàng đợi âm thanh/hình ảnh AI
- `zalo://scheduled` — Tin nhắn hẹn giờ đang chờ
- `zalo://autoreply` — Quy tắc tự động trả lời *(không khả dụng khi bật `--thread <ID>`)*

Hỗ trợ `resources/subscribe` và `resources/unsubscribe` cho cả **stdio** lẫn **SSE (`GET /mcp`)**; server sẽ phát `notifications/resources/updated` khi nhận sự kiện tương ứng (`zalo://status`, `zalo://threads`, `zalo://threads/{id}/*`, `zalo://inbox/events`, `zalo://calls/active`, `zalo://scheduled` và `zalo://autoreply`).

### Resource Templates (`resources/templates/list`)
- `zalo://threads/{thread_id}/messages` — Đọc lịch sử tin nhắn hội thoại `thread_id`
- `zalo://threads/{thread_id}/attachments` — Liệt kê tệp đính kèm của hội thoại `thread_id`

### Prompts dựng sẵn (`prompts/list`, `prompts/get`)
- `zalo_summarize_thread` (`thread_id`, `limit`) — Tóm tắt nội dung & việc cần làm từ ngữ cảnh hội thoại
- `zalo_draft_reply` (`thread_id`, `tone`, `goal`) — Soạn 2 phương án phản hồi để duyệt trước khi gửi
- `zalo_search_and_answer` (`query`, `thread_id`) — Tra cứu lịch sử tin nhắn và tổng hợp câu trả lời có trích dẫn
- `zalo_triage_unread` (`max_threads`) — Phân loại mức độ ưu tiên các hội thoại chưa đọc

---

## 7. Hướng dẫn AI Voice & Video Call (Headless Workflow)

`ctdozlite` cho phép AI Agent thực hiện cuộc gọi Zalo mà **không cần card âm thanh vật lý hay webcam thật** (phù hợp môi trường server / container Linux):

1. **Khởi tạo / Nhận cuộc gọi ở chế độ âm thanh ảo:**
   - Gọi `zalo_call_start` với `virtual_audio_only: true` (hoặc `zalo_call_answer` khi nhận sự kiện `call_incoming` từ `zalo_wait_for_events` / SSE).
   - Hệ thống vẫn chạy đầy đủ vòng lặp RTP/SRTP/Opus 20ms trên nhịp đồng hồ chuẩn mà không lỗi nếu thiếu thiết bị `cpal`.
2. **Phát lời nói AI (TTS -> Zalo Call):**
   - AI TTS xuất âm thanh (khuyến nghị định dạng WAV PCM 16 kHz mono; định dạng WAV tần số/kênh khác được giải mã và resample bằng Pure-Rust với kiểm tra giới hạn header/chunk, các codec khác như MP3/OGG cần `ffmpeg` với `-protocol_whitelist file` và timeout 30s).
   - Gọi `zalo_call_send_audio` với `action: "play"` và `file_path` *(chỉ trong thư mục cho phép bởi `--mcp-upload-dir`)* hoặc `audio_base64`. Âm thanh được trộn mượt mà vào luồng Opus gửi đi.
3. **Nghe người dùng nói (Zalo Call -> STT):**
   - Gọi `zalo_call_record_audio` với `action: "start"` ngay khi cuộc gọi kết nối.
   - Gọi định kỳ `action: "snapshot"` (`clear: true`), `action: "stop"`, hoặc `action: "retry"` nếu ghi đĩa thất bại để lấy tệp `.wav` 16 kHz mono trong `--mcp-download-dir` chuẩn cho Whisper / mô hình STT.
4. **Nhìn & Phát hình ảnh trong Video Call:**
   - Khi nhận/gọi với `is_video: true`, gọi `zalo_call_capture_frame` (`source: "remote"`) để nhận ngay ảnh PNG qua MCP `image` block cho AI Vision phân tích (đặt `save_to_disk: true` nếu muốn lưu vào `--mcp-download-dir`, yêu cầu không bật `--mcp-read-only`).
   - Để phát hình ảnh hoặc video lặp làm camera ảo gửi sang đầu bên kia, gọi `zalo_call_set_media` với `virtual_video_path` *(thuộc `--mcp-upload-dir`, giải mã qua `ffmpeg` với `-protocol_whitelist file`)*.
