use super::*;

/// Computes the vertical height reserved for the central chat message ScrollArea
/// so the composer toolbar and optional sticker picker remain visible on compact windows (e.g. 480x360).
pub(crate) fn compute_chat_stream_height(avail_h: f32, reserved_bottom_h: f32) -> f32 {
    if !avail_h.is_finite() || avail_h <= 0.0 {
        return 64.0;
    }
    // Never let the message ScrollArea claim more height than remains above the composer;
    // keep a small floor (48px) only when window is nearly degenerate.
    (avail_h - reserved_bottom_h).max(48.0)
}

/// Resolves right-drawer circle action #4 ("Quản lý nhóm" / "Đồng bộ lịch sử"):
/// returns `(next_ext_open, should_scroll_to_workspace, should_sync_history)`.
pub(crate) fn resolve_group_manage_click(is_group: bool, currently_open: bool) -> (bool, bool, bool) {
    if is_group {
        let next = !currently_open;
        (next, next, false)
    } else {
        (currently_open, false, true)
    }
}

/// Returns `Some(target_bottom_y)` when `chat_scroll` rendered at a stale offset while forced
/// or stuck to bottom, so the frame discards and re-renders aligned to the bottom.
pub(crate) fn compute_chat_scroll_resync(
    force_bottom: bool,
    jump_active: bool,
    rendered_offset_y: f32,
    post_offset_y: f32,
    content_h: f32,
    inner_h: f32,
) -> Option<f32> {
    if jump_active || !content_h.is_finite() || !inner_h.is_finite() {
        return None;
    }
    let max_offset = (content_h - inner_h).max(0.0);
    let rendered_stale = (rendered_offset_y - max_offset).abs() > 1.0;
    let stuck_at_bottom = (post_offset_y - max_offset).abs() <= 1.0;
    if (force_bottom && (rendered_stale || !stuck_at_bottom))
        || (stuck_at_bottom && rendered_stale)
    {
        Some(max_offset)
    } else {
        None
    }
}

/// Persists snapped bottom offset and requests an immediate multipass discard (or repaint fallback).
fn sync_chat_scroll_bottom_pass(
    ctx: &egui::Context,
    scroll_id: Id,
    target_y: f32,
    offset_x: f32,
) {
    let mut state = egui::scroll_area::State::default();
    state.offset = Vec2::new(offset_x, target_y);
    state.store(ctx, scroll_id);
    ctx.request_discard("chat_scroll_bottom_sync");
    if !ctx.will_discard() {
        ctx.request_repaint();
    }
}

/// Computes the overlay/panel width for the conversation Info Drawer at a given viewport width.
pub(crate) fn compute_compact_drawer_width(screen_w: f32) -> f32 {
    if screen_w < 880.0 {
        (screen_w * 0.85).clamp(240.0, 340.0)
    } else {
        (screen_w * 0.27).clamp(276.0, 340.0)
    }
}

/// Computes total width reserved for the right-aligned action buttons in the Chat Header.
pub(crate) fn compute_chat_header_actions_width(is_group: bool, is_narrow_w: bool) -> f32 {
    // Buttons: search(34) + vanish(34) + audio(34) + video(96 or 34) + divider(8) + drawer(34) + gaps(20)
    let vid_w = if is_group && !is_narrow_w { 96.0 } else { 34.0 };
    34.0 * 4.0 + vid_w + 8.0 + 5.0 * 4.0 + 8.0
}

/// Computes exact width reserved for the Chat Header right action cluster accounting for
/// narrow-mode compaction and whether voice/video call buttons are shown.
pub(crate) fn compute_chat_header_actions_width_exact(
    is_group: bool,
    is_narrow_w: bool,
    show_calls: bool,
) -> f32 {
    if is_narrow_w {
        let btn = 30.0_f32;
        let gap = 2.0_f32;
        let count = 2usize + if show_calls { 2 } else { 0 };
        btn * (count as f32) + gap * ((count - 1) as f32) + 10.0
    } else {
        let btn = 34.0_f32;
        let gap = 4.0_f32;
        let vid_w = if is_group { 96.0 } else { btn };
        let items_w = btn /*drawer*/ + 8.0 /*divider*/ + btn /*vanish*/ + btn /*search*/
            + if show_calls { vid_w + btn /*audio*/ } else { 0.0 };
        let count = 4usize + if show_calls { 2 } else { 0 };
        items_w + gap * ((count - 1) as f32) + 10.0
    }
}

/// Computes exact pixels reserved on the right side of a sidebar thread row header.
pub(crate) fn compute_thread_row_reserved_right(
    time_w: f32,
    is_pinned: bool,
    is_muted: bool,
) -> f32 {
    if !time_w.is_finite() || time_w <= 0.0 {
        return 14.0;
    }
    let pin_w = if is_pinned { 16.0 } else { 0.0 };
    let mute_w = if is_muted { 16.0 } else { 0.0 };
    9.0 + time_w + 10.0 + pin_w + mute_w + 6.0
}

fn trim_hhmmss_fallback(fallback: &str) -> &str {
    let b = fallback.as_bytes();
    if b.len() == 8
        && b[2] == b':'
        && b[5] == b':'
        && b[0].is_ascii_digit()
        && b[1].is_ascii_digit()
        && b[3].is_ascii_digit()
        && b[4].is_ascii_digit()
        && b[6].is_ascii_digit()
        && b[7].is_ascii_digit()
    {
        &fallback[..5]
    } else {
        fallback
    }
}

pub(crate) fn format_sidebar_time(ts_raw: i64, now_unix_secs: i64, fallback: &str) -> String {
    use chrono::{Datelike, Timelike};
    let clean_fb = trim_hhmmss_fallback(fallback);
    if ts_raw <= 0 {
        return clean_fb.to_string();
    }
    let secs = if ts_raw > 10_000_000_000 {
        ts_raw / 1000
    } else {
        ts_raw
    };
    let (Some(utc_dt), Some(now_utc)) = (
        chrono::DateTime::from_timestamp(secs, 0),
        chrono::DateTime::from_timestamp(now_unix_secs, 0),
    ) else {
        return clean_fb.to_string();
    };
    let dt = utc_dt.with_timezone(&chrono::Local);
    let now_dt = now_utc.with_timezone(&chrono::Local);
    if dt.date_naive() == now_dt.date_naive() {
        format!("{:02}:{:02}", dt.hour(), dt.minute())
    } else if dt.year() == now_dt.year() {
        format!("{:02}/{:02}", dt.day(), dt.month())
    } else {
        format!("{:02}/{:02}/{:02}", dt.day(), dt.month(), dt.year().rem_euclid(100))
    }
}

pub(super) fn fit_text_to_width(ui: &egui::Ui, text: &str, font: &FontId, max_w: f32) -> String {
    if max_w < 8.0 || text.is_empty() {
        return String::new();
    }
    let full_w = ui.fonts(|f| f.layout_no_wrap(text.to_string(), font.clone(), Color32::WHITE).size().x);
    if full_w <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut lo = 0usize;
    let mut hi = chars.len();
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        let mut candidate: String = chars[..mid].iter().collect();
        candidate.push('…');
        let w = ui.fonts(|f| f.layout_no_wrap(candidate, font.clone(), Color32::WHITE).size().x);
        if w <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    if lo == 0 {
        return String::new();
    }
    let mut out: String = chars[..lo].iter().collect();
    out.push('…');
    out
}

/// Replaces only the active `@mention` token at or before `cursor_char` while preserving trailing text.
pub(crate) fn replace_active_mention_in_text(
    text: &str,
    cursor_char: Option<usize>,
    mention_name: &str,
) -> Option<(String, usize)> {
    let cursor_byte = match cursor_char {
        Some(ci) => text
            .char_indices()
            .nth(ci)
            .map(|(b, _)| b)
            .unwrap_or(text.len()),
        None => text.len(),
    };
    let head = &text[..cursor_byte];
    let (at_pos, _q) = extract_active_mention_query(head)?;
    let prefix = &text[..at_pos];
    let suffix = &text[cursor_byte..];
    let inserted = if suffix.starts_with(' ') {
        format!("@{mention_name}")
    } else {
        format!("@{mention_name} ")
    };
    let new_cursor_char = prefix.chars().count() + inserted.chars().count();
    let new_text = format!("{prefix}{inserted}{suffix}");
    Some((new_text, new_cursor_char))
}

/// Cached sidebar filter+sort result (query, filter, len, fingerprint, selected, indices, at).
pub(crate) type ThreadListCache = Option<(String, String, usize, u64, usize, Vec<usize>, std::time::Instant)>;

impl ZaloGuiApp {
    /// Start loading the full-resolution texture the image viewer shows. Message bubbles and
    /// the media grid keep a 480 px copy; the `hd_` key keeps this one (and its disk cache) apart.
    pub(super) fn request_hd_texture(&mut self, full_url: &str) -> Option<String> {
        let lower_u = full_url.to_lowercase();
        let is_direct_img = crate::chat::is_zalo_photo_cdn_url(full_url)
            || (!lower_u.starts_with("http://") && !lower_u.starts_with("https://"));
        if full_url.is_empty() || !is_direct_img {
            return None;
        }
        let hk = media_texture_key("hd_", full_url);
        self.request_sticker_image(hk.clone(), full_url.to_string());
        Some(hk)
    }

    pub(super) fn render_chat_workspace(&mut self, ctx: &egui::Context, pal: &ThemePalette) {
        // Responsive breakpoints based on live viewport width
        let screen_rect = ctx.screen_rect();
        let screen_w = screen_rect.width();
        let is_compact_w = screen_w < 880.0;
        let is_narrow_w = screen_w < 620.0;
        let sidebar_is_rail = is_narrow_w || self.sidebar_collapsed;
        if self.last_sidebar_rail != sidebar_is_rail {
            self.last_sidebar_rail = sidebar_is_rail;
            ctx.request_repaint();
        }
        let left_rail_w = if is_narrow_w { 52.0 } else { 62.0 };

        egui::SidePanel::left("left_nav_rail")
            .resizable(false)
            .exact_width(left_rail_w)
            .frame(
                egui::Frame::none()
                    .fill(pal.bg_app)
                    .inner_margin(Margin::symmetric(if is_narrow_w { 4.0 } else { 8.0 }, 14.0))
                    .stroke(Stroke::new(1.0_f32, pal.border)),
            )
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    // User Avatar Button with Cutout Online Status Dot
                    let (av_rect, av_resp) =
                        ui.allocate_exact_size(Vec2::new(40.0, 40.0), Sense::click());
                    let user_disp = if self.user_name.is_empty() {
                        "Người dùng Zalo"
                    } else {
                        &self.user_name
                    };
                    paint_user_avatar(
                        ui.painter(),
                        av_rect.center(),
                        20.0,
                        user_disp,
                        false,
                        self.user_avatar.as_deref(),
                        &self.sticker_textures,
                        &mut self.loading_stickers,
                    );
                    if av_resp.hovered() || self.profile_menu_open {
                        ui.painter().circle_stroke(
                            av_rect.center(),
                            21.0,
                            Stroke::new(2.0_f32, pal.primary_hover),
                        );
                    }
                    if self.settings.show_online_status {
                        let dot_c = Pos2::new(av_rect.right() - 4.0, av_rect.bottom() - 4.0);
                        ui.painter().circle_filled(dot_c, 6.5, pal.bg_app);
                        ui.painter().circle_filled(dot_c, 4.5, pal.accent_online);
                    }

                    if av_resp
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(format!(
                            "{} (Đang trực tuyến — Bấm để mở menu tài khoản)",
                            if self.user_name.is_empty() {
                                "Tài khoản Zalo"
                            } else {
                                &self.user_name
                            }
                        ))
                        .clicked()
                    {
                        self.profile_menu_open = !self.profile_menu_open;
                        if self.profile_menu_open {
                            self.refresh_account_menu_accounts();
                        }
                    }

                    ui.add_space(18.0);

                    // Navigation Icon 1: Tin nhắn (All / Active Chat)
                    let is_msg_nav = !self.feed_modal_open
                        && !self.contacts_view_open
                        && matches!(self.thread_filter, ThreadFilter::All | ThreadFilter::Other);
                    let (nav1_rect, nav1_resp) =
                        ui.allocate_exact_size(Vec2::new(42.0, 42.0), Sense::click());
                    if is_msg_nav {
                        ui.painter().rect_filled(
                            nav1_rect,
                            Rounding::same(11.0),
                            pal.primary.linear_multiply(0.18),
                        );
                        let pill = Rect::from_min_size(
                            Pos2::new(nav1_rect.left() - 6.0, nav1_rect.center().y - 10.0),
                            Vec2::new(3.5, 20.0),
                        );
                        ui.painter()
                            .rect_filled(pill, Rounding::same(2.0), pal.primary);
                    } else if nav1_resp.hovered() {
                        ui.painter()
                            .rect_filled(nav1_rect, Rounding::same(11.0), pal.bg_hover);
                    }
                    draw_icon_chat_nav(
                        ui.painter(),
                        nav1_rect.center(),
                        19.0,
                        if is_msg_nav {
                            pal.primary_hover
                        } else {
                            pal.text_secondary
                        },
                    );
                    let nav_unread: usize = self.unread_counts.values().sum();
                    if nav_unread > 0 {
                        let badge_txt = if nav_unread > 99 {
                            "99+".to_string()
                        } else {
                            nav_unread.to_string()
                        };
                        let bw = if badge_txt.len() >= 3 {
                            24.0
                        } else if badge_txt.len() == 2 {
                            19.0
                        } else {
                            15.0
                        };
                        let badge_rect = Rect::from_center_size(
                            Pos2::new(nav1_rect.right() - 6.0, nav1_rect.top() + 7.0),
                            Vec2::new(bw, 15.0),
                        );
                        ui.painter().rect_filled(
                            badge_rect,
                            Rounding::same(7.5),
                            pal.danger,
                        );
                        ui.painter().rect_stroke(
                            badge_rect,
                            Rounding::same(7.5),
                            Stroke::new(1.2_f32, pal.bg_app),
                        );
                        ui.painter().text(
                            badge_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            badge_txt,
                            FontId::proportional(9.8),
                            Color32::WHITE,
                        );
                    }
                    if nav1_resp
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text("Tin nhắn")
                        .clicked()
                    {
                        self.feed_modal_open = false;
                        self.contacts_view_open = false;
                        self.thread_filter = ThreadFilter::All;
                    }

                    ui.add_space(6.0);

                    // Navigation Icon 2: Danh bạ (Unified Friends + Groups + Invites matching Zalo PC)
                    let direct_cnt = self
                        .threads
                        .iter()
                        .filter(|t| !t.is_group && !t.name.contains("Cloud của tôi"))
                        .count();
                    let group_cnt = self.threads.iter().filter(|t| t.is_group).count();
                    let is_contacts_nav = !self.feed_modal_open && self.contacts_view_open;
                    let (nav2_rect, nav2_resp) =
                        ui.allocate_exact_size(Vec2::new(42.0, 42.0), Sense::click());
                    if is_contacts_nav {
                        ui.painter().rect_filled(
                            nav2_rect,
                            Rounding::same(11.0),
                            pal.primary.linear_multiply(0.18),
                        );
                        let pill = Rect::from_min_size(
                            Pos2::new(nav2_rect.left() - 6.0, nav2_rect.center().y - 10.0),
                            Vec2::new(3.5, 20.0),
                        );
                        ui.painter()
                            .rect_filled(pill, Rounding::same(2.0), pal.primary);
                    } else if nav2_resp.hovered() {
                        ui.painter()
                            .rect_filled(nav2_rect, Rounding::same(11.0), pal.bg_hover);
                    }
                    draw_icon_contacts(
                        ui.painter(),
                        nav2_rect.center(),
                        19.0,
                        if is_contacts_nav {
                            pal.primary_hover
                        } else {
                            pal.text_secondary
                        },
                    );
                    if nav2_resp
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(format!("Danh bạ ({direct_cnt} bạn bè · {group_cnt} nhóm)"))
                        .clicked()
                    {
                        self.feed_modal_open = false;
                        self.contacts_view_open = !self.contacts_view_open;
                    }

                    ui.add_space(6.0);

                    // Navigation Icon 3: Cloud của tôi
                    let is_cloud_selected = !self.feed_modal_open
                        && !self.contacts_view_open
                        && self
                            .threads
                            .get(self.selected_thread_index)
                            .map(|t| t.name.contains("Cloud của tôi"))
                            .unwrap_or(false);
                    let (nav3_rect, nav3_resp) =
                        ui.allocate_exact_size(Vec2::new(42.0, 42.0), Sense::click());
                    if is_cloud_selected {
                        ui.painter().rect_filled(
                            nav3_rect,
                            Rounding::same(11.0),
                            pal.primary.linear_multiply(0.18),
                        );
                    } else if nav3_resp.hovered() {
                        ui.painter()
                            .rect_filled(nav3_rect, Rounding::same(11.0), pal.bg_hover);
                    }
                    draw_icon_cloud(
                        ui.painter(),
                        nav3_rect.center(),
                        19.0,
                        if is_cloud_selected {
                            pal.primary_hover
                        } else {
                            pal.text_secondary
                        },
                    );
                    if nav3_resp
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text("Cloud của tôi")
                        .clicked()
                    {
                        self.feed_modal_open = false;
                        self.contacts_view_open = false;
                        if let Some((cidx, cthread)) = self
                            .threads
                            .iter()
                            .enumerate()
                            .find(|(_, t)| t.name.contains("Cloud của tôi"))
                        {
                            let cid = cthread.id.clone();
                            let cur_len = cthread.messages.len();
                            self.switch_thread_with_draft(cidx);
                            if let Some(tx) = WORKER_TX.get() {
                                let _ = tx.send(WorkerCmd::LoadGroupHistory {
                                    group_id: cid,
                                    is_group: false,
                                    have: cur_len,
                                    user_initiated: false,
                                });
                            }
                        }
                    }

                    ui.add_space(6.0);

                    // Navigation Icon 4: Nhật ký (Social Feed & Profile)
                    let (nav4_rect, nav4_resp) =
                        ui.allocate_exact_size(Vec2::new(42.0, 42.0), Sense::click());
                    if self.feed_modal_open {
                        ui.painter().rect_filled(
                            nav4_rect,
                            Rounding::same(11.0),
                            pal.primary.linear_multiply(0.18),
                        );
                        let pill = Rect::from_min_size(
                            Pos2::new(nav4_rect.left() - 6.0, nav4_rect.center().y - 10.0),
                            Vec2::new(3.5, 20.0),
                        );
                        ui.painter()
                            .rect_filled(pill, Rounding::same(2.0), pal.primary);
                    } else if nav4_resp.hovered() {
                        ui.painter()
                            .rect_filled(nav4_rect, Rounding::same(11.0), pal.bg_hover);
                    }
                    draw_icon_feed(
                        ui.painter(),
                        nav4_rect.center(),
                        19.0,
                        if self.feed_modal_open {
                            pal.primary_hover
                        } else {
                            pal.text_secondary
                        },
                    );
                    if nav4_resp
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text("Tường nhà / Nhật ký bạn bè")
                        .clicked()
                    {
                        self.contacts_view_open = false;
                        self.feed_modal_open = true;
                        self.trigger_feed_timeline_load();
                    }

                    // Push bottom actions to the bottom of the Left Rail
                    let rem_h = (ui.available_height() - 100.0).max(12.0);
                    ui.add_space(rem_h);

                    // Bottom Action 1: Background Sync Indicator Icon
                    let (sync_rect, sync_resp) =
                        ui.allocate_exact_size(Vec2::new(40.0, 40.0), Sense::click());
                    if sync_resp.hovered() {
                        ui.painter()
                            .rect_filled(sync_rect, Rounding::same(10.0), pal.bg_hover);
                    }
                    draw_icon_refresh(
                        ui.painter(),
                        sync_rect.center(),
                        17.0,
                        if sync_resp.hovered() {
                            pal.accent_online
                        } else {
                            pal.text_secondary
                        },
                    );
                    ui.painter().circle_filled(
                        Pos2::new(sync_rect.right() - 9.0, sync_rect.top() + 9.0),
                        3.0,
                        pal.accent_online,
                    );
                    if sync_resp
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(format!(
                            "📲 Đồng bộ tin nhắn từ điện thoại & Làm mới (Bấm để đồng bộ) · {}",
                            self.status_msg
                        ))
                        .clicked()
                    {
                        self.phone_sync_progress = 0.05;
                        self.phone_sync_status =
                            "📲 Đang gửi yêu cầu đồng bộ tin nhắn tới điện thoại…".into();
                        let threads = self.threads.clone();
                        if let Some(tx) = WORKER_TX.get() {
                            let _ = tx.send(WorkerCmd::SyncPhoneMessages {
                                threads,
                                send_phone_prompt: true,
                            });
                        }
                        self.show_toast("📲 Đang gửi yêu cầu đồng bộ tin nhắn tới điện thoại…");
                    }

                    ui.add_space(6.0);

                    // Bottom Action 2: Theme / Settings Icon
                    // Bottom Action 2: Settings Modal Button
                    let has_upd_badge = self
                        .update_info
                        .as_ref()
                        .map(|u| u.has_update)
                        .unwrap_or(false);
                    let (set_rect, set_resp) =
                        ui.allocate_exact_size(Vec2::new(40.0, 40.0), Sense::click());
                    if self.settings_modal_open {
                        ui.painter().rect_filled(
                            set_rect,
                            Rounding::same(10.0),
                            pal.primary.linear_multiply(0.18),
                        );
                    } else if set_resp.hovered() {
                        ui.painter()
                            .rect_filled(set_rect, Rounding::same(10.0), pal.bg_hover);
                    }
                    draw_icon_settings(
                        ui.painter(),
                        set_rect.center(),
                        17.5,
                        if self.settings_modal_open {
                            pal.primary_hover
                        } else if set_resp.hovered() {
                            pal.text_primary
                        } else {
                            pal.text_secondary
                        },
                    );
                    if has_upd_badge {
                        ui.painter().circle_filled(
                            Pos2::new(set_rect.right() - 8.0, set_rect.top() + 8.0),
                            4.2,
                            pal.accent_online,
                        );
                    }
                    let set_tip = if let Some(ref u) = self.update_info {
                        if u.has_update {
                            format!(
                                "Cài đặt Zalo (🚀 Có bản cập nhật mới v{})",
                                u.latest_version
                            )
                        } else {
                            format!("Cài đặt Zalo (v{})", env!("CARGO_PKG_VERSION"))
                        }
                    } else {
                        format!("Cài đặt Zalo (v{})", env!("CARGO_PKG_VERSION"))
                    };
                    if set_resp
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(set_tip)
                        .clicked()
                    {
                        self.settings_modal_open = !self.settings_modal_open;
                        if self.settings_modal_open {
                            if has_upd_badge {
                                self.settings_tab = SettingsTab::Update;
                            }
                            let _ = crate::media::list_media_devices_nonblocking(false);
                            ctx.request_repaint();
                        }
                    }
                });
            });

        if self.contacts_view_open {
            self.render_contacts_page(ctx, pal);
            self.render_profile_popover(ctx, pal);
            self.render_wipe_confirm(ctx, pal);
            self.render_logout_confirm(ctx, pal);
            self.render_toast_overlay(ctx, pal);
            self.render_forward_dialog(ctx, pal);
            self.render_mention_profile_sheet(ctx, pal);
            self.render_reactions_dialog(ctx, pal);
            self.render_call_overlay(ctx, pal);
            self.render_image_viewer_modal(ctx, pal);
            self.render_video_player_modal(ctx, pal);
            self.render_doc_viewer_modal(ctx, pal);
            self.render_phone_lookup_modal(ctx, pal);
            self.render_settings_modal(ctx, pal);
            self.render_hidden_pin_modal(ctx, pal);
            return;
        }
        if self.feed_modal_open {
            self.render_feed_page(ctx, pal);
            self.render_profile_popover(ctx, pal);
            self.render_wipe_confirm(ctx, pal);
            self.render_logout_confirm(ctx, pal);
            self.render_toast_overlay(ctx, pal);
            self.render_forward_dialog(ctx, pal);
            self.render_mention_profile_sheet(ctx, pal);
            self.render_reactions_dialog(ctx, pal);
            self.render_call_overlay(ctx, pal);
            self.render_image_viewer_modal(ctx, pal);
            self.render_video_player_modal(ctx, pal);
            self.render_doc_viewer_modal(ctx, pal);
            self.render_phone_lookup_modal(ctx, pal);
            self.render_settings_modal(ctx, pal);
            self.render_hidden_pin_modal(ctx, pal);
            return;
        }
        // 2. CONVERSATION LIST SIDEBAR (Responsive width, auto-adapts on resize)
        let (sidebar_id, sidebar_min_w, sidebar_max_w) = if sidebar_is_rail {
            ("conversation_sidebar_narrow", 68.0_f32, 68.0_f32)
        } else {
            let min_w = (screen_w * 0.28).clamp(200.0, 240.0);
            let max_w = (screen_w - left_rail_w - 320.0).clamp(min_w, 420.0);
            ("conversation_sidebar", min_w, max_w)
        };
        let sidebar_safe_max_w = sidebar_max_w.max(sidebar_min_w);
        let sidebar_default_w = if sidebar_is_rail {
            68.0_f32
        } else {
            (screen_w * 0.30).clamp(sidebar_min_w, sidebar_safe_max_w)
        };
        egui::SidePanel::left(sidebar_id)
            .resizable(!sidebar_is_rail)
            .default_width(sidebar_default_w)
            .width_range(sidebar_min_w..=sidebar_safe_max_w)
            .frame(
                egui::Frame::none()
                    .fill(pal.bg_sidebar)
                    .stroke(Stroke::new(1.0_f32, pal.border)),
            )
            .show(ctx, |ui| {
                ui.set_min_width(ui.available_width());
                egui::Frame::none()
                    .inner_margin(Margin {
                        left: if sidebar_is_rail { 4.0 } else { 12.0 },
                        right: if sidebar_is_rail { 4.0 } else { 12.0 },
                        top: 12.0,
                        bottom: 8.0,
                    })
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        if sidebar_is_rail {
                            // Compact rail: expand button at top + icon-only search / lookup button
                            ui.vertical_centered(|ui| {
                                let (exp_r, exp_resp) =
                                    ui.allocate_exact_size(Vec2::new(42.0, 30.0), Sense::click());
                                ui.painter().rect_filled(
                                    exp_r,
                                    Rounding::same(8.0),
                                    if exp_resp.hovered() {
                                        pal.bg_hover
                                    } else {
                                        pal.bg_input
                                    },
                                );
                                ui.painter().rect_stroke(
                                    exp_r,
                                    Rounding::same(8.0),
                                    Stroke::new(1.0_f32, pal.border),
                                );
                                ui.painter().text(
                                    exp_r.center(),
                                    egui::Align2::CENTER_CENTER,
                                    "»",
                                    FontId::proportional(15.0),
                                    pal.primary_hover,
                                );
                                let exp_tip = if is_narrow_w {
                                    "Mở rộng cửa sổ & thoát chế độ thu gọn"
                                } else {
                                    "Mở rộng danh sách hội thoại"
                                };
                                if exp_resp
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text(exp_tip)
                                    .clicked()
                                {
                                    if is_narrow_w {
                                        self.expand_window_from_narrow(ctx);
                                    } else {
                                        self.sidebar_collapsed = false;
                                        ctx.request_repaint();
                                    }
                                }

                                ui.add_space(6.0);

                                let (srch_r, srch_resp) =
                                    ui.allocate_exact_size(Vec2::new(42.0, 32.0), Sense::click());
                                ui.painter()
                                    .rect_filled(srch_r, Rounding::same(8.0), pal.bg_input);
                                ui.painter().rect_stroke(
                                    srch_r,
                                    Rounding::same(8.0),
                                    Stroke::new(1.0_f32, pal.border),
                                );
                                draw_icon_search(
                                    ui.painter(),
                                    srch_r.center(),
                                    16.0,
                                    pal.primary_hover,
                                );
                                if srch_resp
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text("Tìm kiếm hội thoại & Tra cứu SĐT")
                                    .clicked()
                                {
                                    self.phone_modal_open = true;
                                }
                            });
                            ui.add_space(6.0);
                        } else {
                            // Search Box + Quick Phone Lookup (`+👤`) + Collapse Rail (`«`) Button
                            let avail_row_w = ui.available_width();
                            let mut trigger_phone_lookup: Option<String> = None;
                            let mut active_search_chips: Vec<String> = Vec::new();
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let search_box_w = (avail_row_w - 72.0).max(96.0);
                                let has_q = !self.search_query.is_empty();
                                let (sbox_rect, _) = ui.allocate_exact_size(
                                    Vec2::new(search_box_w, 32.0),
                                    Sense::hover(),
                                );
                                ui.painter().rect_filled(
                                    sbox_rect,
                                    Rounding::same(16.0),
                                    pal.bg_input,
                                );
                                let edit_min_x = sbox_rect.left() + 30.0;
                                let edit_max_x = (sbox_rect.right()
                                    - if has_q { 28.0 } else { 10.0 })
                                .max(edit_min_x + 24.0);
                                let edit_rect = Rect::from_min_max(
                                    Pos2::new(edit_min_x, sbox_rect.top() + 4.0),
                                    Pos2::new(edit_max_x, sbox_rect.bottom() - 4.0),
                                );
                                // Issue #133: Use a clipped child UI instead of `ui.put` so:
                                // 1) `ui.horizontal` cursor is NOT advanced a second time (which pushed `+👤` out of bounds).
                                // 2) Long hint / query text is strictly clipped inside `edit_rect` and never overlaps
                                //    the clear `X` button or `+👤` button when focused/active.
                                let mut edit_ui = ui.new_child(
                                    egui::UiBuilder::new()
                                        .max_rect(edit_rect)
                                        .layout(Layout::left_to_right(Align::Center)),
                                );
                                edit_ui.set_clip_rect(edit_rect.intersect(ui.clip_rect()));
                                let s_resp = edit_ui
                                    .add(
                                        egui::TextEdit::singleline(&mut self.search_query)
                                            .id(Id::new("sidebar_search_input"))
                                            .frame(false)
                                            .clip_text(true)
                                            .hint_text("Tìm kiếm")
                                            .desired_width(edit_rect.width()),
                                    )
                                    .on_hover_text(
                                        "Tìm hội thoại, SĐT hoặc tin nhắn (hỗ trợ bộ lọc: from: in: has:link|file|image|voice is:starred|pinned #tag \"cụm từ\")",
                                    );
                                let search_active = s_resp.has_focus() || has_q;
                                ui.painter().rect_stroke(
                                    sbox_rect,
                                    Rounding::same(16.0),
                                    Stroke::new(
                                        if s_resp.has_focus() { 1.3_f32 } else { 1.0_f32 },
                                        if search_active {
                                            pal.primary.linear_multiply(if s_resp.has_focus() {
                                                0.9
                                            } else {
                                                0.65
                                            })
                                        } else {
                                            pal.border
                                        },
                                    ),
                                );
                                draw_icon_search(
                                    ui.painter(),
                                    Pos2::new(sbox_rect.left() + 16.0, sbox_rect.center().y),
                                    13.5,
                                    if search_active {
                                        pal.primary_hover
                                    } else {
                                        pal.text_muted
                                    },
                                );
                                // Chip hiển thị filter operator đang dùng (WaveA2) — đặt ở hàng dưới thanh tìm kiếm để không đè viền trên (#133).
                                {
                                    let pq = crate::store::parse_search_query(&self.search_query);
                                    if let Some(f) = &pq.from {
                                        active_search_chips.push(format!("from:{f}"));
                                    }
                                    if let Some(t) = &pq.in_thread {
                                        active_search_chips.push(format!("in:{t}"));
                                    }
                                    for h in &pq.has {
                                        active_search_chips.push(match h {
                                            crate::store::SearchHas::Link => "has:link".to_string(),
                                            crate::store::SearchHas::File => "has:file".to_string(),
                                            crate::store::SearchHas::Image => "has:image".to_string(),
                                            crate::store::SearchHas::Voice => "has:voice".to_string(),
                                        });
                                    }
                                    if pq.is_starred {
                                        active_search_chips.push("is:starred".to_string());
                                    }
                                    if pq.is_pinned {
                                        active_search_chips.push("is:pinned".to_string());
                                    }
                                }
                                let is_ime_busy = self.ime_is_cjk && (self.ime_active || self.ime_just_committed);
                                if is_ime_busy && s_resp.lost_focus() {
                                    s_resp.request_focus();
                                }
                                let s_enter = (s_resp.lost_focus() || s_resp.has_focus())
                                    && ui.input(|i| i.key_pressed(Key::Enter))
                                    && !is_ime_busy;
                                let digits_cnt = self
                                    .search_query
                                    .chars()
                                    .filter(|c| c.is_ascii_digit())
                                    .count();
                                if s_enter && digits_cnt >= 8 {
                                    trigger_phone_lookup =
                                        Some(self.search_query.trim().to_string());
                                }
                                if has_q {
                                    let clr_rect = Rect::from_center_size(
                                        Pos2::new(sbox_rect.right() - 15.0, sbox_rect.center().y),
                                        Vec2::new(18.0, 18.0),
                                    );
                                    let clr_resp = ui.interact(
                                        clr_rect,
                                        Id::new("sidebar_search_clear_btn"),
                                        Sense::click(),
                                    );
                                    if clr_resp.hovered() {
                                        ui.painter().circle_filled(
                                            clr_rect.center(),
                                            8.5,
                                            pal.bg_hover,
                                        );
                                    }
                                    draw_lucide_icon(
                                        ui.painter(),
                                        clr_rect.center(),
                                        lucide::X,
                                        11.5,
                                        if clr_resp.hovered() {
                                            pal.text_primary
                                        } else {
                                            pal.text_muted
                                        },
                                    );
                                    if clr_resp
                                        .on_hover_cursor(CursorIcon::PointingHand)
                                        .on_hover_text("Xóa tìm kiếm")
                                        .clicked()
                                    {
                                        self.search_query.clear();
                                    }
                                }

                                // Add Friend / Lookup by Phone Button (`+👤`)
                                let (add_rect, add_resp) =
                                    ui.allocate_exact_size(Vec2::new(32.0, 32.0), Sense::click());
                                ui.painter().rect_filled(
                                    add_rect,
                                    Rounding::same(8.0),
                                    if self.phone_modal_open {
                                        pal.primary.linear_multiply(0.22)
                                    } else if add_resp.hovered() {
                                        pal.bg_hover
                                    } else {
                                        pal.bg_input
                                    },
                                );
                                ui.painter().rect_stroke(
                                    add_rect,
                                    Rounding::same(8.0),
                                    Stroke::new(
                                        1.0_f32,
                                        if self.phone_modal_open || add_resp.hovered() {
                                            pal.primary
                                        } else {
                                            pal.border
                                        },
                                    ),
                                );
                                draw_icon_user_plus(
                                    ui.painter(),
                                    add_rect.center(),
                                    16.5,
                                    if self.phone_modal_open || add_resp.hovered() {
                                        pal.primary_hover
                                    } else {
                                        pal.text_secondary
                                    },
                                );
                                if add_resp
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text("Tìm kiếm số điện thoại Zalo & Kết bạn")
                                    .clicked()
                                {
                                    self.phone_modal_open = true;
                                    let digits_cnt = self
                                        .search_query
                                        .chars()
                                        .filter(|c| c.is_ascii_digit())
                                        .count();
                                    if digits_cnt >= 8 && self.phone_modal_input.is_empty() {
                                        self.phone_modal_input =
                                            self.search_query.trim().to_string();
                                    }
                                }

                                // Collapse Sidebar to Icon Rail Button (`«`)
                                let (col_rect, col_resp) =
                                    ui.allocate_exact_size(Vec2::new(28.0, 32.0), Sense::click());
                                ui.painter().rect_filled(
                                    col_rect,
                                    Rounding::same(8.0),
                                    if col_resp.hovered() {
                                        pal.bg_hover
                                    } else {
                                        pal.bg_input
                                    },
                                );
                                ui.painter().rect_stroke(
                                    col_rect,
                                    Rounding::same(8.0),
                                    Stroke::new(1.0_f32, pal.border),
                                );
                                ui.painter().text(
                                    col_rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    "«",
                                    FontId::proportional(14.0),
                                    if col_resp.hovered() {
                                        pal.primary_hover
                                    } else {
                                        pal.text_secondary
                                    },
                                );
                                if col_resp
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text("Thu gọn danh sách thành thanh biểu tượng")
                                    .clicked()
                                {
                                    self.sidebar_collapsed = true;
                                    ctx.request_repaint();
                                }
                            });
                            if !active_search_chips.is_empty() {
                                ui.add_space(4.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = Vec2::new(4.0, 3.0);
                                    for chip in &active_search_chips {
                                        egui::Frame::none()
                                            .fill(pal.soft_tint(pal.primary))
                                            .stroke(Stroke::new(
                                                0.8_f32,
                                                pal.soft_stroke(pal.primary),
                                            ))
                                            .rounding(Rounding::same(6.0))
                                            .inner_margin(Margin::symmetric(6.0, 2.0))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new(chip)
                                                        .size(10.0)
                                                        .color(pal.primary_hover)
                                                        .strong(),
                                                );
                                            });
                                    }
                                });
                            }

                            if let Some(phone_str) = trigger_phone_lookup {
                                self.phone_modal_open = true;
                                self.phone_modal_input = phone_str.clone();
                                self.phone_lookup_loading = true;
                                self.phone_lookup_error = None;
                                self.phone_lookup_result = None;
                                if let Some(tx) = WORKER_TX.get() {
                                    let _ = tx.send(WorkerCmd::LookupPhone { phone: phone_str });
                                }
                            }
                            ui.add_space(10.0);

                            ui.horizontal(|ui| {
                                let split_enabled = self.settings.split_priority_inbox;
                                let avail_tab_w = ui.available_width();
                                let compact_tabs = split_enabled && avail_tab_w < 275.0;
                                let ultra_compact_tabs = split_enabled && avail_tab_w < 225.0;
                                let tab_font_size = if ultra_compact_tabs {
                                    11.5
                                } else if compact_tabs {
                                    12.0
                                } else {
                                    12.5
                                };
                                ui.spacing_mut().item_spacing = Vec2::new(
                                    if ultra_compact_tabs {
                                        5.0
                                    } else if compact_tabs {
                                        7.0
                                    } else if split_enabled {
                                        if avail_tab_w < 320.0 { 8.0 } else { 12.0 }
                                    } else if avail_tab_w < 280.0 {
                                        10.0
                                    } else {
                                        14.0
                                    },
                                    4.0,
                                );
                                let group_tab_cnt = self
                                    .threads
                                    .iter()
                                    .filter(|t| {
                                        t.is_group
                                            && (!split_enabled
                                                || (!self.is_thread_hidden(
                                                    &t.id,
                                                    t.presentation.hidden,
                                                ) && !self.is_thread_archived(&t.id, t.is_group)))
                                    })
                                    .count();
                                let group_tab_label = if group_tab_cnt > 0 && !compact_tabs {
                                    format!("Nhóm ({group_tab_cnt})")
                                } else {
                                    "Nhóm".to_string()
                                };
                                let other_unread_cnt = if split_enabled {
                                    crate::chat::count_other_inbox_unread(
                                        &self.threads,
                                        &self.unread_counts,
                                        &self.archived_state.archived_threads,
                                        |t| self.is_thread_hidden(&t.id, t.presentation.hidden),
                                    )
                                } else {
                                    0
                                };
                                let tab_defs: Vec<(ThreadFilter, String, usize)> = if split_enabled
                                {
                                    vec![
                                        (ThreadFilter::All, "Ưu tiên".to_string(), 0),
                                        (ThreadFilter::Other, "Khác".to_string(), other_unread_cnt),
                                        (ThreadFilter::Direct, "Cá nhân".to_string(), 0),
                                        (ThreadFilter::Groups, group_tab_label, 0),
                                    ]
                                } else {
                                    vec![
                                        (ThreadFilter::All, "Tất cả".to_string(), 0),
                                        (ThreadFilter::Direct, "Cá nhân".to_string(), 0),
                                        (ThreadFilter::Groups, group_tab_label, 0),
                                    ]
                                };
                                for (filter, label, badge_unread) in tab_defs {
                                    let active = self.thread_filter == filter;
                                    let text_w = ui.fonts(|f| {
                                        f.layout_no_wrap(
                                            label.clone(),
                                            FontId::proportional(tab_font_size),
                                            pal.text_primary,
                                        )
                                        .size()
                                        .x
                                    });
                                    let badge_info = if badge_unread > 0 {
                                        let badge_txt = if badge_unread > 99 {
                                            "99+".to_string()
                                        } else {
                                            badge_unread.to_string()
                                        };
                                        let bw = if badge_txt.len() >= 3 {
                                            24.0
                                        } else if badge_txt.len() == 2 {
                                            19.0
                                        } else {
                                            15.0
                                        };
                                        Some((badge_txt, bw))
                                    } else {
                                        None
                                    };
                                    let total_w = text_w
                                        + badge_info
                                            .as_ref()
                                            .map_or(0.0, |(_, bw)| *bw + 4.0)
                                        + 4.0;
                                    let (tab_rect, tab_resp) = ui.allocate_exact_size(
                                        Vec2::new(total_w, 26.0),
                                        Sense::click(),
                                    );
                                    let fg = if active {
                                        pal.primary_hover
                                    } else if tab_resp.hovered() {
                                        pal.text_primary
                                    } else {
                                        pal.text_secondary
                                    };
                                    if let Some((badge_txt, bw)) = badge_info {
                                        ui.painter().text(
                                            Pos2::new(tab_rect.left() + 2.0, tab_rect.top() + 8.0),
                                            egui::Align2::LEFT_CENTER,
                                            &label,
                                            FontId::proportional(tab_font_size),
                                            fg,
                                        );
                                        let badge_rect = Rect::from_center_size(
                                            Pos2::new(
                                                tab_rect.left() + 2.0 + text_w + 4.0 + bw * 0.5,
                                                tab_rect.top() + 8.0,
                                            ),
                                            Vec2::new(bw, 14.0),
                                        );
                                        ui.painter().rect_filled(
                                            badge_rect,
                                            Rounding::same(7.0),
                                            pal.danger,
                                        );
                                        ui.painter().text(
                                            badge_rect.center(),
                                            egui::Align2::CENTER_CENTER,
                                            badge_txt,
                                            FontId::proportional(9.5),
                                            Color32::WHITE,
                                        );
                                    } else {
                                        ui.painter().text(
                                            Pos2::new(tab_rect.center().x, tab_rect.top() + 8.0),
                                            egui::Align2::CENTER_CENTER,
                                            &label,
                                            FontId::proportional(tab_font_size),
                                            fg,
                                        );
                                    }
                                    if active {
                                        let line_y = tab_rect.bottom() - 1.0;
                                        ui.painter().line_segment(
                                            [
                                                Pos2::new(tab_rect.left(), line_y),
                                                Pos2::new(tab_rect.right(), line_y),
                                            ],
                                            Stroke::new(2.2_f32, pal.primary),
                                        );
                                    }
                                    if tab_resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
                                    {
                                        self.thread_filter = filter;
                                        if filter == ThreadFilter::Groups {
                                            if let Some((gidx, gthread)) = self
                                                .threads
                                                .iter()
                                                .enumerate()
                                                .find(|(_, t)| {
                                                    t.is_group
                                                        && !self.is_thread_hidden(
                                                            &t.id,
                                                            t.presentation.hidden,
                                                        )
                                                        && (!split_enabled
                                                            || !self.is_thread_archived(
                                                                &t.id, t.is_group,
                                                            ))
                                                })
                                            {
                                                let gid = gthread.id.clone();
                                                let cur_len = gthread.messages.len();
                                                self.switch_thread_with_draft(gidx);
                                                if let Some(tx) = WORKER_TX.get() {
                                                    let _ = tx.send(WorkerCmd::LoadGroupHistory {
                                                        group_id: gid,
                                                        is_group: true,
                                                        have: cur_len,
                                                        user_initiated: false,
                                                    });
                                                }
                                            }
                                            if group_tab_cnt == 0
                                                || self.threads.iter().any(|t| {
                                                    t.is_group
                                                        && crate::chat::is_generic_thread_name(
                                                            &t.name,
                                                        )
                                                })
                                            {
                                                if let Some(tx) = WORKER_TX.get() {
                                                    let _ = tx.send(WorkerCmd::RefreshThreads);
                                                }
                                            }
                                        }
                                    }
                                }

                                let pinned_cnt = self
                                    .threads
                                    .iter()
                                    .filter(|t| {
                                        t.name.contains("Cloud của tôi")
                                            || t.presentation.pinned
                                            || self.settings.pinned_threads.contains(&t.id)
                                            || crate::chat::is_pinned_in_list(
                                                &t.id,
                                                t.is_group,
                                                &self.settings.pinned_threads,
                                            )
                                    })
                                    .count();
                                if pinned_cnt > 0 {
                                    let full_lbl = format!("Đã ghim ({pinned_cnt})");
                                    let short_lbl = format!("Ghim ({pinned_cnt})");
                                    let (full_w, short_w) = ui.fonts(|f| {
                                        (
                                            f.layout_no_wrap(full_lbl.clone(), FontId::proportional(11.0), pal.text_muted).size().x,
                                            f.layout_no_wrap(short_lbl.clone(), FontId::proportional(11.0), pal.text_muted).size().x,
                                        )
                                    });
                                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                                        let avail = ui.available_width();
                                        if avail >= full_w + 4.0 {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(full_lbl).size(11.0).color(pal.text_muted),
                                                )
                                                .wrap_mode(egui::TextWrapMode::Extend),
                                            );
                                        } else if avail >= short_w + 4.0 {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(short_lbl).size(11.0).color(pal.text_muted),
                                                )
                                                .wrap_mode(egui::TextWrapMode::Extend),
                                            );
                                        }
                                    });
                                }
                            });
                            // Chat Folders (WaveA3): hàng tab thứ 2, scroll ngang.
                            // "" = Tất cả; mỗi folder hiện badge unread riêng.
                            if !self.settings.chat_folders.is_empty() {
                                ui.add_space(2.0);
                                egui::ScrollArea::horizontal()
                                    .id_salt("chat_folder_tabs")
                                    .max_height(30.0)
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 6.0;
                                            let folders: Vec<(
                                                String,
                                                usize,
                                                bool,
                                            )> = self
                                                .settings
                                                .chat_folders
                                                .iter()
                                                .map(|f| {
                                                    let n =
                                                        self.folder_unread_count(f);
                                                    (f.name.clone(), n, false)
                                                })
                                                .collect();
                                            let mut next_active: Option<String> =
                                                None;
                                            let all_active =
                                                self.settings.active_chat_folder.is_empty();
                                            if Self::folder_tab_chip(
                                                ui, pal, "Tất cả", 0, all_active,
                                            ) && !all_active
                                            {
                                                next_active = Some(String::new());
                                            }
                                            for (fname, unread, _) in folders {
                                                let is_act =
                                                    self.settings.active_chat_folder
                                                        == fname;
                                                if Self::folder_tab_chip(
                                                    ui, pal, &fname, unread, is_act,
                                                ) && !is_act
                                                {
                                                    next_active = Some(fname.clone());
                                                }
                                            }
                                            // Nút mở quản lý folders.
                                            if ui
                                                .small_button("⚙")
                                                .on_hover_text("Quản lý Chat Folders")
                                                .clicked()
                                            {
                                                self.folder_modal_open = true;
                                            }
                                            if let Some(name) = next_active {
                                                self.settings.active_chat_folder = name;
                                                self.settings.save();
                                            }
                                        });
                                    });
                                }
                            }
                    });

                ui.add(egui::Separator::default().spacing(1.0));

                // Sort threads: "Cloud của tôi" pinned first, then descending by latest message timestamp
                let query = self.search_query.trim().to_lowercase();
                let query_folded = fold_vn_search(&query);
                let query_digits: String = self
                    .search_query
                    .chars()
                    .filter(|c| c.is_ascii_digit())
                    .collect();
                let is_phone_like_query = query_digits.len() >= 8
                    && self
                        .search_query
                        .trim()
                        .chars()
                        .all(|c| c.is_ascii_digit() || matches!(c, '+' | ' ' | '-' | '.'));

                if is_phone_like_query {
                    let raw_q = self.search_query.trim().to_string();
                    egui::Frame::none()
                        .fill(pal.primary.linear_multiply(0.14))
                        .stroke(Stroke::new(1.0_f32, pal.primary))
                        .rounding(Rounding::same(9.0))
                        .inner_margin(Margin::symmetric(10.0, 7.0))
                        .outer_margin(Margin::symmetric(8.0, 4.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let (ir, _) =
                                    ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
                                draw_icon_user_plus(
                                    ui.painter(),
                                    ir.center(),
                                    16.0,
                                    pal.primary_hover,
                                );
                                ui.vertical(|ui| {
                                    ui.label(
                                        RichText::new(format!("Tìm Zalo qua SĐT: {raw_q}"))
                                            .size(12.2)
                                            .color(pal.text_primary)
                                            .strong(),
                                    );
                                    ui.label(
                                        RichText::new("Nhấn nút Tìm hoặc phím Enter để tra cứu")
                                            .size(10.8)
                                            .color(pal.text_secondary),
                                    );
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let btn = egui::Button::new(
                                        RichText::new("Tìm SĐT")
                                            .size(11.5)
                                            .color(Color32::WHITE)
                                            .strong(),
                                    )
                                    .fill(pal.primary)
                                    .rounding(Rounding::same(6.0));
                                    if ui
                                        .add(btn)
                                        .on_hover_cursor(CursorIcon::PointingHand)
                                        .clicked()
                                    {
                                        self.phone_modal_open = true;
                                        self.phone_modal_input = raw_q.clone();
                                        self.phone_lookup_loading = true;
                                        self.phone_lookup_error = None;
                                        self.phone_lookup_result = None;
                                        if let Some(tx) = WORKER_TX.get() {
                                            let _ =
                                                tx.send(WorkerCmd::LookupPhone { phone: raw_q });
                                        }
                                    }
                                });
                            });
                        });
                }

                // Sidebar cache (#135): skip re-filter+sort every frame unless
                // query/filter/threads/selected changed or 500ms passed.
                let cache_key_fingerprint: u64 = {
                    use std::hash::{Hash, Hasher};
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    self.threads.len().hash(&mut h);
                    self.threads.iter().take(64).for_each(|t| {
                        t.id.hash(&mut h);
                        t.preview.hash(&mut h);
                        t.messages.len().hash(&mut h);
                    });
                    if let Some(t) = self.threads.get(self.selected_thread_index) {
                        t.id.hash(&mut h);
                    }
                    self.settings.hidden_threads.len().hash(&mut h);
                    self.unlocked_hidden_threads.len().hash(&mut h);
                    self.settings.has_hidden_chat_pin().hash(&mut h);
                    self.settings.split_priority_inbox.hash(&mut h);
                    self.archived_state.archived_threads.len().hash(&mut h);
                    self.archived_state.version.hash(&mut h);
                    self.archived_ui_rev.hash(&mut h);
                    h.finish()
                };
                let pin_query_matched = self.check_search_query_matches_hidden_pin(&query);
                let cache_key = (
                    query.clone(),
                    format!("{:?}", self.thread_filter),
                    self.threads.len(),
                    cache_key_fingerprint,
                    self.selected_thread_index,
                );
                let cached_indices: Option<Vec<usize>> = if query.chars().count() < 2 {
                    match &self.thread_list_cache {
                        Some((q, f, len, fp, sel, idx, at))
                            if q == &cache_key.0
                                && f == &cache_key.1
                                && *len == cache_key.2
                                && *fp == cache_key.3
                                && *sel == cache_key.4
                                && at.elapsed() < std::time::Duration::from_millis(500) =>
                        {
                            Some(idx.clone())
                        }
                        _ => None,
                    }
                } else {
                    None
                };
                let (filtered_indices, msg_hits): (Vec<usize>, crate::gui::MsgHits) =
                    if let Some(idx) = cached_indices {
                        // msg_hits depend only on query; recompute cheaply only when querying
                        (idx, Vec::new())
                    } else {
                let search_outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut filtered_indices: Vec<usize> = self
                        .threads
                        .iter()
                        .enumerate()
                        .filter(|(idx, t)| {
                            let thread_hidden = self.is_thread_hidden(&t.id, t.presentation.hidden);
                            if pin_query_matched {
                                return thread_hidden;
                            }
                            if query.is_empty() && thread_hidden {
                                return false;
                            }
                            let is_archived = self.is_thread_archived(&t.id, t.is_group);
                            let pass_filter = crate::chat::thread_matches_inbox_filter(
                                self.thread_filter.to_inbox_filter(),
                                self.settings.split_priority_inbox,
                                query.is_empty(),
                                t.is_group,
                                is_archived,
                                thread_hidden,
                            );
                            // Chat Folders (WaveA3): folder active lọc thêm theo rule.
                            let pass_folder = self.thread_passes_active_folder(t);
                            let not_hidden = !thread_hidden || !query.is_empty();
                            // Like official Zalo: hide contacts that have never had any messages unless
                            // actively searching, explicitly enabled in settings, or currently selected.
                            let has_messages = !t.messages.is_empty()
                                || !t.preview.trim().is_empty()
                                || t.name.contains("Cloud của tôi")
                                || self.settings.show_all_contacts
                                || !query.is_empty()
                                || *idx == self.selected_thread_index
                                || (self.settings.split_priority_inbox
                                    && self.thread_filter == ThreadFilter::Other
                                    && is_archived);

                            pass_filter
                                && pass_folder
                                && not_hidden
                                && has_messages
                                && (query.is_empty()
                                    || matches_vn_query(&t.name, &query, &query_folded)
                                    || t.id.contains(&query))
                        })
                        .map(|(i, _)| i)
                        .collect();

                    filtered_indices.sort_by(|&a, &b| {
                        let ta = &self.threads[a];
                        let tb = &self.threads[b];
                        let a_pinned = ta.name.contains("Cloud của tôi")
                            || ta.presentation.pinned
                            || self.settings.pinned_threads.contains(&ta.id)
                            || crate::chat::is_pinned_in_list(
                                &ta.id,
                                ta.is_group,
                                &self.settings.pinned_threads,
                            );
                        let b_pinned = tb.name.contains("Cloud của tôi")
                            || tb.presentation.pinned
                            || self.settings.pinned_threads.contains(&tb.id)
                            || crate::chat::is_pinned_in_list(
                                &tb.id,
                                tb.is_group,
                                &self.settings.pinned_threads,
                            );
                        if a_pinned != b_pinned {
                            return b_pinned.cmp(&a_pinned);
                        }
                        let ts_a = ta
                            .messages
                            .last()
                            .map(|m| normalize_ts_ms(m.ts))
                            .unwrap_or(0);
                        let ts_b = tb
                            .messages
                            .last()
                            .map(|m| normalize_ts_ms(m.ts))
                            .unwrap_or(0);
                        ts_b.cmp(&ts_a)
                    });

                    let msg_hits: crate::gui::MsgHits =
                        if query.chars().count() >= 2 && !pin_query_matched {
                            let mut hits = Vec::new();
                            // RAM scan trước (nhanh, giữ hành vi cũ).
                            for (t_idx, t) in self.threads.iter().enumerate() {
                                if self.is_thread_hidden_locked(&t.id, t.presentation.hidden) {
                                    continue;
                                }
                                for m in t.messages.iter().rev() {
                                    if matches_vn_query(&m.text, &query, &query_folded) {
                                        hits.push((
                                            t_idx,
                                            t.name.clone(),
                                            m.text.clone(),
                                            m.time.clone(),
                                            t.is_group,
                                        ));
                                        if hits.len() >= 25 {
                                            break;
                                        }
                                    }
                                }
                                if hits.len() >= 25 {
                                    break;
                                }
                            }
                            // Nâng cấp WaveA2: query SQLite với operators khi có operator hoặc RAM ít hit.
                            // `from:Long has:image` → ra kết quả DB dù RAM chưa tải hết lịch sử.
                            let pq = crate::store::parse_search_query(&self.search_query);
                            let use_db = pq.from.is_some() || pq.in_thread.is_some() || !pq.has.is_empty()
                                || pq.before_ms.is_some() || pq.after_ms.is_some()
                                || pq.is_starred || pq.is_pinned || !pq.phrases.is_empty() || !pq.hashtags.is_empty();
                            if use_db || hits.len() < 25 {
                                let db = crate::store::db_path_for_account(&self.user_uin);
                                if let Ok(st) = crate::store::MessageStore::open_no_migrate(&db) {
                                    if let Ok(db_hits) = st.search_messages_advanced(&pq, 25) {
                                        for sm in db_hits {
                                            if hits.len() >= 25 { break; }
                                            if hits.iter().any(|(_, _, txt, _, _)| *txt == sm.text) { continue; }
                                            let t_idx = self.threads.iter().position(|t| t.id == sm.thread_id).unwrap_or(usize::MAX);
                                            if t_idx == usize::MAX { continue; }
                                            let t = &self.threads[t_idx];
                                            if self.is_thread_hidden_locked(&t.id, t.presentation.hidden) {
                                                continue;
                                            }
                                            hits.push((t_idx, t.name.clone(), sm.text.clone(), crate::clock::message_time(sm.ts), t.is_group));
                                        }
                                    }
                                }
                            }
                            hits
                        } else {
                            Vec::new()
                        };
                    (filtered_indices, msg_hits)
                }));
                let (filtered_indices, msg_hits): (Vec<usize>, crate::gui::MsgHits) = match search_outcome {
                    Ok(pair) => pair,
                    Err(_) => {
                        self.search_query.clear();
                        self.show_toast("⚠️ Đã đặt lại bộ lọc tìm kiếm");
                        ((0..self.threads.len()).collect(), Vec::new())
                    }
                };
                self.thread_list_cache = Some((
                    cache_key.0,
                    cache_key.1,
                    cache_key.2,
                    cache_key.3,
                    cache_key.4,
                    filtered_indices.clone(),
                    std::time::Instant::now(),
                ));
                (filtered_indices, msg_hits)
                };

                let mut clicked_thread: Option<(usize, String, bool)> = None;
                let mut clicked_msg_hit: Option<(usize, String)> = None;
                #[derive(Clone)]
                enum ThreadCtxAction {
                    TogglePin(String, bool, bool),
                    ToggleArchive(String, bool, bool),
                    SetLabel(String, Option<String>),
                    ToggleUnread(String, bool, bool),
                    SetMute(String, bool, Option<i64>, String),
                    ToggleHide(String, bool, bool),
                    OpenSchedule(usize),
                    DeleteConv(usize, String, String, bool, String),
                    LeaveGroup(usize, String, String),
                    ReportConv(String),
                    /// Gán/bỏ thread vào Chat Folder (WaveA3).
                    AssignFolder(String, String, bool),
                }
                let mut pending_ctx_action: Option<ThreadCtxAction> = None;
                let now_unix = crate::login::unix_now() as i64;
                egui::ScrollArea::vertical()
                    .id_salt("threads_list_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.add_space(4.0);
                        let row_target_w = (ui.available_width() - 14.0).max(44.0);
                        for &i in &filtered_indices {
                            let t = &self.threads[i];
                            let is_selected = i == self.selected_thread_index;
                            let is_user_pinned = t.presentation.pinned
                                || self.settings.pinned_threads.contains(&t.id)
                                || crate::chat::is_pinned_in_list(
                                    &t.id,
                                    t.is_group,
                                    &self.settings.pinned_threads,
                                );
                            let is_pinned_cloud =
                                t.name.contains("Cloud của tôi") || is_user_pinned;
                            let is_muted = crate::unread::is_thread_muted(
                                &self.settings.muted_threads,
                                t,
                                now_unix,
                            );
                            let is_hidden = self.settings.hidden_threads.contains(&t.id)
                                || t.presentation.hidden;
                            let is_archived_now = self.is_thread_archived(&t.id, t.is_group);
                            let cur_label = self.settings.thread_labels.get(&t.id).cloned();
                            let row_height = if sidebar_is_rail { 50.0 } else { 58.0 };
                            let (alloc_rect, row_resp) = ui.allocate_exact_size(
                                Vec2::new(row_target_w, row_height),
                                Sense::click(),
                            );
                            let row_rect = alloc_rect.translate(Vec2::new(4.0, 0.0));
                            // Space is still allocated so the scrollbar is right, but off-screen rows
                            // skip painting, and with it the avatar download/texture for every thread.
                            if !ui.is_rect_visible(row_rect) {
                                continue;
                            }

                            let bg = if is_selected {
                                pal.bg_selected
                            } else if row_resp.hovered() {
                                pal.bg_hover
                            } else {
                                Color32::TRANSPARENT
                            };

                            ui.painter().rect_filled(row_rect, Rounding::same(6.0), bg);
                            if sidebar_is_rail && is_selected {
                                let bar_rect = Rect::from_min_max(
                                    Pos2::new(row_rect.left() + 1.0, row_rect.top() + 8.0),
                                    Pos2::new(row_rect.left() + 4.0, row_rect.bottom() - 8.0),
                                );
                                ui.painter().rect_filled(bar_rect, Rounding::same(1.5), pal.primary);
                            }

                            // Avatar circle with real user/group image & Cutout Status Dot
                            let av_radius = if sidebar_is_rail { 19.0 } else { 22.0 };
                            let avatar_center = if sidebar_is_rail {
                                row_rect.center()
                            } else {
                                Pos2::new(row_rect.left() + 29.0, row_rect.center().y)
                            };
                            paint_user_avatar(
                                ui.painter(),
                                avatar_center,
                                av_radius,
                                &t.name,
                                t.is_group,
                                t.avatar.as_deref(),
                                &self.sticker_textures,
                                &mut self.loading_stickers,
                            );
                            if sidebar_is_rail {
                                let narrow_unread =
                                    self.unread_counts.get(&t.id).copied().unwrap_or(0);
                                if narrow_unread > 0 {
                                    let bpos = Pos2::new(
                                        avatar_center.x + av_radius * 0.72,
                                        avatar_center.y - av_radius * 0.72,
                                    );
                                    let badge_txt = if narrow_unread > 9 {
                                        "9+".to_string()
                                    } else {
                                        narrow_unread.to_string()
                                    };
                                    let cutout_col = if is_selected {
                                        pal.bg_selected
                                    } else {
                                        pal.bg_sidebar
                                    };
                                    ui.painter().circle_filled(bpos, 8.5, cutout_col);
                                    ui.painter().circle_filled(bpos, 7.0, pal.danger);
                                    ui.painter().text(
                                        bpos,
                                        egui::Align2::CENTER_CENTER,
                                        badge_txt,
                                        FontId::proportional(8.8),
                                        Color32::WHITE,
                                    );
                                }
                            }
                            // Cutout status dot (`2.5px` ring matching row background) only when user is actively online
                            let is_user_online = !t.is_group
                                && self
                                    .user_online_map
                                    .get(&t.id)
                                    .map(|(onl, _)| *onl)
                                    .unwrap_or(false);
                            if is_user_online {
                                let cutout_col = if is_selected {
                                    pal.bg_selected
                                } else {
                                    pal.bg_sidebar
                                };
                                let badge_pos = Pos2::new(
                                    avatar_center.x + av_radius * 0.71,
                                    avatar_center.y + av_radius * 0.71,
                                );
                                ui.painter().circle_filled(badge_pos, 6.0, cutout_col);
                                ui.painter()
                                    .circle_filled(badge_pos, 4.0, pal.accent_online);
                            }
                            if self.reaction_unread_counts.get(&t.id).copied().unwrap_or(0) > 0
                            {
                                let react_dot = Pos2::new(
                                    avatar_center.x + av_radius * 0.71,
                                    avatar_center.y - av_radius * 0.71,
                                );
                                ui.painter().circle_filled(
                                    react_dot,
                                    5.5,
                                    Color32::from_rgb(236, 72, 153),
                                );
                                ui.painter().text(
                                    react_dot,
                                    egui::Align2::CENTER_CENTER,
                                    "\u{2764}",
                                    FontId::proportional(7.5),
                                    Color32::WHITE,
                                );
                            }
                            if !sidebar_is_rail {
                                let text_left = row_rect.left() + 58.0;
                                let name_color = if is_selected && pal.is_dark {
                                    Color32::WHITE
                                } else {
                                    pal.text_primary
                                };
                                let name_x = if t.is_group {
                                    draw_icon_contacts(
                                        ui.painter(),
                                        Pos2::new(text_left + 7.0, row_rect.top() + 19.5),
                                        12.5,
                                        pal.primary,
                                    );
                                    text_left + 18.0
                                } else {
                                    text_left
                                };
                                let row_time = format_sidebar_time(
                                    t.messages.last().map(|m| m.ts).unwrap_or(0),
                                    now_unix,
                                    &t.time,
                                );
                                let tw = if row_time.is_empty() {
                                    0.0
                                } else {
                                    ui.fonts(|f| {
                                        f.layout_no_wrap(
                                            row_time.clone(),
                                            FontId::proportional(11.5),
                                            pal.text_muted,
                                        )
                                        .size()
                                        .x
                                    })
                                };
                                let reserved_right = compute_thread_row_reserved_right(
                                    tw,
                                    is_pinned_cloud,
                                    is_muted,
                                );
                                let avail_name_w = (row_rect.right() - name_x - reserved_right).max(24.0);
                                let name_font = FontId::proportional(14.0);
                                let display_name = fit_text_to_width(ui, &t.name, &name_font, avail_name_w);
                                let name_clip = Rect::from_min_max(
                                    Pos2::new(name_x, row_rect.top()),
                                    Pos2::new((row_rect.right() - reserved_right + 2.0).max(name_x + 1.0), row_rect.bottom()),
                                );
                                ui.painter().with_clip_rect(name_clip).text(
                                    Pos2::new(name_x, row_rect.top() + 12.0),
                                    egui::Align2::LEFT_TOP,
                                    display_name,
                                    name_font,
                                    name_color,
                                );

                                let time_right = row_rect.right() - 9.0;
                                if !row_time.is_empty() {
                                    let is_thread_unread = self.unread_counts.get(&t.id).copied().unwrap_or(0) > 0;
                                    let time_col = if is_thread_unread { pal.primary } else { pal.text_muted };
                                    ui.painter().text(
                                        Pos2::new(time_right, row_rect.top() + 13.5),
                                        egui::Align2::RIGHT_TOP,
                                        &row_time,
                                        FontId::proportional(11.5),
                                        time_col,
                                    );
                                    let mut icon_right = time_right - tw - 9.0;
                                    if is_hidden
                                        && self.is_thread_hidden_locked(&t.id, t.presentation.hidden)
                                        && !pin_query_matched
                                    {
                                        draw_lucide_icon(
                                            ui.painter(),
                                            Pos2::new(icon_right, row_rect.top() + 19.5),
                                            lucide::LOCK,
                                            11.0,
                                            pal.text_muted,
                                        );
                                        icon_right -= 14.0;
                                    }
                                    if is_pinned_cloud {
                                        draw_icon_pin(
                                            ui.painter(),
                                            Pos2::new(icon_right, row_rect.top() + 19.5),
                                            11.0,
                                            pal.text_muted,
                                        );
                                        icon_right -= 14.0;
                                    }
                                    if is_muted {
                                        ui.painter().text(
                                            Pos2::new(icon_right + 4.0, row_rect.top() + 13.5),
                                            egui::Align2::RIGHT_TOP,
                                            "🔕",
                                            FontId::proportional(10.5),
                                            pal.text_muted,
                                        );
                                    }
                                }
                                if let Some(ref lbl) = cur_label {
                                    let tag_col = match lbl.as_str() {
                                        "Khách hàng" => Color32::from_rgb(239, 68, 68),
                                        "Gia đình" => Color32::from_rgb(34, 197, 94),
                                        "Công việc" => Color32::from_rgb(249, 115, 22),
                                        "Bạn bè" => Color32::from_rgb(168, 85, 247),
                                        "Trả lời sau" => Color32::from_rgb(234, 179, 8),
                                        _ => Color32::from_rgb(59, 130, 246),
                                    };
                                    ui.painter().circle_filled(
                                        Pos2::new(text_left - 8.0, row_rect.top() + 39.5),
                                        3.5,
                                        tag_col,
                                    );
                                }

                                let is_hidden_locked = is_hidden
                                    && self.is_thread_hidden_locked(&t.id, t.presentation.hidden)
                                    && !pin_query_matched;
                                let last_outgoing =
                                    t.messages.last().map(|m| m.is_outgoing).unwrap_or(false);
                                let is_typing_in_t = !is_hidden_locked
                                    && self.settings.show_typing_indicator
                                    && self
                                        .typing_map
                                        .get(&t.id)
                                        .map(|(_, until)| *until > std::time::Instant::now())
                                        .unwrap_or(false);
                                let raw_preview = if is_hidden_locked {
                                    "🔒 Cuộc trò chuyện đã ẩn · Nhập PIN để mở".to_string()
                                } else if is_typing_in_t {
                                    let who = self
                                        .typing_map
                                        .get(&t.id)
                                        .map(|(w, _)| w.as_str())
                                        .unwrap_or("Đang");
                                    format!("✍ {who} đang soạn thảo…")
                                } else if t.preview.is_empty() {
                                    if t.is_group {
                                        "Nhóm trò chuyện".to_string()
                                    } else {
                                        "Chưa có tin nhắn".to_string()
                                    }
                                } else {
                                    let clean_prev = if last_outgoing
                                        && (t.preview.trim() == "[Tin nhắn đã thu hồi]"
                                            || t.preview.trim().starts_with("[Đã thu hồi]"))
                                    {
                                        "Tin nhắn đã được thu hồi"
                                    } else if t.preview.starts_with("[Hình ảnh] ")
                                        && [".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp"]
                                            .iter()
                                            .any(|ext| {
                                                t.preview.to_ascii_lowercase().ends_with(ext)
                                            }) {
                                        "[Hình ảnh]"
                                    } else {
                                        t.preview.as_str()
                                    };
                                    if last_outgoing && !clean_prev.starts_with("Bạn:") {
                                        format!("Bạn: {clean_prev}")
                                    } else {
                                        clean_prev.to_string()
                                    }
                                };
                                let unread_n = self.unread_counts.get(&t.id).copied().unwrap_or(0);
                                let react_n =
                                    self.reaction_unread_counts.get(&t.id).copied().unwrap_or(0);
                                let has_draft = self.draft_threads.contains(&t.id);
                                let badge_w = if unread_n > 0 {
                                    if unread_n >= 10 { 26.0 } else { 20.0 }
                                } else {
                                    0.0
                                };
                                let react_w = if react_n > 0 {
                                    if react_n >= 10 { 28.0 } else { 24.0 }
                                } else {
                                    0.0
                                };
                                let draft_w = if has_draft { 48.0 } else { 0.0 };
                                let avail_snip_w =
                                    (row_rect.right() - text_left - badge_w - react_w - draft_w - 14.0)
                                        .max(24.0);
                                let snip_font = FontId::proportional(12.5);
                                let snippet = fit_text_to_width(ui, &raw_preview, &snip_font, avail_snip_w);
                                let snip_clip = Rect::from_min_max(
                                    Pos2::new(text_left, row_rect.top() + 28.0),
                                    Pos2::new((text_left + avail_snip_w + 2.0).max(text_left + 1.0), row_rect.bottom()),
                                );
                                ui.painter().with_clip_rect(snip_clip).text(
                                    Pos2::new(text_left, row_rect.top() + 33.5),
                                    egui::Align2::LEFT_TOP,
                                    snippet,
                                    snip_font,
                                    if is_typing_in_t {
                                        pal.primary
                                    } else if unread_n > 0 {
                                        pal.text_primary
                                    } else {
                                        pal.text_secondary
                                    },
                                );
                                // Badge "nháp" sits on row 2 left of unread/reaction badges so it never collides with `t.time`.
                                if has_draft {
                                    let right_pills_off = badge_w + react_w + if badge_w + react_w > 0.0 { 4.0 } else { 0.0 };
                                    let galley = ui.painter().layout_no_wrap(
                                        "nháp".to_string(),
                                        FontId::proportional(10.5),
                                        pal.text_muted,
                                    );
                                    let right_x = row_rect.right() - 8.0 - right_pills_off;
                                    let top_y = row_rect.top() + 33.5;
                                    let text_pos = Pos2::new(right_x - galley.size().x, top_y);
                                    let pencil_center = Pos2::new(
                                        text_pos.x - 7.0,
                                        top_y + galley.size().y * 0.5,
                                    );
                                    draw_icon_pencil(ui.painter(), pencil_center, 10.0, pal.text_muted);
                                    ui.painter().galley(text_pos, galley, pal.text_muted);
                                }
                                if unread_n > 0 {
                                    let badge_txt = if unread_n > 99 {
                                        "99+".to_string()
                                    } else {
                                        unread_n.to_string()
                                    };
                                    let bw = if unread_n >= 10 { 22.0 } else { 18.0 };
                                    let b_rect = Rect::from_min_size(
                                        Pos2::new(
                                            row_rect.right() - bw - 8.0,
                                            row_rect.top() + 31.5,
                                        ),
                                        Vec2::new(bw, 17.0),
                                    );
                                    ui.painter().rect_filled(
                                        b_rect,
                                        Rounding::same(8.5),
                                        pal.primary,
                                    );
                                    ui.painter().text(
                                        b_rect.center(),
                                        egui::Align2::CENTER_CENTER,
                                        badge_txt,
                                        FontId::proportional(10.2),
                                        Color32::WHITE,
                                    );
                                }
                                // Separate reaction indicator (Zalo PC style).
                                // Message badge stays bottom-right; reaction pill sits just
                                // left of it (or alone) so counts never mix.
                                let react_n =
                                    self.reaction_unread_counts.get(&t.id).copied().unwrap_or(0);
                                if react_n > 0 {
                                    let react_txt = if react_n > 99 {
                                        "99+".to_string()
                                    } else {
                                        react_n.to_string()
                                    };
                                    let rw = if react_n >= 10 { 22.0 } else { 18.0 };
                                    let msg_bw = if unread_n >= 10 { 22.0 } else { 18.0 };
                                    let x_off = if unread_n > 0 { msg_bw + 6.0 } else { 0.0 };
                                    let r_rect = Rect::from_min_size(
                                        Pos2::new(
                                            row_rect.right() - rw - 8.0 - x_off,
                                            row_rect.top() + 31.5,
                                        ),
                                        Vec2::new(rw, 17.0),
                                    );
                                    ui.painter().rect_filled(
                                        r_rect,
                                        Rounding::same(8.5),
                                        Color32::from_rgb(236, 72, 153),
                                    );
                                    ui.painter().text(
                                        r_rect.center() + Vec2::new(-5.0, 0.0),
                                        egui::Align2::CENTER_CENTER,
                                        "\u{2764}",
                                        FontId::proportional(9.0),
                                        Color32::WHITE,
                                    );
                                    ui.painter().text(
                                        r_rect.center() + Vec2::new(4.5, 0.0),
                                        egui::Align2::CENTER_CENTER,
                                        react_txt,
                                        FontId::proportional(10.2),
                                        Color32::WHITE,
                                    );
                                }
                            }
                            let row_resp = row_resp.on_hover_cursor(CursorIcon::PointingHand);
                            let row_resp = if sidebar_is_rail {
                                let narrow_unread =
                                    self.unread_counts.get(&t.id).copied().unwrap_or(0);
                                if narrow_unread > 0 {
                                    row_resp.on_hover_text(format!(
                                        "{}\n{} tin nhắn chưa đọc",
                                        t.name, narrow_unread
                                    ))
                                } else {
                                    row_resp.on_hover_text(&t.name)
                                }
                            } else {
                                row_resp
                            };
                            let tid_cl = t.id.clone();
                            let tname_cl = t.name.clone();
                            let tgroup_cl = t.is_group;
                            let unread_now =
                                self.unread_counts.get(&t.id).copied().unwrap_or(0) > 0;
                            let last_msg_id_cl =
                                t.messages.last().map(|m| m.id.clone()).unwrap_or_default();
                            row_resp.context_menu(|ui| {
                                style_context_menu(ui, pal, 224.0);

                                let pin_label = if is_user_pinned {
                                    "Bỏ ghim hội thoại"
                                } else {
                                    "Ghim hội thoại"
                                };
                                if context_menu_item(ui, Some(lucide::PIN), pin_label, pal, false)
                                    .clicked()
                                {
                                    pending_ctx_action = Some(ThreadCtxAction::TogglePin(
                                        tid_cl.clone(),
                                        tgroup_cl,
                                        !is_user_pinned,
                                    ));
                                    ui.close_menu();
                                }

                                if self.settings.split_priority_inbox && !is_hidden {
                                    let archive_label = if is_archived_now {
                                        "Chuyển sang mục Ưu tiên"
                                    } else {
                                        "Chuyển sang mục Khác"
                                    };
                                    if context_menu_item(
                                        ui,
                                        Some(lucide::FOLDER_OPEN),
                                        archive_label,
                                        pal,
                                        false,
                                    )
                                    .clicked()
                                    {
                                        pending_ctx_action = Some(ThreadCtxAction::ToggleArchive(
                                            tid_cl.clone(),
                                            tgroup_cl,
                                            !is_archived_now,
                                        ));
                                        ui.close_menu();
                                    }
                                }

                                context_menu_divider(ui, pal);

                                ui.menu_button(
                                    RichText::new(format!("{}  Phân loại", lucide::SLIDERS))
                                        .size(12.5)
                                        .color(pal.text_primary),
                                    |ui| {
                                        style_context_menu(ui, pal, 156.0);
                                        let categories = [
                                            ("Khách hàng", Color32::from_rgb(239, 68, 68)),
                                            ("Gia đình", Color32::from_rgb(34, 197, 94)),
                                            ("Công việc", Color32::from_rgb(249, 115, 22)),
                                            ("Bạn bè", Color32::from_rgb(168, 85, 247)),
                                            ("Trả lời sau", Color32::from_rgb(234, 179, 8)),
                                            ("Đồng nghiệp", Color32::from_rgb(59, 130, 246)),
                                        ];
                                        for (cat_name, dot_col) in categories {
                                            let is_cur = cur_label.as_deref() == Some(cat_name);
                                            if context_menu_color_dot_item(
                                                ui, cat_name, dot_col, is_cur, pal,
                                            )
                                            .clicked()
                                            {
                                                let next_lbl = if is_cur {
                                                    None
                                                } else {
                                                    Some(cat_name.to_string())
                                                };
                                                pending_ctx_action =
                                                    Some(ThreadCtxAction::SetLabel(
                                                        tid_cl.clone(),
                                                        next_lbl,
                                                    ));
                                                ui.close_menu();
                                            }
                                        }
                                        if cur_label.is_some() {
                                            context_menu_divider(ui, pal);
                                            if context_menu_item(
                                                ui,
                                                Some(lucide::X),
                                                "Bỏ phân loại",
                                                pal,
                                                false,
                                            )
                                            .clicked()
                                            {
                                                pending_ctx_action = Some(
                                                    ThreadCtxAction::SetLabel(tid_cl.clone(), None),
                                                );
                                                ui.close_menu();
                                            }
                                        }
                                    },
                                );

                                if !self.settings.chat_folders.is_empty() {
                                    ui.menu_button(
                                        RichText::new(format!(
                                            "{}  Thêm vào folder",
                                            lucide::FOLDER_OPEN
                                        ))
                                        .size(12.5)
                                        .color(pal.text_primary),
                                        |ui| {
                                            style_context_menu(ui, pal, 168.0);
                                            for fname in self
                                                .settings
                                                .chat_folders
                                                .iter()
                                                .map(|f| f.name.clone())
                                                .collect::<Vec<_>>()
                                            {
                                                let has = self
                                                    .settings
                                                    .chat_folders
                                                    .iter()
                                                    .find(|f| f.name == fname)
                                                    .is_some_and(|f| {
                                                        f.thread_ids
                                                            .iter()
                                                            .any(|id| id == &tid_cl)
                                                    });
                                                let txt = if has {
                                                    format!("{fname}  ✓")
                                                } else {
                                                    fname.clone()
                                                };
                                                if context_menu_item(ui, None, &txt, pal, false)
                                                    .clicked()
                                                {
                                                    pending_ctx_action = Some(
                                                        ThreadCtxAction::AssignFolder(
                                                            tid_cl.clone(),
                                                            fname.clone(),
                                                            !has,
                                                        ),
                                                    );
                                                    ui.close_menu();
                                                }
                                            }
                                        },
                                    );
                                }
                                let unread_label = if unread_now {
                                    "Đánh dấu đã đọc"
                                } else {
                                    "Đánh dấu chưa đọc"
                                };
                                if context_menu_item(
                                    ui,
                                    Some(lucide::MESSAGE_SQUARE),
                                    unread_label,
                                    pal,
                                    false,
                                )
                                .clicked()
                                {
                                    pending_ctx_action = Some(ThreadCtxAction::ToggleUnread(
                                        tid_cl.clone(),
                                        tgroup_cl,
                                        !unread_now,
                                    ));
                                    ui.close_menu();
                                }

                                context_menu_divider(ui, pal);

                                if is_muted {
                                    if context_menu_item(
                                        ui,
                                        Some(lucide::BELL),
                                        "Mở lại thông báo",
                                        pal,
                                        false,
                                    )
                                    .clicked()
                                    {
                                        pending_ctx_action = Some(ThreadCtxAction::SetMute(
                                            tid_cl.clone(),
                                            tgroup_cl,
                                            None,
                                            "Đã mở lại thông báo hội thoại".into(),
                                        ));
                                        ui.close_menu();
                                    }
                                } else {
                                    ui.menu_button(
                                        RichText::new(format!("{}  Tắt thông báo", lucide::BELL))
                                            .size(12.5)
                                            .color(pal.text_primary),
                                        |ui| {
                                            style_context_menu(ui, pal, 184.0);
                                            let rem_today = 86_400 - (now_unix % 86_400);
                                            let dur_8am = (rem_today + 8 * 3600) % 86_400;
                                            let dur_8am = if dur_8am < 600 {
                                                dur_8am + 86_400
                                            } else {
                                                dur_8am
                                            };
                                            let opts: [(&str, i64); 4] = [
                                                ("Trong 1 giờ", 3600),
                                                ("Trong 4 giờ", 14_400),
                                                ("Cho đến 8:00 AM", dur_8am),
                                                ("Cho đến khi được mở lại", -1),
                                            ];
                                            for (opt_label, dur_s) in opts {
                                                if context_menu_item(
                                                    ui, None, opt_label, pal, false,
                                                )
                                                .clicked()
                                                {
                                                    pending_ctx_action =
                                                        Some(ThreadCtxAction::SetMute(
                                                            tid_cl.clone(),
                                                            tgroup_cl,
                                                            Some(dur_s),
                                                            format!(
                                                                "🔕 Đã tắt thông báo ({opt_label})"
                                                            ),
                                                        ));
                                                    ui.close_menu();
                                                }
                                            }
                                        },
                                    );
                                }

                                let hide_label = if is_hidden {
                                    "Bỏ ẩn trò chuyện"
                                } else {
                                    "Ẩn trò chuyện"
                                };
                                if context_menu_item(ui, Some(lucide::LOCK), hide_label, pal, false)
                                    .clicked()
                                {
                                    pending_ctx_action = Some(ThreadCtxAction::ToggleHide(
                                        tid_cl.clone(),
                                        tgroup_cl,
                                        !is_hidden,
                                    ));
                                    ui.close_menu();
                                }

                                if context_menu_item(
                                    ui,
                                    Some(lucide::CLOCK),
                                    "Hẹn giờ gửi tin nhắn / Nhắc hẹn",
                                    pal,
                                    false,
                                )
                                .clicked()
                                {
                                    pending_ctx_action = Some(ThreadCtxAction::OpenSchedule(i));
                                    ui.close_menu();
                                }

                                context_menu_divider(ui, pal);

                                if context_menu_item(
                                    ui,
                                    Some(lucide::TRASH_2),
                                    "Xóa hội thoại",
                                    pal,
                                    true,
                                )
                                .clicked()
                                {
                                    pending_ctx_action = Some(ThreadCtxAction::DeleteConv(
                                        i,
                                        tid_cl.clone(),
                                        tname_cl.clone(),
                                        tgroup_cl,
                                        last_msg_id_cl.clone(),
                                    ));
                                    ui.close_menu();
                                }

                                if tgroup_cl
                                    && context_menu_item(
                                        ui,
                                        Some(lucide::LOG_OUT),
                                        "Rời nhóm",
                                        pal,
                                        true,
                                    )
                                    .clicked()
                                {
                                    pending_ctx_action = Some(ThreadCtxAction::LeaveGroup(
                                        i,
                                        tid_cl.clone(),
                                        tname_cl.clone(),
                                    ));
                                    ui.close_menu();
                                }

                                context_menu_divider(ui, pal);

                                if context_menu_item(ui, Some(lucide::BAN), "Báo xấu", pal, false)
                                    .clicked()
                                {
                                    pending_ctx_action =
                                        Some(ThreadCtxAction::ReportConv(tname_cl.clone()));
                                    ui.close_menu();
                                }
                            });

                            if row_resp.clicked() {
                                clicked_thread = Some((i, t.id.clone(), t.is_group));
                            }
                        }

                        // Global Message Content Matches (`Tin nhắn tìm thấy`)
                        if !msg_hits.is_empty() {
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.add_space(12.0);
                                ui.label(
                                    RichText::new(format!(
                                        "TIN NHẮN TÌM THẤY ({})",
                                        msg_hits.len()
                                    ))
                                    .size(11.0)
                                    .color(pal.primary_hover)
                                    .strong(),
                                );
                            });
                            ui.add_space(4.0);
                            for (t_idx, t_name, m_text, m_time, t_group) in &msg_hits {
                                let (alloc_r, r_resp) = ui.allocate_exact_size(
                                    Vec2::new(row_target_w, 52.0),
                                    Sense::click(),
                                );
                                let r_rect = alloc_r.translate(Vec2::new(4.0, 0.0));
                                if r_resp.hovered() {
                                    ui.painter().rect_filled(
                                        r_rect,
                                        Rounding::same(10.0),
                                        pal.bg_hover,
                                    );
                                }
                                let av_c = Pos2::new(r_rect.left() + 24.0, r_rect.center().y);
                                let hit_ava =
                                    self.threads.get(*t_idx).and_then(|th| th.avatar.as_deref());
                                paint_user_avatar(
                                    ui.painter(),
                                    av_c,
                                    16.0,
                                    t_name,
                                    *t_group,
                                    hit_ava,
                                    &self.sticker_textures,
                                    &mut self.loading_stickers,
                                );
                                let tl = r_rect.left() + 50.0;
                                ui.painter().text(
                                    Pos2::new(tl, r_rect.top() + 9.0),
                                    egui::Align2::LEFT_TOP,
                                    truncate_chars(t_name, 20),
                                    FontId::proportional(12.8),
                                    pal.text_primary,
                                );
                                if !m_time.is_empty() {
                                    ui.painter().text(
                                        Pos2::new(r_rect.right() - 10.0, r_rect.top() + 10.0),
                                        egui::Align2::RIGHT_TOP,
                                        m_time,
                                        FontId::proportional(10.5),
                                        pal.text_muted,
                                    );
                                }
                                ui.painter().text(
                                    Pos2::new(tl, r_rect.top() + 28.0),
                                    egui::Align2::LEFT_TOP,
                                    truncate_chars(m_text, 30),
                                    FontId::proportional(11.8),
                                    pal.primary_hover,
                                );
                                if r_resp
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text(m_text)
                                    .clicked()
                                {
                                    clicked_msg_hit = Some((*t_idx, query.clone()));
                                }
                            }
                        }

                        if query.is_empty()
                            && filtered_indices.is_empty()
                            && self.settings.split_priority_inbox
                            && self.thread_filter == ThreadFilter::Other
                        {
                            ui.vertical_centered(|ui| {
                                ui.add_space(32.0);
                                ui.label(
                                    RichText::new("Chưa có hội thoại nào trong mục Khác.")
                                        .size(12.5)
                                        .color(pal.text_muted),
                                );
                            });
                        }

                        if !query.is_empty() && filtered_indices.is_empty() && msg_hits.is_empty() {
                            ui.vertical_centered(|ui| {
                                ui.add_space(32.0);
                                ui.label(
                                    RichText::new(
                                        "Không tìm thấy hội thoại hoặc tin nhắn phù hợp.",
                                    )
                                    .size(12.5)
                                    .color(pal.text_muted),
                                );
                            });
                        }
                    });

                if let Some((idx, q_str)) = clicked_msg_hit {
                    self.selected_thread_index = idx;
                    self.in_chat_search_open = true;
                    self.in_chat_search_focus_pending = true;
                    self.in_chat_search_query = q_str;
                }
                if let Some((idx, tid, is_group)) = clicked_thread {
                    let resolved_idx = self.threads.iter().position(|t| t.id == tid).unwrap_or(idx);
                    let th_hidden = self
                        .threads
                        .get(resolved_idx)
                        .map(|t| t.presentation.hidden)
                        .unwrap_or(false);
                    if pin_query_matched && self.is_thread_hidden(&tid, th_hidden) {
                        self.unlocked_hidden_threads.insert(tid.clone());
                    }
                    if self.is_thread_hidden_locked(&tid, th_hidden) {
                        self.open_hidden_pin_modal(HiddenPinAction::UnlockThread {
                            idx: resolved_idx,
                            thread_id: tid,
                            is_group,
                        });
                    } else {
                        let switched_thread = self.selected_thread_index != resolved_idx;
                        if switched_thread {
                            self.switch_thread_with_draft(resolved_idx);
                        }
                        self.reaction_unread_counts.remove(&tid);
                        if self.unread_counts.remove(&tid).is_some() {
                            let total_unread: usize = self.unread_counts.values().sum();
                            let title = if total_unread > 0 {
                                format!("({total_unread}) ctdozlite")
                            } else {
                                "ctdozlite".to_string()
                            };
                            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
                        }
                        // Lưu read-point để mở app lại không đếm lại (#119, #146).
                        if let Some(t) = self.threads.get_mut(resolved_idx) {
                            for m in &t.messages {
                                if !m.id.is_empty() {
                                    self.notified_msg_ids.insert(m.id.clone());
                                }
                            }
                            if let Some(mid) = crate::gui::advance_thread_read_point(t) {
                                let tid_c = tid.clone();
                                let uin_c = self.user_uin.clone();
                                std::thread::spawn(move || {
                                    let db = crate::store::db_path_for_account(&uin_c);
                                    if let Ok(mut store) = crate::store::MessageStore::open(&db) {
                                        let _ = store.set_thread_read(&tid_c, &mid);
                                    }
                                });
                            }
                        }
                        if !self.settings.block_seen {
                            let last_mid = self
                                .threads
                                .get(resolved_idx)
                                .and_then(|t| t.messages.last())
                                .map(|m| m.id.clone())
                                .unwrap_or_default();
                            if !last_mid.is_empty() {
                                if let Some(tx) = WORKER_TX.get() {
                                    let _ = tx.send(WorkerCmd::SendSeen {
                                        thread_id: tid.clone(),
                                        is_group,
                                        last_msg_id: last_mid,
                                    });
                                }
                            }
                        }
                        let current_len = self
                            .threads
                            .get(resolved_idx)
                            .map_or(0, |t| t.messages.len());
                        // Startup/refresh only preloads `PRELOAD_MSGS` (20) messages per thread;
                        // hydrate deeper once from SQLite (and cloud for groups/Cloud) on first open.
                        let needs_history = crate::history_sync::should_auto_hydrate_thread(
                            switched_thread,
                            current_len,
                            crate::store::MessageStore::PRELOAD_MSGS,
                            self.hydrated_threads.contains(&tid)
                                || self.hydrating_threads.contains(&tid),
                            self.history_reached_start.contains(&tid),
                        );
                        if needs_history {
                            if let Some(tx) = WORKER_TX.get() {
                                if tx
                                    .send(WorkerCmd::LoadGroupHistory {
                                        group_id: tid.clone(),
                                        is_group,
                                        have: current_len,
                                        user_initiated: false,
                                    })
                                    .is_ok()
                                {
                                    self.hydrating_threads.insert(tid);
                                }
                            }
                        }
                    }
                }
                if let Some(act) = pending_ctx_action {
                    match act {
                        ThreadCtxAction::TogglePin(tid, is_group, pin) => {
                            if pin {
                                if !self.settings.pinned_threads.contains(&tid) {
                                    self.settings.pinned_threads.push(tid.clone());
                                }
                                self.show_toast("📌 Đã ghim hội thoại");
                            } else {
                                self.settings.pinned_threads.retain(|x| x != &tid);
                                self.show_toast("Đã bỏ ghim hội thoại");
                            }
                            if let Some(th) = self.threads.iter_mut().find(|t| t.id == tid) {
                                th.presentation.pinned = pin;
                            }
                            self.settings.save();
                            self.persist_threads_async();
                            if let Some(tx) = WORKER_TX.get() {
                                let _ = tx.send(WorkerCmd::PinThread {
                                    thread_id: tid,
                                    is_group,
                                    pin,
                                });
                            }
                        }
                        ThreadCtxAction::ToggleArchive(tid, is_group, archive) => {
                            let (previous_archived, op_seq) =
                                self.begin_archived_thread_toggle(&tid, is_group, archive);
                            if archive {
                                self.show_toast("Đã chuyển sang mục Khác");
                            } else {
                                self.show_toast("Đã chuyển sang mục Ưu tiên");
                            }
                            if let Some(tx) = WORKER_TX.get() {
                                let _ = tx.send(WorkerCmd::UpdateArchivedThread {
                                    uin: self.user_uin.clone(),
                                    activation_gen: crate::account_manager::account_epoch(),
                                    thread_id: tid,
                                    is_group,
                                    archive,
                                    previous_archived,
                                    version: self.archived_state.version,
                                    op_seq,
                                });
                            }
                        }
                        ThreadCtxAction::SetLabel(tid, lbl_opt) => {
                            if let Some(lbl) = lbl_opt {
                                self.settings.thread_labels.insert(tid, lbl.clone());
                                self.show_toast(format!("🏷️ Đã phân loại: {lbl}"));
                            } else {
                                self.settings.thread_labels.remove(&tid);
                                self.show_toast("Đã bỏ thẻ phân loại");
                            }
                            self.settings.save();
                        }
                        ThreadCtxAction::AssignFolder(tid, fname, add) => {
                            if let Some(f) = self
                                .settings
                                .chat_folders
                                .iter_mut()
                                .find(|f| f.name == fname)
                            {
                                if add {
                                    if !f.thread_ids.iter().any(|id| id == &tid) {
                                        f.thread_ids.push(tid.clone());
                                    }
                                    self.show_toast(format!(
                                        "Đã thêm vào folder “{fname}”"
                                    ));
                                } else {
                                    f.thread_ids.retain(|id| id != &tid);
                                    self.show_toast(format!(
                                        "Đã bỏ khỏi folder “{fname}”"
                                    ));
                                }
                            }
                            self.settings.save();
                        }
                        ThreadCtxAction::ToggleUnread(tid, is_group, unread) => {
                            if unread {
                                self.unread_counts.insert(tid.clone(), 1);
                                self.show_toast("Đã đánh dấu chưa đọc");
                            } else {
                                self.unread_counts.remove(&tid);
                                self.reaction_unread_counts.remove(&tid);
                            }
                            let total_unread: usize = self.unread_counts.values().sum();
                            let title = if total_unread > 0 {
                                format!("({total_unread}) ctdozlite")
                            } else {
                                "ctdozlite".to_string()
                            };
                            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title));
                            if let Some(tx) = WORKER_TX.get() {
                                let _ = tx.send(WorkerCmd::MarkThreadUnread {
                                    thread_id: tid,
                                    is_group,
                                    unread,
                                });
                            }
                        }
                        ThreadCtxAction::SetMute(tid, is_group, dur_opt, toast_txt) => {
                            let (dur_sec, mute) = match dur_opt {
                                Some(-1) => {
                                    crate::unread::set_muted_thread(
                                        &mut self.settings.muted_threads,
                                        &tid,
                                        is_group,
                                        -1,
                                    );
                                    (-1, true)
                                }
                                Some(d) => {
                                    crate::unread::set_muted_thread(
                                        &mut self.settings.muted_threads,
                                        &tid,
                                        is_group,
                                        now_unix + d,
                                    );
                                    (d, true)
                                }
                                None => {
                                    crate::unread::clear_muted_thread(
                                        &mut self.settings.muted_threads,
                                        &tid,
                                        is_group,
                                    );
                                    (-1, false)
                                }
                            };
                            for th in self.threads.iter_mut().filter(|t| {
                                t.is_group == is_group
                                    && crate::unread::mute_key_matches(&tid, &t.id, is_group)
                            }) {
                                th.presentation.muted = mute;
                                th.unread.muted = mute;
                                th.unread.muted_until = if mute && dur_sec > 0 {
                                    Some(now_unix + dur_sec)
                                } else {
                                    None
                                };
                                th.unread.settings_fresh = true;
                                th.unread.fresh = true;
                            }
                            self.settings.save();
                            self.persist_threads_async();
                            self.show_toast(toast_txt);
                            if let Some(tx) = WORKER_TX.get() {
                                let _ = tx.send(WorkerCmd::MuteThread {
                                    thread_id: tid,
                                    is_group,
                                    duration_sec: dur_sec,
                                    mute,
                                });
                            }
                        }
                        ThreadCtxAction::ToggleHide(tid, is_group, hide) => {
                            let is_hidden_now = self
                                .threads
                                .iter()
                                .find(|t| t.id == tid)
                                .map(|t| t.presentation.hidden)
                                .unwrap_or(true);
                            if !hide && self.is_thread_hidden_locked(&tid, is_hidden_now) {
                                self.open_hidden_pin_modal(HiddenPinAction::UnhideThread {
                                    thread_id: tid,
                                    is_group,
                                });
                            } else {
                                self.apply_hide_thread(tid, is_group, hide);
                            }
                        }
                        ThreadCtxAction::OpenSchedule(idx) => {
                            self.selected_thread_index = idx;
                            self.schedule_modal_open = true;
                        }
                        ThreadCtxAction::DeleteConv(idx, tid, tname, is_group, last_msg_id) => {
                            self.pending_delete_thread =
                                Some((idx, tid, tname, is_group, last_msg_id));
                        }
                        ThreadCtxAction::LeaveGroup(idx, tid, tname) => {
                            self.pending_leave_group = Some((idx, tid, tname));
                        }
                        ThreadCtxAction::ReportConv(tname) => {
                            self.show_toast(format!(
                                "🚩 Đã gửi báo xấu hội thoại \"{tname}\" tới hệ thống Zalo"
                            ));
                        }
                    }
                }
            });

        // Extract lightweight metadata for Header, Right Info Drawer, and Central Chat Stream
        let thread_meta = self.threads.get(self.selected_thread_index).map(|t| {
            (
                t.id.clone(),
                t.name.clone(),
                t.avatar.clone(),
                t.is_group,
                t.messages.len(),
                t.vanish.clone(),
            )
        });
        let selected_is_oa = self
            .threads
            .get(self.selected_thread_index)
            .and_then(|t| t.presentation.is_oa)
            == Some(true);
        let selected_is_hidden_locked = self
            .threads
            .get(self.selected_thread_index)
            .is_some_and(|t| self.is_thread_hidden_locked(&t.id, t.presentation.hidden));

        // 3. COLLAPSIBLE RIGHT CONVERSATION INFO DRAWER (Panel >= 880px, Animated Overlay < 880px)
        let mut open_chat_member: Option<crate::chat::SidebarMember> = None;
        let mut view_profile_member: Option<String> = None;
        if is_compact_w && self.info_drawer_open && ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.info_drawer_open = false;
        }
        let drawer_slide_t = self.anim_bool(
            ctx,
            Id::new("info_drawer_slide"),
            self.info_drawer_open && is_compact_w,
            0.16,
        );
        let show_info_drawer = if is_compact_w {
            self.info_drawer_open || drawer_slide_t > 0.01
        } else {
            self.info_drawer_open
        };
        let drawer_w = compute_compact_drawer_width(screen_w);

        // Pre-load group workspace state (note + watch cache) khi chọn nhóm.
        // DB read/write + save chạy trên worker thread (spawn + GuiEvent),
        // không block UI. Save fail → giữ pending, tick sau thử lại.
        if show_info_drawer {
            if let Some((d_id, _, _, d_is_group, _, _)) = &thread_meta {
                if *d_is_group
                    && !self.group_note_loaded.contains(d_id)
                    && !self.group_note_loading.contains(d_id)
                    && !self.group_note_load_error.contains_key(d_id)
                {
                    self.group_note_loading.insert(d_id.clone());
                    let tid = d_id.clone();
                    let uin = self.user_uin.clone();
                    let tx = self.event_tx.clone();
                    std::thread::spawn(move || {
                        let db = crate::store::db_path_for_account(&uin);
                        match crate::store::MessageStore::open(&db) {
                            Ok(store) => {
                                let note = store.get_group_note(&tid);
                                let watch = store.list_group_watch(&tid);
                                let _ = tx.send(crate::gui::GuiEvent::GroupNoteLoaded {
                                    thread_id: tid,
                                    uin,
                                    note: Some(note),
                                    watch,
                                    error: None,
                                });
                            }
                            Err(e) => {
                                let _ = tx.send(crate::gui::GuiEvent::GroupNoteLoaded {
                                    thread_id: tid,
                                    uin,
                                    note: None,
                                    watch: Vec::new(),
                                    error: Some(e.to_string()),
                                });
                            }
                        }
                    });
                }
                if *d_is_group {
                    if let Some(edited) = self.group_note_edited_at.get(d_id).copied() {
                        // Debounce ~1s sau lần gõ cuối; sau fail chờ thêm ~3s mới retry.
                        let retry_ok = self
                            .group_note_save_retry_at
                            .get(d_id)
                            .is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(3));
                        if edited.elapsed() >= std::time::Duration::from_secs(1) && retry_ok {
                            // Đánh dấu đang lưu bằng cách dời mốc edited về hiện tại
                            // (tránh spawn trùng), nhưng giữ key pending để fail còn retry.
                            self.group_note_edited_at
                                .insert(d_id.clone(), std::time::Instant::now());
                            self.group_note_save_retry_at.remove(d_id);
                            let tid = d_id.clone();
                            let uin = self.user_uin.clone();
                            let draft =
                                self.group_note_drafts.get(d_id).cloned().unwrap_or_default();
                            let tx = self.event_tx.clone();
                            std::thread::spawn(move || {
                                let db = crate::store::db_path_for_account(&uin);
                                let res = crate::store::MessageStore::open(&db).and_then(
                                    |mut st| {
                                        st.set_group_note(
                                            &tid,
                                            &draft,
                                            chrono::Local::now().timestamp(),
                                        )
                                    },
                                );
                                match res {
                                    Ok(()) => {
                                        let saved_at = crate::clock::message_time(
                                            chrono::Local::now().timestamp_millis(),
                                        );
                                        let _ = tx.send(crate::gui::GuiEvent::GroupNoteSaved {
                                            thread_id: tid,
                                            saved_at_label: format!("Đã lưu {saved_at}"),
                                            error: None,
                                        });
                                    }
                                    Err(e) => {
                                        let _ = tx.send(crate::gui::GuiEvent::GroupNoteSaved {
                                            thread_id: tid,
                                            saved_at_label: String::new(),
                                            error: Some(e.to_string()),
                                        });
                                    }
                                }
                            });
                        }
                    }
                }
            }
        }

        if show_info_drawer {
            if let Some((ref d_id, ref d_name, ref d_ava, d_is_group, d_msg_count, ref d_vanish)) = thread_meta {
                let shared_photos: Vec<(String, String, String, String)> = self
                    .threads
                    .get(self.selected_thread_index)
                    .map(|t| {
                        t.messages
                            .iter()
                            .rev()
                            .filter_map(|m| {
                                let is_photo = is_zalo_photo_message(m)
                                    || m.link_src.as_deref() == Some("Hình ảnh Zalo")
                                    || m.text.trim() == "[Hình ảnh]"
                                    || m.text.trim().starts_with("[Hình ảnh] ");
                                if is_sticker_message(m).is_some() {
                                    return None;
                                }
                                if !is_photo {
                                    return None;
                                }
                                let thumb = photo_primary_url(m)
                                    .or(m.link_thumb.as_deref())
                                    .or(m.link_url.as_deref())
                                    .filter(|u| !u.is_empty())?;
                                let full = photo_open_target(m, thumb);
                                let title = m
                                    .link_title
                                    .clone()
                                    .unwrap_or_else(|| "Hình ảnh đã chia sẻ".into());
                                Some((
                                    crate::gui::thumb_cache_key(thumb),
                                    thumb.to_string(),
                                    full,
                                    title,
                                ))
                            })
                            .take(40)
                            .collect()
                    })
                    .unwrap_or_default();

                // Extract shared Files / Videos from messages
                let shared_files: Vec<(String, String, String, &'static str, Color32, String, String)> = self
                    .threads
                    .get(self.selected_thread_index)
                    .map(|t| {
                        t.messages
                            .iter()
                            .rev()
                            .filter_map(|m| {
                                if !is_zalo_file_or_video_message(m) {
                                    return None;
                                }
                                let url = attachment_download_target(m).unwrap_or_default().to_string();
                                let fname = crate::chat::resolve_attachment_file_name(
                                    m.link_title.as_deref(),
                                    m.text.trim(),
                                    m.link_url.as_deref().unwrap_or_default(),
                                );
                                let display_name = if fname.trim().is_empty() {
                                    m.link_title
                                        .clone()
                                        .filter(|s| !s.trim().is_empty())
                                        .unwrap_or_else(|| m.text.trim().to_string())
                                } else {
                                    fname
                                };
                                let lower = display_name.to_ascii_lowercase();
                                let (badge, bcol, kind_lbl): (&'static str, Color32, &str) =
                                    if lower.ends_with(".doc") || lower.ends_with(".docx") {
                                        ("W", Color32::from_rgb(37, 99, 235), "Word")
                                    } else if lower.ends_with(".xls")
                                        || lower.ends_with(".xlsx")
                                        || lower.ends_with(".csv")
                                    {
                                        ("X", Color32::from_rgb(22, 163, 74), "Excel")
                                    } else if lower.ends_with(".ppt") || lower.ends_with(".pptx") {
                                        ("P", Color32::from_rgb(234, 88, 12), "PowerPoint")
                                    } else if lower.ends_with(".pdf") {
                                        ("PDF", Color32::from_rgb(220, 38, 38), "PDF")
                                    } else if lower.ends_with(".mp4")
                                        || lower.ends_with(".mov")
                                        || lower.ends_with(".mkv")
                                        || lower.ends_with(".webm")
                                        || m.link_src.as_deref() == Some("Video Zalo")
                                        || m.text.trim().starts_with("[Video]")
                                    {
                                        ("PLAY", Color32::from_rgb(124, 58, 237), "Video")
                                    } else if lower.ends_with(".zip")
                                        || lower.ends_with(".rar")
                                        || lower.ends_with(".7z")
                                    {
                                        ("ZIP", Color32::from_rgb(217, 119, 6), "Nén")
                                    } else {
                                        (lucide::FILE_TEXT, Color32::from_rgb(100, 116, 139), "Tập tin")
                                    };
                                let sub_lbl = m
                                    .link_desc
                                    .as_deref()
                                    .filter(|s| !s.trim().is_empty() && s.len() < 24)
                                    .map(str::to_string)
                                    .unwrap_or_else(|| kind_lbl.to_string());
                                Some((
                                    m.id.clone(),
                                    display_name,
                                    url,
                                    badge,
                                    bcol,
                                    sub_lbl,
                                    m.time.clone(),
                                ))
                            })
                            .take(30)
                            .collect()
                    })
                    .unwrap_or_default();

                let shared_links: Vec<(String, String, String, String)> = self
                    .threads
                    .get(self.selected_thread_index)
                    .map(|t| {
                        t.messages
                            .iter()
                            .rev()
                            .filter_map(|m| {
                                if is_sticker_message(m).is_some()
                                    || is_zalo_photo_message(m)
                                    || is_zalo_file_or_video_message(m)
                                {
                                    return None;
                                }
                                let raw_url = m
                                    .link_url
                                    .as_deref()
                                    .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
                                    .or_else(|| {
                                        let txt = m.text.trim();
                                        let pos = txt.find("https://").or_else(|| txt.find("http://"))?;
                                        let after = &txt[pos..];
                                        let end = after.find(char::is_whitespace).unwrap_or(after.len());
                                        Some(&after[..end])
                                    })?;
                                if crate::chat::is_zalo_photo_cdn_url(raw_url) {
                                    return None;
                                }
                                let domain = raw_url
                                    .split("://")
                                    .nth(1)
                                    .unwrap_or(raw_url)
                                    .split('/')
                                    .next()
                                    .unwrap_or("link")
                                    .trim_start_matches("www.")
                                    .to_string();
                                let title = m
                                    .link_title
                                    .as_deref()
                                    .filter(|s| !s.trim().is_empty())
                                    .unwrap_or(raw_url)
                                    .to_string();
                                Some((title, raw_url.to_string(), domain, m.time.clone()))
                            })
                            .take(30)
                            .collect()
                    })
                    .unwrap_or_default();

                let pinned_msgs: Vec<(String, String, String, String)> = self
                    .threads
                    .get(self.selected_thread_index)
                    .map(|t| {
                        t.messages
                            .iter()
                            .rev()
                            .filter(|m| m.is_pinned)
                            .map(|m| (m.id.clone(), m.sender.clone(), m.text.clone(), m.time.clone()))
                            .collect()
                    })
                    .unwrap_or_default();

                let drawer_thread_muted = self.threads.get(self.selected_thread_index).map(|t| {
                    (
                        t.presentation.muted,
                        t.unread.muted,
                        t.unread.muted_until,
                    )
                });

                let mut close_drawer_requested = false;
                let mut render_drawer_inner = |ui: &mut egui::Ui, close_req: &mut bool| {
                        let drawer_rect = ui.max_rect();
                        ui.set_clip_rect(drawer_rect);
                        ui.set_max_width(drawer_w);
                        // 0. Top Header ("Thông tin nhóm" / "Thông tin hội thoại") matching native Zalo
                        egui::Frame::none()
                            .fill(pal.bg_sidebar)
                            .inner_margin(Margin::symmetric(16.0, 13.0))
                            .show(ui, |ui| {
                                ui.set_width(drawer_w - 32.0);
                                ui.horizontal(|ui| {
                                    ui.add_space(22.0);
                                    let title_w = (ui.available_width() - 26.0).max(60.0);
                                    ui.allocate_ui_with_layout(
                                        Vec2::new(title_w, 22.0),
                                        Layout::centered_and_justified(egui::Direction::LeftToRight),
                                        |ui| {
                                            ui.label(
                                                RichText::new(if d_is_group {
                                                    "Thông tin nhóm"
                                                } else {
                                                    "Thông tin hội thoại"
                                                })
                                                .size(14.5)
                                                .color(pal.text_primary)
                                                .strong(),
                                            );
                                        },
                                    );
                                    let close_btn = ui.add(
                                        egui::Button::new(
                                            RichText::new(lucide::X)
                                                .size(13.0)
                                                .color(pal.text_secondary),
                                        )
                                        .frame(false)
                                        .min_size(Vec2::new(22.0, 22.0)),
                                    );
                                    if close_btn
                                        .on_hover_cursor(CursorIcon::PointingHand)
                                        .on_hover_text("Đóng")
                                        .clicked()
                                    {
                                        *close_req = true;
                                    }
                                });
                            });
                        ui.add(egui::Separator::default().spacing(1.0));

                        egui::ScrollArea::vertical()
                            .id_salt("info_drawer_scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.set_max_width(drawer_w - 4.0);
                                ui.vertical_centered(|ui| {
                                    ui.add_space(16.0);
                                    let (av_rect, _) = ui
                                        .allocate_exact_size(Vec2::new(64.0, 64.0), Sense::hover());
                                    paint_user_avatar(
                                        ui.painter(),
                                        av_rect.center(),
                                        32.0,
                                        d_name,
                                        d_is_group,
                                        d_ava.as_deref(),
                                        &self.sticker_textures,
                                        &mut self.loading_stickers,
                                    );
                                    ui.add_space(10.0);

                                    // Name + Edit Alias Pencil button (like Zalo)
                                    let rename_open_id = Id::new(("drw_rename_open", d_id.as_str()));
                                    let rename_buf_id = Id::new(("drw_rename_buf", d_id.as_str()));
                                    let mut is_renaming: bool =
                                        ui.ctx().data(|d| d.get_temp(rename_open_id)).unwrap_or(false);

                                    ui.horizontal(|ui| {
                                        let max_name_w = (drawer_w - 68.0).max(100.0);
                                        let approx_w = (d_name.chars().count() as f32 * 7.8).min(max_name_w);
                                        let pad_left = ((drawer_w - approx_w - 34.0) * 0.5).max(12.0);
                                        ui.add_space(pad_left);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(truncate_chars(d_name, 26))
                                                    .size(15.0)
                                                    .color(pal.text_primary)
                                                    .strong(),
                                            )
                                            .truncate(),
                                        );
                                        let (edit_r, edit_resp) =
                                            ui.allocate_exact_size(Vec2::new(22.0, 22.0), Sense::click());
                                        ui.painter().circle_filled(
                                            edit_r.center(),
                                            11.0,
                                            if edit_resp.hovered() {
                                                pal.bg_hover
                                            } else {
                                                pal.bg_elevated
                                            },
                                        );
                                        draw_icon_pencil(
                                            ui.painter(),
                                            edit_r.center(),
                                            11.5,
                                            pal.text_secondary,
                                        );
                                        if edit_resp
                                            .on_hover_cursor(CursorIcon::PointingHand)
                                            .on_hover_text("Đổi tên gợi nhớ")
                                            .clicked()
                                        {
                                            is_renaming = !is_renaming;
                                            ui.ctx().data_mut(|d| {
                                                d.insert_temp(rename_open_id, is_renaming);
                                                if is_renaming {
                                                    d.insert_temp(rename_buf_id, d_name.clone());
                                                }
                                            });
                                        }
                                    });

                                    if is_renaming {
                                        ui.add_space(6.0);
                                        let mut buf: String = ui
                                            .ctx()
                                            .data(|d| d.get_temp(rename_buf_id))
                                            .unwrap_or_else(|| d_name.clone());
                                        ui.horizontal(|ui| {
                                            ui.add_space(16.0);
                                            let te = ui.add(
                                                egui::TextEdit::singleline(&mut buf)
                                                    .desired_width(drawer_w - 96.0)
                                                    .margin(Margin::symmetric(6.0, 4.0)),
                                            );
                                            let save_clicked = ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new("Lưu")
                                                            .size(11.0)
                                                            .color(Color32::WHITE),
                                                    )
                                                    .fill(pal.primary)
                                                    .rounding(Rounding::same(6.0)),
                                                )
                                                .clicked();
                                            let enter = te.lost_focus()
                                                && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                            if save_clicked || enter {
                                                let trimmed = buf.trim().to_string();
                                                if !trimmed.is_empty() {
                                                    if let Some(th) =
                                                        self.threads.iter_mut().find(|t| &t.id == d_id)
                                                    {
                                                        th.name = trimmed.clone();
                                                        th.presentation.contact_name = true;
                                                    }
                                                    self.persist_threads_async();
                                                    self.show_toast(format!(
                                                        "Đã cập nhật tên hội thoại: {trimmed}"
                                                    ));
                                                }
                                                ui.ctx().data_mut(|d| d.insert_temp(rename_open_id, false));
                                            } else {
                                                ui.ctx().data_mut(|d| d.insert_temp(rename_buf_id, buf));
                                            }
                                        });
                                    }

                                    ui.add_space(2.0);
                                    let d_is_cloud = d_name.contains("Cloud của tôi");
                                    let d_is_system = !d_is_group
                                        && !d_is_cloud
                                        && (selected_is_oa
                                            || crate::chat::is_system_or_oa_thread(d_id, &d_name));
                                    let d_is_self = !d_is_group
                                        && !d_is_cloud
                                        && !self.user_uin.is_empty()
                                        && d_id == &self.user_uin;
                                    let d_fr_status = if d_is_group || d_is_cloud || d_is_system || d_is_self {
                                        crate::chat::FriendshipStatus::Friend
                                    } else {
                                        self.friend_status_map
                                            .get(d_id)
                                            .copied()
                                            .unwrap_or(crate::chat::FriendshipStatus::Unknown)
                                    };
                                    let d_onl = self.user_online_map.get(d_id);
                                    let (sub_txt, sub_col): (String, Color32) = if d_is_group {
                                        ("Nhóm đang hoạt động".into(), pal.accent_online)
                                    } else if d_is_cloud {
                                        ("Lưu trữ đám mây cá nhân".into(), pal.primary_hover)
                                    } else if d_is_system {
                                        ("Tài khoản hệ thống · OA".into(), pal.primary_hover)
                                    } else if d_is_self {
                                        ("Tài khoản của bạn".into(), pal.primary_hover)
                                    } else {
                                        match d_fr_status {
                                            crate::chat::FriendshipStatus::Friend => match d_onl {
                                                Some((true, lbl)) if !lbl.is_empty() => (
                                                    format!("{} Đã kết bạn · {lbl}", lucide::CHECK),
                                                    pal.accent_online,
                                                ),
                                                Some((false, lbl)) if !lbl.is_empty() => (
                                                    format!("{} Đã kết bạn · {lbl}", lucide::CHECK),
                                                    pal.text_secondary,
                                                ),
                                                _ => (format!("{} Đã kết bạn", lucide::CHECK), pal.text_secondary),
                                            },
                                            crate::chat::FriendshipStatus::IncomingPending => (
                                                "📩 Đã gửi lời mời kết bạn cho bạn".into(),
                                                pal.primary_hover,
                                            ),
                                            crate::chat::FriendshipStatus::OutgoingPending => {
                                                ("⏳ Đã gửi lời mời kết bạn".into(), pal.warning)
                                            }
                                            crate::chat::FriendshipStatus::Stranger => (
                                                "Người lạ · Chưa kết bạn".into(),
                                                Color32::from_rgb(249, 115, 22),
                                            ),
                                            crate::chat::FriendshipStatus::Unknown => {
                                                ("Đang kiểm tra kết bạn…".into(), pal.text_muted)
                                            }
                                        }
                                    };
                                    ui.label(RichText::new(sub_txt).size(11.5).color(sub_col));

                                    ui.add_space(14.0);

                                    // 4 Circular Icon Action Buttons (matching native Zalo Desktop)
                                    let now_unix_drawer = crate::login::unix_now() as i64;
                                    let (d_pres_muted, d_unread_muted, d_unread_until) =
                                        drawer_thread_muted.unwrap_or((false, false, None));
                                    let is_muted = crate::unread::is_muted_state(
                                        &self.settings.muted_threads,
                                        d_id,
                                        d_is_group,
                                        d_pres_muted,
                                        d_unread_muted,
                                        d_unread_until,
                                        now_unix_drawer,
                                    );
                                    let is_pinned = self.settings.pinned_threads.contains(d_id);
                                    let col_w = ((drawer_w - 24.0) / 4.0).max(58.0);

                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 0.0;
                                        ui.add_space(10.0);

                                        // Helper closure to draw 1 circular Zalo icon + 2-line caption
                                        let draw_circle_action =
                                            |ui: &mut egui::Ui,
                                             icon: &str,
                                             line1: &str,
                                             line2: &str,
                                             active: bool|
                                             -> egui::Response {
                                                let (rect, resp) = ui.allocate_exact_size(
                                                    Vec2::new(col_w, 68.0),
                                                    Sense::click(),
                                                );
                                                let c_pos = Pos2::new(rect.center().x, rect.top() + 18.0);
                                                let bg = if active {
                                                    pal.primary.linear_multiply(0.18)
                                                } else if resp.hovered() {
                                                    pal.bg_hover
                                                } else {
                                                    pal.bg_elevated
                                                };
                                                let fg = if active {
                                                    pal.primary_hover
                                                } else {
                                                    pal.text_primary
                                                };
                                                ui.painter().circle_filled(c_pos, 17.0, bg);
                                                ui.painter().text(
                                                    c_pos,
                                                    egui::Align2::CENTER_CENTER,
                                                    icon,
                                                    FontId::proportional(14.5),
                                                    fg,
                                                );
                                                ui.painter().text(
                                                    Pos2::new(rect.center().x, rect.top() + 44.0),
                                                    egui::Align2::CENTER_CENTER,
                                                    line1,
                                                    FontId::proportional(10.8),
                                                    pal.text_secondary,
                                                );
                                                ui.painter().text(
                                                    Pos2::new(rect.center().x, rect.top() + 57.0),
                                                    egui::Align2::CENTER_CENTER,
                                                    line2,
                                                    FontId::proportional(10.8),
                                                    pal.text_secondary,
                                                );
                                                resp.on_hover_cursor(CursorIcon::PointingHand)
                                            };

                                        if draw_circle_action(
                                            ui,
                                            lucide::BELL,
                                            if is_muted { "Bật" } else { "Tắt thông" },
                                            if is_muted { "thông báo" } else { "báo" },
                                            is_muted,
                                        )
                                        .clicked()
                                        {
                                            let new_mute = !is_muted;
                                            let dur_sec = if new_mute { -1 } else { 0 };
                                            if new_mute {
                                                crate::unread::set_muted_thread(
                                                    &mut self.settings.muted_threads,
                                                    d_id,
                                                    d_is_group,
                                                    -1,
                                                );
                                            } else {
                                                crate::unread::clear_muted_thread(
                                                    &mut self.settings.muted_threads,
                                                    d_id,
                                                    d_is_group,
                                                );
                                            }
                                            for th in self.threads.iter_mut().filter(|t| {
                                                t.is_group == d_is_group
                                                    && crate::unread::mute_key_matches(
                                                        d_id,
                                                        &t.id,
                                                        d_is_group,
                                                    )
                                            }) {
                                                th.presentation.muted = new_mute;
                                                th.unread.muted = new_mute;
                                                th.unread.muted_until = None;
                                                th.unread.settings_fresh = true;
                                                th.unread.fresh = true;
                                            }
                                            self.settings.save();
                                            self.persist_threads_async();
                                            self.show_toast(if new_mute {
                                                "🔕 Đã tắt thông báo hội thoại"
                                            } else {
                                                "🔔 Đã bật lại thông báo hội thoại"
                                            });
                                            if let Some(tx) = WORKER_TX.get() {
                                                let _ = tx.send(WorkerCmd::MuteThread {
                                                    thread_id: d_id.clone(),
                                                    is_group: d_is_group,
                                                    duration_sec: dur_sec,
                                                    mute: new_mute,
                                                });
                                            }
                                        }

                                        if draw_circle_action(
                                            ui,
                                            lucide::PIN,
                                            if is_pinned { "Bỏ ghim" } else { "Ghim hội" },
                                            if is_pinned { "hội thoại" } else { "thoại" },
                                            is_pinned,
                                        )
                                        .clicked()
                                        {
                                            let new_pin = !is_pinned;
                                            if new_pin {
                                                self.settings.pinned_threads.push(d_id.clone());
                                            } else {
                                                self.settings.pinned_threads.retain(|x| x != d_id);
                                            }
                                            if let Some(th) =
                                                self.threads.iter_mut().find(|t| &t.id == d_id)
                                            {
                                                th.presentation.pinned = new_pin;
                                            }
                                            self.settings.save();
                                            self.persist_threads_async();
                                            self.show_toast(if new_pin {
                                                "📌 Đã ghim hội thoại"
                                            } else {
                                                "Đã bỏ ghim hội thoại"
                                            });
                                            if let Some(tx) = WORKER_TX.get() {
                                                let _ = tx.send(WorkerCmd::PinThread {
                                                    thread_id: d_id.clone(),
                                                    is_group: d_is_group,
                                                    pin: new_pin,
                                                });
                                            }
                                        }

                                        if d_is_group {
                                            if draw_circle_action(
                                                ui,
                                                lucide::USERS,
                                                "Thêm",
                                                "thành viên",
                                                false,
                                            )
                                            .clicked()
                                            {
                                                ui.ctx().data_mut(|d| {
                                                    d.insert_temp(
                                                        Id::new(("drw_sec_members", d_id.as_str())),
                                                        true,
                                                    );
                                                });
                                                if let Some(tx) = WORKER_TX.get() {
                                                    let _ = tx.send(WorkerCmd::FetchGroupMembers {
                                                        group_id: d_id.clone(),
                                                    });
                                                }
                                                self.fetching_group_members.insert(d_id.clone());
                                                self.show_toast("Đã mở danh sách thành viên nhóm");
                                            }
                                        } else if draw_circle_action(
                                            ui,
                                            lucide::NEWSPAPER,
                                            "Xem hồ sơ",
                                            "& Nhật ký",
                                            false,
                                        )
                                        .clicked()
                                        {
                                            self.feed_modal_open = true;
                                            self.feed_modal_tab = FeedModalTab::Profile;
                                            self.feed_target_uid = d_id.clone();
                                            self.feed_loading_profile = true;
                                            self.feed_profile_error = None;
                                            self.trigger_feed_timeline_load();
                                            if let Some(tx) = WORKER_TX.get() {
                                                let _ = tx.send(WorkerCmd::FetchSocialProfile {
                                                    target_uid: d_id.clone(),
                                                });
                                            }
                                        }

                                        let ext_id = Id::new(("drw_sec_ext", d_id.as_str()));
                                        let ext_open: bool = d_is_group
                                            && ui.ctx().data(|d| d.get_temp(ext_id)).unwrap_or(false);
                                        if draw_circle_action(
                                            ui,
                                            lucide::SETTINGS,
                                            if d_is_group { "Quản lý" } else { "Đồng bộ" },
                                            if d_is_group { "nhóm" } else { "lịch sử" },
                                            ext_open,
                                        )
                                        .clicked()
                                        {
                                            let (next_open, should_scroll, should_sync) =
                                                resolve_group_manage_click(d_is_group, ext_open);
                                            if d_is_group {
                                                let scroll_id =
                                                    Id::new(("drw_sec_ext_scroll", d_id.as_str()));
                                                ui.ctx().data_mut(|d| {
                                                    d.insert_temp(ext_id, next_open);
                                                    if should_scroll {
                                                        d.insert_temp(scroll_id, true);
                                                    } else {
                                                        d.remove::<bool>(scroll_id);
                                                    }
                                                });
                                                ctx.request_repaint();
                                            }
                                            if should_sync {
                                                self.history_reached_start.remove(d_id.as_str());
                                                self.hydrated_threads.remove(d_id.as_str());
                                                self.hydrating_threads.remove(d_id.as_str());
                                                if let Some(tx) = WORKER_TX.get() {
                                                    let _ = tx.send(WorkerCmd::RefreshThreads);
                                                    let _ = tx.send(WorkerCmd::LoadGroupHistory {
                                                        group_id: d_id.clone(),
                                                        is_group: d_is_group,
                                                        have: d_msg_count,
                                                        user_initiated: true,
                                                    });
                                                }
                                                self.show_toast("Đang đồng bộ dữ liệu hội thoại…");
                                            }
                                        }
                                    });

                                    ui.add_space(6.0);
                                    // Compact utility pills (Đồng bộ · Tin đánh dấu · Đã lưu)
                                    let pill_gap = 6.0_f32;
                                    let pill_pad = 14.0_f32;
                                    let pill_w =
                                        ((drawer_w - pill_pad * 2.0 - pill_gap * 2.0) / 3.0).max(66.0);
                                    egui::Frame::none()
                                        .inner_margin(Margin::symmetric(pill_pad, 0.0))
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = pill_gap;
                                                if ui
                                                    .add(
                                                        egui::Button::new(
                                                            RichText::new(format!("{} Đồng bộ", lucide::REFRESH))
                                                                .size(10.8)
                                                                .color(pal.text_secondary),
                                                        )
                                                        .fill(pal.bg_elevated)
                                                        .stroke(Stroke::new(1.0_f32, pal.border))
                                                        .rounding(Rounding::same(6.0))
                                                        .min_size(Vec2::new(pill_w, 25.0)),
                                                    )
                                                    .on_hover_cursor(CursorIcon::PointingHand)
                                                    .clicked()
                                                {
                                                    self.history_reached_start.remove(d_id.as_str());
                                                    self.hydrated_threads.remove(d_id.as_str());
                                                    self.hydrating_threads.remove(d_id.as_str());
                                                    if let Some(tx) = WORKER_TX.get() {
                                                        let _ = tx.send(WorkerCmd::RefreshThreads);
                                                        let _ = tx.send(WorkerCmd::LoadGroupHistory {
                                                            group_id: d_id.clone(),
                                                            is_group: d_is_group,
                                                            have: d_msg_count,
                                                            user_initiated: true,
                                                        });
                                                    }
                                                    self.show_toast("Đang đồng bộ lịch sử hội thoại…");
                                                }

                                                let star_active = self.filter_starred_only;
                                                if ui
                                                    .add(
                                                        egui::Button::new(
                                                            RichText::new(if star_active {
                                                                "Hiện tất cả"
                                                            } else {
                                                                "Tin đánh dấu"
                                                            })
                                                            .size(10.8)
                                                            .color(if star_active {
                                                                Color32::WHITE
                                                            } else {
                                                                pal.text_secondary
                                                            }),
                                                        )
                                                        .fill(if star_active {
                                                            pal.primary
                                                        } else {
                                                            pal.bg_elevated
                                                        })
                                                        .stroke(Stroke::new(1.0_f32, pal.border))
                                                        .rounding(Rounding::same(6.0))
                                                        .min_size(Vec2::new(pill_w, 25.0)),
                                                    )
                                                    .on_hover_cursor(CursorIcon::PointingHand)
                                                    .clicked()
                                                {
                                                    self.filter_starred_only = !self.filter_starred_only;
                                                }

                                                if ui
                                                    .add(
                                                        egui::Button::new(
                                                            RichText::new(format!("{} Đã lưu", lucide::STAR))
                                                                .size(10.8)
                                                                .color(pal.text_secondary),
                                                        )
                                                        .fill(pal.bg_elevated)
                                                        .stroke(Stroke::new(1.0_f32, pal.border))
                                                        .rounding(Rounding::same(6.0))
                                                        .min_size(Vec2::new(pill_w, 25.0)),
                                                    )
                                                    .on_hover_cursor(CursorIcon::PointingHand)
                                                    .clicked()
                                                {
                                                    self.refresh_saved_items();
                                                    self.toast_due_saved();
                                                }
                                            });
                                        });
                                    ui.add_space(12.0);
                                });

                        let (sep0_r, _) =
                            ui.allocate_exact_size(Vec2::new(drawer_w, 6.0), Sense::hover());
                        ui.painter().rect_filled(sep0_r, Rounding::ZERO, pal.bg_app);

                        if d_is_group {
                            let group_members = self
                                .group_members_map
                                .get(d_id)
                                .cloned()
                                .or_else(|| {
                                    self.threads
                                        .get(self.selected_thread_index)
                                        .map(|t| t.presentation.members.clone())
                                })
                                .unwrap_or_default();
                            let is_fetching = self.fetching_group_members.contains(d_id);
                            let sec_mem_id = Id::new(("drw_sec_members", d_id.as_str()));
                            let mut sec_mem_open: bool =
                                ui.ctx().data(|d| d.get_temp(sec_mem_id)).unwrap_or(true);

                            egui::Frame::none()
                                .inner_margin(Margin::symmetric(16.0, 12.0))
                                .show(ui, |ui| {
                                    let hdr_resp = ui
                                        .horizontal(|ui| {
                                            ui.label(
                                                RichText::new("Thành viên nhóm")
                                                    .size(13.0)
                                                    .color(pal.text_primary)
                                                    .strong(),
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        RichText::new(if sec_mem_open {
                                                            lucide::CHEVRON_DOWN
                                                        } else {
                                                            lucide::CHEVRON_RIGHT
                                                        })
                                                        .size(13.0)
                                                        .color(pal.text_secondary),
                                                    );
                                                    let refresh_resp = ui
                                                        .add(
                                                            egui::Button::new(
                                                                RichText::new(lucide::REFRESH)
                                                                    .size(11.5)
                                                                    .color(pal.text_secondary),
                                                            )
                                                            .fill(Color32::TRANSPARENT)
                                                            .frame(false),
                                                        )
                                                        .on_hover_cursor(CursorIcon::PointingHand)
                                                        .on_hover_text("Tải lại danh sách thành viên");
                                                    if refresh_resp.clicked() {
                                                        if let Some(tx) = WORKER_TX.get() {
                                                            let _ = tx.send(
                                                                WorkerCmd::FetchGroupMembers {
                                                                    group_id: d_id.clone(),
                                                                },
                                                            );
                                                        }
                                                        self.fetching_group_members
                                                            .insert(d_id.clone());
                                                    }
                                                },
                                            );
                                        })
                                        .response
                                        .interact(Sense::click());
                                    if hdr_resp.clicked() {
                                        sec_mem_open = !sec_mem_open;
                                        ui.ctx().data_mut(|d| d.insert_temp(sec_mem_id, sec_mem_open));
                                    }

                                    if sec_mem_open {
                                        ui.add_space(6.0);
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(lucide::USERS)
                                                    .size(13.5)
                                                    .color(pal.text_secondary),
                                            );
                                            ui.add_space(6.0);
                                            ui.label(
                                                RichText::new(format!(
                                                    "{} thành viên",
                                                    group_members.len()
                                                ))
                                                .size(12.5)
                                                .color(pal.text_primary),
                                            );
                                        });
                                    ui.add_space(8.0);

                                    if is_fetching && group_members.is_empty() {
                                        ui.horizontal(|ui| {
                                            ui.spinner();
                                            ui.label(
                                                RichText::new("Đang tải danh sách thành viên…")
                                                    .size(11.5)
                                                    .color(pal.text_muted),
                                            );
                                        });
                                    } else if group_members.is_empty() {
                                        let load_btn = egui::Button::new(
                                            RichText::new("Tải danh sách thành viên")
                                                .size(11.5)
                                                .color(pal.primary_hover),
                                        )
                                        .fill(pal.soft_tint(pal.primary))
                                        .stroke(Stroke::new(1.0_f32, pal.soft_stroke(pal.primary)))
                                        .rounding(Rounding::same(6.0));
                                        if ui.add(load_btn).clicked() {
                                            if let Some(tx) = WORKER_TX.get() {
                                                let _ = tx.send(WorkerCmd::FetchGroupMembers {
                                                    group_id: d_id.clone(),
                                                });
                                            }
                                            self.fetching_group_members.insert(d_id.clone());
                                        }
                                    } else {
                                        if group_members.len() > 5 {
                                            ui.add(
                                                egui::TextEdit::singleline(
                                                    &mut self.group_member_search,
                                                )
                                                .hint_text("🔍 Tìm thành viên…")
                                                .margin(Margin::symmetric(6.0, 3.0)),
                                            );
                                            ui.add_space(4.0);
                                        }

                                        let q = self.group_member_search.trim().to_lowercase();
                                        let filtered_members: Vec<&crate::chat::SidebarMember> =
                                            group_members
                                                .iter()
                                                .filter(|m| {
                                                    q.is_empty()
                                                        || m.name.to_lowercase().contains(&q)
                                                        || m.id.contains(&q)
                                                })
                                                .collect();

                                        egui::ScrollArea::vertical()
                                            .id_salt("info_drawer_members_scroll")
                                            .max_height(200.0)
                                            .auto_shrink([false, false])
                                            .show(ui, |ui| {
                                                ui.spacing_mut().item_spacing = Vec2::new(0.0, 5.0);
                                                for m in filtered_members {
                                                    ui.horizontal(|ui| {
                                                        let (av_r, _) = ui.allocate_exact_size(
                                                            Vec2::new(26.0, 26.0),
                                                            Sense::hover(),
                                                        );
                                                        paint_user_avatar(
                                                            ui.painter(),
                                                            av_r.center(),
                                                            13.0,
                                                            &m.name,
                                                            false,
                                                            m.avatar.as_deref(),
                                                            &self.sticker_textures,
                                                            &mut self.loading_stickers,
                                                        );

                                                        ui.add_space(4.0);
                                                        ui.vertical(|ui| {
                                                            ui.horizontal(|ui| {
                                                                ui.label(
                                                                    RichText::new(truncate_chars(
                                                                        &m.name, 16,
                                                                    ))
                                                                    .size(12.0)
                                                                    .color(pal.text_primary)
                                                                    .strong(),
                                                                );
                                                                if m.role == "creator" {
                                                                    ui.label(
                                                                        RichText::new(
                                                                            "Trưởng nhóm",
                                                                        )
                                                                        .size(9.5)
                                                                        .color(Color32::from_rgb(
                                                                            245, 158, 11,
                                                                        )),
                                                                    );
                                                                } else if m.role == "admin" {
                                                                    ui.label(
                                                                        RichText::new("Phó nhóm")
                                                                            .size(9.5)
                                                                            .color(
                                                                                pal.primary_hover,
                                                                            ),
                                                                    );
                                                                }
                                                            });
                                                        });

                                                        ui.with_layout(
                                                            Layout::right_to_left(Align::Center),
                                                            |ui| {
                                                                let chat_btn = ui
                                                                    .add(
                                                                        egui::Button::new(
                                                                            RichText::new(
                                                                                lucide::SEND,
                                                                            )
                                                                            .size(11.0)
                                                                            .color(
                                                                                pal.text_secondary,
                                                                            ),
                                                                        )
                                                                        .fill(Color32::TRANSPARENT)
                                                                        .frame(false),
                                                                    )
                                                                    .on_hover_cursor(
                                                                        CursorIcon::PointingHand,
                                                                    )
                                                                    .on_hover_text(
                                                                        "Nhắn tin riêng",
                                                                    );
                                                                if chat_btn.clicked() {
                                                                    open_chat_member =
                                                                        Some(m.clone());
                                                                }

                                                                let prof_btn = ui
                                                                    .add(
                                                                        egui::Button::new(
                                                                            RichText::new(
                                                                                lucide::USER,
                                                                            )
                                                                            .size(12.0)
                                                                            .color(
                                                                                pal.text_secondary,
                                                                            ),
                                                                        )
                                                                        .fill(Color32::TRANSPARENT)
                                                                        .frame(false),
                                                                    )
                                                                    .on_hover_cursor(
                                                                        CursorIcon::PointingHand,
                                                                    )
                                                                    .on_hover_text(
                                                                        "Xem trang cá nhân",
                                                                    );
                                                                if prof_btn.clicked() {
                                                                    view_profile_member =
                                                                        Some(m.id.clone());
                                                                }
                                                            },
                                                        );
                                                    });
                                                }
                                            });
                                    }
                                    }
                                });

                            let (sep_m, _) =
                                ui.allocate_exact_size(Vec2::new(drawer_w, 6.0), Sense::hover());
                            ui.painter().rect_filled(sep_m, Rounding::ZERO, pal.bg_app);
                        }

                        // ── SECTION 2: Bảng tin nhóm / Bảng tin hội thoại (Zalo style) ──
                        {
                            let sec_board_id = Id::new(("drw_sec_board", d_id.as_str()));
                            let mut sec_board_open: bool =
                                ui.ctx().data(|d| d.get_temp(sec_board_id)).unwrap_or(true);
                            let notes_expand_id = Id::new(("drw_board_notes", d_id.as_str()));
                            let mut notes_expanded: bool =
                                ui.ctx().data(|d| d.get_temp(notes_expand_id)).unwrap_or(false);

                            egui::Frame::none()
                                .inner_margin(Margin::symmetric(16.0, 12.0))
                                .show(ui, |ui| {
                                    let hdr_resp = ui
                                        .horizontal(|ui| {
                                            ui.label(
                                                RichText::new(if d_is_group {
                                                    "Bảng tin nhóm"
                                                } else {
                                                    "Bảng tin hội thoại"
                                                })
                                                .size(13.0)
                                                .color(pal.text_primary)
                                                .strong(),
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        RichText::new(if sec_board_open {
                                                            lucide::CHEVRON_DOWN
                                                        } else {
                                                            lucide::CHEVRON_RIGHT
                                                        })
                                                        .size(13.0)
                                                        .color(pal.text_secondary),
                                                    );
                                                },
                                            );
                                        })
                                        .response
                                        .interact(Sense::click());
                                    if hdr_resp.clicked() {
                                        sec_board_open = !sec_board_open;
                                        ui.ctx().data_mut(|d| d.insert_temp(sec_board_id, sec_board_open));
                                    }

                                    if sec_board_open {
                                        ui.add_space(8.0);
                                        // Row 1: Danh sách nhắc hẹn
                                        let rem_resp = ui
                                            .horizontal(|ui| {
                                                ui.label(
                                                    RichText::new("⏰")
                                                        .size(13.5)
                                                        .color(pal.text_secondary),
                                                );
                                                ui.add_space(6.0);
                                                ui.label(
                                                    RichText::new("Danh sách nhắc hẹn")
                                                        .size(12.3)
                                                        .color(pal.text_primary),
                                                );
                                            })
                                            .response
                                            .interact(Sense::click())
                                            .on_hover_cursor(CursorIcon::PointingHand);
                                        if rem_resp.clicked() {
                                            self.refresh_draft_reminder_cache();
                                            self.reminder_modal_open = true;
                                        }

                                        ui.add_space(8.0);
                                        // Row 2: Ghi chú, ghim, bình chọn
                                        let pin_note_resp = ui
                                            .horizontal(|ui| {
                                                ui.label(
                                                    RichText::new("📄")
                                                        .size(13.5)
                                                        .color(pal.text_secondary),
                                                );
                                                ui.add_space(6.0);
                                                ui.label(
                                                    RichText::new(if pinned_msgs.is_empty() {
                                                        "Ghi chú, ghim, bình chọn".to_string()
                                                    } else {
                                                        format!(
                                                            "Ghi chú, ghim ({}), bình chọn",
                                                            pinned_msgs.len()
                                                        )
                                                    })
                                                    .size(12.3)
                                                    .color(pal.text_primary),
                                                );
                                            })
                                            .response
                                            .interact(Sense::click())
                                            .on_hover_cursor(CursorIcon::PointingHand);
                                        if pin_note_resp.clicked() {
                                            notes_expanded = !notes_expanded;
                                            ui.ctx()
                                                .data_mut(|d| d.insert_temp(notes_expand_id, notes_expanded));
                                        }

                                        if notes_expanded || !pinned_msgs.is_empty() {
                                            ui.add_space(6.0);
                                            for (pmid, psender, ptext, ptime) in pinned_msgs.iter().take(4) {
                                                let pbtn = egui::Button::new(
                                                    RichText::new(format!(
                                                        "📌 {} · {}\n{}",
                                                        truncate_chars(psender, 16),
                                                        ptime,
                                                        truncate_chars(ptext, 46)
                                                    ))
                                                    .size(11.0)
                                                    .color(pal.text_secondary),
                                                )
                                                .fill(pal.bg_elevated)
                                                .stroke(Stroke::new(1.0_f32, pal.border))
                                                .rounding(Rounding::same(6.0))
                                                .min_size(Vec2::new(ui.available_width(), 0.0))
                                                .wrap();
                                                if ui
                                                    .add(pbtn)
                                                    .on_hover_cursor(CursorIcon::PointingHand)
                                                    .on_hover_text("Nhảy tới tin nhắn đã ghim")
                                                    .clicked()
                                                {
                                                    self.group_jump_pending =
                                                        Some((d_id.clone(), pmid.clone()));
                                                }
                                            }
                                        }
                                    }
                                });

                            let (sep_b, _) =
                                ui.allocate_exact_size(Vec2::new(drawer_w, 6.0), Sense::hover());
                            ui.painter().rect_filled(sep_b, Rounding::ZERO, pal.bg_app);
                        }

                        // Group Workspace: ghi chú + thống kê + theo dõi (mặc định thu gọn dưới mục Bảng tin / Quản lý nhóm)
                        let ext_sec_open: bool = ui
                            .ctx()
                            .data(|d| d.get_temp(Id::new(("drw_sec_ext", d_id.as_str()))))
                            .unwrap_or(false)
                            || ui
                                .ctx()
                                .data(|d| d.get_temp(Id::new(("drw_board_notes", d_id.as_str()))))
                                .unwrap_or(false);
                        if d_is_group && ext_sec_open {
                            let ws_id = d_id.clone();
                            let load_err = self.group_note_load_error.get(&ws_id).cloned();
                            let draft = self
                                .group_note_drafts
                                .entry(ws_id.clone())
                                .or_default()
                                .clone();
                            let mut draft_new = draft.clone();
                            let saved_label = self
                                .group_note_saved_label
                                .get(&ws_id)
                                .cloned()
                                .unwrap_or_default();
                            let ws_resp = egui::Frame::none()
                                .inner_margin(Margin::symmetric(16.0, 14.0))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new("Workspace nhóm")
                                                .size(12.5)
                                                .color(pal.text_primary)
                                                .strong(),
                                        );
                                        // Privacy toggle: LLM đọc ảnh/file (mặc định TẮT).
                                        // Ghi DB trước, chỉ lật UI khi thành công —
                                        // fail mà vẫn hiện BẬT là mở toang quyền đọc.
                                        let dbp = crate::store::db_path_for_account(&self.user_uin);
                                        let stored = crate::store::MessageStore::open(&dbp)
                                            .map(|st| crate::thread_script::privacy_allowed(&st, &ws_id))
                                            .unwrap_or(false);
                                        let mut cur = stored;
                                        let tog = ui.checkbox(
                                            &mut cur,
                                            RichText::new("LLM đọc ảnh/file").size(10.5),
                                        );
                                        if tog.changed() {
                                            // Revert UI ngay nếu không persist được —
                                            // checkbox đã lật `cur` nhưng DB vẫn là `stored`.
                                            let mut ok = false;
                                            if let Ok(mut st) = crate::store::MessageStore::open(&dbp) {
                                                let val = if cur { "true" } else { "false" };
                                                match st.thread_kv_set(&ws_id, crate::thread_script::PRIVACY_KEY, val) {
                                                    Ok(()) => {
                                                        let _ = st.push_script_log(
                                                            &ws_id,
                                                            "privacy",
                                                            "info",
                                                            &format!("GUI set llm_read_attachments={cur}"),
                                                        );
                                                        ok = true;
                                                    }
                                                    Err(e) => {
                                                        self.show_toast(format!("Lỗi lưu quyền riêng tư: {e}"));
                                                    }
                                                }
                                            } else {
                                                self.show_toast("Lỗi mở DB — quyền giữ nguyên");
                                            }
                                            if !ok {
                                                // Ép frame sau đọc lại từ DB (stored), không giữ giá trị lật lỗi.
                                                self.show_toast("Không đổi được quyền — giữ nguyên");
                                            }
                                        }
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if !saved_label.is_empty() {
                                                    ui.label(
                                                        RichText::new(&saved_label)
                                                            .size(10.5)
                                                            .color(pal.text_muted),
                                                    );
                                                }
                                            },
                                        );
                                    });
                                    ui.add_space(6.0);
                                    // a. Ghi chú (multiline, auto-save debounce).
                                    // DB lỗi → disable editor + nút thử lại.
                            let note_resp: Option<egui::Response> = if load_err.is_some() {
                                ui.label(
                                    RichText::new("Không tải được ghi chú (lỗi DB).")
                                        .size(11.0)
                                        .color(pal.text_muted),
                                );
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("Thử lại")
                                                .size(11.0)
                                                .color(pal.primary_hover),
                                        )
                                        .fill(pal.soft_tint(pal.primary))
                                        .stroke(Stroke::new(1.0_f32, pal.soft_stroke(pal.primary)))
                                        .rounding(Rounding::same(6.0)),
                                    )
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    self.group_note_load_error.remove(&ws_id);
                                    self.group_note_loading.remove(&ws_id);
                                    self.group_note_loaded.remove(&ws_id);
                                }
                                None
                            } else {
                                Some(ui.add(
                                    egui::TextEdit::multiline(&mut draft_new)
                                        .hint_text("Ghi chú riêng cho nhóm này…")
                                        .desired_rows(3)
                                        .desired_width(f32::INFINITY)
                                        .margin(Margin::symmetric(6.0, 4.0)),
                                ))
                            };
                            if let Some(resp) = note_resp {
                                if resp.changed() {
                                    self.group_note_drafts.insert(ws_id.clone(), draft_new);
                                    self.group_note_edited_at
                                        .insert(ws_id.clone(), std::time::Instant::now());
                                    self.group_note_saved_label.insert(
                                        ws_id.clone(),
                                        "Đang nhập…".to_string(),
                                    );
                                }
                            }
                                    // b. Thống kê (tính từ DB + RAM, rẻ). Nút Làm mới buộc tính lại.
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new("Thống kê")
                                                .size(12.0)
                                                .color(pal.text_primary)
                                                .strong(),
                                        );
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                let rb = egui::Button::new(
                                                    RichText::new("Làm mới")
                                                        .size(10.5)
                                                        .color(pal.text_secondary),
                                                )
                                                .fill(Color32::TRANSPARENT)
                                                .frame(false);
                                                if ui
                                                    .add(rb)
                                                    .on_hover_cursor(CursorIcon::PointingHand)
                                                    .on_hover_text("Tính lại thống kê")
                                                    .clicked()
                                                {
                                                    self.group_stats_cache.remove(&ws_id);
                                                }
                                            },
                                        );
                                    });
                                    // Cache 30s để không tính lại mỗi frame.
                                    // DB + tính toán chạy worker thread (spawn + GuiEvent).
                                    let stats_fresh = self
                                        .group_stats_cache
                                        .get(&ws_id)
                                        .is_some_and(|(at, _)| {
                                            at.elapsed() < std::time::Duration::from_secs(30)
                                        });
                                    if !stats_fresh && !self.group_stats_loading.contains(&ws_id) {
                                        self.group_stats_loading.insert(ws_id.clone());
                                        let tid = ws_id.clone();
                                        let uin = self.user_uin.clone();
                                        let thread_now = self
                                            .threads
                                            .iter()
                                            .find(|t| t.id == tid)
                                            .cloned();
                                        let tx = self.event_tx.clone();
                                        std::thread::spawn(move || {
                                            let db = crate::store::db_path_for_account(&uin);
                                            // DB authoritative của acc đang dùng; mở lỗi
                                            // → chỉ tính trên RAM snapshot.
                                            let store =
                                                crate::store::MessageStore::open(&db).ok();
                                            let st =
                                                crate::group_stats::compute_group_stats(
                                                    store.as_ref(),
                                                    thread_now.as_ref(),
                                                );
                                            let _ = tx.send(crate::gui::GuiEvent::GroupStatsReady {
                                                thread_id: tid,
                                                uin,
                                                stats: st,
                                            });
                                        });
                                    }
                                    if let Some((_, st)) =
                                        self.group_stats_cache.get(&ws_id)
                                    {
                                        ui.label(
                                            RichText::new(format!(
                                                "Tổng {} tin · 7 ngày {} tin",
                                                st.total, st.last_7d
                                            ))
                                            .size(11.0)
                                            .color(pal.text_secondary),
                                        );
                                        // Bar mini 7 ngày (rect vẽ tay, cũ → mới).
                                        let max_day = st.daily.iter().max().copied().unwrap_or(0);
                                        if max_day > 0 {
                                            let (bar_rect, _) = ui.allocate_exact_size(
                                                Vec2::new(ui.available_width(), 28.0),
                                                Sense::hover(),
                                            );
                                            let bw = (bar_rect.width() - 6.0 * 6.0) / 7.0;
                                            for (i, c) in st.daily.iter().enumerate() {
                                                let h = if max_day == 0 {
                                                    0.0
                                                } else {
                                                    (*c as f32 / max_day as f32) * 22.0
                                                };
                                                let x0 = bar_rect.left()
                                                    + i as f32 * (bw + 6.0);
                                                let r = Rect::from_min_size(
                                                    Pos2::new(x0, bar_rect.bottom() - h),
                                                    Vec2::new(bw, h.max(2.0)),
                                                );
                                                ui.painter().rect_filled(
                                                    r,
                                                    Rounding::same(3.0),
                                                    if i == 6 {
                                                        pal.primary
                                                    } else {
                                                        pal.primary.linear_multiply(0.45)
                                                    },
                                                );
                                            }
                                        }
                                        if !st.top_senders.is_empty() {
                                            ui.add_space(4.0);
                                            ui.label(
                                                RichText::new("Top người gửi")
                                                    .size(11.0)
                                                    .color(pal.text_primary)
                                                    .strong(),
                                            );
                                            for (name, cnt) in st.top_senders.iter().take(5) {
                                                ui.horizontal(|ui| {
                                                    ui.label(
                                                        RichText::new(truncate_chars(name, 18))
                                                            .size(11.0)
                                                            .color(pal.text_secondary),
                                                    );
                                                    ui.with_layout(
                                                        Layout::right_to_left(Align::Center),
                                                        |ui| {
                                                            ui.label(
                                                                RichText::new(format!("{cnt}"))
                                                                    .size(11.0)
                                                                    .color(pal.primary_hover)
                                                                    .strong(),
                                                            );
                                                        },
                                                    );
                                                });
                                            }
                                        }
                                        ui.add_space(4.0);
                                        ui.label(
                                            RichText::new(format!(
                                                "Ảnh {} · File {} · Link {} · Voice {}",
                                                st.photos, st.files, st.links, st.voices
                                            ))
                                            .size(11.0)
                                            .color(pal.text_secondary),
                                        );
                                        let peak_txt = match st.peak_hour {
                                            Some(h) => format!(
                                                "Giờ sôi động: {:02}h ({} tin)",
                                                h, st.peak_hour_count
                                            ),
                                            None => "Giờ sôi động: —".to_string(),
                                        };
                                        ui.label(
                                            RichText::new(peak_txt)
                                                .size(11.0)
                                                .color(pal.text_secondary),
                                        );
                                    }
                                    ui.add_space(10.0);
                                    // c. Theo dõi từ khóa.
                                    ui.label(
                                        RichText::new("Theo dõi từ khóa")
                                            .size(12.0)
                                            .color(pal.text_primary)
                                            .strong(),
                                    );
                                    ui.add_space(4.0);
                                    let mut watch_input = self
                                        .group_watch_inputs
                                        .get(&ws_id)
                                        .cloned()
                                        .unwrap_or_default();
                                    ui.horizontal(|ui| {
                                        let ie = egui::TextEdit::singleline(&mut watch_input)
                                            .hint_text("Thêm từ khóa, Enter để theo dõi…")
                                            .desired_width(ui.available_width() - 52.0)
                                            .margin(Margin::symmetric(6.0, 3.0));
                                        let iresp = ui.add(ie);
                                        let add_clicked = ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("＋")
                                                        .size(13.0)
                                                        .color(pal.primary_hover),
                                                )
                                                .fill(Color32::TRANSPARENT)
                                                .frame(false),
                                            )
                                            .on_hover_cursor(CursorIcon::PointingHand)
                                            .clicked();
                                        let enter_pressed = iresp.lost_focus()
                                            && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                        if add_clicked || enter_pressed {
                                            let kw = watch_input.trim().to_string();
                                            if !kw.is_empty() {
                                                let db =
                                                    crate::store::db_path_for_account(&self.user_uin);
                                                let added = crate::store::MessageStore::open(&db)
                                                    .map(|mut s| {
                                                        s.add_group_watch(&ws_id, &kw)
                                                    })
                                                    .unwrap_or(Ok(false));
                                                match added {
                                                    Ok(true) => {
                                                        let list =
                                                            crate::store::MessageStore::open(&db)
                                                                .map(|s| {
                                                                    s.list_group_watch(&ws_id)
                                                                })
                                                                .unwrap_or_default();
                                                        self.group_watch_cache
                                                            .insert(ws_id.clone(), list);
                                                        watch_input.clear();
                                                        iresp.request_focus();
                                                    }
                                                    _ => {
                                                        self.show_toast(
                                                            "Từ khóa đã có hoặc lưu thất bại",
                                                        );
                                                    }
                                                }
                                            }
                                        }
                                    });
                                    self.group_watch_inputs.insert(ws_id.clone(), watch_input);
                                    // List keyword + nút xóa từng cái.
                                    let kws = self
                                        .group_watch_cache
                                        .get(&ws_id)
                                        .cloned()
                                        .unwrap_or_default();
                                    let mut removed_kw: Option<String> = None;
                                    for kw in &kws {
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(format!("🔎 {kw}"))
                                                    .size(11.0)
                                                    .color(pal.text_secondary),
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    if ui
                                                        .add(
                                                            egui::Button::new(
                                                                RichText::new("✕")
                                                                    .size(10.5)
                                                                    .color(pal.text_muted),
                                                            )
                                                            .fill(Color32::TRANSPARENT)
                                                            .frame(false),
                                                        )
                                                        .on_hover_cursor(CursorIcon::PointingHand)
                                                        .on_hover_text("Bỏ theo dõi từ khóa")
                                                        .clicked()
                                                    {
                                                        removed_kw = Some(kw.clone());
                                                    }
                                                },
                                            );
                                        });
                                    }
                                    if let Some(kw) = removed_kw {
                                        let db = crate::store::db_path_for_account(&self.user_uin);
                                        if let Ok(mut s) =
                                            crate::store::MessageStore::open(&db)
                                        {
                                            let _ = s.remove_group_watch(&ws_id, &kw);
                                            self.group_watch_cache.insert(
                                                ws_id.clone(),
                                                s.list_group_watch(&ws_id),
                                            );
                                        }
                                    }
                                    // Tin khớp mới nhất (10 tin, click nhảy tới tin dùng QuoteJump).
                                    if !kws.is_empty() {
                                        ui.add_space(4.0);
                                        ui.label(
                                            RichText::new("Tin khớp mới nhất")
                                                .size(11.0)
                                                .color(pal.text_primary)
                                                .strong(),
                                        );
                                        let lower_kws: Vec<String> =
                                            kws.iter().map(|k| k.to_lowercase()).collect();
                                        let hits: Vec<(String, String, String, String)> = self
                                            .threads
                                            .iter()
                                            .find(|t| t.id == ws_id)
                                            .map(|t| {
                                                t.messages
                                                    .iter()
                                                    .rev()
                                                    .filter(|m| {
                                                        let hay = m.text.to_lowercase();
                                                        !hay.is_empty()
                                                            && lower_kws.iter().any(|k| {
                                                                !k.is_empty() && hay.contains(k)
                                                            })
                                                    })
                                                    .take(10)
                                                    .map(|m| {
                                                        (
                                                            m.id.clone(),
                                                            m.sender.clone(),
                                                            m.time.clone(),
                                                            m.text.clone(),
                                                        )
                                                    })
                                                    .collect()
                                            })
                                            .unwrap_or_default();
                                        if hits.is_empty() {
                                            ui.label(
                                                RichText::new("Chưa có tin nào khớp từ khóa.")
                                                    .size(11.0)
                                                    .color(pal.text_muted),
                                            );
                                        } else {
                                            for (mid, sender, mtime, mtext) in hits {
                                                let preview: String = if mtext.chars().count() > 48
                                                {
                                                    let s: String =
                                                        mtext.chars().take(48).collect();
                                                    format!("{s}…")
                                                } else {
                                                    mtext.clone()
                                                };
                                                let btn = egui::Button::new(
                                                    RichText::new(format!(
                                                        "{sender} · {mtime}\n{preview}"
                                                    ))
                                                    .size(11.0)
                                                    .color(pal.text_secondary),
                                                )
                                                .fill(pal.bg_elevated)
                                                .stroke(Stroke::new(1.0_f32, pal.border))
                                                .rounding(Rounding::same(6.0))
                                                .min_size(Vec2::new(ui.available_width(), 0.0))
                                                .wrap();
                                                if ui
                                                    .add(btn)
                                                    .on_hover_cursor(CursorIcon::PointingHand)
                                                    .on_hover_text("Nhảy tới tin nhắn")
                                                    .clicked()
                                                {
                                                    self.group_jump_pending = Some((ws_id.clone(), mid));
                                                }
                                            }
                                        }
                                    }
                                    ui.add_space(10.0);
                                    // LLM: nút tóm tắt (StubProvider → toast "sắp có").
                                    let sum_btn = egui::Button::new(
                                        RichText::new("✨ Tóm tắt nhóm (sắp có)")
                                            .size(11.5)
                                            .color(pal.primary_hover),
                                    )
                                    .fill(pal.soft_tint(pal.primary))
                                    .stroke(Stroke::new(1.0_f32, pal.soft_stroke(pal.primary)))
                                    .rounding(Rounding::same(6.0))
                                    .min_size(Vec2::new(ui.available_width(), 28.0));
                                    if ui
                                        .add(sum_btn)
                                        .on_hover_cursor(CursorIcon::PointingHand)
                                        .clicked()
                                    {
                                        let uin = self.user_uin.clone();
                                        let threads_snap = self.threads.clone();
                                        let gid = ws_id.clone();
                                        let tx = self.event_tx.clone();
                                        self.group_summary_pending =
                                            Some("⏳ Đang tổng hợp tóm tắt nhóm…".to_string());
                                        std::thread::spawn(move || {
                                            let db = crate::store::db_path_for_account(&uin);
                                            let msg = match crate::store::MessageStore::open(&db) {
                                                Ok(store) => {
                                                    let gctx = crate::group_llm::build_group_context(
                                                        &store,
                                                        &threads_snap,
                                                        &gid,
                                                    );
                                                    let p = crate::group_llm::StubProvider;
                                                    match crate::group_llm::LlmProvider::summarize(
                                                        &p, &gctx,
                                                    ) {
                                                        Ok(s) => s,
                                                        Err(e) => e.to_string(),
                                                    }
                                                }
                                                Err(_) => {
                                                    "chưa cấu hình LLM — tính năng tóm tắt nhóm sắp có"
                                                        .to_string()
                                                }
                                            };
                                            let _ = tx.send(crate::gui::GuiEvent::GroupSummaryReady {
                                                message: msg,
                                            });
                                        });
                                    }
                                });
                            let scroll_id = Id::new(("drw_sec_ext_scroll", d_id.as_str()));
                            if ui.ctx().data(|d| d.get_temp::<bool>(scroll_id)).unwrap_or(false) {
                                ui.ctx().data_mut(|d| d.remove::<bool>(scroll_id));
                                let focus_rect = Rect::from_min_size(
                                    ws_resp.response.rect.min,
                                    Vec2::new(
                                        ws_resp.response.rect.width(),
                                        ws_resp.response.rect.height().min(260.0),
                                    ),
                                );
                                ui.scroll_to_rect(focus_rect, Some(Align::Center));
                            }
                        }
                            if let Some(m) = self.group_summary_pending.take() {
                                self.show_toast(m);
                            }
                            if let Some((tid, reference)) = self.group_jump_pending.take() {
                                let index = self
                                    .threads
                                    .iter()
                                    .find(|t| t.id == tid)
                                    .and_then(|thread| {
                                        crate::message_navigation::unique_reference_index(
                                            &thread.messages,
                                            &reference,
                                        )
                                    });
                                if index.is_some() {
                                    self.filter_starred_only = false;
                                    self.in_chat_search_open = false;
                                    self.in_chat_search_query.clear();
                                    self.quote_jump = Some(QuoteJump {
                                        thread_id: tid,
                                        reference,
                                        highlight_until: std::time::Instant::now()
                                            + std::time::Duration::from_secs(3),
                                        scroll_pending: true,
                                    });
                                    ctx.request_repaint();
                                } else {
                                    self.show_toast("Chưa tải tin nhắn gốc — hãy tải thêm lịch sử rồi thử lại.");
                                }
                            }

                        // ── SECTION 3: Ảnh/Video (4-column grid + "Xem tất cả" like native Zalo) ──
                        {
                            let sec_media_id = Id::new(("drw_sec_media", d_id.as_str()));
                            let mut sec_media_open: bool =
                                ui.ctx().data(|d| d.get_temp(sec_media_id)).unwrap_or(true);
                            let all_media_id = Id::new(("drw_all_media", d_id.as_str()));
                            let mut show_all_media: bool =
                                ui.ctx().data(|d| d.get_temp(all_media_id)).unwrap_or(false);

                            egui::Frame::none()
                                .inner_margin(Margin::symmetric(16.0, 12.0))
                                .show(ui, |ui| {
                                    let hdr_resp = ui
                                        .horizontal(|ui| {
                                            ui.label(
                                                RichText::new("Ảnh/Video")
                                                    .size(13.0)
                                                    .color(pal.text_primary)
                                                    .strong(),
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        RichText::new(if sec_media_open {
                                                            lucide::CHEVRON_DOWN
                                                        } else {
                                                            lucide::CHEVRON_RIGHT
                                                        })
                                                        .size(13.0)
                                                        .color(pal.text_secondary),
                                                    );
                                                },
                                            );
                                        })
                                        .response
                                        .interact(Sense::click());
                                    if hdr_resp.clicked() {
                                        sec_media_open = !sec_media_open;
                                        ui.ctx().data_mut(|d| d.insert_temp(sec_media_id, sec_media_open));
                                    }

                                    if sec_media_open {
                                        ui.add_space(8.0);
                                        if shared_photos.is_empty() {
                                            ui.label(
                                                RichText::new("Chưa có Ảnh/Video được chia sẻ trong hội thoại này")
                                                    .size(11.5)
                                                    .color(pal.text_muted),
                                            );
                                        } else {
                                            let limit = if show_all_media { 40 } else { 8 };
                                            let gap = 6.0_f32;
                                            let cell_sz =
                                                ((drawer_w - 32.0 - gap * 3.0) / 4.0).floor().max(48.0);
                                            for chunk in shared_photos
                                                .iter()
                                                .take(limit)
                                                .collect::<Vec<_>>()
                                                .chunks(4)
                                            {
                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing.x = gap;
                                                    for (tkey, thumb_u, full_u, ptitle) in chunk {
                                                        queue_sticker_fetch(
                                                            &self.sticker_textures,
                                                            &mut self.loading_stickers,
                                                            &self.failed_stickers,
                                                            tkey.clone(),
                                                            thumb_u.clone(),
                                                        );
                                                        let (cell_r, cell_resp) = ui
                                                            .allocate_exact_size(
                                                                Vec2::splat(cell_sz),
                                                                Sense::click(),
                                                            );
                                                        ui.painter().rect_filled(
                                                            cell_r,
                                                            Rounding::same(6.0),
                                                            pal.bg_elevated,
                                                        );
                                                        if let Some(tex) =
                                                            self.sticker_textures.get(tkey)
                                                        {
                                                            crate::gui::mark_texture_used(tkey);
                                                            ui.painter().image(
                                                                tex.id(),
                                                                cell_r,
                                                                Rect::from_min_max(
                                                                    Pos2::ZERO,
                                                                    Pos2::new(1.0, 1.0),
                                                                ),
                                                                Color32::WHITE,
                                                            );
                                                        } else {
                                                            draw_icon_image(
                                                                ui.painter(),
                                                                cell_r.center(),
                                                                18.0,
                                                                pal.text_muted,
                                                            );
                                                        }
                                                        ui.painter().rect_stroke(
                                                            cell_r,
                                                            Rounding::same(6.0),
                                                            Stroke::new(
                                                                1.0_f32,
                                                                if cell_resp.hovered() {
                                                                    pal.primary
                                                                } else {
                                                                    pal.border
                                                                },
                                                            ),
                                                        );
                                                        if cell_resp
                                                            .on_hover_cursor(CursorIcon::PointingHand)
                                                            .on_hover_text("Xem ảnh phóng to")
                                                            .clicked()
                                                        {
                                                            self.image_viewer =
                                                                Some(ImageViewerModal {
                                                                    tex_key: tkey.clone(),
                                                                    hd_tex_key: self
                                                                        .request_hd_texture(full_u),
                                                                    full_url: full_u.clone(),
                                                                    title: ptitle.clone(),
                                                                    sender: d_name.clone(),
                                                                    time: String::new(),
                                                                    zoom: 1.0,
                                                                    pan: Vec2::ZERO,
                                                                    gallery: Vec::new(),
                                                                    gallery_index: 0,
                                                                });
                                                        }
                                                    }
                                                });
                                                ui.add_space(gap);
                                            }

                                            ui.add_space(4.0);
                                            let view_all_btn = egui::Button::new(
                                                RichText::new(if show_all_media {
                                                    "Thu gọn"
                                                } else {
                                                    "Xem tất cả"
                                                })
                                                .size(12.0)
                                                .color(pal.text_primary)
                                                .strong(),
                                            )
                                            .fill(pal.bg_elevated)
                                            .stroke(Stroke::new(1.0_f32, pal.border))
                                            .rounding(Rounding::same(6.0))
                                            .min_size(Vec2::new(drawer_w - 32.0, 30.0));
                                            if ui
                                                .add(view_all_btn)
                                                .on_hover_cursor(CursorIcon::PointingHand)
                                                .clicked()
                                            {
                                                show_all_media = !show_all_media;
                                                ui.ctx().data_mut(|d| {
                                                    d.insert_temp(all_media_id, show_all_media)
                                                });
                                            }
                                        }
                                    }
                                });

                            let (sep_media, _) =
                                ui.allocate_exact_size(Vec2::new(drawer_w, 6.0), Sense::hover());
                            ui.painter().rect_filled(sep_media, Rounding::ZERO, pal.bg_app);
                        }

                        // ── SECTION 4: File (Colored file badges + "Xem tất cả" like native Zalo) ──
                        {
                            let sec_file_id = Id::new(("drw_sec_file", d_id.as_str()));
                            let mut sec_file_open: bool =
                                ui.ctx().data(|d| d.get_temp(sec_file_id)).unwrap_or(true);
                            let all_file_id = Id::new(("drw_all_file", d_id.as_str()));
                            let mut show_all_files: bool =
                                ui.ctx().data(|d| d.get_temp(all_file_id)).unwrap_or(false);

                            egui::Frame::none()
                                .inner_margin(Margin::symmetric(16.0, 12.0))
                                .show(ui, |ui| {
                                    let hdr_resp = ui
                                        .horizontal(|ui| {
                                            ui.label(
                                                RichText::new("File")
                                                    .size(13.0)
                                                    .color(pal.text_primary)
                                                    .strong(),
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        RichText::new(if sec_file_open {
                                                            lucide::CHEVRON_DOWN
                                                        } else {
                                                            lucide::CHEVRON_RIGHT
                                                        })
                                                        .size(13.0)
                                                        .color(pal.text_secondary),
                                                    );
                                                },
                                            );
                                        })
                                        .response
                                        .interact(Sense::click());
                                    if hdr_resp.clicked() {
                                        sec_file_open = !sec_file_open;
                                        ui.ctx().data_mut(|d| d.insert_temp(sec_file_id, sec_file_open));
                                    }

                                    if sec_file_open {
                                        ui.add_space(8.0);
                                        if shared_files.is_empty() {
                                            ui.label(
                                                RichText::new("Chưa có File được chia sẻ trong hội thoại này")
                                                    .size(11.5)
                                                    .color(pal.text_muted),
                                            );
                                        } else {
                                            let limit = if show_all_files { 30 } else { 3 };
                                            for (_fmid, fname, furl, badge, bcol, sub_lbl, ftime) in
                                                shared_files.iter().take(limit)
                                            {
                                                let row_resp = ui
                                                    .horizontal(|ui| {
                                                        let (icon_r, _) = ui.allocate_exact_size(
                                                            Vec2::new(36.0, 36.0),
                                                            Sense::hover(),
                                                        );
                                                        ui.painter().rect_filled(
                                                            icon_r,
                                                            Rounding::same(8.0),
                                                            *bcol,
                                                        );
                                                        if *badge == "PLAY" {
                                                            draw_icon_play(
                                                                ui.painter(),
                                                                icon_r.center(),
                                                                13.5,
                                                                Color32::WHITE,
                                                            );
                                                        } else {
                                                            ui.painter().text(
                                                                icon_r.center(),
                                                                egui::Align2::CENTER_CENTER,
                                                                *badge,
                                                                FontId::proportional(12.5),
                                                                Color32::WHITE,
                                                            );
                                                        }
                                                        ui.add_space(8.0);
                                                        let text_col_w =
                                                            (drawer_w - 32.0 - 46.0).max(100.0);
                                                        ui.allocate_ui_with_layout(
                                                            Vec2::new(text_col_w, 36.0),
                                                            Layout::top_down(Align::Min),
                                                            |ui| {
                                                                ui.spacing_mut().item_spacing.y = 2.0;
                                                                ui.add(
                                                                    egui::Label::new(
                                                                        RichText::new(truncate_chars(
                                                                            fname, 28,
                                                                        ))
                                                                        .size(12.2)
                                                                        .color(pal.text_primary)
                                                                        .strong(),
                                                                    )
                                                                    .truncate(),
                                                                );
                                                                ui.horizontal(|ui| {
                                                                    ui.label(
                                                                        RichText::new(sub_lbl)
                                                                            .size(10.8)
                                                                            .color(pal.text_muted),
                                                                    );
                                                                    let (clk_r, _) = ui.allocate_exact_size(
                                                                        Vec2::new(11.0, 11.0),
                                                                        Sense::hover(),
                                                                    );
                                                                    draw_icon_clock(
                                                                        ui.painter(),
                                                                        clk_r.center(),
                                                                        10.5,
                                                                        pal.text_muted,
                                                                    );
                                                                    ui.with_layout(
                                                                        Layout::right_to_left(
                                                                            Align::Center,
                                                                        ),
                                                                        |ui| {
                                                                            ui.label(
                                                                                RichText::new(ftime)
                                                                                    .size(10.8)
                                                                                    .color(
                                                                                        pal.text_muted,
                                                                                    ),
                                                                            );
                                                                        },
                                                                    );
                                                                });
                                                            },
                                                        );
                                                    })
                                                    .response
                                                    .interact(Sense::click())
                                                    .on_hover_cursor(CursorIcon::PointingHand)
                                                    .on_hover_text(format!("Tải tập tin: {fname}"));
                                                if row_resp.clicked() && !furl.is_empty() {
                                                    self.show_toast(format!(
                                                        "⏳ Đang tải tập tin \"{fname}\"…"
                                                    ));
                                                    if let Some(tx) = WORKER_TX.get() {
                                                        let _ = tx.send(WorkerCmd::DownloadFile {
                                                            url: furl.clone(),
                                                            file_name: fname.clone(),
                                                            download_dir: self
                                                                .settings
                                                                .download_dir
                                                                .clone(),
                                                            backup_scope: backup_media_scope(),
                                                        });
                                                    }
                                                }
                                                ui.add_space(6.0);
                                            }

                                            ui.add_space(2.0);
                                            let view_all_btn = egui::Button::new(
                                                RichText::new(if show_all_files {
                                                    "Thu gọn"
                                                } else {
                                                    "Xem tất cả"
                                                })
                                                .size(12.0)
                                                .color(pal.text_primary)
                                                .strong(),
                                            )
                                            .fill(pal.bg_elevated)
                                            .stroke(Stroke::new(1.0_f32, pal.border))
                                            .rounding(Rounding::same(6.0))
                                            .min_size(Vec2::new(drawer_w - 32.0, 30.0));
                                            if ui
                                                .add(view_all_btn)
                                                .on_hover_cursor(CursorIcon::PointingHand)
                                                .clicked()
                                            {
                                                show_all_files = !show_all_files;
                                                ui.ctx().data_mut(|d| {
                                                    d.insert_temp(all_file_id, show_all_files)
                                                });
                                            }
                                        }
                                    }
                                });

                            let (sep_f, _) =
                                ui.allocate_exact_size(Vec2::new(drawer_w, 6.0), Sense::hover());
                            ui.painter().rect_filled(sep_f, Rounding::ZERO, pal.bg_app);
                        }

                        // ── SECTION 5: Link (Title + blue domain + "Xem tất cả" like native Zalo) ──
                        {
                            let sec_link_id = Id::new(("drw_sec_link", d_id.as_str()));
                            let mut sec_link_open: bool =
                                ui.ctx().data(|d| d.get_temp(sec_link_id)).unwrap_or(true);
                            let all_link_id = Id::new(("drw_all_link", d_id.as_str()));
                            let mut show_all_links: bool =
                                ui.ctx().data(|d| d.get_temp(all_link_id)).unwrap_or(false);

                            egui::Frame::none()
                                .inner_margin(Margin::symmetric(16.0, 12.0))
                                .show(ui, |ui| {
                                    let hdr_resp = ui
                                        .horizontal(|ui| {
                                            ui.label(
                                                RichText::new("Link")
                                                    .size(13.0)
                                                    .color(pal.text_primary)
                                                    .strong(),
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        RichText::new(if sec_link_open {
                                                            lucide::CHEVRON_DOWN
                                                        } else {
                                                            lucide::CHEVRON_RIGHT
                                                        })
                                                        .size(13.0)
                                                        .color(pal.text_secondary),
                                                    );
                                                },
                                            );
                                        })
                                        .response
                                        .interact(Sense::click());
                                    if hdr_resp.clicked() {
                                        sec_link_open = !sec_link_open;
                                        ui.ctx().data_mut(|d| d.insert_temp(sec_link_id, sec_link_open));
                                    }

                                    if sec_link_open {
                                        ui.add_space(8.0);
                                        if shared_links.is_empty() {
                                            ui.label(
                                                RichText::new("Chưa có Link được chia sẻ trong hội thoại này")
                                                    .size(11.5)
                                                    .color(pal.text_muted),
                                            );
                                        } else {
                                            let limit = if show_all_links { 30 } else { 3 };
                                            for (ltitle, lurl, ldomain, ltime) in
                                                shared_links.iter().take(limit)
                                            {
                                                let row_resp = ui
                                                    .horizontal(|ui| {
                                                        let (icon_r, _) = ui.allocate_exact_size(
                                                            Vec2::new(36.0, 36.0),
                                                            Sense::hover(),
                                                        );
                                                        ui.painter().rect_filled(
                                                            icon_r,
                                                            Rounding::same(8.0),
                                                            pal.bg_elevated,
                                                        );
                                                        ui.painter().rect_stroke(
                                                            icon_r,
                                                            Rounding::same(8.0),
                                                            Stroke::new(1.0_f32, pal.border),
                                                        );
                                                        ui.painter().text(
                                                            icon_r.center(),
                                                            egui::Align2::CENTER_CENTER,
                                                            "🔗",
                                                            FontId::proportional(14.0),
                                                            pal.primary_hover,
                                                        );
                                                        ui.add_space(8.0);
                                                        let text_col_w =
                                                            (drawer_w - 32.0 - 46.0).max(100.0);
                                                        ui.allocate_ui_with_layout(
                                                            Vec2::new(text_col_w, 36.0),
                                                            Layout::top_down(Align::Min),
                                                            |ui| {
                                                                ui.spacing_mut().item_spacing.y = 2.0;
                                                                ui.add(
                                                                    egui::Label::new(
                                                                        RichText::new(truncate_chars(
                                                                            ltitle, 28,
                                                                        ))
                                                                        .size(12.2)
                                                                        .color(pal.text_primary)
                                                                        .strong(),
                                                                    )
                                                                    .truncate(),
                                                                );
                                                                ui.horizontal(|ui| {
                                                                    ui.label(
                                                                        RichText::new(truncate_chars(
                                                                            ldomain, 20,
                                                                        ))
                                                                        .size(11.0)
                                                                        .color(pal.primary_hover),
                                                                    );
                                                                    ui.with_layout(
                                                                        Layout::right_to_left(
                                                                            Align::Center,
                                                                        ),
                                                                        |ui| {
                                                                            ui.label(
                                                                                RichText::new(ltime)
                                                                                    .size(10.8)
                                                                                    .color(
                                                                                        pal.text_muted,
                                                                                    ),
                                                                            );
                                                                        },
                                                                    );
                                                                });
                                                            },
                                                        );
                                                    })
                                                    .response
                                                    .interact(Sense::click())
                                                    .on_hover_cursor(CursorIcon::PointingHand)
                                                    .on_hover_text(lurl);
                                                if row_resp.clicked() {
                                                    ui.ctx()
                                                        .open_url(egui::OpenUrl::new_tab(lurl));
                                                }
                                                ui.add_space(6.0);
                                            }

                                            ui.add_space(2.0);
                                            let view_all_btn = egui::Button::new(
                                                RichText::new(if show_all_links {
                                                    "Thu gọn"
                                                } else {
                                                    "Xem tất cả"
                                                })
                                                .size(12.0)
                                                .color(pal.text_primary)
                                                .strong(),
                                            )
                                            .fill(pal.bg_elevated)
                                            .stroke(Stroke::new(1.0_f32, pal.border))
                                            .rounding(Rounding::same(6.0))
                                            .min_size(Vec2::new(drawer_w - 32.0, 30.0));
                                            if ui
                                                .add(view_all_btn)
                                                .on_hover_cursor(CursorIcon::PointingHand)
                                                .clicked()
                                            {
                                                show_all_links = !show_all_links;
                                                ui.ctx().data_mut(|d| {
                                                    d.insert_temp(all_link_id, show_all_links)
                                                });
                                            }
                                        }
                                    }
                                });

                            let (sep_l, _) =
                                ui.allocate_exact_size(Vec2::new(drawer_w, 6.0), Sense::hover());
                            ui.painter().rect_filled(sep_l, Rounding::ZERO, pal.bg_app);
                        }

                        // ── SECTION 6: Thiết lập bảo mật (Tin nhắn tự xóa + Ẩn trò chuyện) ──
                        {
                            let sec_sec_id = Id::new(("drw_sec_security", d_id.as_str()));
                            let mut sec_sec_open: bool =
                                ui.ctx().data(|d| d.get_temp(sec_sec_id)).unwrap_or(true);
                            let is_hidden = self.settings.hidden_threads.contains(d_id);

                            egui::Frame::none()
                                .inner_margin(Margin::symmetric(16.0, 12.0))
                                .show(ui, |ui| {
                                    let hdr_resp = ui
                                        .horizontal(|ui| {
                                            ui.label(
                                                RichText::new("Thiết lập bảo mật")
                                                    .size(13.0)
                                                    .color(pal.text_primary)
                                                    .strong(),
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        RichText::new(if sec_sec_open {
                                                            lucide::CHEVRON_DOWN
                                                        } else {
                                                            lucide::CHEVRON_RIGHT
                                                        })
                                                        .size(13.0)
                                                        .color(pal.text_secondary),
                                                    );
                                                },
                                            );
                                        })
                                        .response
                                        .interact(Sense::click());
                                    if hdr_resp.clicked() {
                                        sec_sec_open = !sec_sec_open;
                                        ui.ctx().data_mut(|d| d.insert_temp(sec_sec_id, sec_sec_open));
                                    }

                                    if sec_sec_open {
                                        ui.add_space(8.0);
                                        // Row 1: Tin nhắn tự xóa
                                        let vanish_sub = match d_vanish {
                                            Some(v) if v.duration_sec > 0 => format!(
                                                "Đang bật ({} giây)",
                                                v.duration_sec
                                            ),
                                            _ if d_is_group => {
                                                "Chỉ dành cho trưởng nhóm".to_string()
                                            }
                                            _ => "Không tự xóa".to_string(),
                                        };
                                        let v_resp = ui
                                            .horizontal(|ui| {
                                                ui.label(
                                                    RichText::new("⏱")
                                                        .size(14.0)
                                                        .color(pal.text_muted),
                                                );
                                                ui.add_space(8.0);
                                                ui.vertical(|ui| {
                                                    ui.spacing_mut().item_spacing.y = 1.0;
                                                    ui.label(
                                                        RichText::new("Tin nhắn tự xóa ⓘ")
                                                            .size(12.2)
                                                            .color(pal.text_secondary),
                                                    );
                                                    ui.label(
                                                        RichText::new(vanish_sub)
                                                            .size(11.0)
                                                            .color(pal.text_muted),
                                                    );
                                                });
                                            })
                                            .response
                                            .interact(Sense::click())
                                            .on_hover_cursor(CursorIcon::PointingHand);
                                        if v_resp.clicked() {
                                            self.vanish_picker_open = !self.vanish_picker_open;
                                        }

                                        ui.add_space(10.0);
                                        // Row 2: Ẩn trò chuyện + Toggle Switch
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new("👁")
                                                    .size(13.5)
                                                    .color(pal.text_secondary),
                                            );
                                            ui.add_space(8.0);
                                            ui.label(
                                                RichText::new("Ẩn trò chuyện")
                                                    .size(12.3)
                                                    .color(pal.text_primary),
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    let (sw_r, sw_resp) = ui.allocate_exact_size(
                                                        Vec2::new(36.0, 20.0),
                                                        Sense::click(),
                                                    );
                                                    ui.painter().rect_filled(
                                                        sw_r,
                                                        Rounding::same(10.0),
                                                        if is_hidden {
                                                            pal.primary
                                                        } else {
                                                            pal.border
                                                        },
                                                    );
                                                    let knob_x = if is_hidden {
                                                        sw_r.right() - 10.0
                                                    } else {
                                                        sw_r.left() + 10.0
                                                    };
                                                    ui.painter().circle_filled(
                                                        Pos2::new(knob_x, sw_r.center().y),
                                                        7.5,
                                                        Color32::WHITE,
                                                    );
                                                    if sw_resp
                                                        .on_hover_cursor(CursorIcon::PointingHand)
                                                        .clicked()
                                                    {
                                                        let new_hide = !is_hidden;
                                                        if !new_hide
                                                            && self.is_thread_hidden_locked(
                                                                d_id, is_hidden,
                                                            )
                                                        {
                                                            self.open_hidden_pin_modal(
                                                                HiddenPinAction::UnhideThread {
                                                                    thread_id: d_id.clone(),
                                                                    is_group: d_is_group,
                                                                },
                                                            );
                                                        } else {
                                                            self.apply_hide_thread(
                                                                d_id.clone(),
                                                                d_is_group,
                                                                new_hide,
                                                            );
                                                        }
                                                    }
                                                },
                                            );
                                        });
                                    }
                                });

                            let (sep_s, _) =
                                ui.allocate_exact_size(Vec2::new(drawer_w, 6.0), Sense::hover());
                            ui.painter().rect_filled(sep_s, Rounding::ZERO, pal.bg_app);
                        }

                        if let Some((d_id2, _, _, _, _, _)) = &thread_meta {
                            let ws_id2 = d_id2.clone();
                            let sec_scr_id = Id::new(("drw_sec_script", ws_id2.as_str()));
                            let mut sec_scr_open: bool =
                                ui.ctx().data(|d| d.get_temp(sec_scr_id)).unwrap_or(false);
                            egui::Frame::none()
                                .inner_margin(Margin::symmetric(16.0, 12.0))
                                .show(ui, |ui| {
                                    let hdr_resp = ui
                                        .horizontal(|ui| {
                                            ui.label(
                                                RichText::new("Tự động hóa & Script")
                                                    .size(13.0)
                                                    .color(pal.text_primary)
                                                    .strong(),
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    ui.label(
                                                        RichText::new(if sec_scr_open {
                                                            lucide::CHEVRON_DOWN
                                                        } else {
                                                            lucide::CHEVRON_RIGHT
                                                        })
                                                        .size(13.0)
                                                        .color(pal.text_secondary),
                                                    );
                                                },
                                            );
                                        })
                                        .response
                                        .interact(Sense::click());
                                    if hdr_resp.clicked() {
                                        sec_scr_open = !sec_scr_open;
                                        ui.ctx().data_mut(|d| d.insert_temp(sec_scr_id, sec_scr_open));
                                    }
                                    if sec_scr_open {
                                        ui.add_space(8.0);
                                        self.render_script_tab(ui, pal, &ws_id2);
                                    }
                                });

                            let (sep_sc, _) =
                                ui.allocate_exact_size(Vec2::new(drawer_w, 6.0), Sense::hover());
                            ui.painter().rect_filled(sep_sc, Rounding::ZERO, pal.bg_app);
                        }

                        // ── SECTION 8: Báo xấu / Xoá lịch sử trò chuyện / Rời nhóm (Zalo style) ──
                        egui::Frame::none()
                            .inner_margin(Margin::symmetric(16.0, 12.0))
                            .show(ui, |ui| {
                                let danger_col = Color32::from_rgb(220, 38, 38);

                                let rep_resp = ui
                                    .horizontal(|ui| {
                                        let (warn_r, _) = ui.allocate_exact_size(
                                            Vec2::new(14.0, 14.0),
                                            Sense::hover(),
                                        );
                                        draw_icon_warning(
                                            ui.painter(),
                                            warn_r.center(),
                                            13.5,
                                            pal.text_secondary,
                                        );
                                        ui.add_space(8.0);
                                        ui.label(
                                            RichText::new("Báo xấu")
                                                .size(12.5)
                                                .color(pal.text_primary),
                                        );
                                    })
                                    .response
                                    .interact(Sense::click())
                                    .on_hover_cursor(CursorIcon::PointingHand);
                                if rep_resp.clicked() {
                                    self.show_toast(format!(
                                        "🚩 Đã gửi báo xấu hội thoại \"{d_name}\" tới hệ thống Zalo"
                                    ));
                                }

                                ui.add_space(10.0);
                                let del_resp = ui
                                    .horizontal(|ui| {
                                        ui.label(
                                            RichText::new(lucide::TRASH_2)
                                                .size(13.5)
                                                .color(danger_col),
                                        );
                                        ui.add_space(8.0);
                                        ui.label(
                                            RichText::new("Xoá lịch sử trò chuyện")
                                                .size(12.5)
                                                .color(danger_col),
                                        );
                                    })
                                    .response
                                    .interact(Sense::click())
                                    .on_hover_cursor(CursorIcon::PointingHand);
                                if del_resp.clicked() {
                                    let uin = self.user_uin.clone();
                                    let del_tid = d_id.clone();
                                    std::thread::spawn(move || {
                                        let db = crate::store::db_path_for_account(&uin);
                                        if let Ok(mut store) = crate::store::MessageStore::open(&db) {
                                            let _ = store.delete_thread(&del_tid);
                                        }
                                    });
                                    if let Some(th) =
                                        self.threads.iter_mut().find(|t| &t.id == d_id)
                                    {
                                        th.messages.clear();
                                        th.preview = "Đã xoá lịch sử trò chuyện".to_string();
                                    }
                                    self.persist_threads_async();
                                    self.show_toast("🗑️ Đã xoá lịch sử trò chuyện");
                                }

                                if d_is_group {
                                    ui.add_space(10.0);
                                    let leave_resp = ui
                                        .horizontal(|ui| {
                                            ui.label(
                                                RichText::new(lucide::LOG_OUT)
                                                    .size(13.5)
                                                    .color(danger_col),
                                            );
                                            ui.add_space(8.0);
                                            ui.label(
                                                RichText::new("Rời nhóm")
                                                    .size(12.5)
                                                    .color(danger_col),
                                            );
                                        })
                                        .response
                                        .interact(Sense::click())
                                        .on_hover_cursor(CursorIcon::PointingHand);
                                    if leave_resp.clicked() {
                                        self.pending_leave_group = Some((
                                            self.selected_thread_index,
                                            d_id.to_string(),
                                            d_name.to_string(),
                                        ));
                                    }
                                }
                            });

                        ui.add(egui::Separator::default().spacing(1.0));

                        egui::Frame::none()
                            .fill(pal.bg_app)
                            .inner_margin(Margin::symmetric(16.0, 12.0))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("Tổng số tin nhắn:")
                                            .size(11.5)
                                            .color(pal.text_muted),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.label(
                                            RichText::new(format!("{d_msg_count} tin nhắn"))
                                                .size(11.5)
                                                .color(pal.text_secondary)
                                                .strong(),
                                        );
                                    });
                                });
                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("Mã định danh (ID):")
                                            .size(11.5)
                                            .color(pal.text_muted),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let char_cnt = d_id.chars().count();
                                        let short_id = if char_cnt > 10 {
                                            let prefix: String = d_id.chars().take(4).collect();
                                            let suffix: String =
                                                d_id.chars().skip(char_cnt - 4).collect();
                                            format!("{prefix}...{suffix}")
                                        } else {
                                            d_id.clone()
                                        };
                                        let (id_rect, id_resp) = ui.allocate_exact_size(
                                            Vec2::new(98.0, 22.0),
                                            Sense::click(),
                                        );
                                        ui.painter().rect_filled(
                                            id_rect,
                                            Rounding::same(5.0),
                                            if id_resp.hovered() {
                                                pal.bg_hover
                                            } else {
                                                pal.bg_elevated
                                            },
                                        );
                                        ui.painter().text(
                                            Pos2::new(id_rect.left() + 7.0, id_rect.center().y),
                                            egui::Align2::LEFT_CENTER,
                                            short_id,
                                            FontId::monospace(10.5),
                                            pal.text_secondary,
                                        );
                                        draw_icon_copy(
                                            ui.painter(),
                                            Pos2::new(id_rect.right() - 10.0, id_rect.center().y),
                                            11.5,
                                            pal.text_secondary,
                                        );
                                        if id_resp
                                            .on_hover_cursor(CursorIcon::PointingHand)
                                            .on_hover_text(format!("Sao chép ID: {d_id}"))
                                            .clicked()
                                        {
                                            ui.ctx().copy_text(d_id.clone());
                                            self.show_toast(
                                                "Đã sao chép ID hội thoại vào bộ nhớ tạm",
                                            );
                                        }
                                    });
                                });
                            });
                        ui.add_space(18.0);
                            });
                };
                if is_compact_w {
                    let screen = ctx.screen_rect();
                    let top_offset = ctx.available_rect().top();
                    let avail_h = (screen.bottom() - top_offset).max(160.0);
                    let x_pos = egui::lerp(
                        (screen.right() + 12.0)..=(screen.right() - drawer_w),
                        drawer_slide_t,
                    );
                    let backdrop_alpha = (110.0 * drawer_slide_t).round() as u8;
                    if backdrop_alpha > 0 {
                        egui::Area::new(egui::Id::new("info_drawer_backdrop"))
                            .order(egui::Order::Middle)
                            .fixed_pos(Pos2::new(screen.left(), top_offset))
                            .show(ctx, |ui| {
                                let dim_rect = egui::Rect::from_min_size(
                                    Pos2::new(screen.left(), top_offset),
                                    Vec2::new((screen.width() - drawer_w * drawer_slide_t).max(0.0), avail_h),
                                );
                                ui.painter().rect_filled(
                                    dim_rect,
                                    0.0,
                                    Color32::from_black_alpha(backdrop_alpha),
                                );
                                if ui.allocate_rect(dim_rect, Sense::click()).clicked() {
                                    close_drawer_requested = true;
                                }
                            });
                    }
                    egui::Area::new(egui::Id::new("conversation_info_drawer_overlay"))
                        .order(egui::Order::Foreground)
                        .fixed_pos(Pos2::new(x_pos, top_offset))
                        .show(ctx, |ui| {
                            egui::Frame::none()
                                .fill(pal.bg_sidebar)
                                .stroke(Stroke::new(1.0_f32, pal.border))
                                .shadow(egui::epaint::Shadow {
                                    offset: Vec2::new(-4.0, 2.0),
                                    blur: 14.0,
                                    spread: 0.0,
                                    color: Color32::from_black_alpha(64),
                                })
                                .show(ui, |ui| {
                                    ui.set_width(drawer_w);
                                    ui.set_min_height(avail_h);
                                    ui.set_max_height(avail_h);
                                    render_drawer_inner(ui, &mut close_drawer_requested);
                                });
                        });
                } else {
                    egui::SidePanel::right("conversation_info_drawer")
                        .resizable(false)
                        .exact_width(drawer_w)
                        .frame(
                            egui::Frame::none()
                                .fill(pal.bg_sidebar)
                                .stroke(Stroke::new(1.0_f32, pal.border)),
                        )
                        .show(ctx, |ui| {
                            render_drawer_inner(ui, &mut close_drawer_requested);
                        });
                }
                if close_drawer_requested {
                    self.info_drawer_open = false;
                    if !is_compact_w {
                        self.settings.info_drawer_open = false;
                        self.settings.save();
                    }
                }
            }
        }

        if let Some(m) = open_chat_member {
            if let Some(idx) = self.threads.iter().position(|t| t.id == m.id) {
                self.selected_thread_index = idx;
            } else {
                self.threads.insert(
                    0,
                    Thread {
                        presentation: Default::default(),
                        unread: Default::default(),
                        id: m.id.clone(),
                        name: m.name.clone(),
                        preview: "Bắt đầu cuộc trò chuyện".to_string(),
                        time: crate::ui::clock(),
                        avatar: m.avatar.clone(),
                        is_group: false,
                        messages: Vec::new(),
                        vanish: None,
                    },
                );
                self.selected_thread_index = 0;
                self.persist_threads_async();
            }
            self.show_toast(format!("Đã mở cuộc trò chuyện với {}", m.name));
        }

        if let Some(uid) = view_profile_member {
            self.feed_modal_open = true;
            self.feed_modal_tab = FeedModalTab::Profile;
            self.feed_target_uid = uid.clone();
            self.feed_loading_profile = true;
            self.feed_profile_error = None;
            self.trigger_feed_timeline_load();
            if let Some(tx) = WORKER_TX.get() {
                let _ = tx.send(WorkerCmd::FetchSocialProfile { target_uid: uid });
            }
        }

        // 4. CENTRAL CHAT AREA (Clean Header, Messages Stream, Icon Toolbar)
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(pal.bg_chat_canvas))
            .show(ctx, |ui| {
                let central_rect = ui.max_rect();
                ui.set_clip_rect(central_rect);
                ui.set_max_width(central_rect.width());
                let header_narrow = central_rect.width() < 460.0;
                let header_compact = central_rect.width() < 560.0;
                if let Some((thread_id, thread_name, thread_avatar, is_group, _msg_count, thread_vanish)) =
                    thread_meta
                {
                    if selected_is_hidden_locked {
                        ui.vertical_centered(|ui| {
                            ui.add_space(110.0);
                            egui::Frame::none()
                                .fill(pal.bg_elevated)
                                .stroke(Stroke::new(1.0_f32, pal.border))
                                .rounding(Rounding::same(12.0))
                                .inner_margin(Margin::symmetric(24.0, 20.0))
                                .show(ui, |ui| {
                                    ui.set_max_width(320.0);
                                    ui.vertical_centered(|ui| {
                                        let (ic_r, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
                                        ui.painter().circle_filled(ic_r.center(), 20.0, pal.soft_tint(pal.primary));
                                        draw_lucide_icon(ui.painter(), ic_r.center(), lucide::LOCK, 18.0, pal.primary_hover);
                                        ui.add_space(10.0);
                                        ui.label(
                                            RichText::new("Cuộc trò chuyện này đã được ẩn")
                                                .size(14.5)
                                                .color(pal.text_primary)
                                                .strong(),
                                        );
                                        ui.add_space(4.0);
                                        ui.label(
                                            RichText::new("Nhập mã PIN 4 số để mở khoá và xem nội dung.")
                                                .size(12.2)
                                                .color(pal.text_secondary),
                                        );
                                        ui.add_space(14.0);
                                        let btn = egui::Button::new(
                                            RichText::new("Mở khoá bằng mã PIN")
                                                .size(12.8)
                                                .color(pal.primary_fg)
                                                .strong(),
                                        )
                                        .fill(pal.primary)
                                        .stroke(Stroke::NONE)
                                        .rounding(Rounding::same(7.0))
                                        .min_size(Vec2::new(170.0, 32.0));
                                        if ui.add(btn).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                                            self.open_hidden_pin_modal(HiddenPinAction::UnlockThread {
                                                idx: self.selected_thread_index,
                                                thread_id: thread_id.clone(),
                                                is_group,
                                            });
                                        }
                                    });
                                });
                        });
                    } else {
                    let is_cloud_thread = thread_name.contains("Cloud của tôi");
                    let is_system_thread = !is_group
                        && !is_cloud_thread
                        && (selected_is_oa
                            || crate::chat::is_system_or_oa_thread(&thread_id, &thread_name));
                    let is_self_thread = !is_group
                        && !is_cloud_thread
                        && !self.user_uin.is_empty()
                        && thread_id == self.user_uin;
                    if !is_group
                        && !is_cloud_thread
                        && !is_system_thread
                        && !is_self_thread
                        && !self.friend_status_map.contains_key(&thread_id)
                        && self.checking_friend_status.insert(thread_id.clone())
                    {
                        if let Some(tx) = WORKER_TX.get() {
                            let _ = tx.send(WorkerCmd::CheckFriendStatus {
                                user_id: thread_id.clone(),
                            });
                        }
                    }
                    if is_group
                        && !self.group_members_map.contains_key(&thread_id)
                        && self.fetching_group_members.insert(thread_id.clone())
                    {
                        if let Some(tx) = WORKER_TX.get() {
                            let _ = tx.send(WorkerCmd::FetchGroupMembers {
                                group_id: thread_id.clone(),
                            });
                        }
                    }
                    let cur_friendship = if is_group || is_cloud_thread || is_system_thread || is_self_thread {
                        crate::chat::FriendshipStatus::Friend
                    } else {
                        self.friend_status_map
                            .get(&thread_id)
                            .copied()
                            .unwrap_or(crate::chat::FriendshipStatus::Unknown)
                    };
                    // 1. Clean Conversation Header Bar (No raw 19-digit ID, no bulky sync button)
                    egui::Frame::none()
                        .fill(pal.bg_sidebar)
                        .inner_margin(Margin::symmetric(if header_narrow { 10.0 } else { 18.0 }, 11.0))
                        .stroke(Stroke::new(1.0_f32, pal.border))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                // Header Avatar (40x40) with Cutout Online Dot
                                let (av_rect, _) =
                                    ui.allocate_exact_size(Vec2::new(40.0, 40.0), Sense::hover());
                                paint_user_avatar(
                                    ui.painter(),
                                    av_rect.center(),
                                    20.0,
                                    &thread_name,
                                    is_group,
                                    thread_avatar.as_deref(),
                                    &self.sticker_textures,
                                    &mut self.loading_stickers,
                                );
                                let cur_onl = self.user_online_map.get(&thread_id);
                                if !is_group
                                    && cur_onl.map(|(onl, _)| *onl).unwrap_or(false)
                                {
                                    let dot_pos =
                                        Pos2::new(av_rect.right() - 4.0, av_rect.bottom() - 4.0);
                                    ui.painter().circle_filled(dot_pos, 6.2, pal.bg_sidebar);
                                    ui.painter().circle_filled(dot_pos, 4.2, pal.accent_online);
                                }
                                ui.add_space(6.0);
                                // Reserve room for the right-hand action cluster so the name/tag
                                // block can never be overlapped by the call buttons.
                                let show_calls = !is_cloud_thread && !is_system_thread && !is_self_thread;
                                let actions_w = compute_chat_header_actions_width_exact(is_group, header_narrow, show_calls);
                                let left_info_w =
                                    (ui.available_width() - actions_w).max(24.0);
                                ui.allocate_ui_with_layout(
                                    Vec2::new(left_info_w, 40.0),
                                    Layout::top_down(Align::Min),
                                    |ui| {
                                        ui.set_max_width(left_info_w);
                                        ui.set_clip_rect(ui.max_rect().intersect(ui.clip_rect()));
                                        ui.spacing_mut().item_spacing.y = 2.0;
                                        ui.horizontal(|ui| {
                                            let name_max = if header_narrow { 24 } else if header_compact { 16 } else { 24 };
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(truncate_chars(
                                                        &thread_name,
                                                        name_max,
                                                    ))
                                                    .size(15.0)
                                                    .color(pal.text_primary)
                                                    .strong(),
                                                )
                                                .truncate(),
                                            );
                                            if !header_compact && left_info_w > 170.0 {
                                                let (tag_lbl, tag_fg, tag_bg, tag_stroke) =
                                                    if is_cloud_thread {
                                                        (
                                                            "Đám mây".to_string(),
                                                            pal.primary_hover,
                                                            pal.soft_tint(pal.primary),
                                                            pal.soft_stroke(pal.primary),
                                                        )
                                                    } else if is_system_thread {
                                                        (
                                                            "Hệ thống".to_string(),
                                                            pal.primary_hover,
                                                            pal.soft_tint(pal.primary),
                                                            pal.soft_stroke(pal.primary),
                                                        )
                                                    } else if is_self_thread {
                                                        (
                                                            "Của bạn".to_string(),
                                                            pal.primary_hover,
                                                            pal.soft_tint(pal.primary),
                                                            pal.soft_stroke(pal.primary),
                                                        )
                                                    } else if is_group {
                                                        (
                                                            "Nhóm".to_string(),
                                                            pal.text_secondary,
                                                            pal.bg_elevated,
                                                            pal.border,
                                                        )
                                                    } else {
                                                        match cur_friendship {
                                                            crate::chat::FriendshipStatus::Friend => (
                                                                format!("{} Bạn bè", lucide::CHECK),
                                                                pal.accent_online,
                                                                pal.soft_tint(pal.accent_online),
                                                                pal.soft_stroke(pal.accent_online),
                                                            ),
                                                            crate::chat::FriendshipStatus::IncomingPending => (
                                                                "Chờ đồng ý kết bạn".to_string(),
                                                                pal.primary_hover,
                                                                pal.soft_tint(pal.primary),
                                                                pal.soft_stroke(pal.primary),
                                                            ),
                                                            crate::chat::FriendshipStatus::OutgoingPending => (
                                                                "Đã gửi lời mời".to_string(),
                                                                pal.warning,
                                                                pal.soft_tint(pal.warning),
                                                                pal.soft_stroke(pal.warning),
                                                            ),
                                                            crate::chat::FriendshipStatus::Stranger => {
                                                                let st_c = pal.stranger_fg();
                                                                (
                                                                    "Người lạ".to_string(),
                                                                    st_c,
                                                                    pal.soft_tint(Color32::from_rgb(249, 115, 22)),
                                                                    pal.soft_stroke(Color32::from_rgb(249, 115, 22)),
                                                                )
                                                            }
                                                            crate::chat::FriendshipStatus::Unknown => (
                                                                "Đang kiểm tra…".to_string(),
                                                                pal.text_muted,
                                                                pal.bg_elevated,
                                                                pal.border,
                                                            ),
                                                        }
                                                    };
                                                egui::Frame::none()
                                                    .fill(tag_bg)
                                                    .stroke(Stroke::new(1.0_f32, tag_stroke))
                                                    .rounding(Rounding::same(4.0))
                                                    .inner_margin(Margin::symmetric(6.0, 1.5))
                                                    .show(ui, |ui| {
                                                        ui.label(
                                                            RichText::new(tag_lbl)
                                                                .size(10.2)
                                                                .color(tag_fg)
                                                                .strong(),
                                                        );
                                                    });
                                            }
                                        });
                                        let is_typing_now = self.settings.show_typing_indicator
                                            && self.typing_map.get(&thread_id)
                                                .map(|(_, until)| *until > std::time::Instant::now())
                                                .unwrap_or(false);
                                        let (sub_status_lbl, sub_status_col): (String, Color32) =
                                            if is_typing_now {
                                                let who = self.typing_map.get(&thread_id).map(|(w, _)| w.as_str()).unwrap_or("Đang");
                                                (format!("✍ {who} đang soạn thảo…"), pal.primary)
                                            } else if is_group {
                                                let m_cnt = self.group_members_map.get(&thread_id)
                                                    .map(|m| m.len())
                                                    .or(self.threads.get(self.selected_thread_index).and_then(|t| t.presentation.member_count).map(|c| c as usize))
                                                    .unwrap_or(0);
                                                let txt = if m_cnt > 0 {
                                                    format!("👥 {m_cnt} thành viên")
                                                } else if self.fetching_group_members.contains(&thread_id) {
                                                    "👥 Đang tải thành viên…".into()
                                                } else {
                                                    "Nhóm trò chuyện".into()
                                                };
                                                (txt, pal.primary_hover)
                                            } else if is_cloud_thread {
                                                ("Lưu trữ đám mây cá nhân".into(), pal.text_secondary)
                                            } else if is_system_thread {
                                                ("Tài khoản hệ thống · Official Account".into(), pal.text_secondary)
                                            } else if is_self_thread {
                                                ("Tin nhắn cá nhân".into(), pal.text_secondary)
                                            } else {
                                                match cur_friendship {
                                                    crate::chat::FriendshipStatus::Friend => {
                                                        match cur_onl {
                                                            Some((true, lbl)) if !lbl.is_empty() => (
                                                                format!("Đã kết bạn · {lbl}"),
                                                                pal.accent_online,
                                                            ),
                                                            Some((false, lbl)) if !lbl.is_empty() => (
                                                                format!("Đã kết bạn · {lbl}"),
                                                                pal.text_secondary,
                                                            ),
                                                            _ => (
                                                                "Đã kết bạn".into(),
                                                                pal.text_secondary,
                                                            ),
                                                        }
                                                    }
                                                    crate::chat::FriendshipStatus::IncomingPending => (
                                                        "Đã gửi lời mời kết bạn cho bạn".into(),
                                                        pal.primary_hover,
                                                    ),
                                                    crate::chat::FriendshipStatus::OutgoingPending => (
                                                        "Đã gửi lời mời kết bạn · Chờ đồng ý".into(),
                                                        pal.warning,
                                                    ),
                                                    crate::chat::FriendshipStatus::Stranger => (
                                                        "Người lạ · Chưa kết bạn trên Zalo".into(),
                                                        Color32::from_rgb(249, 115, 22),
                                                    ),
                                                    crate::chat::FriendshipStatus::Unknown => {
                                                        match cur_onl {
                                                            Some((true, lbl)) if !lbl.is_empty() => (
                                                                lbl.clone(),
                                                                pal.accent_online,
                                                            ),
                                                            Some((false, lbl)) if !lbl.is_empty() => (
                                                                lbl.clone(),
                                                                pal.text_secondary,
                                                            ),
                                                            _ => (
                                                                "Trò chuyện cá nhân".into(),
                                                                pal.text_secondary,
                                                            ),
                                                        }
                                                    }
                                                }
                                            };
                                        let sub_resp = ui.add(
                                            egui::Label::new(
                                                RichText::new(sub_status_lbl)
                                                    .size(11.6)
                                                    .color(sub_status_col),
                                            )
                                            .truncate()
                                            .sense(if is_group { egui::Sense::click() } else { egui::Sense::hover() }),
                                        );
                                        if is_group {
                                            let sub_resp = sub_resp
                                                .on_hover_cursor(CursorIcon::PointingHand)
                                                .on_hover_text("Xem thông tin và thành viên nhóm");
                                            if sub_resp.clicked() {
                                                self.info_drawer_open = true;
                                                self.settings.info_drawer_open = true;
                                                self.settings.save();
                                            }
                                        }
                                    },
                                );

                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.spacing_mut().item_spacing.x = if header_narrow { 2.0 } else { 4.0 };
                                    let btn_sz = if header_narrow { 30.0 } else { 34.0 };
                                    // Info Drawer Toggle Button (always accessible; opens overlay on < 880px)
                                    let (drw_rect, drw_resp) = ui.allocate_exact_size(
                                        Vec2::new(btn_sz, btn_sz),
                                        Sense::click(),
                                    );
                                    ui.painter().rect_filled(
                                        drw_rect,
                                        Rounding::same(8.0),
                                        if self.info_drawer_open {
                                            pal.primary.linear_multiply(0.18)
                                        } else if drw_resp.hovered() {
                                            pal.bg_hover
                                        } else {
                                            Color32::TRANSPARENT
                                        },
                                    );
                                    draw_icon_drawer(
                                        ui.painter(),
                                        drw_rect.center(),
                                        17.0,
                                        if self.info_drawer_open {
                                            pal.primary_hover
                                        } else if drw_resp.hovered() {
                                            pal.text_primary
                                        } else {
                                            pal.text_secondary
                                        },
                                    );
                                    if drw_resp
                                        .on_hover_cursor(CursorIcon::PointingHand)
                                        .on_hover_text("Thông tin hội thoại")
                                        .clicked()
                                    {
                                        self.info_drawer_open = !self.info_drawer_open;
                                        if !is_compact_w {
                                            self.settings.info_drawer_open = self.info_drawer_open;
                                            self.settings.save();
                                        }
                                    }

                                    if !header_narrow {
                                        let (div_r, _) = ui.allocate_exact_size(
                                            Vec2::new(8.0, 20.0),
                                            Sense::hover(),
                                        );
                                        ui.painter().line_segment(
                                            [div_r.center_top(), div_r.center_bottom()],
                                            Stroke::new(1.0_f32, pal.border),
                                        );
                                    }

                                    if !is_cloud_thread && !is_system_thread && !is_self_thread {
                                    let vid_btn_w = if is_group && !header_narrow { 96.0 } else { btn_sz };
                                    let (vid_rect, vid_resp) = ui.allocate_exact_size(
                                        Vec2::new(vid_btn_w, if header_narrow { btn_sz } else { 32.0 }),
                                        Sense::click(),
                                    );
                                    if is_group && !header_narrow {
                                        let bg = if vid_resp.hovered() {
                                            pal.primary.gamma_multiply(0.22)
                                        } else {
                                            pal.soft_tint(pal.primary)
                                        };
                                        ui.painter().rect_filled(
                                            vid_rect,
                                            Rounding::same(8.0),
                                            bg,
                                        );
                                        ui.painter().rect_stroke(
                                            vid_rect,
                                            Rounding::same(8.0),
                                            Stroke::new(1.0_f32, pal.soft_stroke(pal.primary)),
                                        );
                                        draw_icon_video(
                                            ui.painter(),
                                            Pos2::new(vid_rect.left() + 18.0, vid_rect.center().y),
                                            15.5,
                                            pal.primary_hover,
                                        );
                                        ui.painter().text(
                                            Pos2::new(vid_rect.left() + 31.0, vid_rect.center().y),
                                            egui::Align2::LEFT_CENTER,
                                            "Họp Zavi",
                                            FontId::proportional(12.2),
                                            pal.primary_hover,
                                        );
                                    } else {
                                        if vid_resp.hovered() || is_group {
                                            ui.painter().rect_filled(
                                                vid_rect,
                                                Rounding::same(8.0),
                                                if is_group {
                                                    if vid_resp.hovered() {
                                                        pal.primary.gamma_multiply(0.22)
                                                    } else {
                                                        pal.soft_tint(pal.primary)
                                                    }
                                                } else {
                                                    pal.bg_hover
                                                },
                                            );
                                        }
                                        draw_icon_video(
                                            ui.painter(),
                                            vid_rect.center(),
                                            17.5,
                                            if is_group {
                                                pal.primary_hover
                                            } else if vid_resp.hovered() {
                                                pal.text_primary
                                            } else {
                                                pal.text_secondary
                                            },
                                        );
                                    }
                                    if vid_resp
                                        .on_hover_cursor(CursorIcon::PointingHand)
                                        .on_hover_text(if is_group {
                                            "Họp nhóm Zavi (Video)"
                                        } else {
                                            "Gọi Video"
                                        })
                                        .clicked()
                                    {
                                        self.start_outgoing_call(
                                            thread_id.clone(),
                                            thread_name.clone(),
                                            true,
                                            is_group,
                                            if is_group {
                                                "Đang gọi nhóm Zavi…".into()
                                            } else {
                                                "Đang kết nối cuộc gọi video…".into()
                                            },
                                        );
                                    }

                                    let (aud_rect, aud_resp) = ui.allocate_exact_size(
                                        Vec2::new(btn_sz, btn_sz),
                                        Sense::click(),
                                    );
                                    if aud_resp.hovered() {
                                        ui.painter().rect_filled(
                                            aud_rect,
                                            Rounding::same(8.0),
                                            pal.bg_hover,
                                        );
                                    }
                                    draw_icon_phone(
                                        ui.painter(),
                                        aud_rect.center(),
                                        17.5,
                                        if aud_resp.hovered() {
                                            pal.text_primary
                                        } else {
                                            pal.text_secondary
                                        },
                                    );
                                    if aud_resp
                                        .on_hover_cursor(CursorIcon::PointingHand)
                                        .on_hover_text(if is_group {
                                            "Gọi thoại nhóm (Zavi)"
                                        } else {
                                            "Gọi thoại"
                                        })
                                        .clicked()
                                    {
                                        self.start_outgoing_call(
                                            thread_id.clone(),
                                            thread_name.clone(),
                                            false,
                                            is_group,
                                            if is_group {
                                                "Đang gọi nhóm Zavi…".into()
                                            } else {
                                                "Đang kết nối cuộc gọi thoại…".into()
                                            },
                                        );
                                    }
                                    }
                                    if !header_narrow {
                                    // Vanish toggle (tin nhắn tự xoá local-only) — vector clock icon
                                    let vanish_on =
                                        thread_vanish.as_ref().is_some_and(|v| v.enabled());
                                    let (vanish_rect, vanish_resp) = ui.allocate_exact_size(
                                        Vec2::new(btn_sz, btn_sz),
                                        Sense::click(),
                                    );
                                    if vanish_on || self.vanish_picker_open || vanish_resp.hovered() {
                                        ui.painter().rect_filled(
                                            vanish_rect,
                                            Rounding::same(8.0),
                                            if vanish_on || self.vanish_picker_open {
                                                pal.primary.linear_multiply(0.18)
                                            } else {
                                                pal.bg_hover
                                            },
                                        );
                                    }
                                    let vanish_col = if vanish_on {
                                        pal.primary_hover
                                    } else if vanish_resp.hovered() {
                                        pal.text_primary
                                    } else {
                                        pal.text_secondary
                                    };
                                    let vc = vanish_rect.center();
                                    ui.painter().circle_stroke(vc, 7.5, Stroke::new(1.6_f32, vanish_col));
                                    ui.painter().line_segment([vc, vc + Vec2::new(0.0, -4.0)], Stroke::new(1.6_f32, vanish_col));
                                    ui.painter().line_segment([vc, vc + Vec2::new(3.2, 2.0)], Stroke::new(1.6_f32, vanish_col));
                                    if vanish_on {
                                        ui.painter().circle_filled(
                                            Pos2::new(vanish_rect.right() - 7.0, vanish_rect.top() + 7.0),
                                            2.8,
                                            pal.primary,
                                        );
                                    }
                                    let vanish_pos =
                                        vanish_rect.left_bottom() + Vec2::new(-160.0, 6.0);
                                    if vanish_resp
                                        .on_hover_cursor(CursorIcon::PointingHand)
                                        .on_hover_text(if vanish_on {
                                            "Tin nhắn tự xoá đang BẬT — bấm để tắt/đổi thời gian"
                                        } else {
                                            "Bật tin nhắn tự xoá (chỉ ẩn phía bạn)"
                                        })
                                        .clicked()
                                    {
                                        self.vanish_picker_open = !self.vanish_picker_open;
                                    }
                                    if self.vanish_picker_open {
                                        egui::Area::new(Id::new(("vanish_picker", &thread_id)))
                                            .order(egui::Order::Foreground)
                                            .fixed_pos(vanish_pos)
                                            .show(ctx, |ui| {
                                                egui::Frame::none()
                                                    .fill(pal.bg_elevated)
                                                    .stroke(Stroke::new(1.0_f32, pal.border))
                                                    .rounding(Rounding::same(8.0))
                                                    .inner_margin(Margin::symmetric(8.0, 6.0))
                                                    .show(ui, |ui| {
                                                        ui.set_min_width(190.0);
                                                        ui.label(
                                                            RichText::new("Tin nhắn tự xoá")
                                                                .size(12.5)
                                                                .color(pal.text_primary)
                                                                .strong(),
                                                        );
                                                        ui.label(
                                                            RichText::new("Chỉ ẩn phía bạn")
                                                                .size(11.0)
                                                                .color(pal.text_muted),
                                                        );
                                                        ui.add_space(4.0);
                                                        for (dur, label) in
                                                            crate::chat::VANISH_DURATIONS
                                                        {
                                                            let selected = vanish_on
                                                                && thread_vanish.as_ref().is_some_and(
                                                                    |v| v.duration_sec == dur,
                                                                );
                                                            let btn_txt = if selected {
                                                                format!("⏳ {label}  ✓")
                                                            } else {
                                                                format!("      {label}")
                                                            };
                                                            if ui
                                                                .add(
                                                                    egui::Button::new(
                                                                        RichText::new(btn_txt)
                                                                            .size(13.0)
                                                                            .color(pal.text_primary),
                                                                    )
                                                                    .frame(false)
                                                                    .min_size(Vec2::new(180.0, 28.0)),
                                                                )
                                                                .clicked()
                                                            {
                                                                self.vanish_user_disabled
                                                                    .remove(&thread_id);
                                                                if let Some(tx) = WORKER_TX.get() {
                                                                    let _ = tx.send(
                                                                        WorkerCmd::SetThreadVanish {
                                                                            thread_id:
                                                                                thread_id.clone(),
                                                                            duration_sec: dur,
                                                                        },
                                                                    );
                                                                }
                                                                self.vanish_picker_open = false;
                                                            }
                                                        }
                                                        if vanish_on
                                                            && ui
                                                                .add(
                                                                    egui::Button::new(
                                                                        RichText::new("Tắt tự xoá")
                                                                            .size(13.0)
                                                                            .color(Color32::from_rgb(
                                                                                239, 68, 68,
                                                                            )),
                                                                    )
                                                                    .frame(false)
                                                                    .min_size(Vec2::new(180.0, 28.0)),
                                                                )
                                                                .clicked()
                                                        {
                                                            self.vanish_user_disabled
                                                                .insert(thread_id.clone());
                                                            if let Some(tx) = WORKER_TX.get() {
                                                                let _ = tx.send(
                                                                    WorkerCmd::SetThreadVanish {
                                                                        thread_id: thread_id.clone(),
                                                                        duration_sec: 0,
                                                                    },
                                                                );
                                                            }
                                                            self.vanish_picker_open = false;
                                                        }
                                                    });
                                            });
                                    }
                                    }
                                    let (srch_rect, srch_resp) = ui.allocate_exact_size(
                                        Vec2::new(btn_sz, btn_sz),
                                        Sense::click(),
                                    );
                                    ui.painter().rect_filled(
                                        srch_rect,
                                        Rounding::same(8.0),
                                        if self.in_chat_search_open {
                                            pal.primary.linear_multiply(0.18)
                                        } else if srch_resp.hovered() {
                                            pal.bg_hover
                                        } else {
                                            Color32::TRANSPARENT
                                        },
                                    );
                                    draw_icon_search(
                                        ui.painter(),
                                        srch_rect.center(),
                                        16.5,
                                        if self.in_chat_search_open {
                                            pal.primary_hover
                                        } else if srch_resp.hovered() {
                                            pal.text_primary
                                        } else {
                                            pal.text_secondary
                                        },
                                    );
                                    if srch_resp
                                        .on_hover_cursor(CursorIcon::PointingHand)
                                        .on_hover_text("Tìm kiếm tin nhắn trong hội thoại này (Ctrl+F)")
                                        .clicked()
                                        || ui.input(|i| {
                                            (i.modifiers.ctrl || i.modifiers.command)
                                                && i.key_pressed(Key::F)
                                        })
                                    {
                                        self.in_chat_search_open = !self.in_chat_search_open;
                                        if self.in_chat_search_open {
                                            self.in_chat_search_focus_pending = true;
                                        } else {
                                            self.in_chat_search_query.clear();
                                        }
                                    }
                                });
                            });
                        });
                    // 1a. Stranger / Pending Friend Request Banner (matching Zalo PC's top relationship bar)
                    if !is_group
                        && !is_cloud_thread
                        && !is_system_thread
                        && !is_self_thread
                        && matches!(
                            cur_friendship,
                            crate::chat::FriendshipStatus::Stranger
                                | crate::chat::FriendshipStatus::IncomingPending
                                | crate::chat::FriendshipStatus::OutgoingPending
                        )
                    {
                        egui::Frame::none()
                            .fill(pal.bg_elevated)
                            .stroke(Stroke::new(1.0_f32, pal.border))
                            .inner_margin(Margin::symmetric(14.0, 7.0))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                                let draw_label = |ui: &mut egui::Ui| match cur_friendship {
                                    crate::chat::FriendshipStatus::IncomingPending => {
                                        ui.label(
                                            RichText::new(format!(
                                                "{}  {} đã gửi lời mời kết bạn cho bạn",
                                                lucide::USER_PLUS,
                                                truncate_chars(&thread_name, 26)
                                            ))
                                            .size(12.2)
                                            .color(pal.primary_hover)
                                            .strong(),
                                        );
                                    }
                                    crate::chat::FriendshipStatus::OutgoingPending => {
                                        ui.label(
                                            RichText::new(format!(
                                                "Đã gửi lời mời kết bạn tới {} · Đang chờ đồng ý",
                                                truncate_chars(&thread_name, 24)
                                            ))
                                            .size(12.0)
                                            .color(pal.warning),
                                        );
                                    }
                                    crate::chat::FriendshipStatus::Stranger => {
                                        ui.label(
                                            RichText::new(format!(
                                                "Bạn và {} chưa là bạn bè trên Zalo",
                                                truncate_chars(&thread_name, 26)
                                            ))
                                            .size(12.0)
                                            .color(pal.text_secondary),
                                        );
                                    }
                                    _ => {}
                                };
                                let mut draw_buttons = |ui: &mut egui::Ui| match cur_friendship {
                                    crate::chat::FriendshipStatus::IncomingPending => {
                                        let acc_btn = egui::Button::new(
                                            RichText::new(format!(
                                                "{} Đồng ý kết bạn",
                                                lucide::CHECK
                                            ))
                                            .size(11.8)
                                            .color(Color32::WHITE)
                                            .strong(),
                                        )
                                        .fill(pal.accent_online)
                                        .rounding(Rounding::same(6.0))
                                        .min_size(Vec2::new(124.0, 26.0));
                                        if ui
                                            .add(acc_btn)
                                            .on_hover_cursor(CursorIcon::PointingHand)
                                            .clicked()
                                        {
                                            if let Some(tx) = WORKER_TX.get() {
                                                let _ = tx.send(WorkerCmd::AcceptFriend {
                                                    user_id: thread_id.clone(),
                                                    user_name: thread_name.clone(),
                                                });
                                            }
                                        }

                                        let rej_btn = egui::Button::new(
                                            RichText::new("Từ chối")
                                                .size(11.5)
                                                .color(pal.text_secondary),
                                        )
                                        .fill(pal.bg_input)
                                        .stroke(Stroke::new(1.0_f32, pal.border))
                                        .rounding(Rounding::same(6.0))
                                        .min_size(Vec2::new(68.0, 26.0));
                                        if ui
                                            .add(rej_btn)
                                            .on_hover_cursor(CursorIcon::PointingHand)
                                            .clicked()
                                        {
                                            if let Some(tx) = WORKER_TX.get() {
                                                let _ = tx.send(WorkerCmd::RejectFriend {
                                                    user_id: thread_id.clone(),
                                                    user_name: thread_name.clone(),
                                                });
                                            }
                                        }
                                    }
                                    crate::chat::FriendshipStatus::OutgoingPending => {
                                        let undo_btn = egui::Button::new(
                                            RichText::new("Hủy lời mời")
                                                .size(11.5)
                                                .color(pal.text_secondary),
                                        )
                                        .fill(pal.bg_input)
                                        .stroke(Stroke::new(1.0_f32, pal.border))
                                        .rounding(Rounding::same(6.0))
                                        .min_size(Vec2::new(86.0, 26.0));
                                        if ui
                                            .add(undo_btn)
                                            .on_hover_cursor(CursorIcon::PointingHand)
                                            .clicked()
                                        {
                                            if let Some(tx) = WORKER_TX.get() {
                                                let _ = tx.send(WorkerCmd::UndoFriend {
                                                    user_id: thread_id.clone(),
                                                    user_name: thread_name.clone(),
                                                });
                                            }
                                        }
                                    }
                                    crate::chat::FriendshipStatus::Stranger => {
                                        let add_btn = egui::Button::new(
                                            RichText::new(format!(
                                                "{} Kết bạn",
                                                lucide::USER_PLUS
                                            ))
                                            .size(11.8)
                                            .color(pal.primary_fg)
                                            .strong(),
                                        )
                                        .fill(pal.primary)
                                        .rounding(Rounding::same(6.0))
                                        .min_size(Vec2::new(92.0, 26.0));
                                        if ui
                                            .add(add_btn)
                                            .on_hover_cursor(CursorIcon::PointingHand)
                                            .clicked()
                                        {
                                            if let Some(tx) = WORKER_TX.get() {
                                                let _ = tx.send(WorkerCmd::AddFriend {
                                                    user_id: thread_id.clone(),
                                                    user_name: thread_name.clone(),
                                                });
                                            }
                                            self.show_toast(format!(
                                                "Đã gửi lời mời kết bạn tới {}",
                                                thread_name
                                            ));
                                        }
                                    }
                                    _ => {}
                                };
                                if ui.available_width() >= 420.0 {
                                    ui.horizontal(|ui| {
                                        ui.set_width(ui.available_width());
                                        draw_label(ui);
                                        ui.with_layout(
                                            egui::Layout::right_to_left(Align::Center),
                                            |ui| {
                                                ui.horizontal(|ui| {
                                                    draw_buttons(ui);
                                                });
                                            },
                                        );
                                    });
                                } else {
                                    ui.horizontal_wrapped(|ui| {
                                        draw_label(ui);
                                        draw_buttons(ui);
                                    });
                                }
                            });
                    }
                    // 1b. Pinned Message Banner (hidden: parked until server sync is fully supported to avoid mock display)
                    let pinned_msg_info: Option<(usize, String, String)> = None;

                    let mut unpin_idx: Option<usize> = None;
                    if let Some((pidx, psender, ptext)) = pinned_msg_info {
                        egui::Frame::none()
                            .fill(pal.bg_elevated)
                            .stroke(Stroke::new(1.0_f32, pal.primary.linear_multiply(0.4)))
                            .inner_margin(Margin::symmetric(14.0, 7.0))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!("{} Tin ghim:", lucide::PIN))
                                            .size(12.5)
                                            .color(pal.primary)
                                            .strong(),
                                    );
                                    ui.label(
                                        RichText::new(format!("{psender}: {ptext}"))
                                            .size(12.5)
                                            .color(pal.text_primary),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .small_button(format!("Bỏ ghim {}", lucide::X))
                                            .on_hover_cursor(CursorIcon::PointingHand)
                                            .clicked()
                                        {
                                            unpin_idx = Some(pidx);
                                        }
                                    });
                                });
                            });
                    }
                    if let Some(uidx) = unpin_idx {
                        if let Some(real) = self
                            .threads
                            .get_mut(self.selected_thread_index)
                            .and_then(|t| t.messages.get_mut(uidx))
                        {
                            real.is_pinned = false;
                        }
                        self.persist_threads_async();
                        self.status_msg = "Đã bỏ ghim tin nhắn".into();
                    }

                    // 1c-0. GitHub Release Update Available Notification Banner
                    if let Some(upd) = self.update_info.clone() {
                        if upd.has_update
                            && !self.update_banner_dismissed
                            && self.settings.skipped_update_version != upd.latest_version
                        {
                            egui::Frame::none()
                                .fill(pal.accent_online.linear_multiply(0.14))
                                .stroke(Stroke::new(1.0_f32, pal.accent_online))
                                .inner_margin(Margin::symmetric(14.0, 6.0))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        let msg_txt = if self.update_downloading {
                                            let (dl, tot) = self.update_progress.unwrap_or((0, 0));
                                            if tot > 0 {
                                                let pct = ((dl as f64 / tot as f64) * 100.0)
                                                    .clamp(0.0, 100.0);
                                                format!(
                                                    "⏳ Đang tải bản cập nhật v{} từ GitHub ({pct:.0}%)…",
                                                    upd.latest_version
                                                )
                                            } else {
                                                format!(
                                                    "⏳ Đang tải bản cập nhật v{} từ GitHub…",
                                                    upd.latest_version
                                                )
                                            }
                                        } else {
                                            format!(
                                                "🚀 Đã có bản cập nhật mới ctdozlite v{} trên GitHub Releases!",
                                                upd.latest_version
                                            )
                                        };
                                        let banner_lbl = ui.label(
                                            RichText::new(msg_txt)
                                                .size(12.0)
                                                .color(pal.accent_online)
                                                .strong(),
                                        );
                                        if !upd.release_notes.trim().is_empty() {
                                            banner_lbl.on_hover_text(upd.release_notes.trim());
                                        }
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if ui
                                                    .small_button(lucide::X)
                                                    .on_hover_cursor(CursorIcon::PointingHand)
                                                    .on_hover_text("Ẩn thanh thông báo cập nhật")
                                                    .clicked()
                                                {
                                                    self.update_banner_dismissed = true;
                                                }
                                                if ui
                                                    .small_button("Chi tiết")
                                                    .on_hover_cursor(CursorIcon::PointingHand)
                                                    .clicked()
                                                {
                                                    self.update_modal_open = true;
                                                }
                                                if !self.update_downloading {
                                                    if let (Some(dl_url), Some(asset_name)) =
                                                        (upd.download_url.clone(), upd.asset_name.clone())
                                                    {
                                                        if ui
                                                            .add(
                                                                egui::Button::new(
                                                                    RichText::new(format!(
                                                                        "⬇ Cập nhật v{}",
                                                                        upd.latest_version
                                                                    ))
                                                                    .size(11.5)
                                                                    .color(Color32::WHITE)
                                                                    .strong(),
                                                                )
                                                                .fill(pal.accent_online)
                                                                .rounding(Rounding::same(5.0)),
                                                            )
                                                            .on_hover_cursor(
                                                                CursorIcon::PointingHand,
                                                            )
                                                            .clicked()
                                                        {
                                                            self.update_downloading = true;
                                                            self.update_progress =
                                                                Some((0, upd.asset_size));
                                                            self.update_modal_open = true;
                                                            if let Some(tx) = WORKER_TX.get() {
                                                                let _ = tx.send(
                                                                    WorkerCmd::DownloadAndApplyUpdate {
                                                                        download_url: dl_url,
                                                                        asset_name,
                                                                        target_version: upd
                                                                            .latest_version
                                                                            .clone(),
                                                                        expected_sha256: upd
                                                                            .expected_sha256
                                                                            .clone(),
                                                                    },
                                                                );
                                                            }
                                                        }
                                                    }
                                                }
                                            },
                                        );
                                    });
                                });
                        }
                    }

                    if self.filter_starred_only {
                        egui::Frame::none()
                            .fill(pal.soft_tint(pal.warning))
                            .stroke(Stroke::new(1.0_f32, pal.soft_stroke(pal.warning)))
                            .inner_margin(Margin::symmetric(14.0, 6.0))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!("{} Đang lọc tin nhắn đã đánh dấu sao", lucide::STAR))
                                            .size(12.0)
                                            .color(pal.warning)
                                            .strong(),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .small_button(format!("Xem tất cả {}", lucide::X))
                                            .on_hover_cursor(CursorIcon::PointingHand)
                                            .clicked()
                                        {
                                            self.filter_starred_only = false;
                                        }
                                    });
                                });
                            });
                    }

                    // 1d. In-Conversation Message Search Bar (`self.in_chat_search_open`)
                    if self.in_chat_search_open {
                        // Consume Escape so it does not also clear the attachment queue below.
                        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, Key::Escape)) {
                            self.in_chat_search_open = false;
                            self.in_chat_search_query.clear();
                        }
                    }
                    if self.in_chat_search_open {
                        let q_low = self.in_chat_search_query.trim().to_lowercase();
                        let q_folded = fold_vn_search(&q_low);
                        let match_cnt = if q_low.is_empty() {
                            0
                        } else {
                            self.threads
                                .get(self.selected_thread_index)
                                .map(|t| {
                                    t.messages
                                        .iter()
                                        .filter(|m| {
                                            matches_vn_query(&m.text, &q_low, &q_folded)
                                                || matches_vn_query(&m.sender, &q_low, &q_folded)
                                        })
                                        .count()
                                })
                                .unwrap_or(0)
                        };
                        egui::Frame::none()
                            .fill(pal.bg_sidebar)
                            .stroke(Stroke::new(1.0_f32, pal.border))
                            .inner_margin(Margin::symmetric(18.0, 8.0))
                            .show(ui, |ui| {
                                let bar_avail_w = ui.available_width();
                                ui.set_width(bar_avail_w);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    let right_reserve = if q_low.is_empty() {
                                        86.0
                                    } else {
                                        174.0
                                    };
                                    let pill_w = (bar_avail_w - right_reserve).max(140.0);
                                    egui::Frame::none()
                                        .fill(pal.bg_input)
                                        .rounding(Rounding::same(8.0))
                                        .stroke(Stroke::new(
                                            1.0_f32,
                                            pal.primary.linear_multiply(0.65),
                                        ))
                                        .inner_margin(Margin::symmetric(10.0, 5.0))
                                        .show(ui, |ui| {
                                            let inner_w = (pill_w - 20.0).max(110.0);
                                            ui.set_width(inner_w);
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 6.0;
                                                let (ir, _) = ui.allocate_exact_size(
                                                    Vec2::new(15.0, 18.0),
                                                    Sense::hover(),
                                                );
                                                draw_icon_search(
                                                    ui.painter(),
                                                    ir.center(),
                                                    13.5,
                                                    pal.primary_hover,
                                                );
                                                let has_txt =
                                                    !self.in_chat_search_query.is_empty();
                                                let te_w = if has_txt {
                                                    (inner_w - 44.0).max(60.0)
                                                } else {
                                                    (inner_w - 22.0).max(80.0)
                                                };
                                                let te_resp = ui.add(
                                                    egui::TextEdit::singleline(
                                                        &mut self.in_chat_search_query,
                                                    )
                                                    .id(Id::new((
                                                        "in_chat_search_input",
                                                        &thread_id,
                                                    )))
                                                    .frame(false)
                                                    .clip_text(true)
                                                    .hint_text(
                                                        "Tìm tin nhắn trong hội thoại này...",
                                                    )
                                                    .desired_width(te_w),
                                                );
                                                if self.in_chat_search_focus_pending {
                                                    te_resp.request_focus();
                                                    self.in_chat_search_focus_pending = false;
                                                }
                                                if has_txt {
                                                    let (clr_r, clr_resp) = ui
                                                        .allocate_exact_size(
                                                            Vec2::splat(16.0),
                                                            Sense::click(),
                                                        );
                                                    if clr_resp.hovered() {
                                                        ui.painter().circle_filled(
                                                            clr_r.center(),
                                                            8.0,
                                                            pal.bg_hover,
                                                        );
                                                    }
                                                    draw_lucide_icon(
                                                        ui.painter(),
                                                        clr_r.center(),
                                                        lucide::X,
                                                        11.5,
                                                        pal.text_muted,
                                                    );
                                                    if clr_resp
                                                        .on_hover_cursor(CursorIcon::PointingHand)
                                                        .on_hover_text("Xóa từ khóa")
                                                        .clicked()
                                                    {
                                                        self.in_chat_search_query.clear();
                                                    }
                                                }
                                            });
                                        });

                                    if !q_low.is_empty() {
                                        let (badge_accent, badge_fg) = if match_cnt > 0 {
                                            (pal.accent_online, pal.accent_online)
                                        } else {
                                            (pal.danger, pal.danger_text)
                                        };
                                        egui::Frame::none()
                                            .fill(pal.soft_tint(badge_accent))
                                            .stroke(Stroke::new(1.0_f32, pal.soft_stroke(badge_accent)))
                                            .rounding(Rounding::same(6.0))
                                            .inner_margin(Margin::symmetric(8.0, 4.0))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new(if match_cnt > 0 {
                                                        format!("{match_cnt} kết quả")
                                                    } else {
                                                        "0 kết quả".to_string()
                                                    })
                                                    .size(11.5)
                                                    .color(badge_fg)
                                                    .strong(),
                                                );
                                            });
                                    }

                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let close_btn = egui::Button::new(
                                            RichText::new(format!("{} Đóng", lucide::X))
                                                .size(11.8)
                                                .color(pal.text_secondary)
                                                .strong(),
                                        )
                                        .fill(pal.bg_elevated)
                                        .stroke(Stroke::new(1.0_f32, pal.border))
                                        .rounding(Rounding::same(6.0))
                                        .min_size(Vec2::new(66.0, 28.0));
                                        if ui
                                            .add(close_btn)
                                            .on_hover_cursor(CursorIcon::PointingHand)
                                            .on_hover_text("Đóng thanh tìm kiếm (Esc)")
                                            .clicked()
                                        {
                                            self.in_chat_search_open = false;
                                            self.in_chat_search_query.clear();
                                        }
                                    });
                                });
                            });
                    }

                    let posting_restricted = self.threads.get(self.selected_thread_index)
                        .is_some_and(|thread| thread.is_group && thread.presentation.posting_restricted == Some(true));

                    let composer_id = Id::new(("chat_composer_input", &thread_id));
                    let composer_cursor_char =
                        egui::TextEdit::load_state(ui.ctx(), composer_id)
                            .and_then(|st| st.cursor.char_range())
                            .map(|r| r.primary.index);
                    let mention_head = match composer_cursor_char {
                        Some(ci) => {
                            let b = self
                                .input_message
                                .char_indices()
                                .nth(ci)
                                .map(|(idx, _)| idx)
                                .unwrap_or(self.input_message.len());
                            &self.input_message[..b]
                        }
                        None => self.input_message.as_str(),
                    };
                    let active_mention_info = if self.settings.suggest_mentions {
                        extract_active_mention_query(mention_head)
                            .map(|(pos, q)| (pos, q.to_string()))
                    } else {
                        None
                    };
                    let mut mention_candidates: Vec<MentionCandidate> = Vec::new();
                    if let Some((_, ref query)) = active_mention_info {
                        if &self.dismissed_mention_suggest_for != query {
                            let q_trim = query.trim();
                            let q_fold = crate::chat::strip_vn_for_sticker_kw(q_trim);

                            if is_group {
                                if q_trim.is_empty()
                                    || "all".contains(&q_fold)
                                    || "tat ca".contains(&q_fold)
                                    || "nhom".contains(&q_fold)
                                {
                                    mention_candidates.push(MentionCandidate {
                                        id: "-1".to_string(),
                                        name: "All".to_string(),
                                        avatar: None,
                                        role: "Nhac ca nhom (@All)".to_string(),
                                        is_all: true,
                                    });
                                }

                                if let Some(members) = self.group_members_map.get(&thread_id) {
                                    for m in members {
                                        if m.name.trim().is_empty() {
                                            continue;
                                        }
                                        if q_trim.is_empty() {
                                            mention_candidates.push(MentionCandidate {
                                                id: m.id.clone(),
                                                name: m.name.clone(),
                                                avatar: m.avatar.clone(),
                                                role: m.role.clone(),
                                                is_all: false,
                                            });
                                        } else {
                                            let m_fold = crate::chat::strip_vn_for_sticker_kw(&m.name);
                                            if m.name.to_lowercase().contains(&q_trim.to_lowercase())
                                                || m_fold.contains(&q_fold)
                                            {
                                                mention_candidates.push(MentionCandidate {
                                                    id: m.id.clone(),
                                                    name: m.name.clone(),
                                                    avatar: m.avatar.clone(),
                                                    role: m.role.clone(),
                                                    is_all: false,
                                                });
                                            }
                                        }
                                    }
                                } else if self.fetching_group_members.insert(thread_id.clone()) {
                                    if let Some(tx) = WORKER_TX.get() {
                                        let _ = tx.send(WorkerCmd::FetchGroupMembers {
                                            group_id: thread_id.clone(),
                                        });
                                    }
                                }
                            } else {
                                let p_name = thread_name.clone();
                                if !p_name.is_empty() {
                                    let p_fold = crate::chat::strip_vn_for_sticker_kw(&p_name);
                                    if q_trim.is_empty()
                                        || p_name.to_lowercase().contains(&q_trim.to_lowercase())
                                        || p_fold.contains(&q_fold)
                                    {
                                        mention_candidates.push(MentionCandidate {
                                            id: thread_id.clone(),
                                            name: p_name,
                                            avatar: thread_avatar.clone(),
                                            role: "Ban be".to_string(),
                                            is_all: false,
                                        });
                                    }
                                }
                            }
                        }
                    }

                    let contextual_stickers = if posting_restricted { Vec::new() } else { self.resolve_contextual_sticker_suggestions(ctx) };
                    let composer_link_preview = if posting_restricted {
                        None
                    } else {
                        self.resolve_composer_link_preview(ctx)
                    };
                    // Do NOT subtract `contextual_stickers` height from `picker_reserve`!
                    // The sticker strip is a true floating overlay (`egui::Area`) above the composer bar
                    // (matching Zalo PC's `PopoverIdentitiesDefine.STICKER_SUGGESTION`), so the message scroll
                    // area and composer input box never shift or lose IME focus while typing.
                    let has_typing_banner = self.settings.show_typing_indicator
                        && self
                            .typing_map
                            .get(&thread_id)
                            .is_some_and(|(_, until)| *until > std::time::Instant::now());
                    let has_sched_banner = self
                        .scheduled_items
                        .iter()
                        .any(|s| s.thread_id == thread_id);
                    let sticker_picker_t = self.anim_bool(
                        ctx,
                        Id::new("sticker_picker_anim"),
                        self.sticker_picker_open && !posting_restricted,
                        0.16,
                    );
                    let sticker_picker_h = if sticker_picker_t > 0.01 {
                        (screen_rect.height() * 0.38).clamp(120.0, 248.0) * sticker_picker_t
                    } else {
                        0.0
                    };
                    let picker_reserve = if posting_restricted {
                        0.0
                    } else {
                        sticker_picker_h
                            + (if self.replying_to.is_some() { 52.0 } else { 0.0 })
                            + (if self.editing_message.is_some() { 52.0 } else { 0.0 })
                            + (if self.voice_recorder.is_some() { 46.0 } else { 0.0 })
                            + (if has_typing_banner { 36.0 } else { 0.0 })
                            + (if self.pending_attachments.is_empty() {
                                0.0
                            } else {
                                92.0
                            })
                            + (if has_sched_banner { 36.0 } else { 0.0 })
                    };
                    let mut pending_action: Option<(usize, BubbleAction)> = None;
                    let mut poll_actions: Vec<(String, PollCardAction)> = Vec::new();
                    let mut poll_fetches: Vec<(String, i64)> = Vec::new();
                    let mut load_older_clicked = false;
                    let mut custom_toast: Option<String> = None;
                    // each frame, so a 2 000-message group re-laid out 2 000 galleys per repaint.
                    // "Tải thêm tin nhắn cũ" widens the window before asking the server.
                    if self.chat_render_window.0 != thread_id {
                        self.chat_render_window = (thread_id.clone(), CHAT_RENDER_STEP);
                    }
                    let jump_index = self.quote_jump.as_ref().and_then(|jump| {
                        self.threads
                            .get(self.selected_thread_index)
                            .and_then(|thread| jump.target_index(&thread_id, &thread.messages))
                    });
                    if jump_index.is_none() {
                        self.quote_jump = None;
                    }
                    let jump_scroll_pending = self
                        .quote_jump
                        .as_ref()
                        .map(|jump| jump.scroll_pending)
                        .unwrap_or(false);
                    let mut jump_scrolled = false;
                    if let Some(index) = jump_index {
                        let count = self
                            .threads
                            .get(self.selected_thread_index)
                            .map(|thread| thread.messages.len())
                            .unwrap_or(0);
                        self.chat_render_window.1 = crate::message_navigation::render_limit_for_target(
                            self.chat_render_window.1,
                            count,
                            index,
                        );
                    }
                    let render_limit = self.chat_render_window.1;
                    let mut widen_window = false;
                    // Group sender -> avatar and display name map, built once per frame
                    let (member_avatar_by_key, member_name_by_uid): (HashMap<String, String>, HashMap<String, String>) = if is_group {
                        let mut avas = HashMap::new();
                        let mut names = HashMap::new();
                        for th in self.threads.iter().filter(|th| !th.is_group) {
                            if let Some(ref ava) = th.avatar {
                                if !ava.is_empty() {
                                    avas.insert(th.id.clone(), ava.clone());
                                    avas.insert(th.name.clone(), ava.clone());
                                }
                            }
                            names.insert(th.id.clone(), th.name.clone());
                        }
                        let empty_vec = Vec::new();
                        let members = self.group_members_map.get(&thread_id).unwrap_or_else(|| {
                            self.threads.get(self.selected_thread_index).map(|t| &t.presentation.members).unwrap_or(&empty_vec)
                        });
                        for m in members {
                            if let Some(ref ava) = m.avatar {
                                if !ava.is_empty() {
                                    avas.insert(m.id.clone(), ava.clone());
                                    avas.insert(m.name.clone(), ava.clone());
                                }
                            }
                            if !m.name.is_empty() {
                                names.insert(m.id.clone(), m.name.clone());
                            }
                        }
                        (avas, names)
                    } else {
                        (HashMap::new(), HashMap::new())
                    };
                    let approx_chars_per_line = ((ui.available_width() - 120.0).max(80.0) / 7.5).max(12.0) as usize;
                    let composer_lines = self
                        .input_message
                        .split('\n')
                        .map(|seg| seg.chars().count().div_ceil(approx_chars_per_line).max(1))
                        .sum::<usize>()
                        .clamp(1, 5);
                    let composer_extra_h = if posting_restricted { 0.0 } else { (composer_lines.saturating_sub(1) as f32) * 20.0 };
                    let base_composer_h = if posting_restricted { 64.0 } else { 108.0 };
                    let msg_area_height = compute_chat_stream_height(
                        ui.available_height(),
                        base_composer_h + composer_extra_h + picker_reserve,
                    );
                    let scroll_id = ui.make_persistent_id(Id::new(("chat_scroll", &thread_id)));
                    let rendered_offset_y = egui::scroll_area::State::load(ctx, scroll_id)
                        .map_or(0.0, |s| s.offset.y);
                    if jump_index.is_some() {
                        self.force_scroll_to_bottom = false;
                    }
                    let force_snap = self.force_scroll_to_bottom && jump_index.is_none();
                    let chat_scroll_out = egui::ScrollArea::vertical()
                        .id_salt(("chat_scroll", &thread_id))
                        .max_height(msg_area_height)
                        .auto_shrink([false, false])
                        .scroll_bar_visibility(
                            egui::scroll_area::ScrollBarVisibility::AlwaysVisible,
                        )
                        .animated(!force_snap)
                        .stick_to_bottom(jump_index.is_none())
                        .show(ui, |ui| {
                            egui::Frame::none()
                                .inner_margin(Margin::symmetric(18.0, 12.0))
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 0.0;
                                    if let Some(thread) =
                                        self.threads.get(self.selected_thread_index)
                                    {
                                        if thread.messages.is_empty() {
                                            ui.vertical_centered(|ui| {
                                                ui.add_space(60.0);
                                                ui.label(
                                                    RichText::new(
                                                        "Chưa có tin nhắn trong cuộc trò chuyện này.",
                                                    )
                                                    .size(14.0)
                                                    .color(pal.text_muted),
                                                );
                                            });
                                        } else {
                                            if !self.in_chat_search_open
                                                && !self.filter_starred_only
                                            {
                                                let has_more_in_memory = thread.messages.len() > render_limit;
                                                let reached_start = self.history_reached_start.contains(&thread_id);

                                                if reached_start && !has_more_in_memory {
                                                    ui.vertical_centered(|ui| {
                                                        ui.add_space(8.0);
                                                        ui.label(
                                                            RichText::new("— Đây là tin nhắn đầu tiên của cuộc trò chuyện —")
                                                                .size(11.5)
                                                                .color(pal.text_muted),
                                                        );
                                                        ui.add_space(8.0);
                                                    });
                                                } else {
                                                    ui.vertical_centered(|ui| {
                                                        let hist_btn = egui::Button::new(
                                                            RichText::new(format!(
                                                                "{} Tải thêm tin nhắn cũ",
                                                                lucide::REFRESH
                                                            ))
                                                            .size(11.5)
                                                            .color(pal.text_secondary),
                                                        )
                                                        .fill(pal.bg_elevated)
                                                        .stroke(Stroke::new(1.0_f32, pal.border))
                                                        .rounding(Rounding::same(12.0));
                                                        if ui
                                                            .add(hist_btn)
                                                            .on_hover_cursor(CursorIcon::PointingHand)
                                                            .on_hover_text(
                                                                "Đồng bộ thêm lịch sử tin nhắn cũ từ máy chủ Zalo",
                                                            )
                                                            .clicked()
                                                        {
                                                            if has_more_in_memory {
                                                                widen_window = true;
                                                                let new_count = (render_limit + CHAT_RENDER_STEP).min(thread.messages.len());
                                                                custom_toast = Some(format!("Đã hiển thị thêm tin nhắn cũ ({new_count}/{})", thread.messages.len()));
                                                            } else {
                                                                if let Some(tx) = WORKER_TX.get() {
                                                                    let _ = tx.send(
                                                                        WorkerCmd::LoadGroupHistory {
                                                                            group_id: thread_id.clone(),
                                                                            is_group,
                                                                            have: thread.messages.len(),
                                                                            user_initiated: true,
                                                                        },
                                                                    );
                                                                }
                                                                load_older_clicked = true;
                                                            }
                                                        }
                                                        ui.add_space(6.0);
                                                    });
                                                }
                                            }
                                            let only_starred = self.filter_starred_only;
                                            let in_chat_q = if self.in_chat_search_open {
                                                self.in_chat_search_query.trim().to_lowercase()
                                            } else {
                                                String::new()
                                            };
                                            let in_chat_folded = fold_vn_search(&in_chat_q);
                                            let visible_indices: Vec<usize> = thread
                                                .messages
                                                .iter()
                                                .enumerate()
                                                .filter(|(_, m)| {
                                                    (!only_starred || m.is_starred)
                                                        && (in_chat_q.is_empty()
                                                            || matches_vn_query(
                                                                &m.text,
                                                                &in_chat_q,
                                                                &in_chat_folded,
                                                            )
                                                            || matches_vn_query(
                                                                &m.sender,
                                                                &in_chat_q,
                                                                &in_chat_folded,
                                                            ))
                                                })
                                                .map(|(i, _)| i)
                                                .collect();
                                            // Search and the starred filter still scan everything.
                                            let visible_indices: Vec<usize> =
                                                if only_starred || !in_chat_q.is_empty() {
                                                    visible_indices
                                                } else {
                                                    let skip = visible_indices
                                                        .len()
                                                        .saturating_sub(render_limit);
                                                    visible_indices[skip..].to_vec()
                                                };
                                            if visible_indices.is_empty() && !in_chat_q.is_empty() {
                                                ui.vertical_centered(|ui| {
                                                    ui.add_space(56.0);
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "Không tìm thấy tin nhắn nào khớp từ khóa \"{}\".",
                                                            self.in_chat_search_query.trim()
                                                        ))
                                                        .size(13.5)
                                                        .color(pal.text_muted),
                                                    );
                                                });
                                            }
                                            let last_outgoing_idx = thread
                                                .messages
                                                .iter()
                                                .enumerate()
                                                .rev()
                                                .find(|(_, m)| {
                                                    m.is_outgoing && !is_system_notice_message(m)
                                                })
                                                .map(|(i, _)| i);
                                            let visible_msgs: Vec<&crate::chat::ChatMessage> = visible_indices
                                                .iter()
                                                .map(|&i| &thread.messages[i])
                                                .collect();
                                            let album_runs = album_run_lengths(&visible_msgs);
                                            // Each poll's card sits under its newest visible event
                                            // (Zalo Web `getLastMessagePoll`); index -> (poll id, question, ts).
                                            let mut poll_card_at: HashMap<usize, (String, String, i64)> =
                                                HashMap::new();
                                            if is_group {
                                                let mut newest: HashMap<String, (usize, String, i64)> =
                                                    HashMap::new();
                                                for &i in &visible_indices {
                                                    let m = &thread.messages[i];
                                                    if m.kind != crate::message_model::MessageKind::System {
                                                        continue;
                                                    }
                                                    if let Some(r) = crate::poll::poll_ref(m) {
                                                        let ts = crate::clock::normalize_ts_ms(m.ts);
                                                        let question = match newest.get(&r.poll_id) {
                                                            Some((_, q, _)) if r.question.is_empty() => q.clone(),
                                                            _ => r.question,
                                                        };
                                                        newest.insert(r.poll_id, (i, question, ts));
                                                    }
                                                }
                                                for (poll_id, (i, question, ts)) in newest {
                                                    let fetch = match self.polls.get(&poll_id) {
                                                        Some(st) => st.needs_fetch(ts),
                                                        None => true,
                                                    };
                                                    if fetch {
                                                        poll_fetches.push((poll_id.clone(), ts));
                                                    }
                                                    poll_card_at.insert(i, (poll_id, question, ts));
                                                }
                                            }

                                            let vanish_now_ms =
                                                crate::login::unix_now().saturating_mul(1000);
                                            let any_chat_modal_open = self.settings_modal_open
                                                || self.phone_modal_open
                                                || self.update_modal_open
                                                || self.feed_modal_open
                                                || self.schedule_modal_open
                                                || self.saved_modal_open
                                                || self.reminder_modal_open
                                                || self.folder_modal_open
                                                || self.forward_msg.is_some()
                                                || self.mention_profile_sheet.is_some()
                                                || self.image_viewer.is_some()
                                                || self.map_viewer.is_some()
                                                || self.video_player.is_some()
                                                || self.doc_viewer.is_some()
                                                || self.edit_history_open.is_some();
                                            ctx.data_mut(|d| {
                                                d.insert_temp(
                                                    Id::new("pref_double_click_to_reply"),
                                                    self.settings.double_click_to_reply,
                                                );
                                                d.insert_temp(
                                                    Id::new("chat_overlay_modal_open"),
                                                    any_chat_modal_open,
                                                );
                                            });
                                            for (pos, &idx) in visible_indices.iter().enumerate() {
                                                // Later photos of an album are drawn inside the first one's grid.
                                                let run_len = album_runs[pos];
                                                if run_len == 0 {
                                                    continue;
                                                }
                                                let album: Vec<(usize, &crate::chat::ChatMessage)> = if run_len >= 2 {
                                                    visible_indices[pos..pos + run_len]
                                                        .iter()
                                                        .map(|&i| (i, &thread.messages[i]))
                                                        .collect()
                                                } else {
                                                    Vec::new()
                                                };
                                                let msg = &thread.messages[idx];
                                                let prev_msg = pos
                                                    .checked_sub(1)
                                                    .and_then(|p| visible_indices.get(p))
                                                    .map(|&pi| &thread.messages[pi]);
                                                let next_msg = visible_indices
                                                    .get(pos + run_len)
                                                    .map(|&ni| &thread.messages[ni]);

                                                if should_show_time_divider(prev_msg, msg) {
                                                    if pos > 0 {
                                                        ui.add_space(10.0);
                                                    }
                                                    render_date_divider(ui, msg, pal);
                                                    ui.add_space(10.0);
                                                }

                                                let row = ui.scope(|ui| {
                                                    if is_system_notice_message(msg) {
                                                        render_system_notice_pill(ui, msg, pal);
                                                        ui.add_space(6.0);
                                                        if let Some((poll_id, question, _)) = poll_card_at.get(&idx) {
                                                            if let Some(a) = render_poll_card(
                                                                ui,
                                                                question,
                                                                self.polls.get(poll_id),
                                                                &self.user_uin,
                                                                &member_name_by_uid,
                                                                pal,
                                                                vanish_now_ms,
                                                            ) {
                                                                poll_actions.push((poll_id.clone(), a));
                                                            }
                                                            ui.add_space(10.0);
                                                        }
                                                        return;
                                                    }

                                                    let prev_same_sender = prev_msg
                                                        .map(|pm| same_message_cluster(pm, msg))
                                                        .unwrap_or(false);
                                                    let next_same_sender = next_msg
                                                        .map(|nm| same_message_cluster(msg, nm))
                                                        .unwrap_or(false);
                                                    // An album row is "latest" when any of its photos is.
                                                    let is_latest_outgoing = last_outgoing_idx
                                                        .is_some_and(|l| visible_indices[pos..pos + run_len].contains(&l));

                                                    let s_id = if is_group {
                                                        crate::chat::sidebar_sender_id(msg).or_else(|| {
                                                            if msg.sender.chars().all(|c| c.is_ascii_digit()) {
                                                                Some(msg.sender.clone())
                                                            } else {
                                                                None
                                                            }
                                                        })
                                                    } else {
                                                        None
                                                    };
                                                    let sender_ava_opt = if !is_group {
                                                        thread_avatar.as_deref()
                                                    } else {
                                                        s_id.as_deref()
                                                            .and_then(|id| member_avatar_by_key.get(id))
                                                            .or_else(|| member_avatar_by_key.get(msg.sender.as_str()))
                                                            .map(|s| s.as_str())
                                                    };
                                                    let display_sender_fallback = if is_group {
                                                        s_id.as_deref()
                                                            .and_then(|id| member_name_by_uid.get(id))
                                                            .map(|s| s.as_str())
                                                            .unwrap_or(&thread_name)
                                                    } else {
                                                        &thread_name
                                                    };
                                                    let quoted_target = msg.reply_to_id.as_deref().and_then(|rid| {
                                                        thread.messages.iter().find(|m| {
                                                            crate::message_navigation::message_matches_reference(
                                                                m,
                                                                rid,
                                                            )
                                                        })
                                                    });
                                                    let mut map_cache = MapCacheState {
                                                        textures: &self.map_textures,
                                                        loading: &mut self.loading_maps,
                                                        failed: &mut self.failed_maps,
                                                    };
                                                    if let Some(action) = render_chat_bubble(
                                                        ui,
                                                        msg,
                                                        prev_same_sender,
                                                        next_same_sender,
                                                        is_latest_outgoing,
                                                        is_group,
                                                        display_sender_fallback,
                                                        sender_ava_opt,
                                                        pal,
                                                        &self.sticker_textures,
                                                        &mut self.loading_stickers,
                                                        &self.failed_stickers,
                                                        &mut map_cache,
                                                        &self.emoji_textures,
                                                        idx,
                                                        &album,
                                                        quoted_target,
                                                        thread.vanish.as_ref().and_then(|v| {
                                                            let ts_ms = crate::clock::normalize_ts_ms(msg.ts);
                                                            v.remaining_ms(ts_ms, vanish_now_ms)
                                                        }),
                                                        self.translate_pending.contains(
                                                            &crate::chat::translate_request_key(&thread_id, &msg.id),
                                                        ),
                                                        self.doc_previews.get(&msg.id).map(|s| s.as_str()),
                                                        self.doc_preview_loading.contains(&msg.id),
                                                        self.doc_preview_errors.get(&msg.id).map(|s| s.as_str()),
                                                        crate::gui::messages::MdOptions {
                                                            enabled: self.settings.render_markdown,
                                                            zalo_bold: self.settings.zalo_single_star_bold,
                                                        },
                                                    ) {
                                                        pending_action = Some((idx, action));
                                                    }
                                                    let has_badge = !msg.reactions.is_empty() || !msg.reaction_summaries.is_empty();
                                                    let is_card = msg.link_src.is_some()
                                                        || msg.link_title.is_some()
                                                        || msg.link_thumb.is_some()
                                                        || msg.oa_card.is_some()
                                                        || crate::gui::messages::is_zalo_photo_message(msg)
                                                        || crate::gui::messages::is_zalo_file_or_video_message(msg);
                                                    let space = if next_same_sender {
                                                        if has_badge || is_card {
                                                            10.0
                                                        } else {
                                                            6.0
                                                        }
                                                    } else {
                                                        16.0
                                                    };
                                                    ui.add_space(space);
                                                });
                                                if jump_index == Some(idx) {
                                                    render_quote_target(
                                                        ui,
                                                        row.response.rect,
                                                        jump_scroll_pending,
                                                        pal.primary,
                                                    );
                                                    jump_scrolled |= jump_scroll_pending;
                                                }
                                            }
                                            let _ = ui.allocate_exact_size(Vec2::new(1.0, 1.0), Sense::hover());
                                        }
                                    }
                                });
                        });

                    let max_scroll_offset = (chat_scroll_out.content_size.y
                        - chat_scroll_out.inner_rect.height())
                    .max(0.0);
                    let resync_y = compute_chat_scroll_resync(
                        force_snap,
                        jump_index.is_some(),
                        rendered_offset_y,
                        chat_scroll_out.state.offset.y,
                        chat_scroll_out.content_size.y,
                        chat_scroll_out.inner_rect.height(),
                    );
                    if force_snap {
                        self.force_scroll_to_bottom = false;
                    }
                    if let Some(target_y) = resync_y {
                        sync_chat_scroll_bottom_pass(
                            ctx,
                            chat_scroll_out.id,
                            target_y,
                            chat_scroll_out.state.offset.x,
                        );
                    }
                    let effective_offset_y = resync_y.unwrap_or(chat_scroll_out.state.offset.y);
                    let dist_from_bottom = (chat_scroll_out.content_size.y
                        - (effective_offset_y + chat_scroll_out.inner_rect.height()))
                        .max(0.0);
                    if dist_from_bottom > 180.0 {
                        let btn_size = 36.0;
                        let btn_pos = Pos2::new(
                            chat_scroll_out.inner_rect.right() - btn_size - 22.0,
                            chat_scroll_out.inner_rect.bottom() - btn_size - 16.0,
                        );
                        egui::Area::new(Id::new(("auto_scroll_btn", &thread_id)))
                            .order(egui::Order::Middle)
                            .fixed_pos(btn_pos)
                            .show(ctx, |ui| {
                                egui::Frame::none()
                                    .fill(pal.bg_elevated)
                                    .stroke(Stroke::new(1.0_f32, pal.border))
                                    .rounding(Rounding::same(btn_size / 2.0))
                                    .shadow(egui::epaint::Shadow {
                                        offset: Vec2::new(0.0, 2.0),
                                        blur: 8.0,
                                        spread: 0.0,
                                        color: Color32::from_black_alpha(if pal.is_dark { 80 } else { 35 }),
                                    })
                                    .show(ui, |ui| {
                                        let (rect, resp) = ui.allocate_exact_size(Vec2::splat(btn_size), Sense::click());
                                        if resp.hovered() {
                                            ui.painter().circle_filled(rect.center(), btn_size / 2.0, pal.bg_hover);
                                        }
                                        draw_lucide_icon(
                                            ui.painter(),
                                            rect.center(),
                                            lucide::CHEVRON_DOWN,
                                            16.0,
                                            if resp.hovered() { pal.primary_hover } else { pal.text_primary },
                                        );
                                        if resp
                                            .on_hover_cursor(CursorIcon::PointingHand)
                                            .on_hover_text("Cuộn xuống tin nhắn mới nhất")
                                            .clicked()
                                        {
                                            self.force_scroll_to_bottom = true;
                                            let mut next_state = egui::scroll_area::State::default();
                                            next_state.offset = Vec2::new(
                                                chat_scroll_out.state.offset.x,
                                                max_scroll_offset,
                                            );
                                            next_state.store(ctx, chat_scroll_out.id);
                                            ui.ctx().request_repaint();
                                        }
                                    });
                            });
                    }
                    if jump_scrolled {
                        if let Some(jump) = &mut self.quote_jump {
                            jump.scroll_pending = false;
                        }
                    }
                    if widen_window {
                        self.chat_render_window.1 += CHAT_RENDER_STEP;
                    }
                    self.apply_poll_ui(poll_fetches, poll_actions);
                    if let Some(msg) = custom_toast {
                        self.show_toast(msg);
                    } else if load_older_clicked {
                        self.show_toast("Đang kiểm tra tin nhắn cũ từ máy chủ Zalo…");
                    }
                    if let Some((idx, action)) = pending_action {
                        // A tile inside an album row targets its own photo.
                        let (idx, action) = match action {
                            BubbleAction::AlbumMember { idx, action } => (idx, *action),
                            other => (idx, other),
                        };
                        let target = self
                            .threads
                            .get(self.selected_thread_index)
                            .and_then(|t| t.messages.get(idx))
                            .cloned();
                        if let Some(m) = target {
                            match action {
                                // Unwrapped above; albums never nest.
                                BubbleAction::AlbumMember { .. } => {}
                                BubbleAction::Reply => {
                                    if is_group && !m.is_outgoing {
                                        let sender_trimmed = m.sender.trim();
                                        let valid_sender = !sender_trimmed.is_empty()
                                            && sender_trimmed != "0"
                                            && sender_trimmed != "Tôi"
                                            && sender_trimmed != "Bạn"
                                            && !sender_trimmed.chars().all(|c| c.is_ascii_digit());
                                        let reply_name = if valid_sender {
                                            sender_trimmed.to_string()
                                        } else {
                                            let uid_opt = crate::chat::sidebar_sender_id(&m);
                                            uid_opt
                                                .and_then(|uid| {
                                                    self.group_members_map.get(&thread_id).and_then(|ms| {
                                                        ms.iter()
                                                            .find(|gm| gm.id == uid)
                                                            .map(|gm| gm.name.clone())
                                                    })
                                                })
                                                .unwrap_or_default()
                                        };
                                        if !reply_name.is_empty()
                                            && !self.input_message.contains(&format!("@{reply_name}"))
                                        {
                                            let rest = self.input_message.trim_start();
                                            self.input_message = if rest.is_empty() {
                                                format!("@{reply_name} ")
                                            } else {
                                                format!("@{reply_name} {rest}")
                                            };
                                        }
                                    }
                                    self.replying_to = Some(m);
                                    self.composer_focus_pending = true;
                                }
                                BubbleAction::Mention(name) => {
                                    let tag = format!("@{} ", name);
                                    if !self.input_message.contains(&tag) {
                                        if !self.input_message.is_empty()
                                            && !self.input_message.ends_with(' ')
                                        {
                                            self.input_message.push(' ');
                                        }
                                        self.input_message.push_str(&tag);
                                    }
                                    self.composer_focus_pending = true;
                                }
                                BubbleAction::JumpToQuoted(reference) => {
                                    let index = self
                                        .threads
                                        .get(self.selected_thread_index)
                                        .and_then(|thread| {
                                            crate::message_navigation::unique_reference_index(&thread.messages, &reference)
                                        });
                                    if index.is_some() {
                                        self.filter_starred_only = false;
                                        self.in_chat_search_open = false;
                                        self.in_chat_search_query.clear();
                                        self.quote_jump = Some(QuoteJump {
                                            thread_id: thread_id.clone(),
                                            reference,
                                            highlight_until: std::time::Instant::now() + std::time::Duration::from_secs(3),
                                            scroll_pending: true,
                                        });
                                        ctx.request_repaint();
                                    } else {
                                        self.show_toast("Chưa có tin nhắn gốc đã tải với ID duy nhất. Hãy tải thêm lịch sử rồi thử lại.");
                                    }
                                }
                                BubbleAction::Forward => {
                                    self.forward_msg = Some(m);
                                    self.forward_filter.clear();
                                    self.forward_tab = 0;
                                    self.forward_category = None;
                                    self.forward_selected_ids.clear();
                                    self.forward_note.clear();
                                }
                                BubbleAction::ShowReactions => {
                                    self.reactions_dialog = Some((thread_id.clone(), m.id.clone()));
                                    self.reactions_tab = None;
                                }
                                BubbleAction::React(r) => {
                                    // The count is never edited locally: the server echoes our own
                                    // reaction back as a `chat.reaction` event, which is the only
                                    // thing that updates the ledger (deduplicated by event id).
                                    self.status_msg = if crate::chat::is_clear_reaction(r) {
                                        "Đang bỏ thả cảm xúc…".into()
                                    } else {
                                        format!("Đã gửi cảm xúc {r}")
                                    };
                                    if let Some(tx) = WORKER_TX.get() {
                                        let _ = tx.send(WorkerCmd::React {
                                            to_id: thread_id.clone(),
                                            is_group,
                                            msg: m,
                                            reaction: r.to_string(),
                                        });
                                    }
                                }
                                BubbleAction::TogglePin | BubbleAction::ToggleStar => {
                                    let mut pin_now = false;
                                    let mut topic_id = String::new();
                                    if let Some(real) = self
                                        .threads
                                        .get_mut(self.selected_thread_index)
                                        .and_then(|t| t.messages.get_mut(idx))
                                    {
                                        if action == BubbleAction::TogglePin {
                                            real.is_pinned = !real.is_pinned;
                                            pin_now = real.is_pinned;
                                            topic_id = real.board_topic_id.clone();
                                            self.status_msg = if real.is_pinned {
                                                "Đang ghim tin nhắn lên bảng tin nhóm…".into()
                                            } else {
                                                "Đang bỏ ghim tin nhắn…".into()
                                            };
                                        } else {
                                            real.is_starred = !real.is_starred;
                                            let (tid2, mid2) = (thread_id.clone(), real.id.clone());
                                            let starred2 = real.is_starred;
                                            self.status_msg = if real.is_starred {
                                                "Đã lưu tin nhắn".into()
                                            } else {
                                                "Đã bỏ lưu tin nhắn".into()
                                            };
                                            // Đồng bộ 2 chiều star = saved (WaveA2).
                                            let db = crate::store::db_path_for_account(&self.user_uin);
                                            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
                                            if let Ok(mut st) = crate::store::MessageStore::open(&db) {
                                                if starred2 {
                                                    let _ = st.save_message_item(&mid2, &tid2, now);
                                                } else {
                                                    let _ = st.unsave_message_item(&mid2);
                                                }
                                            }
                                            self.refresh_saved_items();
                                        }
                                    }
                                    // Remote pin goes through the group-board API; the local flag is
                                    // optimistic and rolled back by `GuiEvent::MessagePinResult`.
                                    if action == BubbleAction::TogglePin {
                                        if let Some(tx) = WORKER_TX.get() {
                                            let _ = tx.send(WorkerCmd::PinMessage {
                                                thread_id: thread_id.clone(),
                                                is_group,
                                                msg: m,
                                                pin: pin_now,
                                                topic_id,
                                            });
                                        }
                                    }
                                    self.persist_threads_async();
                                }
                                BubbleAction::EditMessage => {
                                    // Mở editor với text cũ; giữ draft trước đó trong `em.draft`.
                                    let now_ms = crate::login::unix_now() * 1000;
                                    if crate::chat::can_edit_message(&m, now_ms) {
                                        let saved_draft = self
                                            .editing_message
                                            .take()
                                            .map(|prev| prev.draft)
                                            .unwrap_or_else(|| std::mem::take(&mut self.input_message));
                                        self.input_message = m.text.clone();
                                        self.editing_message = Some(EditingMessage {
                                            thread_id: thread_id.clone(),
                                            is_group,
                                            msg_id: m.id.clone(),
                                            msg_ts: m.ts,
                                            old_text: m.text.clone(),
                                            draft: saved_draft,
                                        });
                                        self.composer_focus_pending = true;
                                    } else {
                                        self.show_toast(
                                            "Chỉ sửa được tin text của bạn trong 15 phút",
                                        );
                                    }
                                }
                                BubbleAction::ShowEditHistory => {
                                    let db = crate::store::db_path_for_account(&self.user_uin);
                                    let items = crate::store::MessageStore::open_no_migrate(&db)
                                        .map(|s| s.list_message_edits(&m.id))
                                        .unwrap_or_default();
                                    self.edit_history_cache.insert(m.id.clone(), items);
                                    self.edit_history_open = Some((m.id.clone(), m.text.clone()));
                                }
                                BubbleAction::RemindMessage => {
                                    self.open_remind_picker(&thread_id, &m);
                                }
                                BubbleAction::ScheduleReminder => {
                                    let snippet = m.text.trim();
                                    if self.input_message.trim().is_empty() && !snippet.is_empty() {
                                        self.input_message = format!("⏰ [Nhắc hẹn] {snippet}");
                                    } else if self.input_message.trim().is_empty() {
                                        self.input_message = "⏰ [Nhắc hẹn] Kiểm tra lại tin nhắn".into();
                                    }
                                    self.schedule_editing_id = None;
                                    self.schedule_modal_open = true;
                                    self.refresh_scheduled_items();
                                    self.show_toast("🕒 Chọn mốc thời gian để đặt nhắc hẹn");
                                }
                                BubbleAction::CallAgain { is_video } => {
                                    self.start_outgoing_call(
                                        thread_id.clone(),
                                        thread_name.clone(),
                                        is_video,
                                        is_group,
                                        if is_video {
                                            "Đang kết nối cuộc gọi video…".into()
                                        } else {
                                            "Đang kết nối cuộc gọi thoại…".into()
                                        },
                                    );
                                }
                                BubbleAction::DeleteForMe => {
                                    if let Some(tx) = WORKER_TX.get() {
                                        let _ = tx.send(WorkerCmd::DeleteForMe {
                                            to_id: thread_id.clone(),
                                            is_group,
                                            msg: m,
                                        });
                                    }
                                }
                                BubbleAction::RecallForEveryone => {
                                    self.show_toast("Đang thu hồi tin nhắn…");
                                    if let Some(tx) = WORKER_TX.get() {
                                        let _ = tx.send(WorkerCmd::RecallMessage {
                                            to_id: thread_id.clone(),
                                            is_group,
                                            msg: m,
                                        });
                                    }
                                }
                                BubbleAction::OpenImagePopup {
                                    tex_key,
                                    full_url,
                                    title,
                                    sender,
                                    time,
                                } => {
                                    let hd_tex_key = self.request_hd_texture(&full_url);
                                    self.image_viewer = Some(ImageViewerModal {
                                        tex_key,
                                        hd_tex_key,
                                        full_url,
                                        title,
                                        sender,
                                        time,
                                        zoom: 1.0,
                                        pan: Vec2::ZERO,
                                        gallery: Vec::new(),
                                        gallery_index: 0,
                                    });
                                }
                                BubbleAction::OpenMapPopup {
                                    lat,
                                    lon,
                                    title,
                                    address,
                                    sender,
                                    time,
                                } => {
                                    self.map_viewer = Some(MapViewerModal {
                                        lat,
                                        lon,
                                        center_lat: lat,
                                        center_lon: lon,
                                        zoom: 16,
                                        drag_offset: Vec2::ZERO,
                                        title,
                                        address,
                                        sender,
                                        time,
                                    });
                                }
                                BubbleAction::OpenVideoPlayer {
                                    url,
                                    title,
                                    sender,
                                    time,
                                    thumb_key,
                                } => {
                                    let hash = crate::crypto::md5_hex(&url);
                                    let temp_path = crate::storage_manager::ensure_media_category_dir(
                                        &self.user_uin,
                                        crate::storage_manager::MediaCategory::Videos,
                                    )
                                    .join(format!("zlite_video_{hash}.mp4"));
                                    let is_cached = temp_path.exists()
                                        && std::fs::metadata(&temp_path).map(|m| m.len() > 0).unwrap_or(false);
                                    let cached_path = if is_cached { Some(temp_path.clone()) } else { None };

                                    self.video_player = Some(VideoPlayerModal {
                                        url: url.clone(),
                                        title,
                                        sender,
                                        time,
                                        thumb_key,
                                        is_downloaded: is_cached,
                                        is_downloading: !is_cached,
                                        play_on_download: !is_cached,
                                        cached_path,
                                    });

                                    if is_cached {
                                        let _ = open_external_url(temp_path.to_str().unwrap_or(&url));
                                        self.show_toast("🎬 Đang phát video bằng Windows Media Player…");
                                    } else if !url.is_empty()
                                        && (url.starts_with("http://") || url.starts_with("https://"))
                                    {
                                        self.show_toast("⏳ Đang tải video để phát…");
                                        let url_clone = url.clone();
                                        let target_path = temp_path;
                                        std::thread::spawn(move || {
                                            let rt = tokio::runtime::Builder::new_current_thread()
                                                .enable_all()
                                                .build();
                                            if let Ok(rt) = rt {
                                                rt.block_on(async {
                                                    let client = reqwest::Client::builder()
                                                        .timeout(std::time::Duration::from_secs(60))
                                                        .build();
                                                    if let Ok(client) = client {
                                                        if let Ok(resp) = client.get(&url_clone).send().await {
                                                            if resp.status().is_success() {
                                                                if let Ok(bytes) = resp.bytes().await {
                                                                    if !bytes.is_empty() {
                                                                        let _ = std::fs::write(&target_path, &bytes);
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                });
                                            }
                                        });
                                    }
                                }
                                BubbleAction::DownloadFile { url, file_name } => {
                                    self.show_toast(format!(
                                        "⏳ Đang tải tập tin \"{file_name}\"…"
                                    ));
                                    if let Some(tx) = WORKER_TX.get() {
                                        let _ = tx.send(WorkerCmd::DownloadFile {
                                            url,
                                            file_name,
                                            download_dir: self.settings.download_dir.clone(),
                                            backup_scope: backup_media_scope(),
                                        });
                                    }
                                }
                                BubbleAction::SaveMedia { url, file_name } => {
                                    self.save_media(url, file_name);
                                }
                                BubbleAction::RetryMediaFetch { key, url } => {
                                    self.failed_stickers.remove(&key);
                                    self.loading_stickers.remove(&key);
                                    crate::gui::queue_sticker_fetch(
                                        &self.sticker_textures,
                                        &mut self.loading_stickers,
                                        &self.failed_stickers,
                                        key,
                                        url,
                                    );
                                    ctx.request_repaint();
                                }
                                BubbleAction::OpenMentionProfile { name } => {
                                    let sheet = self.resolve_mention_profile(
                                        &thread_id,
                                        is_group,
                                        &m,
                                        &name,
                                    );
                                    self.mention_profile_sheet = Some(sheet);
                                }
                                BubbleAction::FetchDocPreview { url, file_name, msg_id } => {
                                    // Chặn gửi trùng khi user bấm liên tục.
                                    if self.doc_preview_loading.insert(msg_id.clone()) {
                                        self.doc_preview_errors.remove(&msg_id);
                                        self.show_toast(format!(
                                            "⏳ Đang trích nội dung \"{file_name}\"…"
                                        ));
                                        if let Some(tx) = WORKER_TX.get() {
                                            let _ = tx.send(WorkerCmd::FetchDocPreview {
                                                msg_id,
                                                url,
                                                file_name,
                                            });
                                        } else {
                                            self.doc_preview_loading.remove(&m.id);
                                        }
                                    }
                                }
                                BubbleAction::OpenDocViewer { msg_id, file_name } => {
                                    if let Some(text) = self.doc_previews.get(&msg_id).cloned() {
                                        self.doc_viewer =
                                            Some((msg_id, file_name, text));
                                    }
                                }
                                BubbleAction::PlayVoice { url, file_name, msg_id } => {
                                    self.show_toast(format!(
                                        "⏳ Đang tải thoại \"{file_name}\"…"
                                    ));
                                    let download_dir = self.settings.download_dir.clone();
                                    std::thread::spawn(move || {
                                        play_voice_attachment(&url, &file_name, &msg_id, &download_dir);
                                    });
                                }
                                BubbleAction::Translate => {
                                    // Đã dịch rồi → ẩn bản dịch.
                                    if m.translation.is_some() {
                                        if let Some(t) = self
                                            .threads
                                            .get_mut(self.selected_thread_index)
                                        {
                                            if let Some(mm) = t.messages.get_mut(idx) {
                                                mm.translation = None;
                                            }
                                        }
                                    }
                                }
                                BubbleAction::TranslateFrom(source) => {
                                    let key = crate::chat::translate_request_key(&thread_id, &m.id);
                                    // Guard: đang pending → không gửi trùng.
                                    if self.translate_pending.contains(&key) {
                                        self.show_toast("⏳ Đang dịch tin này…");
                                    } else {
                                        let generation = self
                                            .translate_generation
                                            .get(&key)
                                            .copied()
                                            .unwrap_or(0)
                                            .wrapping_add(1);
                                        self.translate_generation.insert(key.clone(), generation);
                                        self.translate_pending.insert(key);
                                        self.show_toast("🌐 Đang dịch…");
                                        if let Some(tx) = WORKER_TX.get() {
                                            let _ = tx.send(WorkerCmd::TranslateMessage {
                                                thread_id: thread_id.clone(),
                                                msg_id: m.id.clone(),
                                                text: m.text.clone(),
                                                target_lang: self
                                                    .settings
                                                    .translate_target
                                                    .clone(),
                                                source_lang: source.to_string(),
                                                generation,
                                            });
                                        }
                                    }
                                }
                            }
                        }
                    }

                    if posting_restricted {
                        egui::Frame::none()
                            .fill(pal.bg_sidebar)
                            .inner_margin(Margin::symmetric(14.0, 18.0))
                            .stroke(Stroke::new(1.0_f32, pal.border))
                            .show(ui, |ui| {
                                ui.vertical_centered(|ui| {
                                    let notice = if self.settings.language == "English" {
                                        "Only group owners and deputies can send messages to this group"
                                    } else {
                                        "Chỉ trưởng/phó nhóm được gửi tin nhắn vào nhóm"
                                    };
                                    ui.label(RichText::new(notice).color(pal.text_secondary).size(14.0));
                                });
                            });
                    } else {
                    // 3. Optional Sticker Picker Drawer (animated height coordination)
                    if sticker_picker_t > 0.01 {
                        self.render_sticker_picker(ui, &thread_id, is_group, pal);
                    }

                    // 3b. Reply banner (quoted message preview above the composer)
                    if self.replying_to.is_some() {
                        let mut cancel = false;
                        let reply_banner = self.replying_to.as_ref().map(|q| {
                            let who = if q.is_outgoing {
                                "chính bạn".to_string()
                            } else if !q.sender.is_empty() && q.sender != "0" {
                                q.sender.clone()
                            } else {
                                thread_name.clone()
                            };
                            let preview = crate::chat::quote_preview_text(q);
                            let preview = if preview.trim().is_empty() {
                                truncate_chars(&q.text, 100).into_owned()
                            } else {
                                truncate_chars(&preview, 100).into_owned()
                            };
                            let thumb_fetch = if let Some(u) =
                                crate::gui::messages::photo_effective_url(q, &self.failed_stickers)
                            {
                                Some((crate::gui::thumb_cache_key(u), u.to_string()))
                            } else if let Some((sid, cid)) =
                                crate::gui::messages::is_sticker_message(q)
                            {
                                q.sticker_image_url()
                                    .map(|u| (format!("stk_{cid}_{sid}"), u))
                            } else {
                                None
                            };
                            let is_sticker = q.sticker_id.is_some()
                                || q.kind == crate::message_model::MessageKind::Sticker;
                            let is_media = thumb_fetch.is_some()
                                || is_sticker
                                || crate::gui::messages::is_zalo_photo_message(q);
                            (who, preview, thumb_fetch, is_media, is_sticker)
                        });
                        if let Some((who, preview, thumb_fetch, is_media, is_sticker)) =
                            reply_banner
                        {
                            if let Some((ref tkey, ref turl)) = thumb_fetch {
                                crate::gui::queue_sticker_fetch(
                                    &self.sticker_textures,
                                    &mut self.loading_stickers,
                                    &self.failed_stickers,
                                    tkey.clone(),
                                    turl.clone(),
                                );
                            }
                            egui::Frame::none()
                                .fill(pal.bg_elevated)
                                .inner_margin(Margin::symmetric(14.0, 6.0))
                                .stroke(Stroke::new(1.0_f32, pal.border))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        if is_media {
                                            let thumb_tex = thumb_fetch.as_ref().and_then(|(k, _)| {
                                                self.sticker_textures.get(k).filter(|tex| {
                                                    let [tw, th] = tex.size();
                                                    tw > 2 && th > 2
                                                })
                                            });
                                            if let Some(tex) = thumb_tex {
                                                ui.add(
                                                    egui::Image::new(tex)
                                                        .fit_to_exact_size(Vec2::splat(34.0))
                                                        .maintain_aspect_ratio(false)
                                                        .rounding(Rounding::same(5.0)),
                                                );
                                            } else {
                                                let (br, _) = ui.allocate_exact_size(
                                                    Vec2::splat(34.0),
                                                    Sense::hover(),
                                                );
                                                ui.painter().rect_filled(
                                                    br,
                                                    Rounding::same(5.0),
                                                    pal.bg_hover,
                                                );
                                                ui.painter().rect_stroke(
                                                    br,
                                                    Rounding::same(5.0),
                                                    Stroke::new(1.0_f32, pal.border),
                                                );
                                                draw_lucide_icon(
                                                    ui.painter(),
                                                    br.center(),
                                                    if is_sticker {
                                                        lucide::SMILE
                                                    } else {
                                                        lucide::IMAGE
                                                    },
                                                    15.0,
                                                    pal.text_secondary,
                                                );
                                            }
                                            ui.add_space(4.0);
                                        }
                                        ui.vertical(|ui| {
                                            ui.label(
                                                RichText::new(format!("Đang trả lời {who}"))
                                                    .size(12.0)
                                                    .color(pal.primary)
                                                    .strong(),
                                            );
                                            ui.label(
                                                RichText::new(preview)
                                                    .size(12.0)
                                                    .color(pal.text_muted),
                                            );
                                        });
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if ui
                                                    .small_button(lucide::X)
                                                    .on_hover_cursor(CursorIcon::PointingHand)
                                                    .on_hover_text("Hủy trả lời")
                                                    .clicked()
                                                {
                                                    cancel = true;
                                                }
                                            },
                                        );
                                    });
                                });
                        }
                        if cancel {
                            self.replying_to = None;
                        }
                    }
                    // text cũ; Enter = recall cũ + gửi mới (bên kia thấy thu hồi
                    // + tin mới, không phải edit liền mạch). Esc = hủy.
                    if self.editing_message.is_some() {
                        let mut cancel_edit = false;
                        if let Some(em) = &self.editing_message {
                            let old_preview: String =
                                truncate_chars(&em.old_text, 100).into_owned();
                            egui::Frame::none()
                                .fill(pal.bg_elevated)
                                .inner_margin(Margin::symmetric(14.0, 6.0))
                                .stroke(Stroke::new(1.0_f32, pal.primary))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.vertical(|ui| {
                                            ui.horizontal(|ui| {
                                                let (pen_r, _) = ui.allocate_exact_size(
                                                    Vec2::new(12.0, 12.0),
                                                    Sense::hover(),
                                                );
                                                draw_icon_pencil(
                                                    ui.painter(),
                                                    pen_r.center(),
                                                    11.5,
                                                    pal.primary,
                                                );
                                                ui.label(
                                                    RichText::new(
                                                        "Đang sửa tin nhắn (Enter để lưu — bên kia sẽ thấy thu hồi + tin mới)",
                                                    )
                                                    .size(12.0)
                                                    .color(pal.primary)
                                                    .strong(),
                                                );
                                            });
                                            ui.label(
                                                RichText::new(old_preview)
                                                    .size(12.0)
                                                    .color(pal.text_muted),
                                            );
                                        });
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if ui
                                                    .small_button(lucide::X)
                                                    .on_hover_cursor(CursorIcon::PointingHand)
                                                    .on_hover_text("Hủy sửa")
                                                    .clicked()
                                                {
                                                    cancel_edit = true;
                                                }
                                            },
                                        );
                                    });
                                });
                        }
                        if cancel_edit || (mention_candidates.is_empty() && ui.input(|i| i.key_pressed(Key::Escape))) {
                            if let Some(em) = self.editing_message.take() {
                                self.input_message = em.draft;
                                self.composer_focus_pending = true;
                            }
                        }
                    }
                    if self.voice_recorder.is_some() {
                        let mut voice_cancel = false;
                        let mut voice_send = false;
                        let elapsed_s = self
                            .voice_recorder
                            .as_ref()
                            .map(|r| r.elapsed().as_secs())
                            .unwrap_or(0);
                        let level = crate::media::mic_level_permille();
                        egui::Frame::none()
                            .fill(pal.danger.linear_multiply(0.1))
                            .inner_margin(Margin::symmetric(14.0, 6.0))
                            .rounding(Rounding::same(8.0))
                            .stroke(Stroke::new(1.0_f32, pal.danger.linear_multiply(0.4)))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("🔴")
                                            .size(14.0),
                                    );
                                    ui.label(
                                        RichText::new(format!(
                                            "Đang thu {:02}:{:02}",
                                            elapsed_s / 60,
                                            elapsed_s % 60
                                        ))
                                        .size(12.5)
                                        .color(pal.text_primary)
                                        .strong(),
                                    );
                                    // Meter đơn giản theo mic level (0..1000 permille).
                                    let bars = (level / 125).min(8) as usize;
                                    let meter: String = (0..8)
                                        .map(|i| if i < bars { '▮' } else { '▯' })
                                        .collect();
                                    ui.label(
                                        RichText::new(meter)
                                            .size(12.0)
                                            .color(pal.danger),
                                    );
                                    ui.with_layout(
                                        Layout::right_to_left(Align::Center),
                                        |ui| {
                                            if ui
                                                .button("Gửi thoại")
                                                .on_hover_cursor(CursorIcon::PointingHand)
                                                .clicked()
                                            {
                                                voice_send = true;
                                            }
                                            if ui
                                                .small_button(lucide::X)
                                                .on_hover_cursor(CursorIcon::PointingHand)
                                                .on_hover_text("Hủy ghi âm")
                                                .clicked()
                                            {
                                                voice_cancel = true;
                                            }
                                        },
                                    );
                                });
                            });
                        if voice_cancel {
                            if let Some(rec) = self.voice_recorder.take() {
                                rec.cancel();
                            }
                            self.show_toast("Đã hủy ghi âm");
                        }
                        if voice_send {
                            self.finish_voice_recording(&thread_id, is_group);
                        }
                        // Repaint liên tục để timer/meter chạy mượt khi đang thu.
                        ui.ctx().request_repaint_after(
                            std::time::Duration::from_millis(200),
                        );
                    }
                    // 3b-2. Live Typing Indicator Banner
                    if self.settings.show_typing_indicator {
                        if let Some((typing_who, until)) = self.typing_map.get(&thread_id) {
                            if *until > std::time::Instant::now() {
                                egui::Frame::none()
                                    .fill(pal.bg_elevated)
                                    .inner_margin(Margin::symmetric(14.0, 5.0))
                                    .rounding(Rounding::same(8.0))
                                    .stroke(Stroke::new(1.0_f32, pal.primary.linear_multiply(0.4)))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(format!("✍  {typing_who} đang soạn thảo…"))
                                                    .size(12.5)
                                                    .italics()
                                                    .color(pal.primary),
                                            );
                                        });
                                    });
                                ui.add_space(3.0);
                                ctx.request_repaint_after(std::time::Duration::from_millis(500));
                            }
                        }
                    }
                    // 3c. Pending attachment strip (`Ctrl+V` / `Shift+Insert`, drag-and-drop, pickers)
                    if is_clipboard_paste_triggered(ctx) && self.paste_clipboard_attachments(ctx) {
                        // Swallow the text Paste event so the composer does not also receive a file path.
                        ctx.input_mut(|i| {
                            i.events.retain(|e| !matches!(e, egui::Event::Paste(_)));
                        });
                    }
                    if !self.pending_attachments.is_empty() && ui.input(|i| i.key_pressed(Key::Escape)) {
                        self.pending_attachments.clear();
                    }
                    if !self.pending_attachments.is_empty() {
                        let mut remove_idx: Option<usize> = None;
                        let mut clear_all = false;
                        egui::Frame::none()
                            .fill(pal.bg_elevated)
                            .inner_margin(Margin::symmetric(14.0, 6.0))
                            .stroke(Stroke::new(1.0_f32, pal.primary.linear_multiply(0.55)))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "{} {} / {} tệp đính kèm — nhập chú thích rồi nhấn Enter để gửi",
                                            lucide::PAPERCLIP,
                                            self.pending_attachments.len(),
                                            super::attachments::MAX_PENDING_ATTACHMENTS
                                        ))
                                        .size(12.0)
                                        .color(pal.primary)
                                        .strong(),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .small_button(format!("{} Hủy tất cả", lucide::X))
                                            .on_hover_cursor(CursorIcon::PointingHand)
                                            .on_hover_text("Bỏ toàn bộ tệp đang chờ (Esc)")
                                            .clicked()
                                        {
                                            clear_all = true;
                                        }
                                    });
                                });
                                ui.add_space(4.0);
                                egui::ScrollArea::horizontal()
                                    .id_salt("pending_attachments_strip")
                                    .max_height(56.0)
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            for (idx, att) in self.pending_attachments.iter().enumerate() {
                                                let (tile, tile_resp) = ui.allocate_exact_size(
                                                    Vec2::new(52.0, 52.0),
                                                    Sense::click(),
                                                );
                                                let fname = att
                                                    .path
                                                    .file_name()
                                                    .map(|n| n.to_string_lossy().into_owned())
                                                    .unwrap_or_default();
                                                match &att.thumb {
                                                    Some(tex) => {
                                                        egui::Image::new(tex)
                                                            .fit_to_exact_size(tile.size())
                                                            .rounding(Rounding::same(6.0))
                                                            .paint_at(ui, tile);
                                                    }
                                                    None => {
                                                        let is_vid = super::attachments::is_video_path(&att.path);
                                                        let tile_bg = if is_vid {
                                                            if pal.is_dark {
                                                                Color32::from_rgb(30, 58, 95)
                                                            } else {
                                                                Color32::from_rgb(232, 241, 255)
                                                            }
                                                        } else {
                                                            pal.bg_hover
                                                        };
                                                        let icon_glyph = if is_vid {
                                                            lucide::FILM
                                                        } else {
                                                            lucide::FILE_TEXT
                                                        };
                                                        let icon_col = if is_vid {
                                                            pal.primary
                                                        } else {
                                                            pal.text_secondary
                                                        };
                                                        ui.painter().rect_filled(tile, Rounding::same(6.0), tile_bg);
                                                        draw_lucide_icon(
                                                            ui.painter(),
                                                            tile.center() - Vec2::new(0.0, 7.0),
                                                            icon_glyph,
                                                            18.0,
                                                            icon_col,
                                                        );
                                                        let lbl = if is_vid {
                                                            "VIDEO".to_string()
                                                        } else {
                                                            att.path
                                                                .extension()
                                                                .map(|e| e.to_string_lossy().to_uppercase())
                                                                .unwrap_or_default()
                                                        };
                                                        ui.painter().text(
                                                            tile.center() + Vec2::new(0.0, 13.0),
                                                            egui::Align2::CENTER_CENTER,
                                                            truncate_chars(&lbl, 5),
                                                            egui::FontId::proportional(10.0),
                                                            icon_col,
                                                        );
                                                    }
                                                }
                                                if tile_resp.hovered() {
                                                    let badge = tile.right_top() + Vec2::new(-8.0, 8.0);
                                                    ui.painter().circle_filled(badge, 7.0, pal.bg_sidebar);
                                                    draw_lucide_icon(ui.painter(), badge, lucide::X, 10.0, pal.text_primary);
                                                }
                                                let hover_text = match att.dims {
                                                    Some((w, h)) => format!("{fname} · {w}×{h} px — bấm để bỏ"),
                                                    None if super::attachments::is_video_path(&att.path) => {
                                                        format!("{fname} (Gửi dạng Video) — bấm để bỏ")
                                                    }
                                                    None => format!("{fname} — bấm để bỏ"),
                                                };
                                                if tile_resp
                                                    .on_hover_cursor(CursorIcon::PointingHand)
                                                    .on_hover_text(hover_text)
                                                    .clicked()
                                                {
                                                    remove_idx = Some(idx);
                                                }
                                            }
                                        });
                                    });
                            });
                        if clear_all {
                            self.pending_attachments.clear();
                        } else if let Some(idx) = remove_idx {
                            self.pending_attachments.remove(idx);
                        }
                    }

                    let thread_sched: Vec<crate::scheduler::ScheduledMessage> = self
                        .scheduled_items
                        .iter()
                        .filter(|s| s.thread_id == thread_id)
                        .cloned()
                        .collect();
                    if let Some(next_sched) = thread_sched.first() {
                        let mut open_sched_mgr = false;
                        let mut cancel_sched_id: Option<i64> = None;
                        egui::Frame::none()
                            .fill(pal.bg_elevated)
                            .inner_margin(Margin::symmetric(14.0, 5.0))
                            .stroke(Stroke::new(1.0_f32, pal.border))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "🕒 Hẹn giờ gửi ({}) · Tiếp theo lúc {}: \"{}\"",
                                            thread_sched.len(),
                                            crate::scheduler::format_schedule_time(
                                                next_sched.deliver_at
                                            ),
                                            truncate_chars(&next_sched.text, 36)
                                        ))
                                        .size(11.6)
                                        .color(pal.primary_hover)
                                        .strong(),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui.small_button("Hủy").clicked() {
                                            cancel_sched_id = Some(next_sched.id);
                                        }
                                        if ui.small_button("Quản lý").clicked() {
                                            open_sched_mgr = true;
                                        }
                                    });
                                });
                            });
                        if let Some(cid) = cancel_sched_id {
                            let db = crate::store::db_path_for_account(&self.user_uin);
                            let cancel_res =
                                crate::scheduler::cancel_scheduled_message_detailed(&db, cid);
                            self.refresh_scheduled_items();
                            match cancel_res {
                                Ok(crate::scheduler::CancelScheduledOutcome::Cancelled(_)) => {
                                    self.show_toast("Đã hủy tin nhắn hẹn giờ")
                                }
                                Ok(
                                    crate::scheduler::CancelScheduledOutcome::AlreadyInFlightOrSent,
                                ) => self.show_toast(
                                    "⚠️ Tin nhắn hẹn giờ đang được gửi hoặc đã gửi, không thể hủy",
                                ),
                                Ok(
                                    crate::scheduler::CancelScheduledOutcome::NotFound
                                    | crate::scheduler::CancelScheduledOutcome::Disallowed(_),
                                ) => self.show_toast("ℹ️ Tin nhắn hẹn giờ không còn trong hàng chờ"),
                                Err(e) => {
                                    self.show_toast(format!("⚠️ Lỗi hủy tin nhắn hẹn giờ: {e}"))
                                }
                            }
                        }
                        if open_sched_mgr {
                            self.schedule_modal_open = true;
                        }
                    }

                    // 4. Bottom Message Composer Bar — Zalo PC 2-row style (Toolbar strip + Full-width Input & Send)
                    let comp_outer_w = ui.available_width();
                    let composer_frame = egui::Frame::none()
                        .fill(pal.bg_sidebar)
                        .inner_margin(Margin::symmetric(14.0, 10.0))
                        .stroke(Stroke::new(1.0_f32, pal.border))
                        .show(ui, |ui| {
                            let comp_inner_w = (comp_outer_w - 28.0).max(140.0);
                            ui.set_width(comp_inner_w);
                            ui.set_max_width(comp_inner_w);

                            let screen = ui.ctx().screen_rect();
                            let drop_split_y = (screen.bottom() - 135.0).max(screen.top() + 120.0);
                            let (has_hovered_files, hovered_has_video, drag_ptr, dropped) =
                                ui.ctx().input(|i| {
                                    let hov = !i.raw.hovered_files.is_empty();
                                    let has_vid = i.raw.hovered_files.iter().any(|hf| {
                                        hf.path
                                            .as_deref()
                                            .is_some_and(super::attachments::is_video_path)
                                    });
                                    let ptr = i.pointer.hover_pos().or(i.pointer.interact_pos());
                                    let drops: Vec<std::path::PathBuf> = i
                                        .raw
                                        .dropped_files
                                        .iter()
                                        .filter_map(|df| df.path.clone())
                                        .collect();
                                    (hov, has_vid, ptr, drops)
                                });

                            let live_drag_ptr: Option<Pos2> =
                                if has_hovered_files || !dropped.is_empty() {
                                    #[cfg(windows)]
                                    let win_pt =
                                        super::win32_frameless::get_cursor_pos().and_then(
                                            |(cx, cy)| {
                                                let ppp = ui.ctx().pixels_per_point().max(0.5);
                                                let inner =
                                                    ui.ctx().input(|i| i.viewport().inner_rect)?;
                                                Some(Pos2::new(
                                                    cx as f32 / ppp - inner.left(),
                                                    cy as f32 / ppp - inner.top(),
                                                ))
                                            },
                                        );
                                    #[cfg(not(windows))]
                                    let win_pt: Option<Pos2> = None;
                                    win_pt.or(drag_ptr)
                                } else {
                                    drag_ptr
                                };

                            if has_hovered_files {
                                ui.ctx().request_repaint();
                                let area_left = (screen.left() + 64.0).min(screen.right() - 120.0);
                                let area_top = screen.top() + 36.0;
                                let area_w = (screen.right() - area_left - 8.0).max(120.0);
                                let quick_h = (drop_split_y - area_top - 6.0).max(80.0);
                                let prev_h = (screen.bottom() - drop_split_y - 10.0).max(70.0);
                                let in_quick = live_drag_ptr.map_or(true, |p| p.y < drop_split_y);
                                let overlay_bg = if pal.is_dark {
                                    Color32::from_rgba_unmultiplied(24, 28, 35, 228)
                                } else {
                                    Color32::from_rgba_unmultiplied(244, 247, 252, 232)
                                };
                                let active_bg = if pal.is_dark {
                                    Color32::from_rgba_unmultiplied(30, 58, 95, 236)
                                } else {
                                    Color32::from_rgba_unmultiplied(228, 240, 255, 242)
                                };
                                egui::Area::new(Id::new("chat_drag_drop_overlay"))
                                    .order(egui::Order::Foreground)
                                    .fixed_pos(Pos2::new(area_left, area_top))
                                    .show(ui.ctx(), |ui| {
                                        ui.set_width(area_w);
                                        ui.spacing_mut().item_spacing = Vec2::new(0.0, 6.0);
                                        let quick_stroke = Stroke::new(
                                            1.5_f32,
                                            if in_quick { pal.primary } else { pal.border },
                                        );
                                        egui::Frame::none()
                                            .fill(if in_quick { active_bg } else { overlay_bg })
                                            .stroke(quick_stroke)
                                            .rounding(Rounding::same(10.0))
                                            .show(ui, |ui| {
                                                ui.set_min_size(Vec2::new(area_w, quick_h));
                                                ui.centered_and_justified(|ui| {
                                                    ui.vertical_centered(|ui| {
                                                        ui.add_space((quick_h * 0.38).max(16.0));
                                                        ui.label(
                                                            RichText::new("Gửi nhanh")
                                                                .size(16.0)
                                                                .color(pal.primary)
                                                                .strong(),
                                                        );
                                                        ui.add_space(4.0);
                                                        ui.label(
                                                            RichText::new(
                                                                "Thả Ảnh, Video hoặc File vào đây để gửi nhanh",
                                                            )
                                                            .size(13.0)
                                                            .color(pal.text_secondary),
                                                        );
                                                        if hovered_has_video {
                                                            ui.add_space(4.0);
                                                            ui.label(
                                                                RichText::new(
                                                                    "Video sẽ được gửi dạng Video phát trực tiếp",
                                                                )
                                                                .size(12.0)
                                                                .color(pal.primary),
                                                            );
                                                        }
                                                    });
                                                });
                                            });
                                        let prev_stroke = Stroke::new(
                                            1.5_f32,
                                            if !in_quick { pal.primary } else { pal.border },
                                        );
                                        egui::Frame::none()
                                            .fill(if !in_quick { active_bg } else { overlay_bg })
                                            .stroke(prev_stroke)
                                            .rounding(Rounding::same(10.0))
                                            .show(ui, |ui| {
                                                ui.set_min_size(Vec2::new(area_w, prev_h));
                                                ui.centered_and_justified(|ui| {
                                                    ui.vertical_centered(|ui| {
                                                        ui.add_space((prev_h * 0.25).max(10.0));
                                                        ui.label(
                                                            RichText::new("Xem trước khi gửi")
                                                                .size(15.0)
                                                                .color(pal.text_primary)
                                                                .strong(),
                                                        );
                                                        ui.add_space(3.0);
                                                        ui.label(
                                                            RichText::new(
                                                                "Thả Ảnh, Video hoặc File vào đây để xem lại trước khi gửi",
                                                            )
                                                            .size(12.5)
                                                            .color(pal.text_secondary),
                                                        );
                                                    });
                                                });
                                            });
                                    });
                            }

                            if !dropped.is_empty() {
                                let quick_send = live_drag_ptr.map_or(true, |p| p.y < drop_split_y);
                                if quick_send {
                                    let active_tid = self
                                        .threads
                                        .get(self.selected_thread_index)
                                        .map(|t| (t.id.clone(), t.is_group));
                                    if let (Some((tid, is_grp)), Some(tx)) =
                                        (active_tid, WORKER_TX.get())
                                    {
                                        let _ = tx.send(WorkerCmd::SendAttachments {
                                            to_id: tid,
                                            is_group: is_grp,
                                            paths: dropped,
                                            caption: String::new(),
                                            original_hd: self.send_hd_original,
                                        });
                                        self.show_toast("Đang tải lên và gửi nhanh…");
                                    }
                                } else if let Some(tx) = WORKER_TX.get() {
                                    let _ = tx.send(WorkerCmd::PrepareAttachments { paths: dropped });
                                }
                            }

                            let is_ime_busy = self.ime_is_cjk && (self.ime_active || self.ime_just_committed);
                            let trigger_screenshot_hotkey = ui.input(|i| {
                                (i.modifiers.alt && i.key_pressed(Key::A))
                                    || ((i.modifiers.command || i.modifiers.ctrl) && i.modifiers.shift && i.key_pressed(Key::A))
                                    || ((i.modifiers.command || i.modifiers.ctrl) && i.modifiers.shift && i.key_pressed(Key::X))
                            });
                            if trigger_screenshot_hotkey {
                                if let Some(tx) = WORKER_TX.get() {
                                    let _ = tx.send(WorkerCmd::TriggerScreenshot);
                                    self.show_toast("Đang bật chế độ chụp màn hình… Kéo chuột để chọn vùng cần chụp");
                                }
                            }
                            let is_cmd_enter_mode = self.settings.send_message_key == "cmd_enter";
                            let composer_has_focus =
                                ui.memory(|m| m.has_focus(composer_id));
                            let (send_via_enter, insert_newline_via_enter) = ui.input(|i| {
                                let ent = composer_has_focus
                                    && i.key_pressed(Key::Enter)
                                    && !is_ime_busy;
                                let cmd_or_ctrl = i.modifiers.command || i.modifiers.ctrl;
                                if is_cmd_enter_mode {
                                    (ent && cmd_or_ctrl, ent && !cmd_or_ctrl)
                                } else {
                                    (ent && !i.modifiers.shift, ent && i.modifiers.shift)
                                }
                            });
                            if send_via_enter || insert_newline_via_enter {
                                ui.input_mut(|i| {
                                    i.events.retain(|ev| {
                                        !matches!(
                                            ev,
                                            egui::Event::Key {
                                                key: Key::Enter,
                                                pressed: true,
                                                ..
                                            }
                                        ) && !matches!(
                                            ev,
                                            egui::Event::Text(t)
                                                if t == "\n" || t == "\r" || t == "\r\n"
                                        )
                                    });
                                });
                            }

                            // Row 1: Zalo PC Icon Toolbar Strip (never crowds the text box)
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;

                                let (stk_rect, stk_resp) = ui.allocate_exact_size(
                                    Vec2::new(30.0, 28.0),
                                    Sense::click(),
                                );
                                if self.sticker_picker_open || stk_resp.hovered() {
                                    ui.painter().rect_filled(
                                        stk_rect,
                                        Rounding::same(6.0),
                                        pal.bg_hover,
                                    );
                                }
                                draw_icon_sticker(
                                    ui.painter(),
                                    stk_rect.center(),
                                    17.0,
                                    if self.sticker_picker_open || stk_resp.hovered() {
                                        Color32::from_rgb(251, 191, 36)
                                    } else {
                                        pal.text_secondary
                                    },
                                );
                                if stk_resp
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text("Nhãn dán (Sticker)")
                                    .clicked()
                                {
                                    self.sticker_picker_open = !self.sticker_picker_open;
                                }

                                let (img_rect, img_resp) = ui.allocate_exact_size(
                                    Vec2::new(30.0, 28.0),
                                    Sense::click(),
                                );
                                if img_resp.hovered() {
                                    ui.painter().rect_filled(
                                        img_rect,
                                        Rounding::same(6.0),
                                        pal.bg_hover,
                                    );
                                }
                                draw_icon_image(
                                    ui.painter(),
                                    img_rect.center(),
                                    17.0,
                                    if img_resp.hovered() {
                                        pal.accent_online
                                    } else {
                                        pal.text_secondary
                                    },
                                );
                                if img_resp
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text("Gửi hình ảnh (chọn được nhiều ảnh)")
                                    .clicked()
                                {
                                    if let Some(tx) = WORKER_TX.get() {
                                        let _ = tx.send(WorkerCmd::PickAttachments {
                                            mode: super::attachments::PickMode::Images,
                                        });
                                    }
                                }

                                let hd_active = self.send_hd_original;
                                let (hd_rect, hd_resp) = ui.allocate_exact_size(
                                    Vec2::new(30.0, 28.0),
                                    Sense::click(),
                                );
                                let hd_bg = if hd_active {
                                    if hd_resp.hovered() {
                                        pal.primary_hover
                                    } else {
                                        pal.primary
                                    }
                                } else if hd_resp.hovered() {
                                    pal.bg_hover
                                } else {
                                    pal.bg_input
                                };
                                let hd_text_col = if hd_active {
                                    Color32::WHITE
                                } else {
                                    pal.text_secondary
                                };
                                ui.painter().rect_filled(
                                    hd_rect,
                                    Rounding::same(6.0),
                                    hd_bg,
                                );
                                if !hd_active {
                                    ui.painter().rect_stroke(
                                        hd_rect,
                                        Rounding::same(6.0),
                                        Stroke::new(1.0_f32, pal.border),
                                    );
                                }
                                ui.painter().text(
                                    hd_rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    "HD",
                                    FontId::proportional(11.0),
                                    hd_text_col,
                                );
                                let hd_tooltip = if hd_active {
                                    "Chế độ gửi ảnh gốc Original / HD: ĐANG BẬT (Ảnh không bị nén, giữ nguyên 100% chất lượng)"
                                } else {
                                    "Chế độ gửi ảnh gốc Original / HD: Đang TẮT (Bấm để bật gửi ảnh chất lượng cao không nén)"
                                };
                                if hd_resp
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text(hd_tooltip)
                                    .clicked()
                                {
                                    self.send_hd_original = !self.send_hd_original;
                                    let msg = if self.send_hd_original {
                                        "Đã BẬT gửi ảnh gốc Original / HD (không nén)"
                                    } else {
                                        "Đã TẮT gửi ảnh gốc Original (chế độ thường)"
                                    };
                                    self.show_toast(msg.to_string());
                                }

                                let (att_rect, att_resp) = ui.allocate_exact_size(
                                    Vec2::new(30.0, 28.0),
                                    Sense::click(),
                                );
                                if att_resp.hovered() {
                                    ui.painter().rect_filled(
                                        att_rect,
                                        Rounding::same(6.0),
                                        pal.bg_hover,
                                    );
                                }
                                draw_icon_attachment(
                                    ui.painter(),
                                    att_rect.center(),
                                    16.5,
                                    if att_resp.hovered() {
                                        pal.primary_hover
                                    } else {
                                        pal.text_secondary
                                    },
                                );
                                let attach_menu_id = ui.make_persistent_id("composer_attach_menu");
                                let att_resp = att_resp
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text("Đính kèm File / Thư mục");
                                if att_resp.clicked() {
                                    ui.memory_mut(|m| m.toggle_popup(attach_menu_id));
                                }
                                let mut pick_mode: Option<super::attachments::PickMode> = None;
                                egui::popup::popup_above_or_below_widget(
                                    ui,
                                    attach_menu_id,
                                    &att_resp,
                                    egui::AboveOrBelow::Above,
                                    egui::PopupCloseBehavior::CloseOnClick,
                                    |ui| {
                                        ui.set_min_width(170.0);
                                        if ui
                                            .button(format!("{}  Chọn File", lucide::FILE_TEXT))
                                            .clicked()
                                        {
                                            pick_mode = Some(super::attachments::PickMode::Files);
                                        }
                                        if ui
                                            .button(format!("{}  Chọn Thư mục", lucide::FOLDER_OPEN))
                                            .clicked()
                                        {
                                            pick_mode = Some(super::attachments::PickMode::Folder);
                                        }
                                    },
                                );
                                if let Some(mode) = pick_mode {
                                    if let Some(tx) = WORKER_TX.get() {
                                        let _ = tx.send(WorkerCmd::PickAttachments { mode });
                                    }
                                }

                                let (cam_rect, cam_resp) = ui.allocate_exact_size(
                                    Vec2::new(30.0, 28.0),
                                    Sense::click(),
                                );
                                if cam_resp.hovered() {
                                    ui.painter().rect_filled(
                                        cam_rect,
                                        Rounding::same(6.0),
                                        pal.bg_hover,
                                    );
                                }
                                draw_icon_camera(
                                    ui.painter(),
                                    cam_rect.center(),
                                    17.0,
                                    if cam_resp.hovered() {
                                        pal.primary_hover
                                    } else {
                                        pal.text_secondary
                                    },
                                );
                                if cam_resp
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text("Chụp ảnh màn hình (Alt+A hoặc click)")
                                    .clicked()
                                {
                                    if let Some(tx) = WORKER_TX.get() {
                                        let _ = tx.send(WorkerCmd::TriggerScreenshot);
                                        self.show_toast("Đang bật chế độ chụp màn hình… Kéo chuột để chọn vùng cần chụp");
                                    }
                                }

                                let (mic_rect, mic_resp) = ui.allocate_exact_size(
                                    Vec2::new(30.0, 28.0),
                                    Sense::click(),
                                );
                                let mic_active = self.voice_recorder.is_some();
                                if mic_resp.hovered() || mic_active {
                                    ui.painter().rect_filled(
                                        mic_rect,
                                        Rounding::same(6.0),
                                        if mic_active {
                                            pal.danger.linear_multiply(0.2)
                                        } else {
                                            pal.bg_hover
                                        },
                                    );
                                }
                                draw_icon_mic(
                                    ui.painter(),
                                    mic_rect.center(),
                                    17.0,
                                    if mic_active {
                                        pal.danger
                                    } else if mic_resp.hovered() {
                                        pal.primary_hover
                                    } else {
                                        pal.text_secondary
                                    },
                                );
                                if mic_resp
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text(if mic_active {
                                        "Đang thu — bấm để dừng và gửi"
                                    } else {
                                        "Ghi âm tin nhắn thoại"
                                    })
                                    .clicked()
                                {
                                    if mic_active {
                                        self.finish_voice_recording(&thread_id, is_group);
                                    } else {
                                        self.toggle_voice_recording();
                                    }
                                }

                                let (sched_rect, sched_resp) = ui.allocate_exact_size(
                                    Vec2::new(30.0, 28.0),
                                    Sense::click(),
                                );
                                if self.schedule_modal_open || sched_resp.hovered() {
                                    ui.painter().rect_filled(
                                        sched_rect,
                                        Rounding::same(6.0),
                                        pal.bg_hover,
                                    );
                                }
                                draw_icon_clock(
                                    ui.painter(),
                                    sched_rect.center(),
                                    16.5,
                                    if self.schedule_modal_open || sched_resp.hovered() {
                                        pal.primary_hover
                                    } else {
                                        pal.text_secondary
                                    },
                                );
                                if sched_resp
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text("Hẹn giờ gửi tin nhắn & Nhắc hẹn")
                                    .clicked()
                                {
                                    self.schedule_modal_open = !self.schedule_modal_open;
                                }
                            });

                            ui.add_space(8.0);

                            // Row 2: Full-width Input Box + Right-locked Send Button
                            egui::Frame::none()
                                .fill(pal.bg_input)
                                .rounding(Rounding::same(10.0))
                                .stroke(Stroke::new(
                                    1.0_f32,
                                    if composer_has_focus {
                                        pal.primary
                                    } else {
                                        pal.border
                                    },
                                ))
                                .inner_margin(Margin::symmetric(12.0, 5.0))
                                .show(ui, |ui| {
                                    let row_inner_w = (comp_inner_w - 24.0).max(110.0);
                                    ui.set_width(row_inner_w);
                                    ui.set_max_width(row_inner_w);

                                    let mut send_clicked = false;
                                    let mut send_selected_sticker: Option<
                                        crate::chat::StickerItem,
                                    > = None;

                                    let response = ui
                                        .horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 8.0;

                                            let send_btn_w =
                                                if central_rect.width() < 420.0 { 46.0 } else { 68.0 };
                                            let input_w = (row_inner_w - send_btn_w - 16.0).max(60.0);
                                            let chars_per_row = (input_w / 7.5).max(12.0) as usize;
                                            let vis_lines = self
                                                .input_message
                                                .split('\n')
                                                .map(|seg| {
                                                    seg.chars().count().div_ceil(chars_per_row).max(1)
                                                })
                                                .sum::<usize>()
                                                .clamp(1, 5);
                                            let box_h = if vis_lines <= 1 {
                                                38.0
                                            } else {
                                                18.0 + (vis_lines as f32 * 20.0)
                                            };
                                            let hint_str = format!(
                                                "Nhập @, tin nhắn tới {}",
                                                truncate_chars(&thread_name, 26)
                                            );
                                            let hide_vi_preedit_sel = self.ime_active && !self.ime_is_cjk;
                                            let resp = ui.scope(|ui| {
                                                if hide_vi_preedit_sel {
                                                    ui.visuals_mut().selection.bg_fill = Color32::TRANSPARENT;
                                                    ui.visuals_mut().selection.stroke = Stroke::NONE;
                                                }
                                                if vis_lines <= 1 {
                                                ui.add(
                                                    egui::TextEdit::multiline(&mut self.input_message)
                                                        .id(composer_id)
                                                        .desired_rows(1)
                                                        .frame(false)
                                                        .hint_text(hint_str)
                                                        .margin(Margin::symmetric(4.0, 9.0))
                                                        .desired_width((input_w - 12.0).max(40.0)),
                                                )
                                            } else {
                                                ui.allocate_ui_with_layout(
                                                    Vec2::new(input_w, box_h),
                                                    Layout::top_down(Align::Min),
                                                    |ui| {
                                                        ui.set_min_size(Vec2::new(input_w, box_h));
                                                        ui.set_max_size(Vec2::new(input_w, box_h));
                                                        egui::ScrollArea::vertical()
                                                            .id_salt((
                                                                "composer_fixed_scroll",
                                                                &thread_id,
                                                            ))
                                                            .max_width(input_w)
                                                            .max_height(box_h)
                                                            .auto_shrink([false, false])
                                                            .stick_to_bottom(true)
                                                            .show(ui, |ui| {
                                                                ui.add(
                                                                    egui::TextEdit::multiline(
                                                                        &mut self.input_message,
                                                                    )
                                                                    .id(composer_id)
                                                                    .desired_rows(vis_lines)
                                                                    .frame(false)
                                                                    .hint_text(hint_str)
                                                                    .margin(Margin::symmetric(
                                                                        4.0,
                                                                        6.0,
                                                                    ))
                                                                    .desired_width(
                                                                        (input_w - 12.0).max(40.0),
                                                                    ),
                                                                )
                                                            })
                                                            .inner
                                                    },
                                                )
                                                .inner
                                            }
                                            }).inner;
                                            if resp.changed()
                                                && !self.input_message.trim().is_empty()
                                                && !self.settings.block_typing
                                            {
                                                let should_emit = self
                                                    .last_typing_sent_at
                                                    .as_ref()
                                                    .map(|(last_tid, t)| {
                                                        last_tid != &thread_id
                                                            || t.elapsed()
                                                                >= std::time::Duration::from_millis(
                                                                    3200,
                                                                )
                                                    })
                                                    .unwrap_or(true);
                                                if should_emit {
                                                    self.last_typing_sent_at = Some((
                                                        thread_id.clone(),
                                                        std::time::Instant::now(),
                                                    ));
                                                    if let Some(tx) = WORKER_TX.get() {
                                                        let _ = tx.send(WorkerCmd::SendTyping {
                                                            thread_id: thread_id.clone(),
                                                            is_group,
                                                        });
                                                    }
                                                }
                                            }

                                            // Right-locked Send Button (never overflows `row_inner_w`)
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    let can_send = !self
                                                        .input_message
                                                        .trim()
                                                        .is_empty()
                                                        || !self.pending_attachments.is_empty();
                                                    let (send_rect, send_resp) = ui
                                                        .allocate_exact_size(
                                                            Vec2::new(send_btn_w, 32.0),
                                                            Sense::click(),
                                                        );
                                                    if send_resp.secondary_clicked() {
                                                        self.schedule_modal_open = true;
                                                    }
                                                    let send_bg = if !can_send {
                                                        pal.primary.linear_multiply(0.42)
                                                    } else if send_resp.hovered() {
                                                        pal.primary_hover
                                                    } else {
                                                        pal.primary
                                                    };
                                                    ui.painter().rect_filled(
                                                        send_rect,
                                                        Rounding::same(16.0),
                                                        send_bg,
                                                    );
                                                    if !is_narrow_w {
                                                        ui.painter().text(
                                                            Pos2::new(
                                                                send_rect.left() + 14.0,
                                                                send_rect.center().y,
                                                            ),
                                                            egui::Align2::LEFT_CENTER,
                                                            "Gửi",
                                                            FontId::proportional(13.0),
                                                            Color32::WHITE,
                                                        );
                                                        draw_icon_send(
                                                            ui.painter(),
                                                            Pos2::new(
                                                                send_rect.right() - 16.0,
                                                                send_rect.center().y,
                                                            ),
                                                            13.5,
                                                            Color32::WHITE,
                                                        );
                                                    } else {
                                                        draw_icon_send(
                                                            ui.painter(),
                                                            send_rect.center(),
                                                            15.5,
                                                            Color32::WHITE,
                                                        );
                                                    }
                                                    send_clicked = send_resp
                                                        .on_hover_cursor(if can_send {
                                                            CursorIcon::PointingHand
                                                        } else {
                                                            CursorIcon::Default
                                                        })
                                                        .clicked();
                                                },
                                            );
                                            resp
                                        })
                                        .inner;

                                    if is_ime_busy && response.lost_focus() {
                                        response.request_focus();
                                    }
                                    if insert_newline_via_enter
                                        && (response.has_focus() || response.lost_focus())
                                    {
                                        if let Some(mut st) =
                                            egui::TextEdit::load_state(ui.ctx(), composer_id)
                                        {
                                            let char_idx = st
                                                .cursor
                                                .char_range()
                                                .map(|r| r.primary.index)
                                                .unwrap_or_else(|| {
                                                    self.input_message.chars().count()
                                                });
                                            let byte_idx = self
                                                .input_message
                                                .char_indices()
                                                .nth(char_idx)
                                                .map(|(i, _)| i)
                                                .unwrap_or(self.input_message.len());
                                            self.input_message.insert(byte_idx, '\n');
                                            let next_c = egui::text::CCursor::new(char_idx + 1);
                                            st.cursor.set_char_range(Some(
                                                egui::text::CCursorRange::one(next_c),
                                            ));
                                            st.store(ui.ctx(), composer_id);
                                        } else {
                                            self.input_message.push('\n');
                                        }
                                        response.request_focus();
                                    }
                                    if response.changed() {
                                        ensure_cjk_font(
                                            ui.ctx(),
                                            std::iter::once(self.input_message.as_str()),
                                        );
                                    }
                                    if self.composer_focus_pending {
                                        response.request_focus();
                                        self.composer_focus_pending = false;
                                    }
                                    response.context_menu(|ui| {
                                        style_context_menu(ui, pal, 234.0);
                                        if context_menu_item(
                                            ui,
                                            Some(lucide::IMAGE),
                                            "Dán ảnh / tệp từ Clipboard (Ctrl+V)",
                                            pal,
                                            false,
                                        )
                                        .clicked()
                                        {
                                            ui.close_menu();
                                            if !self.paste_clipboard_attachments(ctx) {
                                                self.show_toast(
                                                    "Không tìm thấy hình ảnh hoặc tệp nào trong Clipboard",
                                                );
                                            }
                                        }
                                    });

                                    let mut chosen_mention = None;
                                    if !mention_candidates.is_empty() && response.has_focus() {
                                        let len = mention_candidates.len();
                                        if self.composer_mention_selected >= len {
                                            self.composer_mention_selected = 0;
                                        }
                                        if ui.input(|i| i.key_pressed(Key::ArrowUp)) {
                                            self.composer_mention_selected =
                                                (self.composer_mention_selected + len - 1) % len;
                                        } else if ui.input(|i| i.key_pressed(Key::ArrowDown)) {
                                            self.composer_mention_selected =
                                                (self.composer_mention_selected + 1) % len;
                                        } else if ui.input(|i| i.key_pressed(Key::Escape)) {
                                            if let Some((_, ref q)) = active_mention_info {
                                                self.dismissed_mention_suggest_for = q.clone();
                                            }
                                        } else if ui.input(|i| i.key_pressed(Key::Tab))
                                            || (send_via_enter
                                                && !is_ime_busy
                                                && (response.has_focus() || response.lost_focus()))
                                        {
                                            if let Some(cand) =
                                                mention_candidates.get(self.composer_mention_selected)
                                            {
                                                chosen_mention = Some(cand.name.clone());
                                            }
                                        }
                                    } else if !contextual_stickers.is_empty() && response.has_focus() {
                                        let len = contextual_stickers.len();
                                        if ui.input(|i| i.key_pressed(Key::ArrowUp)) {
                                            self.composer_sticker_selected = Some(0);
                                        } else if let Some(sel) = self.composer_sticker_selected {
                                            if ui.input(|i| i.key_pressed(Key::ArrowRight)) {
                                                self.composer_sticker_selected =
                                                    Some((sel + 1) % len);
                                            } else if ui.input(|i| i.key_pressed(Key::ArrowLeft)) {
                                                self.composer_sticker_selected =
                                                    Some((sel + len - 1) % len);
                                            } else if ui.input(|i| i.key_pressed(Key::ArrowDown)) {
                                                self.composer_sticker_selected = None;
                                            }
                                        }
                                    } else {
                                        self.composer_sticker_selected = None;
                                    }

                                    if let Some(ref m_name) = chosen_mention {
                                        if let Some((new_text, new_cursor_char)) =
                                            replace_active_mention_in_text(
                                                &self.input_message,
                                                composer_cursor_char,
                                                m_name,
                                            )
                                        {
                                            self.input_message = new_text;
                                            if let Some(mut st) =
                                                egui::TextEdit::load_state(ui.ctx(), composer_id)
                                            {
                                                let cc = egui::text::CCursor::new(new_cursor_char);
                                                st.cursor.set_char_range(Some(
                                                    egui::text::CCursorRange::one(cc),
                                                ));
                                                st.store(ui.ctx(), composer_id);
                                            }
                                            self.composer_mention_selected = 0;
                                            self.dismissed_mention_suggest_for.clear();
                                            response.request_focus();
                                        }
                                    }

                                    let is_ime_busy = self.ime_is_cjk && (self.ime_active || self.ime_just_committed);
                                    if is_ime_busy && response.lost_focus() {
                                        response.request_focus();
                                    }

                                    let enter_pressed = chosen_mention.is_none()
                                        && (response.lost_focus()
                                            || response.has_focus())
                                        && send_via_enter
                                        && !is_ime_busy;
                                    if enter_pressed {
                                        if let Some(sel) = self.composer_sticker_selected {
                                            if let Some(st) = contextual_stickers.get(sel) {
                                                send_selected_sticker = Some(st.clone());
                                            }
                                        }
                                    }
                                    let can_send = !self.input_message.trim().is_empty()
                                        || !self.pending_attachments.is_empty();

                                    if let Some(chosen) = send_selected_sticker {
                                        self.input_message.clear();
                                        self.dismissed_sticker_suggest_for.clear();
                                        self.composer_sticker_selected = None;
                                        response.request_focus();
                                        if let Some(tx) = WORKER_TX.get() {
                                            let _ = tx.send(WorkerCmd::SendSticker {
                                                to_id: thread_id.clone(),
                                                sticker_id: chosen.sticker_id,
                                                cate_id: chosen.cate_id,
                                                sticker_type: chosen.sticker_type,
                                                is_group,
                                            });
                                        }
                                    } else if (send_clicked || enter_pressed)
                                        && !self.pending_attachments.is_empty()
                                    {
                                        let paths: Vec<std::path::PathBuf> = self
                                            .pending_attachments
                                            .drain(..)
                                            .map(|a| a.path)
                                            .collect();
                                        let cap = self.input_message.trim().to_string();
                                        self.input_message.clear();
                                        self.dismissed_sticker_suggest_for.clear();
                                        self.composer_sticker_selected = None;
                                        response.request_focus();
                                        if let Some(tx) = WORKER_TX.get() {
                                            let _ = tx.send(WorkerCmd::SendAttachments {
                                                to_id: thread_id.clone(),
                                                is_group,
                                                paths,
                                                caption: cap,
                                                original_hd: self.send_hd_original,
                                            });
                                        }
                                    } else if (send_clicked || enter_pressed) && can_send {
                                        let text = self.input_message.trim().to_string();
                                        self.input_message.clear();
                                        self.dismissed_sticker_suggest_for.clear();
                                        self.composer_sticker_selected = None;
                                        response.request_focus();
                                        // WaveA3: đang sửa → recall cũ + gửi mới.
                                        // Hết hạn/khác text rỗng → hủy sửa, gửi như thường.
                                        let editing = self.editing_message.take();
                                        let quoted = self.replying_to.take();
                                        if let Some(tx) = WORKER_TX.get() {
                                            if let Some(em) = editing {
                                                if em.thread_id == thread_id && text != em.old_text && !text.is_empty() {
                                                    let old_msg = self
                                                        .threads
                                                        .iter()
                                                        .find(|t| t.id == em.thread_id)
                                                        .and_then(|t| {
                                                            t.messages.iter().find(|m| {
                                                                m.id == em.msg_id
                                                            })
                                                        })
                                                        .cloned()
                                                        .unwrap_or(crate::chat::ChatMessage {
                                                            id: em.msg_id.clone(),
                                                            text: em.old_text.clone(),
                                                            ts: em.msg_ts,
                                                            is_outgoing: true,
                                                            ..Default::default()
                                                        });
                                                    let _ = tx.send(WorkerCmd::EditMessageCommit {
                                                        to_id: thread_id.clone(),
                                                        is_group: em.is_group,
                                                        old_msg,
                                                        new_text: text,
                                                    });
                                                    self.show_toast("⏳ Đang lưu sửa đổi… (bên kia thấy thu hồi + tin mới)");
                                                } else if !text.is_empty() {
                                                    let _ = tx.send(WorkerCmd::SendMessage {
                                                        to_id: thread_id.clone(),
                                                        text,
                                                        is_group,
                                                    });
                                                }
                                            } else if let Some(quoted) = quoted {
                                                let _ = tx.send(WorkerCmd::SendQuote {
                                                    to_id: thread_id.clone(),
                                                    text,
                                                    quoted,
                                                    is_group,
                                                });
                                            } else {
                                                let _ = tx.send(WorkerCmd::SendMessage {
                                                    to_id: thread_id.clone(),
                                                    text,
                                                    is_group,
                                                });
                                            }
                                        }
                                    } else if enter_pressed {
                                        response.request_focus();
                                    }
                                });
                        });

                    // 4a. Floating Mention Suggestion Popover (`egui::Area`, rendered AFTER composer bar)
                    let mut click_chosen_mention = None;
                    if !mention_candidates.is_empty() {
                        if let Some(chosen) = self.render_mention_suggestion_popover(
                            ctx,
                            composer_frame.response.rect,
                            &mention_candidates,
                            self.composer_mention_selected,
                            pal,
                        ) {
                            click_chosen_mention = Some(chosen);
                        }
                    } else if !contextual_stickers.is_empty() && !self.sticker_picker_open {
                        self.render_contextual_sticker_popover(
                            ctx,
                            composer_frame.response.rect,
                            &contextual_stickers,
                            &thread_id,
                            is_group,
                            pal,
                        );
                    }
                    if let Some(ref link_meta) = composer_link_preview {
                        if mention_candidates.is_empty()
                            && contextual_stickers.is_empty()
                            && !self.sticker_picker_open
                        {
                            self.render_composer_link_preview_popover(
                                ctx,
                                composer_frame.response.rect,
                                link_meta,
                                pal,
                            );
                        }
                    }
                    if let Some(mention_name) = click_chosen_mention {
                        if let Some((new_text, new_cursor_char)) =
                            replace_active_mention_in_text(
                                &self.input_message,
                                composer_cursor_char,
                                &mention_name,
                            )
                        {
                            self.input_message = new_text;
                            if let Some(mut st) =
                                egui::TextEdit::load_state(ui.ctx(), composer_id)
                            {
                                let cc = egui::text::CCursor::new(new_cursor_char);
                                st.cursor.set_char_range(Some(
                                    egui::text::CCursorRange::one(cc),
                                ));
                                st.store(ui.ctx(), composer_id);
                            }
                            self.composer_mention_selected = 0;
                            self.dismissed_mention_suggest_for.clear();
                            self.composer_focus_pending = true;
                        }
                    }
                    }
                    }
                } else {
                    ui.vertical_centered(|ui| {
                        ui.add_space(120.0);
                        ui.label(
                            RichText::new("Chọn một hội thoại bên trái để bắt đầu trò chuyện")
                                .size(15.0)
                                .color(pal.text_muted),
                        );
                    });
                }
            });

        self.render_profile_popover(ctx, pal);
        self.render_wipe_confirm(ctx, pal);
        self.render_logout_confirm(ctx, pal);
        self.render_toast_overlay(ctx, pal);
        self.render_forward_dialog(ctx, pal);
        self.render_mention_profile_sheet(ctx, pal);
        self.render_reactions_dialog(ctx, pal);
        self.render_call_overlay(ctx, pal);
        self.render_image_viewer_modal(ctx, pal);
        self.render_map_viewer_modal(ctx, pal);
        self.render_video_player_modal(ctx, pal);
        self.render_doc_viewer_modal(ctx, pal);
        self.render_phone_lookup_modal(ctx, pal);
        self.render_schedule_modal(ctx, pal);
        self.render_saved_modal(ctx, pal);
        self.render_reminder_ui(ctx, pal);
        self.render_edit_history_modal(ctx, pal);
        self.render_folder_modal(ctx, pal);
        self.render_settings_modal(ctx, pal);
        self.render_hidden_pin_modal(ctx, pal);

        if let Some((del_idx, del_tid, del_name, del_is_group, del_last_id)) =
            self.pending_delete_thread.clone()
        {
            let mut close_confirm = false;
            let mut confirmed_delete = false;
            let max_mw = (ctx.screen_rect().width() - 32.0).clamp(260.0, 380.0);
            egui::Window::new("Xác nhận xoá hội thoại")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .fixed_size(Vec2::new(max_mw, 0.0))
                .frame(
                    egui::Frame::none()
                        .fill(pal.bg_elevated)
                        .rounding(Rounding::same(12.0))
                        .stroke(Stroke::new(1.0_f32, pal.border))
                        .inner_margin(Margin::same(18.0)),
                )
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new(format!(
                            "Xoá cuộc trò chuyện với \"{}\"?",
                            truncate_chars(&del_name, 36)
                        ))
                        .size(14.0)
                        .color(pal.text_primary)
                        .strong(),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(
                            "Toàn bộ tin nhắn cục bộ trong cuộc trò chuyện này sẽ bị xoá và không thể hoàn tác.",
                        )
                        .size(12.5)
                        .color(pal.text_secondary),
                    );
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                egui::Button::new(RichText::new("Huỷ").color(pal.text_primary))
                                    .fill(pal.bg_input)
                                    .stroke(Stroke::new(1.0_f32, pal.border))
                                    .rounding(Rounding::same(8.0))
                                    .min_size(Vec2::new(88.0, 32.0)),
                            )
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .clicked()
                        {
                            close_confirm = true;
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Xoá vĩnh viễn")
                                            .color(Color32::WHITE)
                                            .strong(),
                                    )
                                    .fill(pal.danger)
                                    .rounding(Rounding::same(8.0))
                                    .min_size(Vec2::new(118.0, 32.0)),
                                )
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .clicked()
                            {
                                confirmed_delete = true;
                                close_confirm = true;
                            }
                        });
                    });
                });
            if confirmed_delete {
                let uin = self.user_uin.clone();
                let tid_bg = del_tid.clone();
                std::thread::spawn(move || {
                    let db = crate::store::db_path_for_account(&uin);
                    if let Ok(mut store) = crate::store::MessageStore::open(&db) {
                        let _ = store.delete_thread(&tid_bg);
                    }
                });
                if let Some(pos) = self.threads.iter().position(|t| t.id == del_tid).or_else(|| {
                    if del_idx < self.threads.len() {
                        Some(del_idx)
                    } else {
                        None
                    }
                }) {
                    self.threads.remove(pos);
                    if self.selected_thread_index >= self.threads.len() && !self.threads.is_empty()
                    {
                        self.selected_thread_index = self.threads.len() - 1;
                    }
                }
                if let Some(tx) = WORKER_TX.get() {
                    let _ = tx.send(WorkerCmd::DeleteThread {
                        thread_id: del_tid,
                        is_group: del_is_group,
                        last_cli_msg_id: del_last_id,
                    });
                }
                self.persist_threads_async();
                self.show_toast(format!("Đã xoá hội thoại \"{}\"", del_name));
            }
            if close_confirm || ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.pending_delete_thread = None;
            }
        }

        if let Some((del_idx, del_tid, del_name)) = self.pending_leave_group.clone() {
            let mut close_confirm = false;
            let mut confirmed_leave = false;
            let silent_id = egui::Id::new("silent_leave_group_checkbox");
            let mut silent = ctx.data(|d| d.get_temp::<bool>(silent_id).unwrap_or(false));

            let max_mw = (ctx.screen_rect().width() - 32.0).clamp(260.0, 390.0);
            egui::Window::new("Xác nhận rời nhóm")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .fixed_size(Vec2::new(max_mw, 0.0))
                .frame(
                    egui::Frame::none()
                        .fill(pal.bg_elevated)
                        .rounding(Rounding::same(12.0))
                        .stroke(Stroke::new(1.0_f32, pal.border))
                        .inner_margin(Margin::same(18.0)),
                )
                .show(ctx, |ui| {
                    ui.label(
                        RichText::new(format!(
                            "Rời nhóm \"{}\"?",
                            truncate_chars(&del_name, 36)
                        ))
                        .size(14.0)
                        .color(pal.text_primary)
                        .strong(),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(
                            "Bạn sẽ không thể đọc hoặc gửi tin nhắn trong nhóm này nữa trừ khi được mời lại.",
                        )
                        .size(12.5)
                        .color(pal.text_secondary),
                    );
                    ui.add_space(10.0);
                    if ui.checkbox(&mut silent, "Rời nhóm trong im lặng (không báo thành viên)").changed() {
                        ui.ctx().data_mut(|d| d.insert_temp(silent_id, silent));
                    }
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add(
                                egui::Button::new(RichText::new("Huỷ").color(pal.text_primary))
                                    .fill(pal.bg_input)
                                    .stroke(Stroke::new(1.0_f32, pal.border))
                                    .rounding(Rounding::same(8.0))
                                    .min_size(Vec2::new(88.0, 32.0)),
                            )
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .clicked()
                        {
                            close_confirm = true;
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Rời nhóm")
                                            .color(Color32::WHITE)
                                            .strong(),
                                    )
                                    .fill(pal.danger)
                                    .rounding(Rounding::same(8.0))
                                    .min_size(Vec2::new(104.0, 32.0)),
                                )
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .clicked()
                            {
                                confirmed_leave = true;
                                close_confirm = true;
                            }
                        });
                    });
                });
            if confirmed_leave {
                let uin = self.user_uin.clone();
                let tid_bg = del_tid.clone();
                std::thread::spawn(move || {
                    let db = crate::store::db_path_for_account(&uin);
                    if let Ok(mut store) = crate::store::MessageStore::open(&db) {
                        let _ = store.delete_thread(&tid_bg);
                    }
                });
                if let Some(pos) = self.threads.iter().position(|t| t.id == del_tid).or_else(|| {
                    if del_idx < self.threads.len() {
                        Some(del_idx)
                    } else {
                        None
                    }
                }) {
                    self.threads.remove(pos);
                    if self.selected_thread_index >= self.threads.len() && !self.threads.is_empty() {
                        self.selected_thread_index = self.threads.len() - 1;
                    }
                }
                if let Some(tx) = WORKER_TX.get() {
                    let _ = tx.send(WorkerCmd::LeaveGroup {
                        uin: self.user_uin.clone(),
                        activation_gen: crate::account_manager::account_epoch(),
                        group_id: del_tid.clone(),
                        silent,
                    });
                }
                self.persist_threads_async();
                self.show_toast(format!("Đang rời nhóm \"{}\"…", del_name));
            }
            if close_confirm || ctx.input(|i| i.key_pressed(Key::Escape)) {
                self.pending_leave_group = None;
            }
        }
    }
    /// Tab Scripts trong drawer hội thoại: list script + editor + panel log/output.
    fn render_script_tab(&mut self, ui: &mut egui::Ui, pal: &ThemePalette, thread_id: &str) {
        let tid = thread_id.to_string();
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("⚙️ Scripts")
                    .size(12.5)
                    .color(pal.text_primary)
                    .strong(),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                // 2 tab nhỏ: Danh sách / Soạn thảo.
                let list_btn = egui::Button::new(
                    RichText::new("Danh sách").size(10.5).color(if self.script_tab == 0 {
                        pal.primary_hover
                    } else {
                        pal.text_muted
                    }),
                )
                .fill(Color32::TRANSPARENT)
                .frame(false);
                if ui
                    .add(list_btn)
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .clicked()
                {
                    self.script_tab = 0;
                    self.script_editing_id = None;
                }
                ui.label(RichText::new("·").size(10.5).color(pal.text_muted));
                let edit_btn = egui::Button::new(
                    RichText::new("＋ Mới").size(10.5).color(if self.script_tab == 1 {
                        pal.primary_hover
                    } else {
                        pal.text_muted
                    }),
                )
                .fill(Color32::TRANSPARENT)
                .frame(false);
                if ui
                    .add(edit_btn)
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text("Soạn script mới")
                    .clicked()
                {
                    self.script_tab = 1;
                    self.script_editing_id = None;
                    self.script_name_draft.clear();
                    self.script_trigger_draft = "manual".to_string();
                    self.script_arg_draft.clear();
                    self.script_code_draft.clear();
                }
            });
        });
        ui.add_space(4.0);
        if self.script_tab == 1 {
            self.render_script_editor(ui, pal, &tid);
            return;
        }
        // ── List scripts của thread (nạp off-UI-thread qua GuiEvent, cache theo thread) ──
        if !self.script_list_cache.contains_key(&tid) && !self.script_loading_threads.contains(&tid) {
            self.script_loading_threads.insert(tid.clone());
            let tid_bg = tid.clone();
            let uin_bg = self.user_uin.clone();
            let tx_bg = self.event_tx.clone();
            std::thread::spawn(move || {
                let db = crate::store::db_path_for_account(&uin_bg);
                let (scripts, logs) = crate::store::MessageStore::open(&db)
                    .map(|s| (s.list_thread_scripts(&tid_bg), s.list_script_logs(&tid_bg, 30)))
                    .unwrap_or_default();
                let _ = tx_bg.send(crate::gui::GuiEvent::ThreadScriptsLoaded {
                    thread_id: tid_bg,
                    scripts,
                    logs,
                });
            });
        }
        let scripts = self.script_list_cache.get(&tid).cloned().unwrap_or_default();
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!("{} script", scripts.len()))
                    .size(11.0)
                    .color(pal.text_muted),
            );
            for (tpl_id, tpl_label, _, _) in crate::thread_script::builtin_templates() {
                let b = egui::Button::new(
                    RichText::new(tpl_label).size(10.0).color(pal.primary_hover),
                )
                .fill(pal.soft_tint(pal.primary))
                .stroke(Stroke::new(1.0_f32, pal.soft_stroke(pal.primary)))
                .rounding(Rounding::same(6.0));
                if ui
                    .add(b)
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(format!("Tạo script từ mẫu {tpl_id}"))
                    .clicked()
                {
                    if let Some((code, trig)) =
                        crate::thread_script::builtin_template_code(tpl_id)
                    {
                        let name = tpl_label.to_string();
                        let tid_bg = tid.clone();
                        let uin_bg = self.user_uin.clone();
                        let tx_bg = self.event_tx.clone();
                        let code_bg = code.to_string();
                        let trig_str = trig.to_string();
                        let label_bg = tpl_label.to_string();
                        std::thread::spawn(move || {
                            let db = crate::store::db_path_for_account(&uin_bg);
                            let (trig_main, trig_arg) =
                                if let Some(mins) = trig_str.strip_prefix("on_interval_") {
                                    ("on_interval".to_string(), mins.to_string())
                                } else {
                                    (trig_str, String::new())
                                };
                            let ok = crate::store::MessageStore::open(&db)
                                .and_then(|mut store| {
                                    store.save_thread_script(
                                        &tid_bg, &name, &code_bg, &trig_main, &trig_arg, true,
                                    )
                                })
                                .map(|id| id > 0)
                                .unwrap_or(false);
                            let _ = tx_bg.send(crate::gui::GuiEvent::ThreadScriptSaved {
                                thread_id: tid_bg,
                                close_editor: false,
                                ok,
                                toast: Some(if ok {
                                    format!("Đã tạo script từ mẫu {label_bg}")
                                } else {
                                    "⚠️ Tạo script thất bại (lỗi DB)".to_string()
                                }),
                                logs: None,
                            });
                        });
                    }
                }
            }
        });
        ui.add_space(4.0);
        if self.script_loading_threads.contains(&tid) && scripts.is_empty() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(
                    RichText::new("Đang tải script…")
                        .size(11.0)
                        .color(pal.text_muted),
                );
            });
        } else if scripts.is_empty() {
            ui.label(
                RichText::new("Chưa có script. Bấm ＋ Mới hoặc chọn 1 mẫu ở trên.")
                    .size(11.0)
                    .color(pal.text_muted),
            );
        }
        let mut toggle_req: Option<(i64, bool)> = None;
        let mut edit_req: Option<crate::thread_script::ThreadScript> = None;
        let mut del_req: Option<i64> = None;
        let mut run_req: Option<crate::thread_script::ThreadScript> = None;
        for s in &scripts {
            ui.horizontal(|ui| {
                // Toggle bật/tắt.
                let mut on = s.enabled;
                if ui.checkbox(&mut on, "").changed() {
                    toggle_req = Some((s.id, on));
                }
                let name_txt = if s.enabled {
                    RichText::new(&s.name).size(11.0).color(pal.text_primary).strong()
                } else {
                    RichText::new(&s.name).size(11.0).color(pal.text_muted)
                };
                ui.label(name_txt);
                ui.label(
                    RichText::new(format!("· {}", s.trigger))
                        .size(10.0)
                        .color(pal.text_muted),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("✕").size(10.5).color(pal.text_muted),
                            )
                            .fill(Color32::TRANSPARENT)
                            .frame(false),
                        )
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text("Xóa script")
                        .clicked()
                    {
                        del_req = Some(s.id);
                    }
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("▶ Chạy thử")
                                    .size(10.0)
                                    .color(pal.primary_hover),
                            )
                            .fill(Color32::TRANSPARENT)
                            .frame(false),
                        )
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text("Chạy ngay + hiện output")
                        .clicked()
                    {
                        run_req = Some(s.clone());
                    }
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Sửa").size(10.0).color(pal.primary_hover),
                            )
                            .fill(Color32::TRANSPARENT)
                            .frame(false),
                        )
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .clicked()
                    {
                        edit_req = Some(s.clone());
                    }
                });
            });
        }
        if let Some((id, on)) = toggle_req {
            let tid_bg = tid.clone();
            let uin_bg = self.user_uin.clone();
            let tx_bg = self.event_tx.clone();
            std::thread::spawn(move || {
                let db = crate::store::db_path_for_account(&uin_bg);
                let ok = crate::store::MessageStore::open(&db)
                    .and_then(|mut store| store.set_thread_script_enabled(id, on))
                    .is_ok();
                let _ = tx_bg.send(crate::gui::GuiEvent::ThreadScriptSaved {
                    thread_id: tid_bg,
                    close_editor: false,
                    ok,
                    toast: None,
                    logs: None,
                });
            });
        }
        if let Some(s) = edit_req {
            self.script_tab = 1;
            self.script_editing_id = Some(s.id);
            self.script_name_draft = s.name;
            self.script_trigger_draft = s.trigger;
            self.script_arg_draft = s.trigger_arg;
            self.script_code_draft = s.code;
            self.script_output.clear();
        }
        if let Some(id) = del_req {
            let tid_bg = tid.clone();
            let uin_bg = self.user_uin.clone();
            let tx_bg = self.event_tx.clone();
            std::thread::spawn(move || {
                let db = crate::store::db_path_for_account(&uin_bg);
                let ok = crate::store::MessageStore::open(&db)
                    .and_then(|mut store| store.delete_thread_script(id, &tid_bg))
                    .is_ok();
                let _ = tx_bg.send(crate::gui::GuiEvent::ThreadScriptSaved {
                    thread_id: tid_bg,
                    close_editor: false,
                    ok,
                    toast: Some(if ok {
                        "Đã xóa script".to_string()
                    } else {
                        "⚠️ Xóa script thất bại".to_string()
                    }),
                    logs: None,
                });
            });
        }
        if let Some(s) = run_req {
            let uin_bg = self.user_uin.clone();
            let snapshot = self.threads.clone();
            let tid_bg = tid.clone();
            let tx_bg = self.event_tx.clone();
            self.script_output = "⏳ Đang chạy thử script…".to_string();
            std::thread::spawn(move || {
                let db = crate::store::db_path_for_account(&uin_bg);
                let ev = crate::thread_script::ScriptEvent::test();
                let (output, outbox, toasts, is_group) =
                    match crate::thread_script::run_script(&db, &snapshot, &tid_bg, &s, &ev) {
                        Ok(out) => {
                            let is_group = snapshot
                                .iter()
                                .find(|t| t.id == tid_bg)
                                .map(|t| t.is_group)
                                .unwrap_or(false);
                            let mut shown = out.output.clone();
                            if !out.outbox.is_empty() {
                                shown.push_str(&format!(
                                    "\n📤 {} tin đã xếp hàng gửi",
                                    out.outbox.len()
                                ));
                            }
                            if shown.trim().is_empty() {
                                shown = "(chạy xong, không có output)".to_string();
                            }
                            (shown, out.outbox, out.toasts, is_group)
                        }
                        Err(e) => {
                            crate::thread_script::persist_error_log(
                                &db,
                                &tid_bg,
                                &s.name,
                                &e.to_string(),
                            );
                            (format!("❌ {e}"), Vec::new(), Vec::new(), false)
                        }
                    };
                let logs = crate::store::MessageStore::open(&db)
                    .map(|st| st.list_script_logs(&tid_bg, 30))
                    .unwrap_or_default();
                let _ = tx_bg.send(crate::gui::GuiEvent::ThreadScriptRunResult {
                    thread_id: tid_bg,
                    output,
                    outbox,
                    toasts,
                    is_group,
                    logs,
                });
            });
        }
        if !self.script_output.trim().is_empty() {
            ui.add_space(6.0);
            ui.label(
                RichText::new("Output").size(11.0).color(pal.text_primary).strong(),
            );
            ui.label(
                RichText::new(self.script_output.clone())
                    .size(11.0)
                    .color(pal.text_secondary),
            );
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Log chạy").size(11.0).color(pal.text_primary).strong(),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("Xóa log").size(10.0).color(pal.text_muted),
                        )
                        .fill(Color32::TRANSPARENT)
                        .frame(false),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .clicked()
                {
                    let tid_bg = tid.clone();
                    let uin_bg = self.user_uin.clone();
                    let tx_bg = self.event_tx.clone();
                    std::thread::spawn(move || {
                        let db = crate::store::db_path_for_account(&uin_bg);
                        let ok = crate::store::MessageStore::open(&db)
                            .and_then(|mut store| store.clear_script_logs(&tid_bg))
                            .is_ok();
                        let _ = tx_bg.send(crate::gui::GuiEvent::ThreadScriptSaved {
                            thread_id: tid_bg,
                            close_editor: false,
                            ok,
                            toast: Some("Đã xóa log script".to_string()),
                            logs: Some(Vec::new()),
                        });
                    });
                }
            });
        });
        let logs = self.script_logs_cache.get(&tid).cloned().unwrap_or_default();
        if logs.is_empty() {
            ui.label(
                RichText::new("Chưa có log.").size(11.0).color(pal.text_muted),
            );
        } else {
            for l in logs.iter().take(30) {
                let icon = if l.level == "error" { "❌" } else { "·" };
                let line = format!("{} [{}] {}", icon, l.name, l.msg);
                let preview: String = line.chars().take(120).collect();
                ui.label(
                    RichText::new(preview).size(10.5).color(if l.level == "error" {
                        Color32::from_rgb(200, 90, 90)
                    } else {
                        pal.text_muted
                    }),
                );
            }
        }
    }

    /// Editor soạn script: tên + trigger + code + nút Lưu/Chạy thử/Xóa.
    fn render_script_editor(&mut self, ui: &mut egui::Ui, pal: &ThemePalette, thread_id: &str) {
        let tid = thread_id.to_string();
        ui.label(
            RichText::new(if self.script_editing_id.is_some() {
                "Sửa script"
            } else {
                "Script mới"
            })
            .size(12.0)
            .color(pal.text_primary)
            .strong(),
        );
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Tên").size(11.0).color(pal.text_secondary));
            ui.add(
                egui::TextEdit::singleline(&mut self.script_name_draft)
                    .hint_text("vd. tổng-hợp-ngày")
                    .desired_width(ui.available_width())
                    .margin(Margin::symmetric(6.0, 3.0)),
            );
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new("Trigger").size(11.0).color(pal.text_secondary));
            egui::ComboBox::from_id_salt("script_trigger_combo")
                .selected_text(self.script_trigger_draft.clone())
                .show_ui(ui, |ui| {
                    for opt in ["manual", "on_message", "on_interval", "on_keyword"] {
                        ui.selectable_value(
                            &mut self.script_trigger_draft,
                            opt.to_string(),
                            opt,
                        );
                    }
                });
            if self.script_trigger_draft == "on_interval"
                || self.script_trigger_draft == "on_keyword"
            {
                ui.add(
                    egui::TextEdit::singleline(&mut self.script_arg_draft)
                        .hint_text(if self.script_trigger_draft == "on_interval" {
                            "phút (vd. 60)"
                        } else {
                            "từ khóa (vd. deadline)"
                        })
                        .desired_width(90.0)
                        .margin(Margin::symmetric(6.0, 3.0)),
                );
            }
        });
        // Gợi ý trigger đầy đủ cho on_interval_N (UX viết tay dạng rút gọn vẫn parse được).
        if self.script_trigger_draft.starts_with("on_interval_") {
            ui.label(
                RichText::new("Gợi ý: dùng Trigger = on_interval + ô phút bên cạnh.")
                    .size(10.0)
                    .color(pal.text_muted),
            );
        }
        ui.add_space(4.0);
        let code_resp = ui.add(
            egui::TextEdit::multiline(&mut self.script_code_draft)
                .hint_text("// rhai: get_messages(thread_id, 50), thread_stats(thread_id), kv_get/kv_set, send_queued(thread_id, text), toast(msg), log(msg)")
                .desired_rows(12)
                .desired_width(f32::INFINITY)
                .code_editor()
                .margin(Margin::symmetric(6.0, 4.0)),
        );
        let _ = code_resp;
        ui.add_space(4.0);
        let mut save_req = false;
        let mut test_req = false;
        ui.horizontal(|ui| {
            if ui
                .add(
                    egui::Button::new(
                        RichText::new("💾 Lưu").size(11.0).color(pal.primary_hover),
                    )
                    .fill(pal.soft_tint(pal.primary))
                    .stroke(Stroke::new(1.0_f32, pal.soft_stroke(pal.primary)))
                    .rounding(Rounding::same(6.0)),
                )
                .on_hover_cursor(CursorIcon::PointingHand)
                .clicked()
            {
                save_req = true;
            }
            if ui
                .add(
                    egui::Button::new(
                        RichText::new("▶ Chạy thử").size(11.0).color(pal.primary_hover),
                    )
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .rounding(Rounding::same(6.0)),
                )
                .on_hover_cursor(CursorIcon::PointingHand)
                .clicked()
            {
                test_req = true;
            }
            if self.script_editing_id.is_some()
                && ui
                    .add(
                        egui::Button::new(
                            RichText::new("✕ Xóa").size(11.0).color(pal.text_muted),
                        )
                        .fill(Color32::TRANSPARENT)
                        .frame(false),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .clicked()
            {
                if let Some(id) = self.script_editing_id {
                    let tid_bg = tid.clone();
                    let uin_bg = self.user_uin.clone();
                    let tx_bg = self.event_tx.clone();
                    std::thread::spawn(move || {
                        let db = crate::store::db_path_for_account(&uin_bg);
                        let ok = crate::store::MessageStore::open(&db)
                            .and_then(|mut store| store.delete_thread_script(id, &tid_bg))
                            .is_ok();
                        let _ = tx_bg.send(crate::gui::GuiEvent::ThreadScriptSaved {
                            thread_id: tid_bg,
                            close_editor: true,
                            ok,
                            toast: Some("Đã xóa script".to_string()),
                            logs: None,
                        });
                    });
                } else {
                    self.script_tab = 0;
                    self.script_editing_id = None;
                }
            }
            if ui
                .add(
                    egui::Button::new(
                        RichText::new("← Danh sách").size(11.0).color(pal.text_muted),
                    )
                    .fill(Color32::TRANSPARENT)
                    .frame(false),
                )
                .on_hover_cursor(CursorIcon::PointingHand)
                .clicked()
            {
                self.script_tab = 0;
                self.script_editing_id = None;
            }
        });
        if save_req {
            if self.script_name_draft.trim().is_empty() {
                self.show_toast("⚠️ Nhập tên script trước khi lưu");
            } else if self.script_code_draft.trim().is_empty() {
                self.show_toast("⚠️ Script rỗng — chưa lưu");
            } else {
                let uin_bg = self.user_uin.clone();
                let tid_bg = tid.clone();
                let edit_id = self.script_editing_id;
                let s_name = self.script_name_draft.clone();
                let s_code = self.script_code_draft.clone();
                let s_trig = self.script_trigger_draft.clone();
                let s_arg = self.script_arg_draft.clone();
                let tx_bg = self.event_tx.clone();
                std::thread::spawn(move || {
                    let db = crate::store::db_path_for_account(&uin_bg);
                    let ok = crate::store::MessageStore::open(&db)
                        .map(|mut store| {
                            if let Some(id) = edit_id {
                                store
                                    .update_thread_script(
                                        id, &tid_bg, &s_name, &s_code, &s_trig, &s_arg, true,
                                    )
                                    .unwrap_or(false)
                            } else {
                                store
                                    .save_thread_script(
                                        &tid_bg, &s_name, &s_code, &s_trig, &s_arg, true,
                                    )
                                    .map(|new_id| new_id > 0)
                                    .unwrap_or(false)
                            }
                        })
                        .unwrap_or(false);
                    let _ = tx_bg.send(crate::gui::GuiEvent::ThreadScriptSaved {
                        thread_id: tid_bg,
                        close_editor: ok,
                        ok,
                        toast: Some(if ok {
                            "Đã lưu script".to_string()
                        } else {
                            "⚠️ Lưu thất bại (lỗi DB)".to_string()
                        }),
                        logs: None,
                    });
                });
            }
        }
        if test_req {
            let uin_bg = self.user_uin.clone();
            let snapshot = self.threads.clone();
            let tid_bg = tid.clone();
            let tx_bg = self.event_tx.clone();
            let probe = crate::thread_script::ThreadScript {
                id: self.script_editing_id.unwrap_or(0),
                thread_id: tid.clone(),
                name: if self.script_name_draft.trim().is_empty() {
                    "chạy-thử".to_string()
                } else {
                    self.script_name_draft.clone()
                },
                code: self.script_code_draft.clone(),
                trigger: self.script_trigger_draft.clone(),
                trigger_arg: self.script_arg_draft.clone(),
                enabled: true,
                created_at: 0,
                updated_at: 0,
            };
            self.script_output = "⏳ Đang chạy thử script…".to_string();
            std::thread::spawn(move || {
                let db = crate::store::db_path_for_account(&uin_bg);
                let ev = crate::thread_script::ScriptEvent::test();
                let (output, outbox, toasts, is_group) =
                    match crate::thread_script::run_script(&db, &snapshot, &tid_bg, &probe, &ev) {
                        Ok(out) => {
                            let is_group = snapshot
                                .iter()
                                .find(|t| t.id == tid_bg)
                                .map(|t| t.is_group)
                                .unwrap_or(false);
                            let mut shown = out.output.clone();
                            if !out.outbox.is_empty() {
                                shown.push_str(&format!(
                                    "\n📤 {} tin đã xếp hàng gửi",
                                    out.outbox.len()
                                ));
                            }
                            if shown.trim().is_empty() {
                                shown = "(chạy xong, không có output)".to_string();
                            }
                            (shown, out.outbox, out.toasts, is_group)
                        }
                        Err(e) => {
                            crate::thread_script::persist_error_log(
                                &db,
                                &tid_bg,
                                &probe.name,
                                &e.to_string(),
                            );
                            (format!("❌ {e}"), Vec::new(), Vec::new(), false)
                        }
                    };
                let logs = crate::store::MessageStore::open(&db)
                    .map(|st| st.list_script_logs(&tid_bg, 30))
                    .unwrap_or_default();
                let _ = tx_bg.send(crate::gui::GuiEvent::ThreadScriptRunResult {
                    thread_id: tid_bg,
                    output,
                    outbox,
                    toasts,
                    is_group,
                    logs,
                });
            });
        }
        if !self.script_output.trim().is_empty() {
            ui.add_space(6.0);
            ui.label(
                RichText::new("Output").size(11.0).color(pal.text_primary).strong(),
            );
            ui.label(
                RichText::new(self.script_output.clone())
                    .size(11.0)
                    .color(pal.text_secondary),
            );
        }
    }

}

/// Highlight the exact resolved row and optionally center it in the message viewport.
fn render_quote_target(ui: &egui::Ui, rect: egui::Rect, scroll_pending: bool, color: Color32) {
    ui.painter().rect_stroke(
        rect.expand(2.0),
        Rounding::same(8.0),
        Stroke::new(2.0_f32, color),
    );
    if scroll_pending {
        ui.scroll_to_rect(rect, Some(Align::Center));
    }
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(100));
}

/// Download a voice/audio attachment to the OS temp dir and open it with the default
/// player. Runs on a plain thread (called from the `PlayVoice` dispatch): never blocks
/// the UI, never panics on network/OS errors — worst case the file is cached for "Lưu về máy".
fn play_voice_attachment(url: &str, file_name: &str, msg_id: &str, download_dir: &str) {
    let clean = crate::chat::resolve_attachment_file_name(Some(file_name), file_name, url);
    let bytes = std::thread::scope(|s| {
        s.spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .ok()
                .and_then(|rt| {
                    rt.block_on(async {
                        let client = reqwest::Client::builder()
                            .timeout(std::time::Duration::from_secs(25))
                            .build()
                            .ok()?;
                        let resp = client.get(url).send().await.ok()?;
                        if !resp.status().is_success() {
                            return None;
                        }
                        resp.bytes().await.ok().map(|b| b.to_vec())
                    })
                })
        })
        .join()
        .ok()
        .flatten()
    });
    let Some(bytes) = bytes else { return };
    if bytes.is_empty() || bytes.len() > 16 * 1024 * 1024 {
        return;
    }
    let _ = download_dir;
    let uin = crate::account_manager::active_uin();
    let mut path = crate::storage_manager::ensure_media_category_dir(
        &uin,
        crate::storage_manager::MediaCategory::Voices,
    );
    let safe_name = if clean.is_empty() {
        format!("voice_{msg_id}.m4a")
    } else {
        format!("voice_{msg_id}_{clean}")
    };
    path.push(safe_name);
    if std::fs::write(&path, &bytes).is_err() {
        return;
    }
    #[cfg(target_os = "windows")]
    {
        // Không dùng `cmd /C start`: cmd diễn giải `&` trong tên file thành
        // toán tử shell (`a&calc&b.mp3` → chạy `calc`). ShellExecuteW mở file
        // trực tiếp, coi path là target chứ không parse shell syntax.
        #[link(name = "shell32")]
        extern "system" {
            fn ShellExecuteW(
                hwnd: *mut std::ffi::c_void,
                lp_operation: *const u16,
                lp_file: *const u16,
                lp_parameters: *const u16,
                lp_directory: *const u16,
                n_show_cmd: i32,
            ) -> isize;
        }
        let op: Vec<u16> = "open\0".encode_utf16().collect();
        let path_s = path.display().to_string();
        let mut file: Vec<u16> = path_s.encode_utf16().collect();
        file.push(0);
        unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                5, // SW_SHOW
            );
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(&path).spawn();
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(&path).spawn();
    }
}


#[derive(Debug, Clone)]
pub(crate) struct MentionCandidate {
    #[allow(dead_code)]
    pub id: String,
    pub name: String,
    pub avatar: Option<String>,
    pub role: String,
    pub is_all: bool,
}

pub(crate) fn extract_active_mention_query(text: &str) -> Option<(usize, &str)> {
    let at_idx = text.rfind('@')?;
    if at_idx > 0 {
        let prev_char = text[..at_idx].chars().next_back()?;
        if !prev_char.is_whitespace()
            && !matches!(prev_char, '(' | '[' | '{' | '"' | '\'' | '<' | '`')
        {
            return None;
        }
    }
    let after = &text[at_idx + 1..];
    if after.contains('\n') || after.contains('\r') || after.contains(';') {
        return None;
    }
    if after.split_whitespace().count() > 3 {
        return None;
    }
    Some((at_idx, after))
}

impl ZaloGuiApp {
    /// Bắt đầu thu mic (nút 🎤). Lỗi mic/quyền → toast thân thiện, không crash.
    pub(super) fn toggle_voice_recording(&mut self) {
        if self.voice_recorder.is_some() {
            return;
        }
        match crate::audio::VoiceRecorder::start() {
            Ok(rec) => {
                self.voice_recorder = Some(rec);
                self.show_toast("🔴 Đang thu — bấm Gửi thoại để gửi, X để hủy");
            }
            Err(e) => {
                self.show_toast(format!("Không thu được: {e}"));
            }
        }
    }

    /// Dừng thu, encode MP3 rồi gửi qua worker (nút Gửi thoại / bấm mic lần nữa).
    pub(super) fn finish_voice_recording(&mut self, thread_id: &str, is_group: bool) {
        let Some(rec) = self.voice_recorder.take() else {
            return;
        };
        match rec.stop_and_encode() {
            Ok(record) => {
                self.show_toast(format!(
                    "⏳ Đang gửi thoại ({}s)…",
                    record.duration_secs
                ));
                match WORKER_TX.get() {
                    Some(tx) => {
                        // Gửi thất bại (kênh đóng) → dọn ngay, không để file mồ côi.
                        if tx
                            .send(WorkerCmd::SendVoice {
                                to_id: thread_id.to_string(),
                                is_group,
                                voice_path: record.path.clone(),
                                voice_dir: record.dir.clone(),
                                mime: record.mime.clone(),
                                duration_secs: record.duration_secs,
                            })
                            .is_err()
                        {
                            record.cleanup();
                            self.show_toast("Không gửi được thoại: kênh worker đã đóng");
                        }
                    }
                    None => {
                        record.cleanup();
                        self.show_toast("Không gửi được thoại: worker chưa sẵn sàng");
                    }
                }
            }
            Err(e) => {
                self.show_toast(format!("Không gửi được thoại: {e}"));
            }
        }
    }

    pub(super) fn render_mention_suggestion_popover(
        &mut self,
        ctx: &egui::Context,
        composer_rect: Rect,
        candidates: &[MentionCandidate],
        selected_idx: usize,
        pal: &ThemePalette,
    ) -> Option<String> {
        if candidates.is_empty() {
            return None;
        }

        let max_visible = 6;
        let item_h = 36.0_f32;
        let header_h = 28.0_f32;
        let footer_h = 24.0_f32;
        let visible_items = candidates.len().min(max_visible);
        let content_h = (visible_items as f32 * item_h) + header_h + footer_h + 16.0;
        let raw_comp_w = composer_rect.width();
        let popover_w = if raw_comp_w.is_finite() {
            raw_comp_w.clamp(280.0, 380.0_f32.max(280.0))
        } else {
            320.0
        };
        let pos = Pos2::new(
            composer_rect.left() + 8.0,
            (composer_rect.top() - content_h - 4.0).max(48.0),
        );

        let mut chosen = None;

        egui::Area::new(Id::new("zalo_composer_mention_popover"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(if pal.is_dark {
                        Color32::from_rgb(33, 37, 43)
                    } else {
                        Color32::WHITE
                    })
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .rounding(Rounding::same(10.0))
                    .shadow(egui::epaint::Shadow {
                        offset: Vec2::new(0.0, -4.0),
                        blur: 16.0,
                        spread: 0.0,
                        color: Color32::from_black_alpha(if pal.is_dark { 120 } else { 35 }),
                    })
                    .inner_margin(Margin::symmetric(10.0, 8.0))
                    .show(ui, |ui| {
                        ui.set_width(popover_w - 20.0);

                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("👥  NHẮC ĐẾN THÀNH VIÊN (@mention)")
                                    .size(11.0)
                                    .color(pal.primary)
                                    .strong(),
                            );
                        });
                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(2.0);

                        let scroll_max_h = (visible_items as f32 * item_h) + 2.0;
                        egui::ScrollArea::vertical()
                            .id_salt("mention_candidates_scroll")
                            .max_height(scroll_max_h)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                for (idx, cand) in candidates.iter().enumerate() {
                                    let is_sel = idx == selected_idx;
                                    let (row_rect, row_resp) = ui.allocate_exact_size(
                                        Vec2::new(ui.available_width(), item_h),
                                        Sense::click(),
                                    );

                                    if is_sel || row_resp.hovered() {
                                        ui.painter().rect_filled(
                                            row_rect,
                                            Rounding::same(6.0),
                                            if is_sel {
                                                pal.bg_selected
                                            } else {
                                                pal.bg_hover
                                            },
                                        );
                                    }

                                    let ava_center =
                                        Pos2::new(row_rect.left() + 18.0, row_rect.center().y);
                                    if cand.is_all {
                                        ui.painter().circle_filled(ava_center, 12.0, pal.primary);
                                        ui.painter().text(
                                            ava_center,
                                            egui::Align2::CENTER_CENTER,
                                            "@",
                                            FontId::proportional(12.0),
                                            Color32::WHITE,
                                        );
                                    } else {
                                        paint_user_avatar(
                                            ui.painter(),
                                            ava_center,
                                            12.0,
                                            &cand.name,
                                            false,
                                            cand.avatar.as_deref(),
                                            &self.sticker_textures,
                                            &mut self.loading_stickers,
                                        );
                                    }

                                    let name_left = row_rect.left() + 38.0;
                                    let name_text = if cand.is_all {
                                        "@All".to_string()
                                    } else {
                                        truncate_chars(&cand.name, 24).to_string()
                                    };
                                    ui.painter().text(
                                        Pos2::new(name_left, row_rect.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        name_text,
                                        FontId::proportional(13.0),
                                        if is_sel {
                                            pal.primary
                                        } else {
                                            pal.text_primary
                                        },
                                    );

                                    if !cand.role.is_empty() {
                                        let role_str = match cand.role.as_str() {
                                            "creator" | "Trưởng nhóm" => "Trưởng nhóm",
                                            "admin" | "Phó nhóm" => "Phó nhóm",
                                            other => other,
                                        };
                                        let role_col = match cand.role.as_str() {
                                            "creator" | "Trưởng nhóm" => {
                                                Color32::from_rgb(234, 179, 8)
                                            }
                                            "admin" | "Phó nhóm" => pal.primary,
                                            _ => pal.text_muted,
                                        };
                                        ui.painter().text(
                                            Pos2::new(row_rect.right() - 8.0, row_rect.center().y),
                                            egui::Align2::RIGHT_CENTER,
                                            role_str,
                                            FontId::proportional(11.0),
                                            role_col,
                                        );
                                    }

                                    if row_resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
                                    {
                                        chosen = Some(cand.name.clone());
                                    }
                                }
                            });

                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new("↑↓ duyệt · Enter/Tab chèn · Esc huỷ")
                                .size(10.5)
                                .color(pal.text_muted),
                        );
                    });
            });

        chosen
    }

    fn resolve_mention_profile(
        &self,
        thread_id: &str,
        is_group: bool,
        msg: &ChatMessage,
        mention_name: &str,
    ) -> MentionProfileSheet {
        let clean_name = mention_name.trim().trim_start_matches('@').trim();
        let mut uid = String::new();
        let mut name = clean_name.to_string();
        let mut avatar: Option<String> = None;
        let mut role_kind = String::new();

        let raw_mentions = msg.wire_ref.fields.get("mentions").or_else(|| {
            msg.history_source
                .as_ref()
                .and_then(|s| s.pointer("/meta/mentionsList"))
        });
        if let Some(raw) = raw_mentions {
            let parsed_vec: Option<Vec<serde_json::Value>> = match raw {
                serde_json::Value::Array(a) => Some(a.clone()),
                serde_json::Value::String(s) => serde_json::from_str(s).ok(),
                _ => None,
            };
            if let Some(list) = parsed_vec {
                let utf16: Vec<u16> = msg.text.encode_utf16().collect();
                for item in list {
                    let item_uid = item
                        .get("uid")
                        .or_else(|| item.get("userId"))
                        .and_then(|v| {
                            v.as_str()
                                .map(str::to_string)
                                .or_else(|| v.as_u64().map(|n| n.to_string()))
                        })
                        .unwrap_or_default();
                    if item_uid.is_empty() {
                        continue;
                    }
                    let pos = item
                        .get("pos")
                        .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
                        .map(|n| n as usize);
                    let len = item
                        .get("len")
                        .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
                        .map(|n| n as usize);
                    if let (Some(p), Some(l)) = (pos, len) {
                        if let Some(slice) = utf16.get(p..p.saturating_add(l)) {
                            if let Ok(sub) = String::from_utf16(slice) {
                                let sub_clean = sub.trim().trim_start_matches('@').trim();
                                if sub_clean.eq_ignore_ascii_case(clean_name) {
                                    uid = item_uid;
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }

        if uid.is_empty() {
            for (k, v) in &msg.resolved_mention_uids {
                let k_clean = k.trim().trim_start_matches('@').trim();
                if k_clean.eq_ignore_ascii_case(clean_name) && !v.is_empty() {
                    uid = v.clone();
                    break;
                }
            }
        }

        if let Some(members) = self.group_members_map.get(thread_id) {
            let found = if !uid.is_empty() {
                members.iter().find(|m| m.id == uid)
            } else {
                members
                    .iter()
                    .find(|m| m.name.trim().eq_ignore_ascii_case(clean_name))
            };
            if let Some(gm) = found {
                if uid.is_empty() {
                    uid = gm.id.clone();
                }
                if !gm.name.trim().is_empty() {
                    name = gm.name.trim().to_string();
                }
                if avatar.is_none() {
                    avatar = gm.avatar.clone().filter(|a| !a.is_empty());
                }
                role_kind = gm.role.clone();
            }
        }

        if let Some(thread) = self.threads.iter().find(|t| t.id == thread_id) {
            let members = &thread.presentation.members;
            let found = if !uid.is_empty() {
                members.iter().find(|m| m.id == uid)
            } else {
                members
                    .iter()
                    .find(|m| m.name.trim().eq_ignore_ascii_case(clean_name))
            };
            if let Some(gm) = found {
                if uid.is_empty() {
                    uid = gm.id.clone();
                }
                if avatar.is_none() {
                    avatar = gm.avatar.clone().filter(|a| !a.is_empty());
                }
                if role_kind.is_empty() {
                    role_kind = gm.role.clone();
                }
            }

            if uid.is_empty() && msg.sender.trim().eq_ignore_ascii_case(clean_name) {
                if msg.is_outgoing {
                    uid = self.user_uin.clone();
                } else if let Some(sid) = crate::chat::sidebar_sender_id(msg) {
                    uid = sid;
                }
            }

            if uid.is_empty()
                && msg
                    .reply_to_sender
                    .as_deref()
                    .is_some_and(|s| s.trim().eq_ignore_ascii_case(clean_name))
            {
                if let Some(rid) = msg.reply_to_id.as_deref() {
                    if let Some(q) = thread.messages.iter().find(|candidate| {
                        crate::message_navigation::message_matches_reference(candidate, rid)
                    }) {
                        if q.is_outgoing {
                            uid = self.user_uin.clone();
                        } else if let Some(sid) = crate::chat::sidebar_sender_id(q) {
                            uid = sid;
                        }
                    }
                }
            }
        }

        if let Some(th) = self.threads.iter().find(|th| {
            !th.is_group
                && ((!uid.is_empty() && th.id == uid)
                    || (uid.is_empty() && th.name.trim().eq_ignore_ascii_case(clean_name)))
        }) {
            if uid.is_empty() {
                uid = th.id.clone();
            }
            if avatar.is_none() {
                avatar = th.avatar.clone().filter(|a| !a.is_empty());
            }
        }

        if let Some(fp) = self.feed_friend_profiles.iter().find(|fp| {
            (!uid.is_empty() && fp.uid == uid)
                || (uid.is_empty()
                    && (fp.display_name.trim().eq_ignore_ascii_case(clean_name)
                        || fp.zalo_name.trim().eq_ignore_ascii_case(clean_name)))
        }) {
            if uid.is_empty() {
                uid = fp.uid.clone();
            }
            if avatar.is_none() && !fp.avatar_url.is_empty() {
                avatar = Some(fp.avatar_url.clone());
            }
        }

        if (!self.user_uin.is_empty() && uid == self.user_uin)
            || (uid.is_empty()
                && !self.user_name.is_empty()
                && self.user_name.trim().eq_ignore_ascii_case(clean_name))
        {
            if uid.is_empty() {
                uid = self.user_uin.clone();
            }
            if avatar.is_none() {
                avatar = self.user_avatar.clone();
            }
        }

        let is_friend = !uid.is_empty()
            && self
                .friend_status_map
                .get(&uid)
                .is_some_and(|st| *st == crate::chat::FriendshipStatus::Friend);

        let role_label = match role_kind.as_str() {
            "creator" | "Trưởng nhóm" => "Trưởng nhóm".to_string(),
            "admin" | "Phó nhóm" => "Phó nhóm".to_string(),
            "member" => "Thành viên nhóm".to_string(),
            _ if !uid.is_empty() && uid == self.user_uin => "Tài khoản của bạn".to_string(),
            _ if is_friend => "Bạn bè".to_string(),
            _ if is_group => "Thành viên nhóm".to_string(),
            _ => "Người dùng Zalo".to_string(),
        };

        MentionProfileSheet {
            uid,
            name,
            avatar,
            role_label,
            role_kind,
            thread_id: thread_id.to_string(),
            is_group_context: is_group,
        }
    }

    // ── Chat Folders (WaveA3) ─────────────────────────────────────
    /// `true` khi thread lọt qua rule của folder đang active ("": mọi thread).
    pub(super) fn thread_passes_active_folder(&self, t: &crate::chat::Thread) -> bool {
        let name = self.settings.active_chat_folder.trim();
        if name.is_empty() {
            return true;
        }
        let Some(f) = self.settings.chat_folders.iter().find(|f| f.name == name) else {
            return true;
        };
        self.thread_matches_folder(t, f)
    }

    /// Rule match thuần (test được): label/direct/group/unread/thread_ids.
    /// Rỗng rule (`is_empty_rule`) = mọi thread.
    pub(super) fn thread_matches_folder(
        &self,
        t: &crate::chat::Thread,
        f: &crate::gui::ChatFolder,
    ) -> bool {
        if f.is_empty_rule() {
            return true;
        }
        if !f.thread_ids.is_empty() && f.thread_ids.iter().any(|id| id == &t.id) {
            return true;
        }
        if f.only_direct && t.is_group {
            return false;
        }
        if f.only_groups && !t.is_group {
            return false;
        }
        if f.only_unread && self.unread_counts.get(&t.id).copied().unwrap_or(0) == 0 {
            return false;
        }
        if !f.matches_label(&t.id, &self.settings.thread_labels) {
            return false;
        }
        // Có ít nhất 1 rule loại trừ pass → lọt.
        f.only_direct || f.only_groups || f.only_unread || !f.labels.is_empty()
    }

    /// Tổng unread của mọi thread lọt folder (badge trên tab).
    pub(super) fn folder_unread_count(&self, f: &crate::gui::ChatFolder) -> usize {
        self.threads
            .iter()
            .filter(|t| self.thread_matches_folder(t, f))
            .map(|t| self.unread_counts.get(&t.id).copied().unwrap_or(0))
            .sum()
    }

    /// 1 chip tab folder: tên + badge unread. Trả `true` khi được bấm.
    pub(super) fn folder_tab_chip(
        ui: &mut egui::Ui,
        pal: &ThemePalette,
        name: &str,
        unread: usize,
        active: bool,
    ) -> bool {
        let label = if unread > 0 {
            format!("{name} ({unread})")
        } else {
            name.to_string()
        };
        let (rect, resp) = ui.allocate_exact_size(
            Vec2::new(
                ui.fonts(|f| {
                    f.layout_no_wrap(
                        label.clone(),
                        FontId::proportional(12.0),
                        pal.text_primary,
                    )
                    .size()
                    .x
                }) + 20.0,
                24.0,
            ),
            Sense::click(),
        );
        let bg = if active {
            pal.soft_tint(pal.primary)
        } else if resp.hovered() {
            pal.bg_hover
        } else {
            pal.bg_input
        };
        ui.painter().rect_filled(rect, Rounding::same(12.0), bg);
        if active {
            ui.painter().rect_stroke(
                rect,
                Rounding::same(12.0),
                Stroke::new(1.0_f32, pal.soft_stroke(pal.primary)),
            );
        }
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            label,
            FontId::proportional(12.0),
            if active {
                pal.primary_hover
            } else {
                pal.text_secondary
            },
        );
        resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
    }
    // ── Message reminders (WaveA1) ──────────────────────────────────
    /// Mở picker nhanh sau menu "Nhắc tôi về tin này".
    pub(super) fn open_remind_picker(&mut self, thread_id: &str, m: &crate::chat::ChatMessage) {
        let preview: String = m.text.chars().take(140).collect();
        let preview = if preview.trim().is_empty() {
            "[Tin nhắn không có text]".to_string()
        } else {
            preview
        };
        self.remind_pick_msg = Some((thread_id.to_string(), m.id.clone(), preview));
        self.remind_custom_open = false;
        self.remind_custom_input.clear();
        self.refresh_draft_reminder_cache();
    }

    /// Lưu 1 reminder vào SQLite (gọi từ picker/modal). Trả `Ok(())` hoặc message lỗi.
    pub(super) fn save_reminder_at(&mut self, due_at: i64) -> Result<(), String> {
        let (thread_id, msg_id, preview) = match self.remind_pick_msg.clone() {
            Some(v) => v,
            None => return Err("Chưa chọn tin nhắn để nhắc".into()),
        };
        let now_sec = crate::login::unix_now() as i64;
        let db = crate::store::db_path_for_account(&self.user_uin);
        match crate::store::MessageStore::open(&db) {
            Ok(mut st) => match st.add_reminder(&thread_id, &msg_id, due_at, &preview, now_sec) {
                Ok(_) => {
                    self.remind_pick_msg = None;
                    self.remind_custom_open = false;
                    self.remind_custom_input.clear();
                    self.refresh_draft_reminder_cache();
                    self.show_toast(format!(
                        "⏰ Sẽ nhắc lại lúc {}",
                        crate::scheduler::format_reminder_time(due_at, now_sec)
                    ));
                    Ok(())
                }
                Err(e) => Err(e.to_string()),
            },
            Err(e) => Err(e.to_string()),
        }
    }

    /// Render picker nhanh + modal quản lý reminder. Gọi cuối `render_chat_workspace`.
    pub(super) fn render_reminder_ui(&mut self, ctx: &egui::Context, pal: &ThemePalette) {
        // Toast reminder tới giờ: banner click được → nhảy tới tin (tái dùng QuoteJump).
        if !self.reminder_due_pending.is_empty() {
            let items = self.reminder_due_pending.clone();
            let first = &items[0];
            let preview: String = first.text_preview.chars().take(90).collect();
            let extra = if items.len() > 1 {
                format!(" (+{} nhắc khác)", items.len() - 1)
            } else {
                String::new()
            };
            let screen = ctx.screen_rect();
            egui::Area::new(egui::Id::new("reminder_due_banner"))
                .order(egui::Order::Foreground)
                .fixed_pos(Pos2::new(
                    (screen.right() - 360.0).max(80.0),
                    screen.bottom() - 92.0,
                ))
                .show(ctx, |ui| {
                    egui::Frame::none()
                        .fill(pal.bg_elevated)
                        .stroke(Stroke::new(1.0_f32, pal.primary))
                        .rounding(Rounding::same(10.0))
                        .inner_margin(Margin::symmetric(12.0, 8.0))
                        .show(ui, |ui| {
                            ui.set_min_width(320.0);
                            ui.label(
                                RichText::new(format!("⏰ Nhắc tin: {preview}{extra}"))
                                    .size(12.5)
                                    .color(pal.text_primary)
                                    .strong(),
                            );
                            ui.horizontal(|ui| {
                                let jump_label = if items.len() > 1 {
                                    format!("Xem ngay ({} nhắc)", items.len())
                                } else {
                                    "Xem ngay".to_string()
                                };
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(jump_label)
                                                .size(12.0)
                                                .color(Color32::WHITE),
                                        )
                                        .fill(pal.primary)
                                        .rounding(Rounding::same(6.0)),
                                    )
                                    .clicked()
                                {
                                    let (tid, mid) =
                                        (first.thread_id.clone(), first.msg_id.clone());
                                    self.jump_to_reminder(&tid, &mid);
                                }
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("Để sau")
                                                .size(12.0)
                                                .color(pal.text_secondary),
                                        )
                                        .frame(false),
                                    )
                                    .clicked()
                                {
                                    self.reminder_due_pending.clear();
                                }
                            });
                        });
                });
        }
        // Picker nhanh: +15m / +1h / tối nay 21h / mai 8h / tuỳ chọn.
        let mut save_at: Option<i64> = None;
        let mut save_err: Option<String> = None;
        let now_sec = crate::login::unix_now() as i64;
        if let Some((tid, mid, preview)) = self.remind_pick_msg.clone() {
            egui::Window::new("⏰ Nhắc tôi về tin này")
                .id(egui::Id::new("remind_picker"))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    ui.set_min_width(300.0);
                    ui.label(
                        RichText::new(format!("“{}”", preview.chars().take(80).collect::<String>()))
                            .size(12.5)
                            .color(pal.text_primary)
                            .italics(),
                    );
                    ui.add_space(6.0);
                    let quick: [(&str, i64); 4] = [
                        ("+15 phút", now_sec + 15 * 60),
                        ("+1 giờ", now_sec + 3600),
                        ("Tối nay (21:00)", crate::scheduler::parse_custom_schedule_input("21:00", now_sec).unwrap_or(now_sec + 3 * 3600)),
                        ("Mai 8h", crate::scheduler::parse_custom_schedule_input("08:00", now_sec + 86_400).unwrap_or(now_sec + 12 * 3600)),
                    ];
                    for (label, ts) in quick {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(format!(
                                        "{label} · {}",
                                        crate::scheduler::format_schedule_time(ts)
                                    ))
                                    .size(13.0)
                                    .color(pal.text_primary),
                                )
                                .min_size(Vec2::new(290.0, 28.0)),
                            )
                            .clicked()
                        {
                            save_at = Some(ts);
                        }
                    }
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Tuỳ chọn:").size(12.5).color(pal.text_secondary));
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.remind_custom_input)
                                .hint_text("08:00, +30m, 31/12 09:30…")
                                .desired_width(170.0),
                        );
                        let commit = resp.lost_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if ui.button("Lưu").clicked() || commit {
                            match crate::scheduler::parse_custom_schedule_input(
                                &self.remind_custom_input,
                                now_sec,
                            ) {
                                Ok(ts) => save_at = Some(ts),
                                Err(e) => save_err = Some(e),
                            }
                        }
                    });
                    if let Some(e) = save_err.clone() {
                        ui.label(RichText::new(e).size(12.0).color(Color32::from_rgb(239, 68, 68)));
                    }
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if ui.button("Danh sách nhắc").clicked() {
                            self.reminder_modal_open = true;
                        }
                        if ui.button("Đóng").clicked() {
                            self.remind_pick_msg = None;
                            self.remind_custom_open = false;
                        }
                    });
                    let _ = (tid, mid);
                });
        }
        if let Some(ts) = save_at {
            if let Err(e) = self.save_reminder_at(ts) {
                self.show_toast(format!("⚠️ {e}"));
            }
            let _ = ctx;
        }
        // Modal quản lý list reminder (xem/xoá/nhảy tới).
        if self.reminder_modal_open {
            let mut close = false;
            let mut jump: Option<(String, String)> = None;
            let mut del: Option<i64> = None;
            let now_lbl = crate::login::unix_now() as i64;
            egui::Window::new(format!("⏰ Tin cần nhắc ({})", self.reminder_items.len()))
                .id(egui::Id::new("reminder_list_modal"))
                .collapsible(false)
                .resizable(true)
                .min_size(Vec2::new(380.0, 200.0))
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    if self.reminder_items.is_empty() {
                        ui.label(
                            RichText::new("Chưa có tin nào được nhắc. Chuột phải vào tin → “Nhắc tôi về tin này”.")
                                .size(12.5)
                                .color(pal.text_secondary),
                        );
                    } else {
                        egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                            for r in self.reminder_items.clone() {
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.set_min_width(230.0);
                                        let pv: String =
                                            r.text_preview.chars().take(60).collect();
                                        ui.label(
                                            RichText::new(if pv.is_empty() {
                                                "(không có text)".to_string()
                                            } else {
                                                pv
                                            })
                                            .size(12.5)
                                            .color(pal.text_primary)
                                            .strong(),
                                        );
                                        ui.label(
                                            RichText::new(crate::scheduler::format_reminder_time(
                                                r.due_at, now_lbl,
                                            ))
                                            .size(11.5)
                                            .color(pal.text_secondary),
                                        );
                                    });
                                    if ui.small_button("Xem").clicked() {
                                        jump = Some((r.thread_id.clone(), r.msg_id.clone()));
                                    }
                                    if ui.small_button("🗑 Xoá").clicked() {
                                        del = Some(r.id);
                                    }
                                });
                                ui.separator();
                            }
                        });
                    }
                    ui.add_space(4.0);
                    if ui.button("Đóng").clicked() {
                        close = true;
                    }
                });
            if let Some((tid, mid)) = jump {
                self.reminder_modal_open = false;
                self.jump_to_reminder(&tid, &mid);
            }
            if let Some(id) = del {
                let db = crate::store::db_path_for_account(&self.user_uin);
                if let Ok(mut st) = crate::store::MessageStore::open(&db) {
                    let _ = st.delete_reminder(id);
                }
                self.refresh_draft_reminder_cache();
            }
            if close {
                self.reminder_modal_open = false;
            }
        }
    }
}
