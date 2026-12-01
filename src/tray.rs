//! Cross-platform system tray icon and tray notification bubble policy.
//!
//! Keeps the application running in the background when the main window is closed,
//! exposes left-click restore and right-click context menus ("Mở ctdozlite" / "Thoát hoàn toàn"),
//! and formats tray tooltips and floating notification bubbles according to user settings.

use std::sync::mpsc::{self, Receiver, Sender};

/// Action taken when the user requests to close the main application window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseAction {
    /// Hide the main window to the system tray and keep running in the background.
    MinimizeToTray,
    /// Terminate the application completely.
    Quit,
}

/// Display mode for the floating chat bubble near the system tray.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrayBubbleMode {
    /// Show a full chat bubble preview with sender name and message excerpt.
    #[default]
    Full,
    /// Show only a compact count notice ("Có n tin nhắn mới") without message content.
    Simple,
    /// Disable the tray bubble completely so it never overlaps other windows.
    Off,
}

impl TrayBubbleMode {
    /// Vietnamese option title shown in the Notifications settings panel.
    pub fn label(self) -> &'static str {
        match self {
            Self::Full => "Bong bóng chat đầy đủ",
            Self::Simple => "Thông báo đơn giản (Có n tin nhắn mới)",
            Self::Off => "Tắt bong bóng ở khay hệ thống",
        }
    }

    /// Vietnamese option subtitle explaining how the mode behaves.
    pub fn description(self) -> &'static str {
        match self {
            Self::Full => {
                "Hiển thị bong bóng xem trước người gửi và nội dung tin nhắn ở góc khay hệ thống"
            }
            Self::Simple => {
                "Chỉ hiển thị thông báo gọn nhẹ dạng \"Có n tin nhắn mới\", ẩn nội dung tin nhắn"
            }
            Self::Off => {
                "Không hiển thị bong bóng nổi ở khay hệ thống để tránh đè lên các màn hình khác"
            }
        }
    }
}

/// Content rendered inside the floating tray notification bubble viewport.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayBubbleContent {
    /// Full chat bubble showing sender name, message preview, and target conversation ID.
    Full {
        unread_total: usize,
        sender_name: String,
        preview: String,
        thread_id: String,
    },
    /// Minimal count-only notification without sender or message content.
    Simple { unread_total: usize, text: String },
}

impl TrayBubbleContent {
    /// Return the total unread message count represented by this bubble.
    pub fn unread_total(&self) -> usize {
        match self {
            Self::Full { unread_total, .. } | Self::Simple { unread_total, .. } => *unread_total,
        }
    }

    /// Return the target conversation ID if the bubble links to a specific chat.
    pub fn thread_id(&self) -> Option<&str> {
        match self {
            Self::Full { thread_id, .. } if !thread_id.is_empty() => Some(thread_id.as_str()),
            _ => None,
        }
    }
}

/// User interaction emitted by the native OS system tray icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayCommand {
    /// Restore and focus the main application window.
    ShowWindow,
    /// Quit the application completely.
    Quit,
}

/// Decide whether a window close event should hide to tray or exit the process.
pub fn resolve_close_action(minimize_to_tray: bool, allow_quit: bool) -> CloseAction {
    if !allow_quit && minimize_to_tray {
        CloseAction::MinimizeToTray
    } else {
        CloseAction::Quit
    }
}

/// Format the hover tooltip displayed on the system tray icon.
pub fn format_tray_tooltip(unread_total: usize) -> String {
    if unread_total == 0 {
        "ctdozlite".to_string()
    } else {
        format!("ctdozlite — Có {unread_total} tin nhắn mới")
    }
}

/// Format the compact count-only notification text ("Có n tin nhắn mới").
pub fn format_simple_notification(unread_total: usize) -> String {
    let count = unread_total.max(1);
    format!("Có {count} tin nhắn mới")
}

/// Build the tray bubble payload according to user settings and unread state.
///
/// Returns `None` when global notifications are disabled, the bubble mode is `Off`,
/// or there are no unread messages to report.
pub fn build_tray_bubble_payload(
    mode: TrayBubbleMode,
    notifications_enabled: bool,
    unread_total: usize,
    sender_name: &str,
    preview: &str,
    thread_id: &str,
) -> Option<TrayBubbleContent> {
    if !notifications_enabled || unread_total == 0 {
        return None;
    }
    match mode {
        TrayBubbleMode::Off => None,
        TrayBubbleMode::Simple => Some(TrayBubbleContent::Simple {
            unread_total,
            text: format_simple_notification(unread_total),
        }),
        TrayBubbleMode::Full => {
            let sender = sender_name.trim();
            let sender_clean = if sender.is_empty() {
                "Tin nhắn mới".to_string()
            } else {
                sender.to_string()
            };
            let body = preview.trim();
            let preview_clean = if body.is_empty() {
                format_simple_notification(unread_total)
            } else {
                body.to_string()
            };
            Some(TrayBubbleContent::Full {
                unread_total,
                sender_name: sender_clean,
                preview: preview_clean,
                thread_id: thread_id.to_string(),
            })
        }
    }
}

/// Compute the preferred floating viewport dimensions `[width, height]` in logical points.
pub fn tray_bubble_window_size(content: &TrayBubbleContent) -> [f32; 2] {
    match content {
        TrayBubbleContent::Simple { .. } => [236.0, 44.0],
        TrayBubbleContent::Full { .. } => [324.0, 88.0],
    }
}

/// Compute the bottom-right screen coordinates `[x, y]` for the tray bubble above the taskbar.
pub fn tray_bubble_position(
    monitor_size: Option<[f32; 2]>,
    bubble_size: [f32; 2],
) -> Option<[f32; 2]> {
    let [mon_w, mon_h] = monitor_size?;
    if mon_w <= 0.0 || mon_h <= 0.0 {
        return None;
    }
    let x = (mon_w - bubble_size[0] - 18.0).max(12.0);
    let y = (mon_h - bubble_size[1] - 64.0).max(12.0);
    Some([x, y])
}

/// Owned handle to the platform system tray icon backend.
///
/// Always fails open when the desktop environment does not expose a tray service so the
/// UI never blocks or crashes on headless or minimal window managers.
pub struct SystemTray {
    cmd_rx: Receiver<TrayCommand>,
    active: bool,
    backend: PlatformTrayBackend,
}

impl SystemTray {
    /// Start the native system tray icon on a background thread when supported.
    pub fn start(
        repaint_ctx: eframe::egui::Context,
        initial_icon: Option<(Vec<u8>, u32, u32)>,
    ) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (active, backend) = PlatformTrayBackend::start(cmd_tx, repaint_ctx, initial_icon);
        Self {
            cmd_rx,
            active,
            backend,
        }
    }

    /// Return `true` when a native tray icon is currently visible to the user.
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Poll the next pending tray interaction without blocking the UI thread.
    pub fn poll_command(&self) -> Option<TrayCommand> {
        self.cmd_rx.try_recv().ok()
    }

    /// Update the tray tooltip and optional RGBA badge icon without blocking the UI thread.
    pub fn update_unread(&mut self, unread_total: usize, icon_rgba: Option<(Vec<u8>, u32, u32)>) {
        if !self.active {
            return;
        }
        let tooltip = format_tray_tooltip(unread_total);
        self.backend.update(tooltip, icon_rgba);
    }

    /// Remove the tray icon cleanly before exiting the process.
    pub fn shutdown(&mut self) {
        if self.active {
            self.active = false;
            self.backend.shutdown();
        }
    }
}

impl Drop for SystemTray {
    fn drop(&mut self) {
        self.shutdown();
    }
}

// ---------------------------------------------------------------------------
// Windows native Win32 Shell_NotifyIconW backend
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
mod platform {
    use super::*;
    use std::ffi::c_void;
    use std::sync::{Arc, Mutex};

    const WM_APP: u32 = 0x8000;
    const WM_TRAYICON: u32 = WM_APP + 1;
    const WM_TRAY_UPDATE: u32 = WM_APP + 2;
    const WM_TRAY_QUIT: u32 = WM_APP + 3;

    const WM_COMMAND: u32 = 0x0111;
    const WM_DESTROY: u32 = 0x0002;
    const WM_LBUTTONUP: u32 = 0x0202;
    const WM_LBUTTONDBLCLK: u32 = 0x0203;
    const WM_RBUTTONUP: u32 = 0x0205;
    const WM_CONTEXTMENU: u32 = 0x007B;

    const NIF_MESSAGE: u32 = 0x0000_0001;
    const NIF_ICON: u32 = 0x0000_0002;
    const NIF_TIP: u32 = 0x0000_0004;

    const NIM_ADD: u32 = 0x0000_0000;
    const NIM_MODIFY: u32 = 0x0000_0001;
    const NIM_DELETE: u32 = 0x0000_0002;

    const MF_STRING: u32 = 0x0000_0000;
    const MF_SEPARATOR: u32 = 0x0000_0800;
    const TPM_RIGHTBUTTON: u32 = 0x0002;
    const TPM_BOTTOMALIGN: u32 = 0x0020;

    const GWLP_USERDATA: i32 = -21;
    const IDI_APPLICATION: usize = 32512;

    const IDM_SHOW: usize = 1001;
    const IDM_QUIT: usize = 1002;

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct Msg {
        hwnd: isize,
        message: u32,
        w_param: usize,
        l_param: isize,
        time: u32,
        pt: Point,
        l_private: u32,
    }

    #[repr(C)]
    struct WndClassExW {
        cb_size: u32,
        style: u32,
        lpfn_wnd_proc: Option<unsafe extern "system" fn(isize, u32, usize, isize) -> isize>,
        cb_cls_extra: i32,
        cb_wnd_extra: i32,
        h_instance: isize,
        h_icon: isize,
        h_cursor: isize,
        hbr_background: isize,
        lpsz_menu_name: *const u16,
        lpsz_class_name: *const u16,
        h_icon_sm: isize,
    }

    #[repr(C)]
    struct NotifyIconDataW {
        cb_size: u32,
        hwnd: isize,
        u_id: u32,
        u_flags: u32,
        u_callback_message: u32,
        h_icon: isize,
        sz_tip: [u16; 128],
        dw_state: u32,
        dw_state_mask: u32,
        sz_info: [u16; 256],
        u_version: u32,
        sz_info_title: [u16; 64],
        dw_info_flags: u32,
        guid_item: [u8; 16],
        h_balloon_icon: isize,
    }

    #[repr(C)]
    struct IconInfo {
        f_icon: i32,
        x_hotspot: u32,
        y_hotspot: u32,
        hbm_mask: isize,
        hbm_color: isize,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(lp_module_name: *const u16) -> isize;
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassExW(lpwcx: *const WndClassExW) -> u16;
        fn CreateWindowExW(
            dw_ex_style: u32,
            lp_class_name: *const u16,
            lp_window_name: *const u16,
            dw_style: u32,
            x: i32,
            y: i32,
            n_width: i32,
            n_height: i32,
            h_wnd_parent: isize,
            h_menu: isize,
            h_instance: isize,
            lp_param: *mut c_void,
        ) -> isize;
        fn DestroyWindow(hwnd: isize) -> i32;
        fn DefWindowProcW(hwnd: isize, msg: u32, w_param: usize, l_param: isize) -> isize;
        fn GetMessageW(lp_msg: *mut Msg, hwnd: isize, min: u32, max: u32) -> i32;
        fn TranslateMessage(lp_msg: *const Msg) -> i32;
        fn DispatchMessageW(lp_msg: *const Msg) -> isize;
        fn PostMessageW(hwnd: isize, msg: u32, w_param: usize, l_param: isize) -> i32;
        fn PostQuitMessage(n_exit_code: i32);
        fn SetWindowLongPtrW(hwnd: isize, n_index: i32, dw_new_long: isize) -> isize;
        fn GetWindowLongPtrW(hwnd: isize, n_index: i32) -> isize;
        fn LoadIconW(h_instance: isize, lp_icon_name: *const u16) -> isize;
        fn CreateIconIndirect(piconinfo: *const IconInfo) -> isize;
        fn DestroyIcon(h_icon: isize) -> i32;
        fn CreatePopupMenu() -> isize;
        fn AppendMenuW(
            h_menu: isize,
            u_flags: u32,
            u_id_new_item: usize,
            lp_new_item: *const u16,
        ) -> i32;
        fn TrackPopupMenuEx(
            h_menu: isize,
            u_flags: u32,
            x: i32,
            y: i32,
            hwnd: isize,
            lptpm: *const c_void,
        ) -> i32;
        fn DestroyMenu(h_menu: isize) -> i32;
        fn GetCursorPos(lp_point: *mut Point) -> i32;
        fn SetForegroundWindow(hwnd: isize) -> i32;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn CreateBitmap(
            n_width: i32,
            n_height: i32,
            n_planes: u32,
            n_bit_count: u32,
            lp_bits: *const c_void,
        ) -> isize;
        fn DeleteObject(ho: isize) -> i32;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn Shell_NotifyIconW(dw_message: u32, lp_data: *mut NotifyIconDataW) -> i32;
    }

    struct PendingUpdate {
        tooltip: Option<String>,
        icon_rgba: Option<(Vec<u8>, u32, u32)>,
    }

    struct WinTrayState {
        cmd_tx: Sender<TrayCommand>,
        repaint_ctx: eframe::egui::Context,
        pending: Arc<Mutex<PendingUpdate>>,
        current_hicon: isize,
        owns_hicon: bool,
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn copy_wide_into(s: &str, dst: &mut [u16]) {
        dst.fill(0);
        for (slot, ch) in dst
            .iter_mut()
            .take(dst.len().saturating_sub(1))
            .zip(s.encode_utf16())
        {
            *slot = ch;
        }
    }

    fn create_hicon_from_rgba(rgba: &[u8], width: u32, height: u32) -> Option<isize> {
        let pixel_count = (width as usize).checked_mul(height as usize)?;
        if rgba.len() != pixel_count.checked_mul(4)? || width == 0 || height == 0 {
            return None;
        }
        let mut bgra = Vec::with_capacity(rgba.len());
        for px in rgba.chunks_exact(4) {
            bgra.push(px[2]);
            bgra.push(px[1]);
            bgra.push(px[0]);
            bgra.push(px[3]);
        }
        let mask_stride = ((width as usize).div_ceil(16)) * 2;
        let mask = vec![0u8; mask_stride * (height as usize)];

        // SAFETY: `bgra` and `mask` are valid buffers sized to `width * height` for the
        // duration of `CreateBitmap`, and both GDI bitmaps are freed immediately after
        // `CreateIconIndirect` copies their data.
        unsafe {
            let hbm_color = CreateBitmap(
                width as i32,
                height as i32,
                1,
                32,
                bgra.as_ptr() as *const c_void,
            );
            if hbm_color == 0 {
                return None;
            }
            let hbm_mask = CreateBitmap(
                width as i32,
                height as i32,
                1,
                1,
                mask.as_ptr() as *const c_void,
            );
            if hbm_mask == 0 {
                DeleteObject(hbm_color);
                return None;
            }
            let info = IconInfo {
                f_icon: 1,
                x_hotspot: 0,
                y_hotspot: 0,
                hbm_mask,
                hbm_color,
            };
            let hicon = CreateIconIndirect(&info);
            DeleteObject(hbm_color);
            DeleteObject(hbm_mask);
            (hicon != 0).then_some(hicon)
        }
    }

    fn base_nid(hwnd: isize) -> NotifyIconDataW {
        NotifyIconDataW {
            cb_size: std::mem::size_of::<NotifyIconDataW>() as u32,
            hwnd,
            u_id: 1,
            u_flags: 0,
            u_callback_message: WM_TRAYICON,
            h_icon: 0,
            sz_tip: [0; 128],
            dw_state: 0,
            dw_state_mask: 0,
            sz_info: [0; 256],
            u_version: 0,
            sz_info_title: [0; 64],
            dw_info_flags: 0,
            guid_item: [0; 16],
            h_balloon_icon: 0,
        }
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: isize,
        msg: u32,
        w_param: usize,
        l_param: isize,
    ) -> isize {
        let state_ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WinTrayState;
        if state_ptr.is_null() {
            return DefWindowProcW(hwnd, msg, w_param, l_param);
        }
        // SAFETY: `state_ptr` points to the heap-allocated `WinTrayState` owned by this
        // thread for the full lifetime of `hwnd` until `WM_DESTROY` clears `GWLP_USERDATA`.
        let state = &mut *state_ptr;

        match msg {
            WM_TRAYICON => {
                let event = (l_param as u32) & 0xFFFF;
                match event {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                        let _ = state.cmd_tx.send(TrayCommand::ShowWindow);
                        state.repaint_ctx.request_repaint();
                    }
                    WM_RBUTTONUP | WM_CONTEXTMENU => {
                        let menu = CreatePopupMenu();
                        if menu != 0 {
                            let open_w = to_wide("Mở ctdozlite");
                            let quit_w = to_wide("Thoát hoàn toàn");
                            AppendMenuW(menu, MF_STRING, IDM_SHOW, open_w.as_ptr());
                            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
                            AppendMenuW(menu, MF_STRING, IDM_QUIT, quit_w.as_ptr());
                            let mut pt = Point { x: 0, y: 0 };
                            GetCursorPos(&mut pt);
                            SetForegroundWindow(hwnd);
                            TrackPopupMenuEx(
                                menu,
                                TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
                                pt.x,
                                pt.y,
                                hwnd,
                                std::ptr::null(),
                            );
                            DestroyMenu(menu);
                        }
                    }
                    _ => {}
                }
                0
            }
            WM_COMMAND => {
                let cmd_id = w_param & 0xFFFF;
                if cmd_id == IDM_SHOW {
                    let _ = state.cmd_tx.send(TrayCommand::ShowWindow);
                    state.repaint_ctx.request_repaint();
                } else if cmd_id == IDM_QUIT {
                    let _ = state.cmd_tx.send(TrayCommand::Quit);
                    state.repaint_ctx.request_repaint();
                }
                0
            }
            WM_TRAY_UPDATE => {
                let (tooltip, icon_rgba) = if let Ok(mut guard) = state.pending.lock() {
                    (guard.tooltip.take(), guard.icon_rgba.take())
                } else {
                    (None, None)
                };
                let mut nid = base_nid(hwnd);
                if let Some(tip) = tooltip {
                    nid.u_flags |= NIF_TIP;
                    copy_wide_into(&tip, &mut nid.sz_tip);
                }
                if let Some((rgba, w, h)) = icon_rgba {
                    if let Some(new_icon) = create_hicon_from_rgba(&rgba, w, h) {
                        if state.owns_hicon && state.current_hicon != 0 {
                            DestroyIcon(state.current_hicon);
                        }
                        state.current_hicon = new_icon;
                        state.owns_hicon = true;
                        nid.u_flags |= NIF_ICON;
                        nid.h_icon = new_icon;
                    }
                }
                if nid.u_flags != 0 {
                    Shell_NotifyIconW(NIM_MODIFY, &mut nid);
                }
                0
            }
            WM_TRAY_QUIT => {
                let mut nid = base_nid(hwnd);
                Shell_NotifyIconW(NIM_DELETE, &mut nid);
                if state.owns_hicon && state.current_hicon != 0 {
                    DestroyIcon(state.current_hicon);
                    state.current_hicon = 0;
                    state.owns_hicon = false;
                }
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                // SAFETY: Reclaims the `Box<WinTrayState>` stored in `GWLP_USERDATA` once.
                drop(Box::from_raw(state_ptr));
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, w_param, l_param),
        }
    }

    pub struct PlatformTrayBackend {
        hwnd: isize,
        pending: Arc<Mutex<PendingUpdate>>,
        join_handle: Option<std::thread::JoinHandle<()>>,
    }

    impl PlatformTrayBackend {
        pub fn start(
            cmd_tx: Sender<TrayCommand>,
            repaint_ctx: eframe::egui::Context,
            initial_icon: Option<(Vec<u8>, u32, u32)>,
        ) -> (bool, Self) {
            let pending = Arc::new(Mutex::new(PendingUpdate {
                tooltip: None,
                icon_rgba: None,
            }));
            let pending_bg = Arc::clone(&pending);
            let (ready_tx, ready_rx) = mpsc::channel::<Option<isize>>();

            let handle = std::thread::Builder::new()
                .name("ctdozlite-tray-win32".into())
                .spawn(move || {
                    let class_name = to_wide("CtdozliteTrayWindowClass");
                    let window_name = to_wide("ctdozlite_tray");
                    // SAFETY: Standard Win32 window registration and message loop owned
                    // exclusively by this dedicated tray thread.
                    unsafe {
                        let h_instance = GetModuleHandleW(std::ptr::null());
                        let wc = WndClassExW {
                            cb_size: std::mem::size_of::<WndClassExW>() as u32,
                            style: 0,
                            lpfn_wnd_proc: Some(wnd_proc),
                            cb_cls_extra: 0,
                            cb_wnd_extra: 0,
                            h_instance,
                            h_icon: 0,
                            h_cursor: 0,
                            hbr_background: 0,
                            lpsz_menu_name: std::ptr::null(),
                            lpsz_class_name: class_name.as_ptr(),
                            h_icon_sm: 0,
                        };
                        RegisterClassExW(&wc);

                        let hwnd = CreateWindowExW(
                            0,
                            class_name.as_ptr(),
                            window_name.as_ptr(),
                            0,
                            0,
                            0,
                            0,
                            0,
                            0,
                            0,
                            h_instance,
                            std::ptr::null_mut(),
                        );
                        if hwnd == 0 {
                            let _ = ready_tx.send(None);
                            return;
                        }

                        let (hicon, owns_hicon) = initial_icon
                            .as_ref()
                            .and_then(|(rgba, w, h)| create_hicon_from_rgba(rgba, *w, *h))
                            .map(|h| (h, true))
                            .unwrap_or_else(|| {
                                (LoadIconW(0, IDI_APPLICATION as *const u16), false)
                            });

                        let state = Box::new(WinTrayState {
                            cmd_tx,
                            repaint_ctx,
                            pending: pending_bg,
                            current_hicon: hicon,
                            owns_hicon,
                        });
                        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);

                        let mut nid = base_nid(hwnd);
                        nid.u_flags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
                        nid.h_icon = hicon;
                        copy_wide_into("ctdozlite", &mut nid.sz_tip);

                        if Shell_NotifyIconW(NIM_ADD, &mut nid) == 0 {
                            DestroyWindow(hwnd);
                            let _ = ready_tx.send(None);
                            return;
                        }

                        let _ = ready_tx.send(Some(hwnd));

                        let mut msg: Msg = std::mem::zeroed();
                        while GetMessageW(&mut msg, 0, 0, 0) > 0 {
                            TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    }
                })
                .ok();

            let hwnd = ready_rx
                .recv_timeout(std::time::Duration::from_millis(800))
                .ok()
                .flatten()
                .unwrap_or(0);
            let active = hwnd != 0;
            (
                active,
                Self {
                    hwnd,
                    pending,
                    join_handle: handle,
                },
            )
        }

        pub fn update(&mut self, tooltip: String, icon_rgba: Option<(Vec<u8>, u32, u32)>) {
            if self.hwnd == 0 {
                return;
            }
            if let Ok(mut guard) = self.pending.lock() {
                guard.tooltip = Some(tooltip);
                if icon_rgba.is_some() {
                    guard.icon_rgba = icon_rgba;
                }
            }
            // SAFETY: `PostMessageW` is thread-safe and non-blocking for valid `self.hwnd`.
            unsafe {
                PostMessageW(self.hwnd, WM_TRAY_UPDATE, 0, 0);
            }
        }

        pub fn shutdown(&mut self) {
            if self.hwnd != 0 {
                // SAFETY: Signals the tray message loop to remove the icon and destroy `hwnd`.
                unsafe {
                    PostMessageW(self.hwnd, WM_TRAY_QUIT, 0, 0);
                }
                self.hwnd = 0;
            }
            if let Some(handle) = self.join_handle.take() {
                let _ = handle.join();
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Linux dynamic GTK3 GtkStatusIcon backend (fail-open when headless/no GTK3)
// ---------------------------------------------------------------------------

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::ffi::{c_char, c_int, c_uint, c_ulong, c_void, CString};
    use std::sync::{Arc, Mutex};

    const RTLD_LAZY: c_int = 1;
    const RTLD_LOCAL: c_int = 0;
    const GDK_COLORSPACE_RGB: c_int = 0;

    extern "C" {
        fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }

    type GtkInitCheckFn = unsafe extern "C" fn(*mut c_int, *mut *mut *mut c_char) -> c_int;
    type GtkMainFn = unsafe extern "C" fn();
    type GtkMainQuitFn = unsafe extern "C" fn();
    type GtkStatusIconNewFn = unsafe extern "C" fn() -> *mut c_void;
    type GtkStatusIconSetTooltipTextFn = unsafe extern "C" fn(*mut c_void, *const c_char);
    type GtkStatusIconSetVisibleFn = unsafe extern "C" fn(*mut c_void, c_int);
    type GtkStatusIconSetFromPixbufFn = unsafe extern "C" fn(*mut c_void, *mut c_void);
    type GtkMenuNewFn = unsafe extern "C" fn() -> *mut c_void;
    type GtkMenuItemNewWithLabelFn = unsafe extern "C" fn(*const c_char) -> *mut c_void;
    type GtkMenuShellAppendFn = unsafe extern "C" fn(*mut c_void, *mut c_void);
    type GtkWidgetShowAllFn = unsafe extern "C" fn(*mut c_void);
    type GtkMenuPopupAtPointerFn = unsafe extern "C" fn(*mut c_void, *const c_void);
    type GSignalConnectDataFn = unsafe extern "C" fn(
        *mut c_void,
        *const c_char,
        *const c_void,
        *mut c_void,
        *const c_void,
        c_int,
    ) -> c_ulong;
    type GIdleAddFn =
        unsafe extern "C" fn(unsafe extern "C" fn(*mut c_void) -> c_int, *mut c_void) -> c_uint;
    type GObjectUnrefFn = unsafe extern "C" fn(*mut c_void);
    type GdkPixbufNewFromDataFn = unsafe extern "C" fn(
        *const u8,
        c_int,
        c_int,
        c_int,
        c_int,
        c_int,
        c_int,
        Option<unsafe extern "C" fn(*mut u8, *mut c_void)>,
        *mut c_void,
    ) -> *mut c_void;

    #[derive(Clone, Copy)]
    struct GtkApi {
        gtk_init_check: GtkInitCheckFn,
        gtk_main: GtkMainFn,
        gtk_main_quit: GtkMainQuitFn,
        gtk_status_icon_new: GtkStatusIconNewFn,
        gtk_status_icon_set_tooltip_text: GtkStatusIconSetTooltipTextFn,
        gtk_status_icon_set_visible: GtkStatusIconSetVisibleFn,
        gtk_status_icon_set_from_pixbuf: GtkStatusIconSetFromPixbufFn,
        gtk_menu_new: GtkMenuNewFn,
        gtk_menu_item_new_with_label: GtkMenuItemNewWithLabelFn,
        gtk_menu_shell_append: GtkMenuShellAppendFn,
        gtk_widget_show_all: GtkWidgetShowAllFn,
        gtk_menu_popup_at_pointer: GtkMenuPopupAtPointerFn,
        g_signal_connect_data: GSignalConnectDataFn,
        g_idle_add: GIdleAddFn,
        g_object_unref: GObjectUnrefFn,
        gdk_pixbuf_new_from_data: GdkPixbufNewFromDataFn,
    }

    unsafe fn load_sym<T>(handle: *mut c_void, name: &[u8]) -> Option<T> {
        let ptr = dlsym(handle, name.as_ptr() as *const c_char);
        if ptr.is_null() {
            return None;
        }
        // SAFETY: Caller specifies the exact C ABI function pointer type matching `name`.
        Some(std::mem::transmute_copy::<*mut c_void, T>(&ptr))
    }

    impl GtkApi {
        fn load() -> Option<Self> {
            // SAFETY: Dynamically probes GTK3/GLib/GdkPixbuf shared libraries at runtime so
            // Linux builds require no extra link-time dependencies and fail open if absent.
            unsafe {
                let gtk = dlopen(
                    b"libgtk-3.so.0\0".as_ptr() as *const c_char,
                    RTLD_LAZY | RTLD_LOCAL,
                );
                if gtk.is_null() {
                    return None;
                }
                let pixbuf = dlopen(
                    b"libgdk_pixbuf-2.0.so.0\0".as_ptr() as *const c_char,
                    RTLD_LAZY | RTLD_LOCAL,
                );
                let gobj = dlopen(
                    b"libgobject-2.0.so.0\0".as_ptr() as *const c_char,
                    RTLD_LAZY | RTLD_LOCAL,
                );
                let glib = dlopen(
                    b"libglib-2.0.so.0\0".as_ptr() as *const c_char,
                    RTLD_LAZY | RTLD_LOCAL,
                );
                let pixbuf_h = if pixbuf.is_null() { gtk } else { pixbuf };
                let gobj_h = if gobj.is_null() { gtk } else { gobj };
                let glib_h = if glib.is_null() { gtk } else { glib };

                Some(Self {
                    gtk_init_check: load_sym(gtk, b"gtk_init_check\0")?,
                    gtk_main: load_sym(gtk, b"gtk_main\0")?,
                    gtk_main_quit: load_sym(gtk, b"gtk_main_quit\0")?,
                    gtk_status_icon_new: load_sym(gtk, b"gtk_status_icon_new\0")?,
                    gtk_status_icon_set_tooltip_text: load_sym(
                        gtk,
                        b"gtk_status_icon_set_tooltip_text\0",
                    )?,
                    gtk_status_icon_set_visible: load_sym(gtk, b"gtk_status_icon_set_visible\0")?,
                    gtk_status_icon_set_from_pixbuf: load_sym(
                        gtk,
                        b"gtk_status_icon_set_from_pixbuf\0",
                    )?,
                    gtk_menu_new: load_sym(gtk, b"gtk_menu_new\0")?,
                    gtk_menu_item_new_with_label: load_sym(gtk, b"gtk_menu_item_new_with_label\0")?,
                    gtk_menu_shell_append: load_sym(gtk, b"gtk_menu_shell_append\0")?,
                    gtk_widget_show_all: load_sym(gtk, b"gtk_widget_show_all\0")?,
                    gtk_menu_popup_at_pointer: load_sym(gtk, b"gtk_menu_popup_at_pointer\0")?,
                    g_signal_connect_data: load_sym(gobj_h, b"g_signal_connect_data\0")?,
                    g_idle_add: load_sym(glib_h, b"g_idle_add\0")?,
                    g_object_unref: load_sym(gobj_h, b"g_object_unref\0")?,
                    gdk_pixbuf_new_from_data: load_sym(pixbuf_h, b"gdk_pixbuf_new_from_data\0")?,
                })
            }
        }
    }

    struct PendingLinuxUpdate {
        tooltip: Option<String>,
        icon_rgba: Option<(Vec<u8>, u32, u32)>,
        quit: bool,
    }

    struct LinuxTrayState {
        api: GtkApi,
        status_icon: *mut c_void,
        menu: *mut c_void,
        cmd_tx: Sender<TrayCommand>,
        repaint_ctx: eframe::egui::Context,
        pending: Arc<Mutex<PendingLinuxUpdate>>,
    }

    // SAFETY: Raw GTK pointers inside `LinuxTrayState` are only dereferenced on the dedicated
    // GTK main-loop thread via signal callbacks and `g_idle_add`.
    unsafe impl Send for LinuxTrayState {}

    unsafe extern "C" fn destroy_rgba_buffer(_pixels: *mut u8, data: *mut c_void) {
        if !data.is_null() {
            // SAFETY: `data` was created via `Box::into_raw(Box::new(rgba_vec))` in `apply_icon`.
            drop(Box::from_raw(data as *mut Vec<u8>));
        }
    }

    unsafe fn apply_icon(api: &GtkApi, status_icon: *mut c_void, rgba: Vec<u8>, w: u32, h: u32) {
        let Some(expected) = (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(4))
        else {
            return;
        };
        if rgba.len() != expected || w == 0 || h == 0 {
            return;
        }
        let mut boxed = Box::new(rgba);
        let ptr = boxed.as_mut_ptr();
        let user_data = Box::into_raw(boxed) as *mut c_void;
        let pixbuf = (api.gdk_pixbuf_new_from_data)(
            ptr,
            GDK_COLORSPACE_RGB,
            1,
            8,
            w as c_int,
            h as c_int,
            (w * 4) as c_int,
            Some(destroy_rgba_buffer),
            user_data,
        );
        if pixbuf.is_null() {
            // SAFETY: `gdk_pixbuf_new_from_data` failed so the destroy callback will not run.
            drop(Box::from_raw(user_data as *mut Vec<u8>));
            return;
        }
        (api.gtk_status_icon_set_from_pixbuf)(status_icon, pixbuf);
        (api.g_object_unref)(pixbuf);
    }

    unsafe extern "C" fn on_activate(_icon: *mut c_void, user_data: *mut c_void) {
        if user_data.is_null() {
            return;
        }
        // SAFETY: `user_data` points to `LinuxTrayState` kept alive until after `gtk_main` exits.
        let state = &*(user_data as *const LinuxTrayState);
        let _ = state.cmd_tx.send(TrayCommand::ShowWindow);
        state.repaint_ctx.request_repaint();
    }

    unsafe extern "C" fn on_popup_menu(
        _icon: *mut c_void,
        _button: c_uint,
        _activate_time: c_uint,
        user_data: *mut c_void,
    ) {
        if user_data.is_null() {
            return;
        }
        // SAFETY: `user_data` points to `LinuxTrayState` owned by the GTK thread.
        let state = &*(user_data as *const LinuxTrayState);
        (state.api.gtk_widget_show_all)(state.menu);
        (state.api.gtk_menu_popup_at_pointer)(state.menu, std::ptr::null());
    }

    unsafe extern "C" fn on_menu_show(_item: *mut c_void, user_data: *mut c_void) {
        on_activate(std::ptr::null_mut(), user_data);
    }

    unsafe extern "C" fn on_menu_quit(_item: *mut c_void, user_data: *mut c_void) {
        if user_data.is_null() {
            return;
        }
        // SAFETY: `user_data` points to `LinuxTrayState` owned by the GTK thread.
        let state = &*(user_data as *const LinuxTrayState);
        let _ = state.cmd_tx.send(TrayCommand::Quit);
        state.repaint_ctx.request_repaint();
    }

    unsafe extern "C" fn on_idle_apply(user_data: *mut c_void) -> c_int {
        if user_data.is_null() {
            return 0;
        }
        // SAFETY: Runs on the GTK main-loop thread while `LinuxTrayState` is live.
        let state = &*(user_data as *const LinuxTrayState);
        let (tooltip, icon_rgba, quit) = if let Ok(mut guard) = state.pending.lock() {
            (guard.tooltip.take(), guard.icon_rgba.take(), guard.quit)
        } else {
            (None, None, false)
        };
        if quit {
            (state.api.gtk_status_icon_set_visible)(state.status_icon, 0);
            (state.api.gtk_main_quit)();
            return 0;
        }
        if let Some(tip) = tooltip {
            if let Ok(c_tip) = CString::new(tip) {
                (state.api.gtk_status_icon_set_tooltip_text)(state.status_icon, c_tip.as_ptr());
            }
        }
        if let Some((rgba, w, h)) = icon_rgba {
            apply_icon(&state.api, state.status_icon, rgba, w, h);
        }
        0 // G_SOURCE_REMOVE
    }

    pub struct PlatformTrayBackend {
        g_idle_add: Option<GIdleAddFn>,
        state_ptr: usize,
        pending: Arc<Mutex<PendingLinuxUpdate>>,
        join_handle: Option<std::thread::JoinHandle<()>>,
    }

    impl PlatformTrayBackend {
        pub fn start(
            cmd_tx: Sender<TrayCommand>,
            repaint_ctx: eframe::egui::Context,
            initial_icon: Option<(Vec<u8>, u32, u32)>,
        ) -> (bool, Self) {
            let pending = Arc::new(Mutex::new(PendingLinuxUpdate {
                tooltip: None,
                icon_rgba: None,
                quit: false,
            }));

            // Skip GTK initialization in headless environments (e.g. unit tests or SSH sessions).
            if std::env::var_os("DISPLAY").is_none() {
                return (
                    false,
                    Self {
                        g_idle_add: None,
                        state_ptr: 0,
                        pending,
                        join_handle: None,
                    },
                );
            }

            let Some(api) = GtkApi::load() else {
                return (
                    false,
                    Self {
                        g_idle_add: None,
                        state_ptr: 0,
                        pending,
                        join_handle: None,
                    },
                );
            };

            let pending_bg = Arc::clone(&pending);
            let (ready_tx, ready_rx) = mpsc::channel::<usize>();
            let g_idle_add = api.g_idle_add;

            let handle = std::thread::Builder::new()
                .name("ctdozlite-tray-gtk".into())
                .spawn(move || {
                    // SAFETY: All GTK calls execute sequentially on this dedicated thread.
                    unsafe {
                        if (api.gtk_init_check)(std::ptr::null_mut(), std::ptr::null_mut()) == 0 {
                            let _ = ready_tx.send(0);
                            return;
                        }
                        let status_icon = (api.gtk_status_icon_new)();
                        if status_icon.is_null() {
                            let _ = ready_tx.send(0);
                            return;
                        }
                        (api.gtk_status_icon_set_tooltip_text)(
                            status_icon,
                            b"ctdozlite\0".as_ptr() as *const c_char,
                        );
                        if let Some((rgba, w, h)) = initial_icon {
                            apply_icon(&api, status_icon, rgba, w, h);
                        }

                        let menu = (api.gtk_menu_new)();
                        let lbl_show =
                            CString::new("Mở ctdozlite").expect("static label has no NUL");
                        let lbl_quit =
                            CString::new("Thoát hoàn toàn").expect("static label has no NUL");
                        let item_show = (api.gtk_menu_item_new_with_label)(lbl_show.as_ptr());
                        let item_quit = (api.gtk_menu_item_new_with_label)(lbl_quit.as_ptr());
                        (api.gtk_menu_shell_append)(menu, item_show);
                        (api.gtk_menu_shell_append)(menu, item_quit);

                        let state = Box::new(LinuxTrayState {
                            api,
                            status_icon,
                            menu,
                            cmd_tx,
                            repaint_ctx,
                            pending: pending_bg,
                        });
                        let state_ptr = Box::into_raw(state);

                        (api.g_signal_connect_data)(
                            status_icon,
                            b"activate\0".as_ptr() as *const c_char,
                            on_activate as *const c_void,
                            state_ptr as *mut c_void,
                            std::ptr::null(),
                            0,
                        );
                        (api.g_signal_connect_data)(
                            status_icon,
                            b"popup-menu\0".as_ptr() as *const c_char,
                            on_popup_menu as *const c_void,
                            state_ptr as *mut c_void,
                            std::ptr::null(),
                            0,
                        );
                        (api.g_signal_connect_data)(
                            item_show,
                            b"activate\0".as_ptr() as *const c_char,
                            on_menu_show as *const c_void,
                            state_ptr as *mut c_void,
                            std::ptr::null(),
                            0,
                        );
                        (api.g_signal_connect_data)(
                            item_quit,
                            b"activate\0".as_ptr() as *const c_char,
                            on_menu_quit as *const c_void,
                            state_ptr as *mut c_void,
                            std::ptr::null(),
                            0,
                        );

                        (api.gtk_status_icon_set_visible)(status_icon, 1);
                        let _ = ready_tx.send(state_ptr as usize);

                        (api.gtk_main)();

                        // SAFETY: `gtk_main` has returned; no further GTK callbacks can run.
                        drop(Box::from_raw(state_ptr));
                    }
                })
                .ok();

            let state_ptr = ready_rx
                .recv_timeout(std::time::Duration::from_millis(800))
                .unwrap_or(0);
            let active = state_ptr != 0;
            (
                active,
                Self {
                    g_idle_add: active.then_some(g_idle_add),
                    state_ptr,
                    pending,
                    join_handle: handle,
                },
            )
        }

        pub fn update(&mut self, tooltip: String, icon_rgba: Option<(Vec<u8>, u32, u32)>) {
            let Some(g_idle_add) = self.g_idle_add else {
                return;
            };
            if self.state_ptr == 0 {
                return;
            }
            if let Ok(mut guard) = self.pending.lock() {
                guard.tooltip = Some(tooltip);
                if icon_rgba.is_some() {
                    guard.icon_rgba = icon_rgba;
                }
            }
            // SAFETY: `g_idle_add` is thread-safe and schedules `on_idle_apply` on the GTK thread.
            unsafe {
                g_idle_add(on_idle_apply, self.state_ptr as *mut c_void);
            }
        }

        pub fn shutdown(&mut self) {
            if let (Some(g_idle_add), ptr) = (self.g_idle_add.take(), self.state_ptr) {
                self.state_ptr = 0;
                if ptr != 0 {
                    if let Ok(mut guard) = self.pending.lock() {
                        guard.quit = true;
                    }
                    // SAFETY: Schedules `gtk_main_quit` on the GTK main-loop thread.
                    unsafe {
                        g_idle_add(on_idle_apply, ptr as *mut c_void);
                    }
                }
            }
            if let Some(handle) = self.join_handle.take() {
                let _ = handle.join();
            }
        }
    }
}

// ---------------------------------------------------------------------------
// macOS / other platforms fallback (minimizes to Dock so the window stays reachable)
// ---------------------------------------------------------------------------

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
mod platform {
    use super::*;

    pub struct PlatformTrayBackend;

    impl PlatformTrayBackend {
        pub fn start(
            _cmd_tx: Sender<TrayCommand>,
            _repaint_ctx: eframe::egui::Context,
            _initial_icon: Option<(Vec<u8>, u32, u32)>,
        ) -> (bool, Self) {
            (false, Self)
        }

        pub fn update(&mut self, _tooltip: String, _icon_rgba: Option<(Vec<u8>, u32, u32)>) {}

        pub fn shutdown(&mut self) {}
    }
}

use platform::PlatformTrayBackend;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_close_action_minimizes_when_enabled_and_not_quitting() {
        assert_eq!(
            resolve_close_action(true, false),
            CloseAction::MinimizeToTray
        );
        assert_eq!(resolve_close_action(false, false), CloseAction::Quit);
        assert_eq!(resolve_close_action(true, true), CloseAction::Quit);
        assert_eq!(resolve_close_action(false, true), CloseAction::Quit);
    }

    #[test]
    fn tray_tooltip_and_simple_notification_format_counts() {
        assert_eq!(format_tray_tooltip(0), "ctdozlite");
        assert_eq!(format_tray_tooltip(3), "ctdozlite — Có 3 tin nhắn mới");
        assert_eq!(format_simple_notification(1), "Có 1 tin nhắn mới");
        assert_eq!(format_simple_notification(7), "Có 7 tin nhắn mới");
        assert_eq!(format_simple_notification(0), "Có 1 tin nhắn mới");
    }

    #[test]
    fn build_tray_bubble_payload_respects_mode_and_notification_toggle() {
        assert_eq!(
            build_tray_bubble_payload(TrayBubbleMode::Off, true, 5, "Alice", "Hello", "t1"),
            None
        );
        assert_eq!(
            build_tray_bubble_payload(TrayBubbleMode::Full, false, 5, "Alice", "Hello", "t1"),
            None
        );
        assert_eq!(
            build_tray_bubble_payload(TrayBubbleMode::Full, true, 0, "Alice", "Hello", "t1"),
            None
        );

        assert_eq!(
            build_tray_bubble_payload(TrayBubbleMode::Simple, true, 4, "Alice", "Secret", "t1"),
            Some(TrayBubbleContent::Simple {
                unread_total: 4,
                text: "Có 4 tin nhắn mới".to_string(),
            })
        );

        assert_eq!(
            build_tray_bubble_payload(TrayBubbleMode::Full, true, 2, "Alice", "Xin chào", "t1"),
            Some(TrayBubbleContent::Full {
                unread_total: 2,
                sender_name: "Alice".to_string(),
                preview: "Xin chào".to_string(),
                thread_id: "t1".to_string(),
            })
        );
    }

    #[test]
    fn tray_bubble_mode_serde_roundtrip_handles_all_variants() {
        for (mode, expected_json) in [
            (TrayBubbleMode::Full, "\"full\""),
            (TrayBubbleMode::Simple, "\"simple\""),
            (TrayBubbleMode::Off, "\"off\""),
        ] {
            let raw = serde_json::to_string(&mode).unwrap();
            assert_eq!(raw, expected_json);
            let parsed: TrayBubbleMode = serde_json::from_str(&raw).unwrap();
            assert_eq!(parsed, mode);
        }
    }

    #[test]
    fn tray_bubble_position_clamps_to_bottom_right_corner() {
        let full_size = tray_bubble_window_size(&TrayBubbleContent::Full {
            unread_total: 1,
            sender_name: "A".into(),
            preview: "B".into(),
            thread_id: "t1".into(),
        });
        let simple_size = tray_bubble_window_size(&TrayBubbleContent::Simple {
            unread_total: 1,
            text: "Có 1 tin nhắn mới".into(),
        });
        assert!(simple_size[0] < full_size[0]);
        assert!(simple_size[1] < full_size[1]);
        assert_eq!(
            tray_bubble_position(Some([1920.0, 1080.0]), full_size),
            Some([1920.0 - full_size[0] - 18.0, 1080.0 - full_size[1] - 64.0])
        );
        assert_eq!(tray_bubble_position(None, simple_size), None);
    }
}
