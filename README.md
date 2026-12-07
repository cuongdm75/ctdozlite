# ctdozlite

**[Tiếng Việt](README.md)** · **[English](docs/i18n/README_EN.md)** · **[한국어](docs/i18n/README_KO.md)** · **[日本語](docs/i18n/README_JA.md)** · **[简体中文](docs/i18n/README_ZH.md)**

[![Website](https://img.shields.io/badge/website-ctdozlite.ctdo.net-0068FF.svg)](https://ctdozlite.ctdo.net/)
[![Release](https://img.shields.io/github/v/release/ctdoteam1110/ctdozlite?label=release)](https://github.com/ctdoteam1110/ctdozlite/releases)
[![CI & Release](https://github.com/ctdoteam1110/ctdozlite/actions/workflows/ci-release.yml/badge.svg)](https://github.com/ctdoteam1110/ctdozlite/actions/workflows/ci-release.yml)
[![Rust](https://img.shields.io/badge/rust-stable-orange.svg)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/platform-Windows%20%7C%20Linux%20%7C%20macOS-blue.svg)](https://github.com/ctdoteam1110/ctdozlite/releases)
[![License: MIT OR Apache-2.0](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue.svg)](LICENSE-MIT)

Client Zalo Desktop thuần **Rust** (`eframe`/`egui` + `ratatui`), kết nối trực tiếp API & WebSocket của Zalo Web/PC — **không Electron, không Chromium, không Node.js**.

- **Tải nhanh:** [Website](https://ctdozlite.ctdo.net/) · [GitHub Releases](https://github.com/ctdoteam1110/ctdozlite/releases) · [Hướng dẫn cài đặt](docs/CAI_DAT.md)
- **Tra cứu trước khi mở Issue:** [Tính năng & giới hạn](docs/TINH_NANG.md) · [Lỗi đã biết](docs/DA_BIET.md) · [Xử lý sự cố](docs/KHAC_PHUC_SU_CO.md)

![Cảnh báo miễn trừ trách nhiệm & sở hữu trí tuệ](docs/assets/warning-vi.svg)

> [!CAUTION]
> **Miễn trừ trách nhiệm:** Dự án chỉ phục vụ học tập & nghiên cứu tương thích giao thức (*Educational & Interoperability Research Only*), **hoàn toàn phi thương mại** (không thu phí, không quảng cáo, không thu thập dữ liệu) và **không liên kết với VNG / Zalo**. Chi tiết pháp lý & cam kết gỡ bỏ trong 72h xem tại mục [Pháp lý & Ghi công](#-pháp-lý--ghi-công).

![Giao diện ctdozlite Native trên Windows](docs/assets/demo-windows.png)

---

## Có gì mới trong v0.1.5

v0.1.5 tái cấu trúc phần lớn ứng dụng, từ giao diện desktop và terminal đến đồng bộ lịch sử, quản lý tài khoản, lưu trữ và cập nhật. Bản này giảm công việc lặp khi đồng bộ và bắt buộc xác minh SHA-256 trước khi cài bản cập nhật.

Xem thay đổi và giới hạn còn lại trong [Changelog v0.1.5](CHANGELOG.md#015---2026-12-01).

## ⚡ Hiệu năng thực tế (`v0.1.4`)

| Chỉ số (Windows 11, `--release`) | Zalo PC (Electron) | `ctdozlite` (Rust Native) |
| :--- | :--- | :--- |
| **RAM khi chờ (Working Set)** | 1.800 – 1.975 MB | **~156 MB** *(Private: ~62 – 80 MB, tiết kiệm >91%)* |
| **Số tiến trình nền** | 7 tiến trình | **1 tiến trình duy nhất** |
| **Kích thước binary** | ~136 MB | **~47,6 MB** *(~17,2 MB khi strip symbols)* |
| **Khởi động cửa sổ** | 2,5 – 4,0 giây | **~0,04 – 0,15 giây** |
| **Phụ thuộc runtime** | Chromium + Node.js | **Thuần native** (`ffmpeg` tùy chọn khi gọi video) |

---

## ✨ Tính năng nổi bật

- **Nhắn tin & Media thời gian thực:** Chat 1-1, Nhóm, Cloud của tôi, trả lời trích dẫn, chuyển tiếp, thả cảm xúc (`❤️` hover nhanh), ghim, thu hồi, bình chọn nhóm (Polls), `@mention` chuẩn UTF-16, dán ảnh `Ctrl+V`, gợi ý sticker tiếng Việt và xem trực tiếp PDF/Word/Excel/PPT/CSV.
- **Đồng bộ lịch sử Dual Sync:** Tự động thử iOS Sync V2 (Wasmtime `libzproto_wasm`) và chuyển sang Android Sync V1 (RSA-2048 + AES-256 + LZMA2) nếu cần.
- **Quản lý dữ liệu 3 tầng & Đa tài khoản:** Lưu trữ SQLite WAL tách biệt theo từng tài khoản (`accounts/<uin>_history.db`), phân tách dung lượng **Media / Bộ nhớ đệm / Hệ thống**, dọn dẹp nhanh và đổi thư mục lưu trữ.
- **Khóa PIN 4 số & Khay hệ thống:** Đặt PIN khóa nhanh (`Ctrl+L`), tự khóa khi máy rảnh/ngủ, ẩn nội dung thông báo; hỗ trợ System Tray trên Windows & Linux.
- **Gọi thoại & Video 1-1 thuần Rust:** Báo hiệu cuộc gọi, bắt tay ZRTP, âm thanh `cpal` + `opus` và video H.264 RTP/RTCP không cần `ZaloCall.exe`.
- **GUI + TUI + Tự động hóa:** Giao diện desktop `egui` (Dark/Light) hoặc terminal `ratatui`, tích hợp Local REST/MCP Server, kịch bản Rhai, hẹn giờ gửi tin và cầu nối 2 chiều Telegram ↔ Zalo.

---

## 📥 Cài đặt & Sử dụng nhanh

Tải gói dựng sẵn mới nhất tại **[GitHub Releases](https://github.com/ctdoteam1110/ctdozlite/releases)** (xem kiểm tra SHA-256 chi tiết ở [`docs/CAI_DAT.md`](docs/CAI_DAT.md)):

| Hệ điều hành | Gói phát hành | Cách dùng |
| :--- | :--- | :--- |
| **Windows** | Bộ cài `.exe` / Portable `.exe` | Chạy bộ cài hoặc mở trực tiếp `ctdozlite.exe` |
| **macOS** | `.dmg` (`arm64`, `x86_64`, Universal) | Mở `.dmg`, kéo `ctdozlite.app` vào `/Applications` |
| **Linux** | `.deb` (chuẩn & glibc 2.31), `.rpm`, `.AppImage`, `.tar.gz` | Cài qua `apt`/`dnf` hoặc `chmod +x` rồi chạy `.AppImage` |

### Lệnh CLI thường dùng

| Lệnh | Chức năng |
| :--- | :--- |
| `ctdozlite --gui` | Mở giao diện đồ họa desktop *(mặc định)* |
| `ctdozlite --tui --qr` | Mở giao diện Terminal (TUI) kèm mã QR đăng nhập |
| `ctdozlite --data-dir <PATH> --gui` | Chỉ định thư mục riêng lưu session, DB, media & cache |
| `ctdozlite --gui --dev` | Bật thêm khay chẩn đoán mạng (Dev Inspector) |
| `ctdozlite --mcp [--thread <ID>]` | Khởi chạy **MCP Server** (stdio JSON-RPC 2.0) với 41 tools (chat, media, bảo mật & VoIP AI Media I/O) cho Claude Desktop / Cursor / AI Agent |
| `ctdozlite --api-port 17890 --api-only` | Chạy headless Streamable HTTP (`/mcp`), SSE & REST API cục bộ (yêu cầu `CTDOZLITE_API_TOKEN`) |
| `ctdozlite --logout` | Đăng xuất và xóa phiên lưu cục bộ |

<details>
<summary><b>🛠️ Tự biên dịch từ mã nguồn (Windows / Linux / macOS) — Nhấn để mở</b></summary>

Yêu cầu: **Rust stable**, **CMake 3.15+**, trình biên dịch C/C++ (để biên dịch tĩnh `libopus` & `sqlite3`), và `ffmpeg` trong `PATH` *(tùy chọn cho gọi video)*. Với CMake 4.x, đặt `CMAKE_POLICY_VERSION_MINIMUM=3.5`.

```bash
# Linux (Ubuntu/Debian cài phụ thuộc trước):
# sudo apt install -y build-essential cmake pkg-config libasound2-dev libxcb-render0-dev \
#   libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev libssl-dev libgtk-3-dev zenity xclip wl-clipboard ffmpeg

git clone https://github.com/ctdoteam1110/ctdozlite.git
cd ctdozlite
CMAKE_POLICY_VERSION_MINIMUM=3.5 cargo build --release --locked --bin ctdozlite
```

Trên Windows PowerShell: `$env:CMAKE_POLICY_VERSION_MINIMUM="3.5"; cargo build --release --locked --bin ctdozlite` → đầu ra `target\release\ctdozlite.exe`.
</details>

---

## 🔒 Bảo mật & Quyền riêng tư

![Cảnh báo bảo mật dữ liệu & khóa phiên](docs/assets/security-vi.svg)

> [!CAUTION]
> - **Bảo vệ khóa phiên (`SESSION_SECURITY.md`):** Tệp `session.json` chứa `zpw_sek`, `zpw_enk` và IMEI cho phép truy cập thẳng tài khoản mà không cần đăng nhập lại. Tuyệt đối **không gửi, đính kèm vào Issue hay commit** `session.json`, `*.db`, `app_settings.json`, `*.log`. Nếu lỡ lộ, mở ngay Zalo trên điện thoại (*Cài đặt → Tài khoản và bảo mật → Lịch sử đăng nhập*) để đăng xuất.
> - **Dữ liệu hoàn toàn cục bộ:** Mặc định ứng dụng chỉ kết nối trực tiếp máy chủ Zalo chính thức (giống `chat.zalo.me`). Nội dung chat chỉ đi tới bên thứ ba khi chính bạn bật **Trợ lý AI** (endpoint LLM tự chọn) hoặc **Cầu nối Telegram ↔ Zalo**.

---

## 📚 Tài liệu dự án

| Tài liệu | Nội dung |
| :--- | :--- |
| [Tính năng & giới hạn](docs/TINH_NANG.md) | Trạng thái hoạt động thực tế của từng tính năng |
| [Hướng dẫn cài đặt](docs/CAI_DAT.md) · [Sử dụng](docs/HUONG_DAN_SU_DUNG.md) | Cài đặt đa nền tảng, kiểm tra SHA-256, phím tắt & cờ CLI |
| [MCP Server & REST API](docs/MCP_SERVER.md) | Cấu hình AI Agent (Claude Desktop / Cursor), 41 MCP tools (kèm VoIP AI Media I/O), Streamable HTTP/SSE & Guardrails |
| [Kiến trúc hệ thống](docs/KIEN_TRUC_HE_THONG.md) · [Giao thức](docs/GIAO_THUC_ZALO.md) | Thiết kế UI/Worker, SQLite WAL, `ParamCipher v2` & `signkey` |
| [Xử lý sự cố](docs/KHAC_PHUC_SU_CO.md) · [Cầu nối Telegram](docs/CAU_TELEGRAM_ZALO.md) | Bảng mã lỗi Zalo thường gặp & thiết lập đồng bộ Telegram |
| [AGENTS.md](AGENTS.md) · [SESSION_SECURITY.md](SESSION_SECURITY.md) | Quy chuẩn bảo mật, đóng góp mã nguồn & cổng kiểm tra tự động |

---

## 🏆 Đóng góp tiêu biểu (Key Contributors)

| Thành viên | GitHub | Đóng góp chính |
| :--- | :--- | :--- |
| **TIPC1110** | [@TIPC1110](https://github.com/TIPC1110) | Kiến trúc lõi, VoIP engine, `egui` shell, Danh bạ/Nhật ký, App Lock, Quản lý dữ liệu 3 tầng & phát hành |
| **Đỗ Trung Thành** | [@thanhdo1110](https://github.com/thanhdo1110) | GUI modular, Atom One Dark, MCP/REST API, Hẹn giờ tin nhắn, Auto-Updater & xử lý 25+ Issues |
| **Thuong Tin** | [@thuongtin](https://github.com/thuongtin) | 10 PRs: `--data-dir`, macOS helpers, atomic session, media cache, updater, định danh tin nhắn & trích dẫn |
| **Đinh Mạnh Cường** | [@cuongdm75](https://github.com/cuongdm75) | Chọn thư mục tải native, tùy chỉnh UI, trả lời trích dẫn, chuyển tiếp tin nhắn & bảo toàn link card |
| **Trần Đức Thịnh** | [@Fin12n](https://github.com/Fin12n) | Thiết kế lại thẻ tập tin, phát video trực tiếp, cải tiến UI/UX & giải mã Sync V2 protobuf |
| **hoanglong149** | [@hoanglong149](https://github.com/hoanglong149) | Wasmtime Sync V2, chống thu hồi, tối ưu CPU/RAM, TUI + LLM Agent & cầu nối Telegram ↔ Zalo |
| **ngxccc · TraiNguyenVan · ducseul · gr219 · GrootTheDeveloper · minhngoc2512 · Leoaxo098 · ziq3 · NamGTitm** | Cộng đồng GitHub | Tiêu chuẩn kỹ thuật, bộ gõ tiếng Việt Linux IME, đa tài khoản, album đa tệp, SQLite virtualization, Linux/Windows Tray, Twemoji, Polls & chẩn đoán đồng bộ |

👉 Danh sách vinh danh đầy đủ **117+ thành viên** đóng góp mã nguồn, kiểm thử và báo lỗi: **[Bảng vàng Contributors](https://ctdozlite.ctdo.net/contributors.html)**.

---

## 🙏 Pháp lý & Ghi công

`ctdozlite` trân trọng cảm ơn **VNG Corporation** và đội ngũ **Zalo** đã xây dựng nền tảng nhắn tin phục vụ hàng chục triệu người dùng Việt Nam.

- **Không sở hữu thương hiệu & Không phân phối lại mã gốc:** Toàn bộ ứng dụng được viết lại độc lập bằng Rust từ nghiên cứu phân tích tĩnh gói cài đặt công khai nhằm mục đích học tập tương thích giao thức. Chúng tôi không sở hữu thương hiệu/logo `Zalo` (chỉ dùng ở mức mô tả tương thích) và không đóng gói mã máy hay tài nguyên gốc của Zalo trong bản phát hành.
- **Tài nguyên nghiên cứu & bên thứ ba:** Thư mục `web-bundle/` (phục vụ đối chiếu giao thức) và bộ ảnh thử nghiệm `src/assets/ami_fat_cat/` (tác phẩm của họa sĩ gốc) không thuộc quyền sở hữu của dự án và sẽ được **gỡ bỏ ngay lập tức** khi chủ sở hữu yêu cầu.
- **Cam kết phản hồi trong 72 giờ:** Mọi yêu cầu hợp pháp từ VNG Corporation, đại diện Zalo hoặc chủ sở hữu quyền (gỡ bỏ, đổi tên, điều chỉnh nội dung) qua **GitHub Issues** hoặc email maintainer đều được phản hồi và thực thi trong vòng **72 giờ**.

## 📜 Giấy phép

Phân phối dưới giấy phép kép **[MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE)** cho mục đích học tập và nghiên cứu kỹ thuật hệ thống.
