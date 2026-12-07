use super::*;

fn settings_btn_fill_secondary(pal: &ThemePalette) -> Color32 {
    if pal.is_dark {
        pal.bg_hover
    } else {
        Color32::from_rgb(241, 245, 249)
    }
}

fn settings_btn_primary(
    ui: &mut egui::Ui,
    label: impl Into<String>,
    pal: &ThemePalette,
) -> egui::Response {
    let btn = egui::Button::new(
        RichText::new(label.into())
            .size(12.5)
            .color(pal.primary_fg)
            .strong(),
    )
    .fill(pal.primary)
    .stroke(Stroke::NONE)
    .rounding(Rounding::same(7.0))
    .wrap_mode(egui::TextWrapMode::Extend)
    .min_size(Vec2::new(0.0, 30.0));
    ui.add(btn).on_hover_cursor(CursorIcon::PointingHand)
}

fn settings_btn_secondary(
    ui: &mut egui::Ui,
    label: impl Into<String>,
    pal: &ThemePalette,
) -> egui::Response {
    let btn = egui::Button::new(
        RichText::new(label.into())
            .size(12.5)
            .color(pal.text_primary),
    )
    .fill(settings_btn_fill_secondary(pal))
    .stroke(Stroke::new(1.0_f32, pal.border))
    .rounding(Rounding::same(7.0))
    .wrap_mode(egui::TextWrapMode::Extend)
    .min_size(Vec2::new(0.0, 30.0));
    ui.add(btn).on_hover_cursor(CursorIcon::PointingHand)
}

fn settings_btn_accent(
    ui: &mut egui::Ui,
    label: impl Into<String>,
    pal: &ThemePalette,
) -> egui::Response {
    let btn = egui::Button::new(
        RichText::new(label.into())
            .size(12.2)
            .color(pal.primary_hover)
            .strong(),
    )
    .fill(pal.soft_tint(pal.primary))
    .stroke(Stroke::new(1.0_f32, pal.soft_stroke(pal.primary)))
    .rounding(Rounding::same(7.0))
    .wrap_mode(egui::TextWrapMode::Extend)
    .min_size(Vec2::new(0.0, 30.0));
    ui.add(btn).on_hover_cursor(CursorIcon::PointingHand)
}

fn settings_btn_danger(
    ui: &mut egui::Ui,
    label: impl Into<String>,
    pal: &ThemePalette,
) -> egui::Response {
    let btn = egui::Button::new(
        RichText::new(label.into())
            .size(12.5)
            .color(pal.danger_text)
            .strong(),
    )
    .fill(pal.soft_tint(pal.danger))
    .stroke(Stroke::new(1.0_f32, pal.soft_stroke(pal.danger)))
    .rounding(Rounding::same(7.0))
    .wrap_mode(egui::TextWrapMode::Extend)
    .min_size(Vec2::new(0.0, 30.0));
    ui.add(btn).on_hover_cursor(CursorIcon::PointingHand)
}

fn settings_pill_btn(
    ui: &mut egui::Ui,
    label: &str,
    selected: bool,
    pal: &ThemePalette,
) -> egui::Response {
    let text = if selected {
        RichText::new(label)
            .size(12.2)
            .color(pal.primary_hover)
            .strong()
    } else {
        RichText::new(label).size(12.2).color(pal.text_primary)
    };
    let btn = egui::Button::new(text)
        .fill(if selected {
            pal.bg_selected
        } else {
            settings_btn_fill_secondary(pal)
        })
        .stroke(Stroke::new(
            if selected { 1.5_f32 } else { 1.0_f32 },
            if selected { pal.primary } else { pal.border },
        ))
        .rounding(Rounding::same(7.0))
        .wrap_mode(egui::TextWrapMode::Extend)
        .min_size(Vec2::new(0.0, 28.0));
    ui.add(btn).on_hover_cursor(CursorIcon::PointingHand)
}

fn settings_card_frame(pal: &ThemePalette) -> egui::Frame {
    egui::Frame::none()
        .fill(pal.bg_elevated)
        .stroke(Stroke::new(1.0_f32, pal.border))
        .rounding(Rounding::same(10.0))
        .inner_margin(Margin::symmetric(14.0, 12.0))
}

/// Compute corner popup height: full interactive card (`164.0`) vs locked compact card (`118.0`).
pub(super) fn popup_layout_height(allow_interact: bool) -> f32 {
    if allow_interact {
        164.0_f32
    } else {
        118.0_f32
    }
}

/// Compute optimal Zoom-style gallery tile rectangles so each tile (`aspect` width/height)
/// has maximum area and the bottom row is horizontally centered.
pub(crate) fn compute_call_gallery_tiles(
    count: usize,
    rect: Rect,
    gap: f32,
    aspect: f32,
) -> Vec<Rect> {
    let total_w = rect.width();
    let total_h = rect.height();
    if count == 0 || total_w <= 0.0 || total_h <= 0.0 {
        return Vec::new();
    }
    let aspect = if aspect > 0.05 { aspect } else { 16.0 / 9.0 };
    let mut best: Option<(usize, usize, f32, f32, f32, usize)> = None;
    for cols in 1..=count {
        let rows = count.div_ceil(cols);
        let cell_w = (total_w - ((cols - 1) as f32) * gap) / (cols as f32);
        let cell_h = (total_h - ((rows - 1) as f32) * gap) / (rows as f32);
        if cell_w <= 0.0 || cell_h <= 0.0 {
            continue;
        }
        let w = cell_w.min(cell_h * aspect);
        let h = w / aspect;
        let area = w * h;
        let waste = rows * cols - count;
        let take = match best {
            None => true,
            Some((_, _, _, _, best_area, best_waste)) => {
                area > best_area + 0.5 || ((area - best_area).abs() <= 0.5 && waste < best_waste)
            }
        };
        if take {
            best = Some((cols, rows, w.floor(), h.floor(), area, waste));
        }
    }
    let Some((cols, rows, tw, th, _, _)) = best else {
        return Vec::new();
    };
    let grid_h = (rows as f32) * th + ((rows - 1) as f32) * gap;
    let y0 = rect.top() + ((total_h - grid_h) * 0.5).max(0.0).floor();
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let row = i / cols;
        let col = i % cols;
        let in_row = if row + 1 == rows {
            count - cols * (rows - 1)
        } else {
            cols
        };
        let row_w = (in_row as f32) * tw + ((in_row - 1) as f32) * gap;
        let x0 = rect.left() + ((total_w - row_w) * 0.5).max(0.0).floor();
        out.push(Rect::from_min_size(
            Pos2::new(
                x0 + (col as f32) * (tw + gap),
                y0 + (row as f32) * (th + gap),
            ),
            Vec2::new(tw, th),
        ));
    }
    out
}

/// Compute per-stream aspect-preserving tile rectangles (e.g. mobile portrait `9:16` next to PC landscape `16:9`).
pub(crate) fn compute_call_fit_aspects(aspects: &[f32], rect: Rect, gap: f32) -> Vec<Rect> {
    let box_w = rect.width();
    let box_h = rect.height();
    if aspects.is_empty() || box_w <= 0.0 || box_h <= 0.0 {
        return Vec::new();
    }
    let clean: Vec<f32> = aspects
        .iter()
        .map(|&a| if a > 0.05 { a } else { 16.0 / 9.0 })
        .collect();
    if clean.len() == 1 {
        let a = clean[0];
        let mut w = box_w.min(box_h * a);
        let mut h = w / a;
        if h > box_h {
            h = box_h;
            w = h * a;
        }
        return vec![Rect::from_center_size(
            rect.center(),
            Vec2::new(w.floor(), h.floor()),
        )];
    }
    if clean.len() == 2 {
        let (a0, a1) = (clean[0], clean[1]);
        if box_h * (a0 + a1) + gap <= box_w {
            let w0 = (box_h * a0).floor();
            let w1 = (box_h * a1).floor();
            let total_w = w0 + w1 + gap;
            let x0 = rect.left() + ((box_w - total_w) * 0.5).floor();
            return vec![
                Rect::from_min_size(Pos2::new(x0, rect.top()), Vec2::new(w0, box_h)),
                Rect::from_min_size(Pos2::new(x0 + w0 + gap, rect.top()), Vec2::new(w1, box_h)),
            ];
        }
        if box_w / a0 + box_w / a1 + gap <= box_h {
            let h0 = (box_w / a0).floor();
            let h1 = (box_w / a1).floor();
            let total_h = h0 + h1 + gap;
            let y0 = rect.top() + ((box_h - total_h) * 0.5).floor();
            return vec![
                Rect::from_min_size(Pos2::new(rect.left(), y0), Vec2::new(box_w, h0)),
                Rect::from_min_size(Pos2::new(rect.left(), y0 + h0 + gap), Vec2::new(box_w, h1)),
            ];
        }
        let sum_a = a0 + a1;
        let hh = ((box_w - gap) / sum_a).floor();
        let ww0 = (hh * a0).floor();
        let ww1 = (hh * a1).floor();
        let tw = ww0 + ww1 + gap;
        let xx = rect.left() + ((box_w - tw) * 0.5).max(0.0).floor();
        let yy = rect.top() + ((box_h - hh) * 0.5).max(0.0).floor();
        return vec![
            Rect::from_min_size(Pos2::new(xx, yy), Vec2::new(ww0, hh)),
            Rect::from_min_size(Pos2::new(xx + ww0 + gap, yy), Vec2::new(ww1, hh)),
        ];
    }
    let avg = clean.iter().sum::<f32>() / (clean.len() as f32);
    compute_call_gallery_tiles(clean.len(), rect, gap, avg)
}

/// Compute Speaker View layout: `(main_stage_rect, thumbnail_strip_rects)`.
pub(crate) fn compute_call_speaker_layout(
    strip_count: usize,
    rect: Rect,
    gap: f32,
    aspect: f32,
) -> (Rect, Vec<Rect>) {
    let box_w = rect.width();
    let box_h = rect.height();
    if strip_count == 0 || box_w <= 0.0 || box_h <= 0.0 {
        return (rect, Vec::new());
    }
    let aspect = if aspect > 0.05 { aspect } else { 16.0 / 9.0 };
    let wide = box_w >= box_h * 1.15;
    if wide {
        let strip_w = (box_w * 0.22).floor().clamp(140.0, 210.0);
        let tile_w = strip_w;
        let tile_h = (tile_w / aspect).floor();
        let fit = (((box_h + gap) / (tile_h + gap)).floor() as usize).max(1);
        let vis = strip_count.min(fit);
        let total_h = (vis as f32) * tile_h + ((vis.saturating_sub(1)) as f32) * gap;
        let y0 = rect.top() + ((box_h - total_h) * 0.5).max(0.0).floor();
        let mut strip = Vec::with_capacity(vis);
        for i in 0..vis {
            strip.push(Rect::from_min_size(
                Pos2::new(rect.right() - strip_w, y0 + (i as f32) * (tile_h + gap)),
                Vec2::new(tile_w, tile_h),
            ));
        }
        let main = Rect::from_min_size(
            rect.min,
            Vec2::new((box_w - strip_w - gap).max(120.0), box_h),
        );
        (main, strip)
    } else {
        let strip_h = (box_h * 0.20).floor().clamp(84.0, 128.0);
        let tile_h = strip_h;
        let tile_w = (tile_h * aspect).floor();
        let fit = (((box_w + gap) / (tile_w + gap)).floor() as usize).max(1);
        let vis = strip_count.min(fit);
        let total_w = (vis as f32) * tile_w + ((vis.saturating_sub(1)) as f32) * gap;
        let x0 = rect.left() + ((box_w - total_w) * 0.5).max(0.0).floor();
        let mut strip = Vec::with_capacity(vis);
        for i in 0..vis {
            strip.push(Rect::from_min_size(
                Pos2::new(x0 + (i as f32) * (tile_w + gap), rect.bottom() - strip_h),
                Vec2::new(tile_w, tile_h),
            ));
        }
        let main = Rect::from_min_size(
            rect.min,
            Vec2::new(box_w, (box_h - strip_h - gap).max(120.0)),
        );
        (main, strip)
    }
}

/// Compute maximum remote tiles per page in Gallery View based on minimum readable tile width (`170px`).
pub(crate) fn compute_call_per_page(stage_w: f32) -> usize {
    let min_tile_w = 170.0_f32;
    let cols = (stage_w / min_tile_w).floor().clamp(1.0, 4.0) as usize;
    (cols * 2).max(2)
}

impl ZaloGuiApp {
    pub(super) fn render_profile_popover(&mut self, ctx: &egui::Context, pal: &ThemePalette) {
        if !self.profile_menu_open {
            return;
        }
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.profile_menu_open = false;
            return;
        }

        let mut close_menu = false;
        let mut do_logout = false;
        let mut do_wipe = false;
        let mut switch_target: Option<String> = None;
        let mut add_account = false;
        let accounts = self.account_menu_accounts.clone();
        let area_resp = egui::Area::new(Id::new("left_rail_profile_popover"))
            .order(egui::Order::Foreground)
            .fixed_pos(Pos2::new(68.0, 44.0))
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(pal.bg_elevated)
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .rounding(Rounding::same(12.0))
                    .inner_margin(Margin::same(10.0))
                    .show(ui, |ui| {
                        ui.set_width(220.0);
                        let display_user = if self.user_name.is_empty() {
                            "Người dùng Zalo"
                        } else {
                            &self.user_name
                        };
                        ui.label(
                            RichText::new(display_user)
                                .size(14.0)
                                .color(pal.text_primary)
                                .strong(),
                        );
                        ui.horizontal(|ui| {
                            let (dr, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                            ui.painter()
                                .circle_filled(dr.center(), 3.8, pal.accent_online);
                            ui.label(
                                RichText::new("Đang hoạt động")
                                    .size(11.5)
                                    .color(pal.text_secondary),
                            );
                        });
                        if !self.user_uin.is_empty() {
                            ui.label(
                                RichText::new(format!("UIN: {}", self.user_uin))
                                    .size(10.5)
                                    .color(pal.text_muted),
                            );
                        }

                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new("Tài khoản đã đăng nhập")
                                .size(10.5)
                                .color(pal.text_muted),
                        );
                        ui.add_space(2.0);
                        for acc in &accounts {
                            let is_current = acc.uin == self.user_uin;
                            let (row, resp) =
                                ui.allocate_exact_size(Vec2::new(200.0, 38.0), Sense::click());
                            if is_current {
                                ui.painter()
                                    .rect_filled(row, Rounding::same(8.0), pal.bg_selected);
                            } else if resp.hovered() {
                                ui.painter()
                                    .rect_filled(row, Rounding::same(8.0), pal.bg_input);
                            }
                            let name = acc.display_name.as_str();
                            let avatar = acc
                                .avatar
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty());
                            paint_user_avatar(
                                ui.painter(),
                                Pos2::new(row.left() + 19.0, row.center().y),
                                13.0,
                                name,
                                false,
                                avatar,
                                &self.sticker_textures,
                                &mut self.loading_stickers,
                            );
                            ui.painter().text(
                                Pos2::new(row.left() + 40.0, row.center().y),
                                egui::Align2::LEFT_CENTER,
                                truncate_chars(name, 17),
                                FontId::proportional(12.5),
                                pal.text_primary,
                            );
                            let unread = self.background_unread.get(&acc.uin).copied().unwrap_or(0);
                            if is_current {
                                ui.painter().text(
                                    Pos2::new(row.right() - 10.0, row.center().y),
                                    egui::Align2::RIGHT_CENTER,
                                    lucide::CHECK,
                                    FontId::proportional(13.0),
                                    pal.accent_online,
                                );
                            } else if unread > 0 {
                                let label = if unread > 99 {
                                    "99+".to_string()
                                } else {
                                    unread.to_string()
                                };
                                let badge_w = if label.len() > 2 { 28.0 } else { 20.0 };
                                let badge = Rect::from_center_size(
                                    Pos2::new(row.right() - 8.0 - badge_w / 2.0, row.center().y),
                                    Vec2::new(badge_w, 18.0),
                                );
                                ui.painter()
                                    .rect_filled(badge, Rounding::same(9.0), pal.danger);
                                ui.painter().text(
                                    badge.center(),
                                    egui::Align2::CENTER_CENTER,
                                    label,
                                    FontId::proportional(10.5),
                                    Color32::WHITE,
                                );
                            }
                            if !is_current
                                && resp
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text("Chuyển sang tài khoản này")
                                    .clicked()
                            {
                                switch_target = Some(acc.uin.clone());
                            }
                        }
                        {
                            let (row, resp) =
                                ui.allocate_exact_size(Vec2::new(200.0, 36.0), Sense::click());
                            if resp.hovered() {
                                ui.painter()
                                    .rect_filled(row, Rounding::same(8.0), pal.bg_input);
                            }
                            let icon_center = Pos2::new(row.left() + 19.0, row.center().y);
                            ui.painter().circle_filled(
                                icon_center,
                                13.0,
                                pal.primary.linear_multiply(0.16),
                            );
                            ui.painter().text(
                                icon_center,
                                egui::Align2::CENTER_CENTER,
                                lucide::PLUS,
                                FontId::proportional(14.0),
                                pal.primary_hover,
                            );
                            ui.painter().text(
                                Pos2::new(row.left() + 40.0, row.center().y),
                                egui::Align2::LEFT_CENTER,
                                "Thêm tài khoản",
                                FontId::proportional(12.5),
                                pal.primary_hover,
                            );
                            if resp
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .on_hover_text("Đăng nhập thêm tài khoản bằng mã QR hoặc số điện thoại")
                                .clicked()
                            {
                                add_account = true;
                            }
                        }

                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(4.0);
                        if ui
                            .add_sized(
                                [200.0, 28.0],
                                egui::Button::new(
                                    RichText::new(format!("{}  Quản lý tài khoản", lucide::USER))
                                        .size(12.2)
                                        .color(pal.text_primary),
                                )
                                .fill(Color32::TRANSPARENT),
                            )
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .clicked()
                        {
                            self.settings_modal_open = true;
                            self.settings_tab = SettingsTab::Account;
                            close_menu = true;
                        }

                        if ui
                            .add_sized(
                                [200.0, 28.0],
                                egui::Button::new(
                                    RichText::new(format!("{}  Nhật ký & Hồ sơ Social", lucide::NEWSPAPER))
                                        .size(12.2)
                                        .color(pal.text_primary),
                                )
                                .fill(Color32::TRANSPARENT),
                            )
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .clicked()
                        {
                            self.feed_modal_open = true;
                            self.trigger_feed_timeline_load();
                            close_menu = true;
                        }

                        if ui
                            .add_sized(
                                [200.0, 28.0],
                                egui::Button::new(
                                    RichText::new(format!("{}  Làm mới hội thoại", lucide::REFRESH))
                                        .size(12.2)
                                        .color(pal.text_primary),
                                )
                                .fill(Color32::TRANSPARENT),
                            )
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .on_hover_text("Làm mới danh bạ, nhóm và tin nhắn mới từ máy chủ Zalo")
                            .clicked()
                        {
                            if let Some(tx) = WORKER_TX.get() {
                                let _ = tx.send(WorkerCmd::RefreshThreadsManual);
                            }
                            self.status_msg = "⏳ Đang làm mới danh sách hội thoại…".into();
                            close_menu = true;
                        }

                        let theme_lbl = if self.dark_mode {
                            format!("{}  Chuyển giao diện Sáng", lucide::SUN)
                        } else {
                            format!("{}  Chuyển giao diện Tối", lucide::MOON)
                        };
                        if ui
                            .add_sized(
                                [200.0, 28.0],
                                egui::Button::new(
                                    RichText::new(theme_lbl).size(12.2).color(pal.text_primary),
                                )
                                .fill(Color32::TRANSPARENT),
                            )
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .clicked()
                        {
                            self.dark_mode = !self.dark_mode;
                            self.theme_dirty = true;
                            close_menu = true;
                        }
                        let has_upd = self
                            .update_info
                            .as_ref()
                            .map(|u| u.has_update)
                            .unwrap_or(false);
                        let upd_lbl = if has_upd {
                            format!(
                                "{}  Cập nhật mới (v{})",
                                lucide::SPARKLES,
                                self.update_info
                                    .as_ref()
                                    .map(|u| u.latest_version.as_str())
                                    .unwrap_or("")
                            )
                        } else {
                            format!(
                                "{}  Kiểm tra cập nhật (v{})",
                                lucide::REFRESH,
                                env!("CARGO_PKG_VERSION")
                            )
                        };
                        if ui
                            .add_sized(
                                [200.0, 28.0],
                                egui::Button::new(
                                    RichText::new(upd_lbl).size(12.2).color(if has_upd {
                                        pal.accent_online
                                    } else {
                                        pal.text_primary
                                    }),
                                )
                                .fill(Color32::TRANSPARENT),
                            )
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .clicked()
                        {
                            self.settings_modal_open = true;
                            self.settings_tab = SettingsTab::Update;
                            self.update_checking = true;
                            self.update_status =
                                "⏳ Đang kiểm tra bản cập nhật mới trên GitHub Releases…".into();
                            if let Some(tx) = WORKER_TX.get() {
                                let _ = tx.send(WorkerCmd::CheckForUpdates { silent: false });
                            }
                            close_menu = true;
                        }

                        if self.dev_mode {
                            let dev_lbl = if self.dev_panel_open {
                                "Đóng Dev Inspector"
                            } else {
                                "Mở Dev Inspector"
                            };
                            if ui
                                .add_sized(
                                    [200.0, 28.0],
                                    egui::Button::new(
                                        RichText::new(dev_lbl).size(12.2).color(pal.warning),
                                    )
                                    .fill(Color32::TRANSPARENT),
                                )
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .clicked()
                            {
                                self.dev_panel_open = !self.dev_panel_open;
                                if self.dev_panel_open {
                                    self.scanner_findings = logger::scan_logs();
                                }
                                close_menu = true;
                            }
                        }

                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(4.0);

                        if ui
                            .add_sized(
                                [200.0, 30.0],
                                egui::Button::new(
                                    RichText::new("Xoá dữ liệu tin nhắn cục bộ")
                                        .size(12.0)
                                        .color(pal.text_secondary),
                                )
                                .fill(pal.bg_input)
                                .stroke(Stroke::new(1.0_f32, pal.border))
                                .rounding(Rounding::same(7.0)),
                            )
                            .on_hover_text(
                                "Xoá zalo_history.db và threads_cache.json. Phiên đăng nhập giữ nguyên.",
                            )
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .clicked()
                        {
                            do_wipe = true;
                            close_menu = true;
                        }
                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(4.0);

                        if ui
                            .add_sized(
                                [200.0, 30.0],
                                egui::Button::new(
                                    RichText::new("Đăng xuất tài khoản")
                                        .size(12.5)
                                        .color(pal.danger_text)
                                        .strong(),
                                )
                                .fill(pal.soft_tint(pal.danger))
                                .stroke(Stroke::new(1.0_f32, pal.soft_stroke(pal.danger)))
                                .rounding(Rounding::same(7.0)),
                            )
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .clicked()
                        {
                            do_logout = true;
                            close_menu = true;
                        }
                        ui.add_space(4.0);
                        if ui
                            .add_sized(
                                [200.0, 28.0],
                                egui::Button::new(
                                    RichText::new(format!(
                                        "{}  Thoát hoàn toàn (Ctrl+Q)",
                                        lucide::X
                                    ))
                                    .size(12.0)
                                    .color(pal.text_secondary),
                                )
                                .fill(pal.bg_input)
                                .stroke(Stroke::new(1.0_f32, pal.border))
                                .rounding(Rounding::same(7.0)),
                            )
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .clicked()
                        {
                            #[cfg(windows)]
                            self.begin_windows_quit(ctx);
                            #[cfg(not(windows))]
                            {
                                self.allow_quit = true;
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                std::process::exit(0);
                            }
                        }
                    });
            });

        if ctx.input(|i| i.pointer.any_click())
            && !area_resp.response.hovered()
            && ctx
                .input(|i| i.pointer.interact_pos())
                .map(|p| p.x > 64.0 || p.y > 60.0)
                .unwrap_or(false)
        {
            close_menu = true;
        }

        if do_logout {
            // Issue #130: Ask for confirmation before logging out.
            self.logout_confirm_open = true;
        }
        if do_wipe {
            // Destructive and irreversible, so it asks first.
            self.wipe_confirm_open = true;
        }
        if let Some(target_uin) = switch_target {
            self.switch_to_saved_account(target_uin);
            close_menu = true;
        }
        if add_account {
            self.begin_add_account();
            close_menu = true;
        }
        if close_menu {
            self.profile_menu_open = false;
        }
    }

    pub(super) fn render_toast_overlay(&mut self, ctx: &egui::Context, pal: &ThemePalette) {
        let is_locked = self.app_locked;
        let mask_avatar = self.should_mask_notifications();
        let allow_interact = crate::app_lock::popup_allows_interaction(is_locked);
        fn get_desktop_bottom_right_pos(ctx: &egui::Context, popup_w: f32, popup_h: f32) -> Pos2 {
            #[cfg(target_os = "windows")]
            if let Some(work) = super::win32_frameless::active_window_work_area() {
                let scale = ctx.pixels_per_point().max(1.0);
                let left_pt = work.left as f32 / scale;
                let top_pt = work.top as f32 / scale;
                let right_pt = work.right as f32 / scale;
                let bottom_pt = work.bottom as f32 / scale;
                return Pos2::new(
                    (right_pt - popup_w - 14.0).max(left_pt + 14.0),
                    (bottom_pt - popup_h - 14.0).max(top_pt + 14.0),
                );
            }
            if let Some(mon) = ctx.input(|i| i.viewport().monitor_size) {
                if mon.x > popup_w && mon.y > popup_h {
                    return Pos2::new(
                        (mon.x - popup_w - 14.0).max(14.0),
                        (mon.y - popup_h - 48.0).max(14.0),
                    );
                }
            }
            Pos2::new(1120.0, 680.0)
        }
        let screen = ctx.screen_rect();

        // 1. Native desktop corner mini popup (`show_viewport_immediate`, zero PowerShell latency)
        let mut jump_to_tid: Option<String> = None;
        let mut quick_reply_send: Option<(String, bool, String)> = None;
        let mut close_popup = false;

        if let Some(ref mut popup) = self.incoming_popup {
            let bubble_mode = self.settings.tray_bubble_mode;
            let popup_duration_ms: u64 = if bubble_mode == super::TrayBubbleMode::Simple {
                5000
            } else {
                6500
            };
            let elapsed_ms = popup.created_at.elapsed().as_millis() as u64;
            // Linux/macOS already get an OS banner (os_notify); the extra window lags on Wayland.
            if elapsed_ms >= popup_duration_ms
                || !self.settings.enable_notifications
                || bubble_mode == super::TrayBubbleMode::Off
                || cfg!(not(target_os = "windows"))
            {
                close_popup = true;
            } else if bubble_mode == super::TrayBubbleMode::Simple {
                const POPUP_TITLE: &str = "ctdozlite — Tin nhắn mới";
                ctx.request_repaint_after(Duration::from_millis(40));
                let popup_w = 244.0_f32;
                let popup_h = 44.0_f32;
                let corner_pos = get_desktop_bottom_right_pos(ctx, popup_w, popup_h);
                let vp_id = egui::ViewportId::from_hash_of("zalo_corner_notification_popup");
                let builder = egui::ViewportBuilder::default()
                    .with_title(POPUP_TITLE)
                    .with_decorations(false)
                    .with_always_on_top()
                    .with_taskbar(false)
                    .with_resizable(false)
                    .with_active(false)
                    .with_position(corner_pos)
                    .with_inner_size([popup_w, popup_h]);

                let tid_cl = popup.thread_id.clone();
                let simple_text = super::format_simple_tray_notification(
                    self.unread_counts.values().sum::<usize>().max(popup.unread_total),
                );
                let mut paused = false;
                let anim_enabled = self.settings.animations_enabled;
                let anim_speed = self.settings.normalized_animation_speed();

                ctx.show_viewport_immediate(vp_id, builder, |vp_ctx, _class| {
                    #[cfg(target_os = "windows")]
                    if super::win32_frameless::sync_frameless_window_by_title(POPUP_TITLE, true) {
                        vp_ctx.request_repaint();
                    }
                    pal.apply_to_ctx_with_anim(vp_ctx, anim_enabled, anim_speed);
                    vp_ctx.request_repaint_after(Duration::from_millis(40));
                    if vp_ctx.input(|i| i.pointer.has_pointer()) {
                        paused = true;
                    }
                    if vp_ctx.input(|i| i.key_pressed(Key::Escape)) {
                        close_popup = true;
                    }
                    egui::CentralPanel::default()
                        .frame(
                            egui::Frame::none()
                                .fill(pal.bg_elevated)
                                .stroke(Stroke::new(1.0_f32, pal.primary))
                                .rounding(Rounding::same(10.0))
                                .inner_margin(Margin::symmetric(12.0, 8.0)),
                        )
                        .show(vp_ctx, |ui| {
                            let full_rect = ui.max_rect();
                            ui.horizontal_centered(|ui| {
                                ui.label(
                                    RichText::new(lucide::BELL)
                                        .size(14.0)
                                        .color(pal.primary_hover),
                                );
                                ui.add_space(4.0);
                                let label_sense = if allow_interact {
                                    Sense::click()
                                } else {
                                    Sense::hover()
                                };
                                let mut text_resp = ui.add(
                                    egui::Label::new(
                                        RichText::new(&simple_text)
                                            .size(13.0)
                                            .strong()
                                            .color(pal.text_primary),
                                    )
                                    .sense(label_sense),
                                );
                                if allow_interact {
                                    text_resp = text_resp.on_hover_cursor(CursorIcon::PointingHand);
                                }
                                if allow_interact && text_resp.clicked() {
                                    jump_to_tid = Some(tid_cl.clone());
                                    close_popup = true;
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let dismiss_btn = ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(lucide::X)
                                                    .size(11.0)
                                                    .color(pal.text_muted),
                                            )
                                            .frame(false),
                                        )
                                        .on_hover_cursor(CursorIcon::PointingHand);
                                    if dismiss_btn.clicked() {
                                        close_popup = true;
                                    }
                                });
                            });
                            if allow_interact
                                && !close_popup
                                && vp_ctx.input(|i| i.pointer.primary_clicked())
                                && vp_ctx
                                    .input(|i| i.pointer.interact_pos())
                                    .map(|p| full_rect.contains(p))
                                    .unwrap_or(false)
                            {
                                jump_to_tid = Some(tid_cl.clone());
                                close_popup = true;
                            }
                        });
                });

                if paused {
                    popup.created_at = std::time::Instant::now();
                }
            } else {
                const POPUP_DURATION_MS: u64 = 6500;
                const POPUP_TITLE: &str = "ctdozlite — Tin nhắn mới";
                ctx.request_repaint_after(Duration::from_millis(40));
                let popup_w = 376.0_f32;
                // Fits header + one-line name + two-line preview + quick reply; the preview is
                // capped at two lines below so long messages cannot push the reply bar out.
                let popup_h = popup_layout_height(allow_interact);
                let corner_pos = get_desktop_bottom_right_pos(ctx, popup_w, popup_h);
                let vp_id = egui::ViewportId::from_hash_of("zalo_corner_notification_popup");
                let builder = egui::ViewportBuilder::default()
                    .with_title(POPUP_TITLE)
                    .with_decorations(false)
                    .with_always_on_top()
                    .with_taskbar(false)
                    .with_resizable(false)
                    .with_position(corner_pos)
                    .with_inner_size([popup_w, popup_h]);

                let tid_cl = popup.thread_id.clone();
                let s_name = popup.sender_name.clone();
                let p_text = popup.preview_text.clone();
                let is_grp = popup.is_group;
                let unread_cnt = popup.unread_total;
                let avt_tex = popup
                    .avatar_url
                    .as_ref()
                    .map(|u| crate::gui::thumb_cache_key(u))
                    .and_then(|k| self.sticker_textures.get(&k).cloned());
                let logo_tex = self.app_logo_texture.clone();
                let mut draft_local = popup.reply_draft.clone();
                let mut paused = !draft_local.trim().is_empty();
                let anim_enabled = self.settings.animations_enabled;
                let anim_speed = self.settings.normalized_animation_speed();

                ctx.show_viewport_immediate(vp_id, builder, |vp_ctx, _class| {
                    #[cfg(target_os = "windows")]
                    if super::win32_frameless::sync_frameless_window_by_title(POPUP_TITLE, true) {
                        vp_ctx.request_repaint();
                    }
                    pal.apply_to_ctx_with_anim(vp_ctx, anim_enabled, anim_speed);
                    vp_ctx.request_repaint_after(Duration::from_millis(40));
                    if vp_ctx.input(|i| i.pointer.has_pointer()) {
                        paused = true;
                    }
                    if vp_ctx.input(|i| i.key_pressed(Key::Escape)) {
                        close_popup = true;
                    }

                    let card_bg = pal.bg_elevated;
                    egui::CentralPanel::default()
                        .frame(
                            egui::Frame::none()
                                .fill(card_bg)
                                .stroke(Stroke::new(1.0_f32, pal.border))
                                .rounding(Rounding::same(12.0))
                                .inner_margin(Margin::symmetric(14.0, 10.0)),
                        )
                        .show(vp_ctx, |ui| {
                            let full_rect = ui.max_rect();

                            ui.horizontal(|ui| {
                                if let Some(ref ltex) = logo_tex {
                                    ui.add(
                                        egui::Image::from_texture((ltex.id(), Vec2::splat(15.0)))
                                            .rounding(Rounding::same(6.0)),
                                    );
                                } else {
                                    let (dr, _) =
                                        ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                                    ui.painter().circle_filled(dr.center(), 4.0, pal.primary);
                                }
                                ui.label(
                                    RichText::new("ctdozlite · Tin nhắn mới")
                                        .size(11.5)
                                        .color(pal.text_secondary)
                                        .strong(),
                                );
                                if unread_cnt > 1 {
                                    egui::Frame::none()
                                        .fill(pal.primary)
                                        .rounding(Rounding::same(11.0))
                                        .inner_margin(Margin::symmetric(6.0, 1.5))
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new(format!("{unread_cnt} chưa đọc"))
                                                    .size(10.5)
                                                    .color(Color32::WHITE)
                                                    .strong(),
                                            );
                                        });
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let close_btn = egui::Button::new(
                                            RichText::new(lucide::X)
                                                .size(12.5)
                                                .color(pal.text_muted),
                                        )
                                        .frame(false);
                                        if ui
                                            .add(close_btn)
                                            .on_hover_cursor(CursorIcon::PointingHand)
                                            .on_hover_text("Đóng thông báo (Esc)")
                                            .clicked()
                                        {
                                            close_popup = true;
                                        }
                                        if allow_interact {
                                            ui.add_space(4.0);
                                            let open_fg = if pal.is_dark {
                                                Color32::from_rgb(147, 197, 253)
                                            } else {
                                                pal.primary
                                            };
                                            let open_bg = if pal.is_dark {
                                                Color32::from_rgb(30, 58, 95)
                                            } else {
                                                Color32::from_rgb(232, 241, 255)
                                            };
                                            let open_btn = egui::Button::new(
                                                RichText::new("Mở chat")
                                                    .size(11.5)
                                                    .color(open_fg)
                                                    .strong(),
                                            )
                                            .fill(open_bg)
                                            .stroke(Stroke::NONE)
                                            .rounding(Rounding::same(6.0))
                                            .min_size(Vec2::new(62.0, 24.0));
                                            if ui
                                                .add(open_btn)
                                                .on_hover_cursor(CursorIcon::PointingHand)
                                                .clicked()
                                            {
                                                jump_to_tid = Some(tid_cl.clone());
                                                close_popup = true;
                                            }
                                        }
                                    },
                                );
                            });

                            ui.add_space(6.0);

                            // Body row: Avatar + Sender + Message Preview (clickable to jump to chat)
                            let body_resp = ui
                                .horizontal(|ui| {
                                    let (av_rect, _) =
                                        ui.allocate_exact_size(Vec2::splat(42.0), Sense::hover());
                                    if mask_avatar {
                                        ui.painter().circle_filled(
                                            av_rect.center(),
                                            21.0,
                                            pal.bg_hover,
                                        );
                                        ui.painter().text(
                                            av_rect.center(),
                                            egui::Align2::CENTER_CENTER,
                                            lucide::LOCK,
                                            FontId::proportional(16.0),
                                            pal.text_secondary,
                                        );
                                    } else {
                                        if let Some(ref tex) = avt_tex {
                                            let mut mesh = egui::Mesh::with_texture(tex.id());
                                            let center = av_rect.center();
                                            let r = 21.0_f32;
                                            let segs = 28usize;
                                            mesh.vertices.push(egui::epaint::Vertex {
                                                pos: center,
                                                uv: Pos2::new(0.5, 0.5),
                                                color: Color32::WHITE,
                                            });
                                            for i in 0..=segs {
                                                let a = (i as f32 / segs as f32)
                                                    * std::f32::consts::TAU;
                                                let (s, c) = a.sin_cos();
                                                mesh.vertices.push(egui::epaint::Vertex {
                                                    pos: Pos2::new(
                                                        center.x + c * r,
                                                        center.y + s * r,
                                                    ),
                                                    uv: Pos2::new(0.5 + c * 0.5, 0.5 + s * 0.5),
                                                    color: Color32::WHITE,
                                                });
                                            }
                                            for i in 1..=segs {
                                                mesh.indices.extend_from_slice(&[
                                                    0,
                                                    i as u32,
                                                    (i + 1) as u32,
                                                ]);
                                            }
                                            ui.painter().add(egui::Shape::mesh(mesh));
                                        } else {
                                            ui.painter().circle_filled(
                                                av_rect.center(),
                                                21.0,
                                                avatar_color_for(&s_name, is_grp),
                                            );
                                            let ch = s_name
                                                .chars()
                                                .find(|c| c.is_alphanumeric())
                                                .unwrap_or('Z')
                                                .to_uppercase()
                                                .to_string();
                                            ui.painter().text(
                                                av_rect.center(),
                                                egui::Align2::CENTER_CENTER,
                                                ch,
                                                FontId::proportional(16.0),
                                                Color32::WHITE,
                                            );
                                        }
                                        let dot_pos =
                                            Pos2::new(av_rect.right() - 4.0, av_rect.bottom() - 4.0);
                                        ui.painter().circle_filled(dot_pos, 5.5, card_bg);
                                        ui.painter().circle_filled(dot_pos, 4.0, pal.accent_online);
                                    }

                                    ui.add_space(8.0);
                                    ui.vertical(|ui| {
                                        ui.set_max_width(popup_w - 86.0);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&s_name)
                                                    .size(13.5)
                                                    .color(pal.text_primary)
                                                    .strong(),
                                            )
                                            .truncate(),
                                        );
                                        ui.add_space(2.0);
                                        // At most two lines, ending in "…" when longer.
                                        let mut job = egui::text::LayoutJob::simple(
                                            p_text.clone(),
                                            FontId::proportional(12.0),
                                            pal.text_secondary,
                                            ui.available_width(),
                                        );
                                        job.wrap.max_rows = 2;
                                        ui.add(egui::Label::new(job).selectable(false));
                                    });
                                })
                                .response;

                            if allow_interact {
                                let body_click = ui.interact(
                                    body_resp.rect,
                                    Id::new("popup_body_jump_click"),
                                    Sense::click(),
                                );
                                if body_click.hovered() {
                                    vp_ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                if body_click.clicked() {
                                    jump_to_tid = Some(tid_cl.clone());
                                    close_popup = true;
                                }

                                ui.add_space(6.0);

                                // Quick Reply bar right inside the corner popup
                                ui.horizontal(|ui| {
                                    let input_w = (ui.available_width() - 58.0).max(160.0);
                                    let te_resp = ui.add_sized(
                                        [input_w, 29.0],
                                        egui::TextEdit::singleline(&mut draft_local)
                                            .hint_text(
                                                RichText::new("Trả lời nhanh… (Enter để gửi)")
                                                    .color(pal.text_muted),
                                            )
                                            .margin(Margin::symmetric(8.0, 5.0))
                                            .font(FontId::proportional(12.0)),
                                    );
                                    if te_resp.has_focus() {
                                        paused = true;
                                    }
                                    let enter_send = te_resp.lost_focus()
                                        && vp_ctx.input(|i| i.key_pressed(Key::Enter));
                                    let btn_send = ui
                                        .add_sized(
                                            [50.0, 29.0],
                                            egui::Button::new(
                                                RichText::new("Gửi")
                                                    .size(12.0)
                                                    .color(pal.primary_fg)
                                                    .strong(),
                                            )
                                            .fill(pal.primary)
                                            .stroke(Stroke::NONE)
                                            .rounding(Rounding::same(6.0)),
                                        )
                                        .on_hover_cursor(CursorIcon::PointingHand)
                                        .clicked();
                                    if (enter_send || btn_send) && !draft_local.trim().is_empty() {
                                        quick_reply_send = Some((
                                            tid_cl.clone(),
                                            is_grp,
                                            draft_local.trim().to_string(),
                                        ));
                                        draft_local.clear();
                                        close_popup = true;
                                    }
                                });
                            }

                            let frac = if paused {
                                1.0_f32
                            } else {
                                (1.0 - (elapsed_ms as f32 / POPUP_DURATION_MS as f32))
                                    .clamp(0.0, 1.0)
                            };
                            let bar_y = full_rect.bottom() + 5.0;
                            ui.painter().rect_filled(
                                Rect::from_min_size(
                                    Pos2::new(full_rect.left(), bar_y),
                                    Vec2::new(full_rect.width() * frac, 2.5),
                                ),
                                Rounding::same(1.25),
                                pal.primary,
                            );
                        });
                });

                popup.reply_draft = draft_local;
                if paused {
                    popup.created_at = std::time::Instant::now();
                }
            }
        }
        if close_popup {
            self.incoming_popup = None;
            ctx.request_repaint();
        }
        if allow_interact {
            if let Some((tid, is_group, text)) = quick_reply_send {
                let now_ts = crate::login::unix_now() as i64;
                let now_time = crate::ui::clock();
                if let Some(t) = self.threads.iter_mut().find(|t| t.id == tid) {
                    t.preview = format!("Bạn: {text}");
                    t.time = now_time.clone();
                    t.messages.push(ChatMessage {
                        id: format!("local_{now_ts}"),
                        sender: "Bạn".into(),
                        text: text.clone(),
                        time: now_time,
                        is_outgoing: true,
                        ts: now_ts,
                        ..Default::default()
                    });
                }
                self.unread_counts.remove(&tid);
                if let Some(tx) = WORKER_TX.get() {
                    let _ = tx.send(WorkerCmd::SendMessage {
                        to_id: tid,
                        text,
                        is_group,
                    });
                }
                self.show_toast(format!("{} Đã gửi trả lời nhanh", lucide::CHECK));
            }
            if let Some(tid) = jump_to_tid {
                if let Some(idx) = self.threads.iter().position(|t| t.id == tid) {
                    self.selected_thread_index = idx;
                    self.unread_counts.remove(&tid);
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            }
        }

        if screen.width() < 64.0 || screen.height() < 64.0 {
            return;
        }

        if !super::toast_overlay_allows_standard_toast(is_locked) {
            return;
        }
        let Some((ref text, ts)) = self.toast_notice else {
            return;
        };
        let text = text.clone();
        let reveal_path = if allow_interact {
            self.toast_reveal_path.clone()
        } else {
            None
        };
        // A toast with a button stays longer so there is time to reach it.
        let lifetime = if reveal_path.is_some() { 6000 } else { 2500 };
        if ts.elapsed() > Duration::from_millis(lifetime) {
            self.toast_notice = None;
            self.toast_reveal_path = None;
            return;
        }
        let slide = if self.settings.animations_enabled {
            let dur = (0.18 / self.settings.normalized_animation_speed()).max(0.05);
            let raw = (ts.elapsed().as_secs_f32() / dur).clamp(0.0, 1.0);
            if raw < 1.0 {
                ctx.request_repaint();
            }
            self.anim_value(ctx, Id::new("floating_toast_slide"), raw, 0.08)
        } else {
            ctx.request_repaint_after(Duration::from_millis(200));
            1.0
        };
        let toast_w = (screen.width() - 28.0).clamp(180.0, 340.0);
        let slide_y = (1.0 - slide) * 14.0;
        // The button row makes the toast taller; lift it so it stays on screen.
        let bottom_gap = if reveal_path.is_some() { 92.0 } else { 54.0 };
        let mut reveal_clicked = false;
        let area = egui::Area::new(Id::new("floating_toast_notice"))
            .order(egui::Order::Tooltip)
            .fixed_pos(Pos2::new(
                (screen.right() - toast_w - 14.0).max(screen.left() + 14.0),
                (screen.bottom() - bottom_gap + slide_y).max(screen.top() + 14.0),
            ))
            .interactable(reveal_path.is_some())
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(pal.bg_elevated)
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .rounding(Rounding::same(10.0))
                    .inner_margin(Margin::symmetric(14.0, 9.0))
                    .show(ui, |ui| {
                        ui.set_max_width((toast_w - 28.0).max(120.0));
                        let max_r = ui.max_rect();
                        ui.painter().rect_filled(
                            Rect::from_min_size(
                                Pos2::new(max_r.left() - 14.0, max_r.top() - 9.0),
                                Vec2::new(2.0, 32.0),
                            ),
                            Rounding {
                                nw: 10.0,
                                sw: 10.0,
                                ne: 0.0,
                                se: 0.0,
                            },
                            pal.primary,
                        );
                        ui.horizontal(|ui| {
                            let (dr, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                            ui.painter()
                                .circle_filled(dr.center(), 4.0, pal.accent_online);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&text)
                                        .size(12.0)
                                        .color(pal.text_primary)
                                        .strong(),
                                )
                                .wrap(),
                            );
                        });
                        if reveal_path.is_some() {
                            ui.add_space(6.0);
                            let btn = egui::Button::new(
                                RichText::new(format!("{} Mở thư mục", lucide::FOLDER_OPEN))
                                    .size(11.8)
                                    .color(pal.text_primary),
                            )
                            .fill(pal.bg_app)
                            .stroke(Stroke::new(1.0_f32, pal.border))
                            .rounding(Rounding::same(6.0))
                            .min_size(Vec2::new(96.0, 26.0));
                            reveal_clicked = ui
                                .add(btn)
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .on_hover_text("Mở thư mục chứa tập tin vừa lưu")
                                .clicked();
                        }
                    });
            });
        if let Some(path) = reveal_path {
            if reveal_clicked {
                super::reveal_in_file_manager(&path);
                self.toast_notice = None;
                self.toast_reveal_path = None;
            } else if ctx
                .input(|i| i.pointer.hover_pos())
                .is_some_and(|p| area.response.rect.contains(p))
            {
                // Hold the toast while the pointer is on it; restart the countdown with the
                // slide-in already finished.
                if let Some((_, ts)) = self.toast_notice.as_mut() {
                    *ts = std::time::Instant::now() - Duration::from_millis(1000);
                }
            }
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    }

    pub(super) fn render_phone_lookup_modal(&mut self, ctx: &egui::Context, pal: &ThemePalette) {
        if !self.phone_modal_open {
            return;
        }
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.phone_modal_open = false;
            return;
        }

        let mut open = true;
        let mut trigger_lookup: Option<String> = None;
        let mut open_chat_user: Option<crate::chat::PhoneLookupResult> = None;
        let mut add_friend_user: Option<(String, String)> = None;

        egui::Window::new("Tìm kiếm Số điện thoại & Kết bạn Zalo")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .default_width((ctx.screen_rect().width() * 0.78).clamp(280.0, 390.0))
            .frame(
                egui::Frame::window(&ctx.style())
                    .fill(pal.bg_elevated)
                    .rounding(Rounding::same(14.0))
                    .stroke(Stroke::new(1.2_f32, pal.primary))
                    .inner_margin(Margin::symmetric(20.0, 16.0)),
            )
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(
                        "Nhập số điện thoại để tìm tài khoản Zalo (VD: 0912345678 hoặc +84...):",
                    )
                    .size(12.2)
                    .color(pal.text_secondary),
                );
                ui.add_space(6.0);

                ui.horizontal(|ui| {
                    let te = egui::TextEdit::singleline(&mut self.phone_modal_input)
                        .hint_text("Số điện thoại Zalo...")
                        .margin(Margin::symmetric(10.0, 7.0))
                        .desired_width(250.0);
                    let resp = ui.add(te);
                    let enter = (resp.lost_focus() || resp.has_focus())
                        && ui.input(|i| i.key_pressed(Key::Enter));

                    let search_btn = egui::Button::new(
                        RichText::new("Tìm kiếm")
                            .size(12.8)
                            .color(Color32::WHITE)
                            .strong(),
                    )
                    .fill(pal.primary)
                    .rounding(Rounding::same(8.0))
                    .min_size(Vec2::new(88.0, 32.0));

                    if (ui
                        .add(search_btn)
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .clicked()
                        || enter)
                        && !self.phone_modal_input.trim().is_empty()
                    {
                        trigger_lookup = Some(self.phone_modal_input.trim().to_string());
                    }
                });

                ui.add_space(12.0);

                if self.phone_lookup_loading {
                    ui.vertical_centered(|ui| {
                        ui.add_space(16.0);
                        ui.spinner();
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("Đang tra cứu hồ sơ Zalo theo số điện thoại…")
                                .size(12.5)
                                .color(pal.text_secondary),
                        );
                        ui.add_space(12.0);
                    });
                } else if let Some(ref err) = self.phone_lookup_error {
                    egui::Frame::none()
                        .fill(pal.danger.linear_multiply(0.14))
                        .stroke(Stroke::new(1.0_f32, pal.danger))
                        .rounding(Rounding::same(10.0))
                        .inner_margin(Margin::symmetric(12.0, 10.0))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(format!("Không tìm thấy: {err}"))
                                    .size(12.5)
                                    .color(pal.text_primary)
                                    .strong(),
                            );
                        });
                } else if let Some(ref prof) = self.phone_lookup_result {
                    egui::Frame::none()
                        .fill(pal.bg_input)
                        .stroke(Stroke::new(1.0_f32, pal.border))
                        .rounding(Rounding::same(12.0))
                        .inner_margin(Margin::symmetric(14.0, 12.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let (av_rect, _) =
                                    ui.allocate_exact_size(Vec2::splat(54.0), Sense::hover());
                                paint_user_avatar(
                                    ui.painter(),
                                    av_rect.center(),
                                    27.0,
                                    &prof.display_name,
                                    false,
                                    Some(prof.avatar.as_str()),
                                    &self.sticker_textures,
                                    &mut self.loading_stickers,
                                );

                                ui.add_space(6.0);
                                ui.vertical(|ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(&prof.display_name)
                                                .size(15.0)
                                                .color(pal.text_primary)
                                                .strong(),
                                        );
                                        let (f_lbl, f_col) = match prof.friendship {
                                            crate::chat::FriendshipStatus::Friend => {
                                                (format!("{} Bạn bè", lucide::CHECK), pal.accent_online)
                                            }
                                            crate::chat::FriendshipStatus::IncomingPending => {
                                                ("Chờ bạn đồng ý".to_string(), pal.primary_hover)
                                            }
                                            crate::chat::FriendshipStatus::OutgoingPending => {
                                                ("Đã gửi lời mời".to_string(), pal.warning)
                                            }
                                            crate::chat::FriendshipStatus::Stranger => {
                                                ("Chưa kết bạn".to_string(), pal.stranger_fg())
                                            }
                                            crate::chat::FriendshipStatus::Unknown => {
                                                ("Đang kiểm tra…".to_string(), pal.text_muted)
                                            }
                                        };
                                        egui::Frame::none()
                                            .fill(pal.soft_tint(f_col))
                                            .stroke(Stroke::new(1.0_f32, pal.soft_stroke(f_col)))
                                            .rounding(Rounding::same(5.0))
                                            .inner_margin(Margin::symmetric(6.0, 2.0))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    RichText::new(f_lbl)
                                                        .size(10.5)
                                                        .color(f_col)
                                                        .strong(),
                                                );
                                            });
                                    });
                                    ui.label(
                                        RichText::new(format!(
                                            "SĐT: {} · UID: {}",
                                            prof.phone, prof.user_id
                                        ))
                                        .size(11.5)
                                        .color(pal.text_secondary),
                                    );
                                    if !prof.status.is_empty() {
                                        ui.label(
                                            RichText::new(&prof.status)
                                                .size(11.5)
                                                .color(pal.text_muted),
                                        );
                                    }
                                });
                            });

                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                let chat_btn = egui::Button::new(
                                    RichText::new("Nhắn tin ngay")
                                        .size(12.5)
                                        .color(Color32::WHITE)
                                        .strong(),
                                )
                                .fill(pal.primary)
                                .rounding(Rounding::same(8.0))
                                .min_size(Vec2::new(155.0, 32.0));
                                if ui
                                    .add(chat_btn)
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    open_chat_user = Some(prof.clone());
                                }

                                match prof.friendship {
                                    crate::chat::FriendshipStatus::Friend => {
                                        let badge_btn = egui::Button::new(
                                            RichText::new(format!(
                                                "{} Đã là bạn bè",
                                                lucide::CHECK
                                            ))
                                            .size(12.2)
                                            .color(pal.accent_online)
                                            .strong(),
                                        )
                                        .fill(pal.soft_tint(pal.accent_online))
                                        .stroke(Stroke::new(1.0_f32, pal.soft_stroke(pal.accent_online)))
                                        .rounding(Rounding::same(8.0))
                                        .min_size(Vec2::new(155.0, 32.0));
                                        ui.add_enabled(false, badge_btn);
                                    }
                                    crate::chat::FriendshipStatus::OutgoingPending => {
                                        let pending_btn = egui::Button::new(
                                            RichText::new("Đã gửi lời mời")
                                                .size(12.2)
                                                .color(pal.warning)
                                                .strong(),
                                        )
                                        .fill(pal.soft_tint(pal.warning))
                                        .stroke(Stroke::new(1.0_f32, pal.soft_stroke(pal.warning)))
                                        .rounding(Rounding::same(8.0))
                                        .min_size(Vec2::new(155.0, 32.0));
                                        ui.add_enabled(false, pending_btn);
                                    }
                                    crate::chat::FriendshipStatus::IncomingPending => {
                                        let accept_btn = egui::Button::new(
                                            RichText::new(format!(
                                                "{} Đồng ý kết bạn",
                                                lucide::CHECK
                                            ))
                                            .size(12.5)
                                            .color(Color32::WHITE)
                                            .strong(),
                                        )
                                        .fill(pal.accent_online)
                                        .rounding(Rounding::same(8.0))
                                        .min_size(Vec2::new(155.0, 32.0));
                                        if ui
                                            .add(accept_btn)
                                            .on_hover_cursor(CursorIcon::PointingHand)
                                            .clicked()
                                        {
                                            add_friend_user = Some((
                                                prof.user_id.clone(),
                                                prof.display_name.clone(),
                                            ));
                                        }
                                    }
                                    _ => {
                                        let friend_btn = egui::Button::new(
                                            RichText::new(format!(
                                                "{} Kết bạn Zalo",
                                                lucide::USER_PLUS
                                            ))
                                            .size(12.5)
                                            .color(pal.accent_online)
                                            .strong(),
                                        )
                                        .fill(pal.soft_tint(pal.accent_online))
                                        .stroke(Stroke::new(1.0_f32, pal.soft_stroke(pal.accent_online)))
                                        .rounding(Rounding::same(8.0))
                                        .min_size(Vec2::new(155.0, 32.0));
                                        if ui
                                            .add(friend_btn)
                                            .on_hover_cursor(CursorIcon::PointingHand)
                                            .clicked()
                                        {
                                            add_friend_user = Some((
                                                prof.user_id.clone(),
                                                prof.display_name.clone(),
                                            ));
                                        }
                                    }
                                }
                            });
                        });
                }
            });

        if let Some(phone_q) = trigger_lookup {
            self.phone_lookup_loading = true;
            self.phone_lookup_error = None;
            self.phone_lookup_result = None;
            if let Some(tx) = WORKER_TX.get() {
                let _ = tx.send(WorkerCmd::LookupPhone { phone: phone_q });
            }
        }

        if let Some(prof) = open_chat_user {
            if let Some(idx) = self.threads.iter().position(|t| t.id == prof.user_id) {
                self.selected_thread_index = idx;
            } else {
                let opened = Thread {
                    presentation: Default::default(),
                    unread: Default::default(),
                    id: prof.user_id.clone(),
                    name: prof.display_name.clone(),
                    preview: format!("SĐT: {}", prof.phone),
                    time: crate::ui::clock(),
                    avatar: if prof.avatar.is_empty() {
                        None
                    } else {
                        Some(prof.avatar)
                    },
                    is_group: false,
                    messages: Vec::new(),
                    // Khôi phục vanish đã lưu TRƯỚC khi persist: thread mới
                    // `vanish: None` + persist ngay sẽ ghi đè policy trong
                    // SQLite thành tắt → tin cũ ngừng tự xoá (#1260).
                    vanish: {
                        let db = crate::store::db_path_for_account(&self.user_uin);
                        crate::store::MessageStore::open(&db)
                            .ok()
                            .and_then(|st| st.load_thread_vanish(&prof.user_id))
                            .filter(|(d, _)| *d > 0)
                            .map(|(duration_sec, started_at_sec)| {
                                crate::chat::VanishSetting {
                                    duration_sec,
                                    started_at_sec,
                                }
                            })
                    },
                };
                // Đăng ký watch trước persist để sweep tick 2s không bỏ lỡ (#1260).
                if opened.vanish.as_ref().is_some_and(|v| v.enabled()) {
                    if let Ok(mut watch) = VANISH_THREADS.lock() {
                        if !watch.contains(&opened.id) {
                            watch.push(opened.id.clone());
                        }
                    }
                }
                self.threads.insert(0, opened);
                self.selected_thread_index = 0;
                self.persist_threads_async();
            }
            self.search_query.clear();
            self.phone_modal_open = false;
            self.show_toast(format!("Đã mở cuộc trò chuyện với {}", prof.display_name));
        }

        if let Some((uid, uname)) = add_friend_user {
            if let Some(tx) = WORKER_TX.get() {
                let _ = tx.send(WorkerCmd::AddFriend {
                    user_id: uid,
                    user_name: uname.clone(),
                });
            }
            self.show_toast(format!("Đang gửi lời mời kết bạn tới {uname}…"));
        }

        if !open {
            self.phone_modal_open = false;
        }
    }
    pub(super) fn render_settings_modal(&mut self, ctx: &egui::Context, pal: &ThemePalette) {
        if !self.settings_modal_open {
            self.app_lock_ui.reset_settings_drafts();
            return;
        }
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.settings_modal_open = false;
            self.app_lock_ui.reset_settings_drafts();
            self.settings.save();
            return;
        }

        let mut open = true;
        let screen = ctx.screen_rect();
        let win_w = (screen.width() * 0.90)
            .min(screen.width() - 16.0)
            .clamp(280.0, 780.0);
        let win_h = (screen.height() * 0.88)
            .min(screen.height() - 16.0)
            .clamp(260.0, 600.0);
        let sidebar_w = if win_w < 560.0 { 148.0 } else { 200.0 };
        let content_pad_x = if win_w < 560.0 { 12.0 } else { 24.0 };
        let modal_rect = Rect::from_center_size(screen.center(), Vec2::new(win_w, win_h));

        // Full-screen translucent scrim behind the Settings modal (blocks background clicks)
        egui::Area::new(Id::new("settings_modal_frosted_backdrop"))
            .order(egui::Order::Middle)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (bg_rect, bg_resp) =
                    ui.allocate_exact_size(screen.size(), Sense::click_and_drag());
                ui.painter().rect_filled(
                    bg_rect,
                    Rounding::ZERO,
                    if pal.is_dark {
                        Color32::from_rgba_unmultiplied(6, 9, 16, 178)
                    } else {
                        Color32::from_rgba_unmultiplied(15, 23, 42, 132)
                    },
                );
                if bg_resp.clicked() {
                    if let Some(pos) = bg_resp.interact_pointer_pos() {
                        if !modal_rect.contains(pos) {
                            open = false;
                        }
                    }
                }
            });

        let mut theme_switched = false;
        let mut trigger_sync = false;
        let mut trigger_phone_sync = false;
        let mut apply_proxy_now = false;
        let mut clear_proxy_now = false;
        let mut spawn_multi_zalo = false;
        let mut pick_dl_dir = false;
        let mut open_dl_dir = false;
        let mut pick_storage_root = false;
        let mut clear_cache_now = false;
        let mut open_storage_dir: Option<std::path::PathBuf> = None;
        let mut pick_migrate_file = false;
        let mut pick_migrate_dir = false;
        let mut export_theme_tpl = false;
        let mut reload_theme_json = false;
        let mut export_sticker_tpl = false;
        let mut reload_sticker_json = false;
        let mut export_autoreply_tpl = false;
        let mut do_logout = false;
        let mut lock_now_requested = false;
        let mut switch_to_uin: Option<String> = None;
        let mut add_new_account = false;
        egui::Window::new("settings_window_modal")
            .order(egui::Order::Foreground)
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size(Vec2::new(win_w, win_h))
            .frame(
                egui::Frame::none()
                    .fill(pal.bg_chat_canvas)
                    .stroke(Stroke::new(1.2_f32, pal.border))
                    .rounding(Rounding::same(12.0))
                    .shadow(egui::epaint::Shadow {
                        offset: Vec2::new(0.0, 14.0),
                        blur: 40.0,
                        spread: 6.0,
                        color: Color32::from_black_alpha(160),
                    })
                    .inner_margin(Margin::ZERO),
            )
            .show(ctx, |ui| {
                // Form controls inside Settings: thin neutral outline, a visible slider rail
                // (inactive.bg_fill) and the filled part of sliders in the accent colour.
                {
                    let v = ui.visuals_mut();
                    let r = Rounding::same(7.0);
                    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, pal.border);
                    v.widgets.inactive.bg_fill = pal.bg_input_track;
                    v.widgets.inactive.weak_bg_fill = settings_btn_fill_secondary(pal);
                    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, pal.text_primary);
                    v.widgets.hovered.bg_fill = pal.bg_hover;
                    v.widgets.hovered.weak_bg_fill = pal.bg_hover;
                    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, pal.primary);
                    v.widgets.active.bg_fill = pal.bg_selected;
                    v.widgets.active.weak_bg_fill = pal.bg_selected;
                    v.widgets.active.fg_stroke = Stroke::new(1.2_f32, pal.text_primary);
                    v.slider_trailing_fill = true;
                    v.widgets.inactive.rounding = r;
                    v.widgets.hovered.rounding = r;
                    v.widgets.active.rounding = r;
                    v.widgets.open.rounding = r;
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    egui::Frame::none()
                        .fill(pal.bg_sidebar)
                        .inner_margin(Margin::symmetric(10.0, 16.0))
                        .show(ui, |ui| {
                            ui.set_width(sidebar_w);
                            ui.set_height(win_h - 32.0);
                            ui.vertical(|ui| {
                                ui.add_space(4.0);
                                ui.label(
                                    RichText::new("Cài đặt")
                                        .size(17.5)
                                        .color(pal.text_primary)
                                        .strong(),
                                );
                                ui.add_space(10.0);

                                egui::ScrollArea::vertical()
                                    .id_salt("settings_sidebar_tabs_scroll")
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        let tab_w = (sidebar_w - 4.0).max(120.0);
                                        let tabs = [
                                            (SettingsTab::General, lucide::SETTINGS, "Cài đặt chung"),
                                            (SettingsTab::Account, lucide::USER, "Tài khoản"),
                                            (SettingsTab::Privacy, lucide::LOCK, "Quyền riêng tư"),
                                            (SettingsTab::Sync, lucide::REFRESH, "Đồng bộ tin nhắn"),
                                            (SettingsTab::DataStorage, lucide::FOLDER_OPEN, "Quản lý dữ liệu"),
                                            (SettingsTab::Appearance, lucide::PAINTBRUSH, "Giao diện"),
                                            (SettingsTab::Notifications, lucide::BELL, "Thông báo"),
                                            (SettingsTab::Messages, lucide::MESSAGE_SQUARE, "Tin nhắn"),
                                            (SettingsTab::Utilities, lucide::SLIDERS, "Tiện ích"),
                                            (SettingsTab::Update, lucide::SPARKLES, "Cập nhật"),
                                        ];
                                        for (tab, icon, title) in tabs {
                                            let is_active = self.settings_tab == tab;
                                            let text_col = if is_active {
                                                pal.primary_hover
                                            } else {
                                                pal.text_secondary
                                            };

                                            let (rect, resp) = ui.allocate_exact_size(
                                                Vec2::new(tab_w, 36.0),
                                                Sense::click(),
                                            );
                                            if is_active || resp.hovered() {
                                                ui.painter().rect_filled(
                                                    rect,
                                                    Rounding::same(8.0),
                                                    if is_active {
                                                        pal.bg_selected
                                                    } else {
                                                        pal.bg_hover
                                                    },
                                                );
                                            }
                                            let icon_pt = Pos2::new(rect.left() + 14.0, rect.center().y);
                                            draw_lucide_icon(
                                                ui.painter(),
                                                icon_pt,
                                                icon,
                                                14.5,
                                                text_col,
                                            );
                                            let text_pt = Pos2::new(rect.left() + 34.0, rect.center().y);
                                            ui.painter().text(
                                                text_pt,
                                                egui::Align2::LEFT_CENTER,
                                                title,
                                                FontId::proportional(13.0),
                                                if is_active {
                                                    pal.text_primary
                                                } else {
                                                    text_col
                                                },
                                            );

                                            if resp
                                                .on_hover_cursor(CursorIcon::PointingHand)
                                                .clicked()
                                            {
                                                self.settings_tab = tab;
                                                if tab == SettingsTab::DataStorage {
                                                    crate::storage_manager::trigger_scan();
                                                }
                                            }
                                            ui.add_space(2.0);
                                        }
                                        ui.add_space(8.0);
                                        ui.separator();
                                        ui.add_space(8.0);

                                        let (lo_rect, lo_resp) = ui.allocate_exact_size(
                                            Vec2::new(tab_w, 36.0),
                                            Sense::click(),
                                        );
                                        if lo_resp.hovered() {
                                            ui.painter().rect_filled(
                                                lo_rect,
                                                Rounding::same(8.0),
                                                pal.soft_tint(pal.danger),
                                            );
                                        }
                                        let lo_icon_pt = Pos2::new(lo_rect.left() + 14.0, lo_rect.center().y);
                                        draw_lucide_icon(
                                            ui.painter(),
                                            lo_icon_pt,
                                            lucide::LOG_OUT,
                                            14.5,
                                            pal.danger,
                                        );
                                        let lo_text_pt = Pos2::new(lo_rect.left() + 34.0, lo_rect.center().y);
                                        ui.painter().text(
                                            lo_text_pt,
                                            egui::Align2::LEFT_CENTER,
                                            "Đăng xuất",
                                            FontId::proportional(13.0),
                                            pal.danger,
                                        );
                                        if lo_resp
                                            .on_hover_cursor(CursorIcon::PointingHand)
                                            .on_hover_text("Đăng xuất khỏi tài khoản Zalo hiện tại")
                                            .clicked()
                                        {
                                            do_logout = true;
                                        }
                                    });
                            });
                        });

                    let content_w = (win_w - sidebar_w - 20.0 - content_pad_x * 2.0).max(160.0);
                    egui::Frame::none()
                        .fill(pal.bg_chat_canvas)
                        .inner_margin(Margin::symmetric(content_pad_x, 16.0))
                        .show(ui, |ui| {
                            // The sidebar row above zeroes horizontal spacing; restore it so
                            // buttons, labels and inputs in every tab do not touch each other.
                            {
                                let s = ui.spacing_mut();
                                s.item_spacing = Vec2::new(8.0, 6.0);
                                s.interact_size.y = 30.0;
                                s.button_padding = Vec2::new(12.0, 6.0);
                                s.slider_width = 160.0;
                            }
                            ui.vertical(|ui| {
                                ui.set_min_width(content_w);
                                ui.set_max_width(content_w);
                                ui.set_height(win_h - 32.0);

                                ui.horizontal(|ui| {
                                    let tab_title = match self.settings_tab {
                                        SettingsTab::General => "Cài đặt chung",
                                        SettingsTab::Account => "Quản lý tài khoản",
                                        SettingsTab::Privacy => "Quyền riêng tư",
                                        SettingsTab::Sync => "Đồng bộ tin nhắn",
                                        SettingsTab::DataStorage => "Quản lý dữ liệu",
                                        SettingsTab::Appearance => "Giao diện",
                                        SettingsTab::Notifications => "Thông báo",
                                        SettingsTab::Messages => "Tin nhắn",
                                        SettingsTab::Utilities => "Tiện ích",
                                        SettingsTab::Update => "Cập nhật",
                                    };
                                    ui.label(
                                        RichText::new(tab_title)
                                            .size(15.5)
                                            .color(pal.text_primary)
                                            .strong(),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let (cr, c_resp) = ui.allocate_exact_size(
                                            Vec2::splat(26.0),
                                            Sense::click(),
                                        );
                                        if c_resp.hovered() {
                                            ui.painter().rect_filled(
                                                cr,
                                                Rounding::same(6.0),
                                                pal.bg_hover,
                                            );
                                        }
                                        draw_lucide_icon(
                                            ui.painter(),
                                            cr.center(),
                                            lucide::X,
                                            14.0,
                                            if c_resp.hovered() {
                                                pal.text_primary
                                            } else {
                                                pal.text_secondary
                                            },
                                        );
                                        if c_resp
                                            .on_hover_cursor(CursorIcon::PointingHand)
                                            .clicked()
                                        {
                                            open = false;
                                        }
                                    });
                                });

                                ui.add_space(8.0);
                                ui.separator();
                                ui.add_space(8.0);

                                let inner_w = (content_w - 14.0).max(300.0);
                                let card_w = (inner_w - 28.0).max(220.0);
                                egui::ScrollArea::vertical()
                                    .max_width(content_w)
                                    .max_height((win_h - 86.0).max(240.0))
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        ui.vertical(|ui| {
                                            ui.set_min_width(inner_w);
                                            ui.set_max_width(inner_w);
                                            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                                            match self.settings_tab {
                                                SettingsTab::General => {
                                                    ui.label(RichText::new("Danh bạ").color(pal.text_primary).size(13.5).strong());
                                                    ui.add_space(2.0);
                                                    ui.label(RichText::new("Tùy chọn danh sách liên hệ hiển thị trong danh bạ:").color(pal.text_secondary).size(12.0));
                                                    ui.add_space(6.0);
                                                    settings_card_frame(pal).show(ui, |ui| {
                                                        ui.vertical(|ui| {
                                                            ui.set_min_width(card_w);
                                                            ui.set_max_width(card_w);
                                                            ui.radio_value(&mut self.settings.show_all_contacts, true, "Hiển thị tất cả danh bạ");
                                                            ui.add_space(4.0);
                                                            ui.radio_value(&mut self.settings.show_all_contacts, false, "Chỉ hiển thị bạn bè đang sử dụng Zalo");
                                                        });
                                                    });
                                                    ui.add_space(14.0);

                                            ui.label(RichText::new("Ngôn ngữ").color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(6.0);
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.set_min_width(card_w);
                                                ui.set_max_width(card_w);
                                                ui.horizontal(|ui| {
                                                    ui.label(RichText::new("Thay đổi ngôn ngữ").color(pal.text_primary).size(13.2));
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        egui::ComboBox::from_id_salt("setting_lang_combo")
                                                            .selected_text(&self.settings.language)
                                                            .width(130.0)
                                                            .show_ui(ui, |ui| {
                                                                ui.selectable_value(&mut self.settings.language, "Tiếng Việt".into(), "Tiếng Việt");
                                                                ui.selectable_value(&mut self.settings.language, "English".into(), "English");
                                                            });
                                                    });
                                                });
                                            });
                                            ui.add_space(14.0);

                                            ui.label(RichText::new("Khởi động & Lưu trữ").color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(6.0);
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.set_min_width(card_w);
                                                ui.set_max_width(card_w);
                                                ui.horizontal(|ui| {
                                                    ui.label(RichText::new("Khởi động Zalo khi mở máy").color(pal.text_primary).size(13.2));
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        render_toggle_switch(ui, &mut self.settings.autostart_on_boot, pal);
                                                    });
                                                });
                                                ui.add_space(8.0);
                                                let previous_close_to_tray = self.settings.close_to_tray;
                                                ui.horizontal(|ui| {
                                                    ui.label(RichText::new("Thu nhỏ xuống khay hệ thống khi đóng cửa sổ").color(pal.text_primary).size(13.2));
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        render_toggle_switch(ui, &mut self.settings.close_to_tray, pal);
                                                    });
                                                });
                                                let close_to_tray_desc = if cfg!(target_os = "macos") {
                                                    "Nhấn nút đóng (X) sẽ thu nhỏ ứng dụng xuống Dock thay vì thoát hoàn toàn (Ctrl+Q để thoát hẳn)"
                                                } else if cfg!(target_os = "linux") {
                                                    "Nhấn nút đóng (X) sẽ ẩn ứng dụng xuống khay hệ thống khi phiên làm việc hỗ trợ khay (X11); trên Wayland hoặc khi không có khay ứng dụng sẽ thoát (Ctrl+Q để thoát hẳn)"
                                                } else {
                                                    "Nhấn nút đóng (X) sẽ ẩn ứng dụng xuống khay hệ thống thay vì thoát hoàn toàn (Ctrl+Q để thoát hẳn)"
                                                };
                                                ui.label(RichText::new(close_to_tray_desc).color(pal.text_secondary).size(11.5));
                                                if self.settings.close_to_tray != previous_close_to_tray {
                                                    self.settings.save();
                                                }
                                                ui.add_space(8.0);
                                                ui.horizontal(|ui| {
                                                    ui.label(RichText::new("Ghi nhớ tài khoản đăng nhập lần trước").color(pal.text_primary).size(13.2));
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        render_toggle_switch(ui, &mut self.settings.remember_login, pal);
                                                    });
                                                });
                                                ui.add_space(10.0);
                                                ui.separator();
                                                ui.add_space(6.0);
                                                ui.label(RichText::new("Thư mục lưu file:").color(pal.text_secondary).size(12.2));
                                                ui.add_space(4.0);
                                                ui.horizontal(|ui| {
                                                    ui.label(
                                                        RichText::new(truncate_chars(&self.settings.download_dir, 36))
                                                            .size(12.0)
                                                            .color(pal.text_muted),
                                                    );
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        if settings_btn_secondary(ui, "Thay đổi", pal).clicked() {
                                                            pick_dl_dir = true;
                                                        }
                                                        if settings_btn_secondary(ui, "Mở thư mục", pal).clicked() {
                                                            open_dl_dir = true;
                                                        }
                                                    });
                                                });
                                                ui.add_space(8.0);
                                                ui.horizontal(|ui| {
                                                    ui.label(RichText::new("Dịch tin nhắn sang ngôn ngữ:").color(pal.text_primary).size(13.2));
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        let resp = ui.add_sized(
                                                            [60.0, 30.0],
                                                            egui::TextEdit::singleline(&mut self.settings.translate_target)
                                                                .vertical_align(Align::Center)
                                                                .hint_text("vi"),
                                                        );
                                                        if resp.lost_focus() {
                                                            let norm = self.settings.translate_target.trim().to_ascii_lowercase();
                                                            self.settings.translate_target =
                                                                if norm.is_empty() { "vi".into() } else { norm };
                                                            self.settings.save();
                                                        } else if resp.changed() {
                                                            self.settings.save();
                                                        }
                                                    });
                                                });
                                            });
                                            ui.add_space(14.0);

                                            ui.label(RichText::new("Âm thanh & Video cuộc gọi").color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(6.0);
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.set_min_width(card_w);
                                                ui.set_max_width(card_w);
                                                let (mics, cams, devices_scanning) = crate::media::list_media_devices_nonblocking(false);
                                                if devices_scanning {
                                                    ctx.request_repaint_after(Duration::from_millis(120));
                                                }
                                                ui.horizontal(|ui| {
                                                    ui.label(RichText::new(format!("{} Microphone:", lucide::MIC)).color(pal.text_primary).size(13.0));
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        let cur_mic_lbl = if self.settings.selected_mic_device.is_empty() {
                                                            "Mặc định hệ thống"
                                                        } else {
                                                            &self.settings.selected_mic_device
                                                        };
                                                        egui::ComboBox::from_id_salt("setting_mic_device_combo")
                                                            .selected_text(truncate_chars(cur_mic_lbl, 30))
                                                            .width(230.0)
                                                            .show_ui(ui, |ui| {
                                                                if ui.selectable_label(self.settings.selected_mic_device.is_empty(), "Mặc định hệ thống").clicked() {
                                                                    self.settings.selected_mic_device.clear();
                                                                    crate::media::set_selected_mic_device("");
                                                                    self.settings.save();
                                                                }
                                                                for m in &mics {
                                                                    if ui.selectable_label(self.settings.selected_mic_device == *m, m).clicked() {
                                                                        self.settings.selected_mic_device = m.clone();
                                                                        crate::media::set_selected_mic_device(m);
                                                                        self.settings.save();
                                                                    }
                                                                }
                                                            });
                                                    });
                                                });
                                                ui.add_space(8.0);
                                                ui.horizontal(|ui| {
                                                    ui.label(RichText::new(format!("{} Camera:", lucide::VIDEO)).color(pal.text_primary).size(13.0));
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        let cur_cam_lbl = if self.settings.selected_camera_device.is_empty() {
                                                            cams.first().map(String::as_str).unwrap_or("Mặc định hệ thống")
                                                        } else {
                                                            &self.settings.selected_camera_device
                                                        };
                                                        egui::ComboBox::from_id_salt("setting_cam_device_combo")
                                                            .selected_text(truncate_chars(cur_cam_lbl, 30))
                                                            .width(230.0)
                                                            .show_ui(ui, |ui| {
                                                                if ui.selectable_label(self.settings.selected_camera_device.is_empty(), "Tự động (Camera đầu tiên)").clicked() {
                                                                    self.settings.selected_camera_device.clear();
                                                                    crate::media::set_selected_camera_device("");
                                                                    self.settings.save();
                                                                }
                                                                for c in &cams {
                                                                    if ui.selectable_label(self.settings.selected_camera_device == *c, c).clicked() {
                                                                        self.settings.selected_camera_device = c.clone();
                                                                        crate::media::set_selected_camera_device(c);
                                                                        self.settings.save();
                                                                    }
                                                                }
                                                            });
                                                    });
                                                });
                                                ui.add_space(8.0);
                                                ui.horizontal(|ui| {
                                                    ui.label(RichText::new("Âm lượng Micro:").color(pal.text_primary).size(12.8));
                                                    let mut gain_val = self.settings.mic_gain_percent;
                                                    if ui.add(egui::Slider::new(&mut gain_val, 0..=200).suffix("%")).changed() {
                                                        self.settings.mic_gain_percent = gain_val;
                                                        crate::media::set_mic_gain_percent(gain_val);
                                                        self.settings.save();
                                                    }
                                                });
                                                ui.add_space(4.0);
                                                ui.horizontal(|ui| {
                                                    ui.label(RichText::new("Kiểm tra tín hiệu Micro:").color(pal.text_secondary).size(12.0));
                                                    let lvl = (crate::media::mic_level_permille() as f32 / 1000.0).clamp(0.0, 1.0);
                                                    let (m_rect, _) = ui.allocate_exact_size(Vec2::new(180.0, 8.0), Sense::hover());
                                                    ui.painter().rect_filled(m_rect, Rounding::same(4.0), pal.bg_input_track);
                                                    if lvl > 0.005 {
                                                        let fill_w = (m_rect.width() * lvl).max(4.0);
                                                        let fill_col = if lvl > 0.85 {
                                                            pal.danger
                                                        } else if lvl > 0.6 {
                                                            pal.warning
                                                        } else {
                                                            pal.accent_online
                                                        };
                                                        ui.painter().rect_filled(
                                                            Rect::from_min_size(m_rect.min, Vec2::new(fill_w, m_rect.height())),
                                                            Rounding::same(4.0),
                                                            fill_col,
                                                        );
                                                    }
                                                });
                                                ui.add_space(6.0);
                                                ui.horizontal(|ui| {
                                                    if settings_btn_secondary(
                                                        ui,
                                                        format!("{} Mẫu tin nhắn từ chối cuộc gọi →", lucide::MESSAGE_SQUARE),
                                                        pal,
                                                    )
                                                    .clicked()
                                                    {
                                                        self.settings_tab = SettingsTab::Messages;
                                                    }
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        let scan_label = if devices_scanning {
                                                            format!("{} Đang quét…", lucide::REFRESH)
                                                        } else {
                                                            format!("{} Quét lại thiết bị", lucide::REFRESH)
                                                        };
                                                        if settings_btn_secondary(ui, scan_label, pal).clicked() {
                                                            let _ = crate::media::list_media_devices_nonblocking(true);
                                                            ctx.request_repaint_after(Duration::from_millis(120));
                                                        }
                                                    });
                                                });
                                            });
                                            ui.add_space(14.0);

                                            ui.label(RichText::new(format!("{} Cấu hình Proxy & Đa phiên làm việc", lucide::GLOBE)).color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(6.0);
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.vertical(|ui| {
                                                    ui.set_min_width(card_w);
                                                    ui.set_max_width(card_w);
                                                    ui.label(
                                                        RichText::new(
                                                            "Định tuyến kết nối qua máy chủ Proxy và hỗ trợ mở nhiều cửa sổ Zalo với hồ sơ dữ liệu độc lập.",
                                                        )
                                                        .color(pal.text_secondary)
                                                        .size(12.0),
                                                    );
                                                    ui.add_space(8.0);
                                                    ui.label(RichText::new("Địa chỉ Proxy:").color(pal.text_primary).size(12.6));
                                                    ui.add_space(4.0);
                                                    ui.horizontal(|ui| {
                                                        ui.add_sized(
                                                            [(card_w - 178.0).max(140.0), 30.0],
                                                            egui::TextEdit::singleline(&mut self.settings.proxy_url)
                                                                .vertical_align(Align::Center)
                                                                .hint_text("http://user:pass@ip:port hoặc socks5://127.0.0.1:1080"),
                                                        );
                                                        if settings_btn_primary(ui, "Áp dụng Proxy", pal).clicked() {
                                                            apply_proxy_now = true;
                                                        }
                                                        if settings_btn_secondary(ui, "Tắt", pal).clicked() {
                                                            clear_proxy_now = true;
                                                        }
                                                    });
                                                    ui.add_space(10.0);
                                                    ui.separator();
                                                    ui.add_space(6.0);
                                                    ui.label(RichText::new("Mở thêm cửa sổ Zalo độc lập:").color(pal.text_primary).size(12.6));
                                                    ui.add_space(4.0);
                                                    ui.horizontal(|ui| {
                                                        ui.label(RichText::new("Tên hồ sơ:").color(pal.text_secondary).size(12.2));
                                                        ui.add_sized(
                                                            [130.0, 30.0],
                                                            egui::TextEdit::singleline(&mut self.settings.multi_profile_name)
                                                                .vertical_align(Align::Center)
                                                                .hint_text("acc2, work, shop1…"),
                                                        );
                                                        if settings_btn_primary(
                                                            ui,
                                                            format!("{} Mở thêm cửa sổ Zalo mới", lucide::PLUS),
                                                            pal,
                                                        )
                                                        .clicked()
                                                        {
                                                            spawn_multi_zalo = true;
                                                        }
                                                    });
                                                });
                                            });
                                        }
                                        SettingsTab::Account => {
                                            ui.label(RichText::new("Tài khoản đang đăng nhập").color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(6.0);
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.set_min_width(card_w);
                                                ui.set_max_width(card_w);
                                                ui.horizontal(|ui| {
                                                    let (av_r, _) = ui.allocate_exact_size(Vec2::splat(46.0), Sense::hover());
                                                    let user_disp = if self.user_name.is_empty() {
                                                        "Người dùng Zalo"
                                                    } else {
                                                        &self.user_name
                                                    };
                                                    paint_user_avatar(
                                                        ui.painter(),
                                                        av_r.center(),
                                                        23.0,
                                                        user_disp,
                                                        false,
                                                        self.user_avatar.as_deref(),
                                                        &self.sticker_textures,
                                                        &mut self.loading_stickers,
                                                    );
                                                    ui.add_space(10.0);
                                                    ui.vertical(|ui| {
                                                        ui.label(RichText::new(user_disp).size(15.0).color(pal.text_primary).strong());
                                                        ui.horizontal(|ui| {
                                                            let (dr, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                                                            ui.painter().circle_filled(dr.center(), 3.5, pal.accent_online);
                                                            ui.label(RichText::new("Đang hoạt động").size(11.5).color(pal.accent_online));
                                                            if !self.user_uin.is_empty() {
                                                                ui.label(RichText::new(format!("· UIN: {}", self.user_uin)).size(11.0).color(pal.text_muted));
                                                            }
                                                        });
                                                    });
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        if settings_btn_danger(ui, "Đăng xuất", pal).clicked() {
                                                            do_logout = true;
                                                        }
                                                    });
                                                });
                                            });

                                            ui.add_space(14.0);
                                            ui.horizontal(|ui| {
                                                ui.label(RichText::new("Danh sách tài khoản đã lưu").color(pal.text_primary).size(13.5).strong());
                                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                    if settings_btn_accent(
                                                        ui,
                                                        format!("{} Thêm tài khoản", lucide::PLUS),
                                                        pal,
                                                    )
                                                    .clicked()
                                                    {
                                                        add_new_account = true;
                                                    }
                                                });
                                            });
                                            ui.add_space(2.0);
                                            ui.label(
                                                RichText::new("Chuyển đổi nhanh giữa các tài khoản Zalo đã lưu trên thiết bị.")
                                                    .size(11.8)
                                                    .color(pal.text_secondary),
                                            );
                                            ui.add_space(10.0);

                                            let saved = crate::account_manager::list_saved_accounts(&self.user_uin);
                                            let mut delete_target: Option<String> = None;

                                            for acc in &saved {
                                                egui::Frame::none()
                                                    .fill(if acc.is_current { pal.bg_selected } else { pal.bg_elevated })
                                                    .stroke(Stroke::new(1.0_f32, if acc.is_current { pal.primary } else { pal.border }))
                                                    .rounding(Rounding::same(10.0))
                                                    .inner_margin(Margin::symmetric(14.0, 12.0))
                                                    .show(ui, |ui| {
                                                        ui.set_min_width(card_w);
                                                        ui.set_max_width(card_w);
                                                        ui.horizontal(|ui| {
                                                            let (av_r, _) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
                                                            paint_user_avatar(
                                                                ui.painter(),
                                                                av_r.center(),
                                                                17.0,
                                                                &acc.display_name,
                                                                false,
                                                                acc.avatar.as_deref(),
                                                                &self.sticker_textures,
                                                                &mut self.loading_stickers,
                                                            );
                                                            ui.add_space(8.0);
                                                            ui.vertical(|ui| {
                                                                ui.label(RichText::new(&acc.display_name).size(13.2).color(pal.text_primary).strong());
                                                                ui.label(RichText::new(acc.subtitle()).size(10.8).color(pal.text_muted));
                                                            });
                                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                                if acc.is_current {
                                                                    ui.label(RichText::new(format!("{} Đang sử dụng", lucide::CHECK)).size(11.5).color(pal.accent_online).strong());
                                                                } else {
                                                                    let del_btn = egui::Button::new(
                                                                        RichText::new(lucide::X).size(12.5).color(pal.text_muted),
                                                                    )
                                                                    .fill(settings_btn_fill_secondary(pal))
                                                                    .stroke(Stroke::new(1.0_f32, pal.border))
                                                                    .rounding(Rounding::same(7.0))
                                                                    .min_size(Vec2::new(30.0, 30.0));
                                                                    if ui.add(del_btn).on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Xoá tài khoản này khỏi danh sách lưu").clicked() {
                                                                        delete_target = Some(acc.uin.clone());
                                                                    }
                                                                    if settings_btn_accent(
                                                                        ui,
                                                                        format!("{} Chuyển sang", lucide::REFRESH),
                                                                        pal,
                                                                    )
                                                                    .clicked()
                                                                    {
                                                                        switch_to_uin = Some(acc.uin.clone());
                                                                    }
                                                                }
                                                            });
                                                        });
                                                    });
                                                ui.add_space(6.0);
                                            }

                                            if let Some(target) = delete_target {
                                                match crate::account_manager::delete_saved_account(&target) {
                                                    Ok(()) => {
                                                        self.show_toast("✅ Đã xóa tài khoản đã lưu khỏi thiết bị.");
                                                    }
                                                    Err(e) => {
                                                        self.show_toast(format!(
                                                            "⚠️ Không thể xóa hết dữ liệu tài khoản: {e}"
                                                        ));
                                                    }
                                                }
                                                self.refresh_saved_credentials_cache();
                                            }

                                            ui.add_space(14.0);
                                            ui.separator();
                                            ui.add_space(10.0);
                                            ui.label(RichText::new("Mở nhiều cửa sổ Zalo độc lập (Multi-Instance)").color(pal.text_primary).size(13.0).strong());
                                            ui.add_space(2.0);
                                            ui.label(RichText::new("Khởi chạy thêm một cửa sổ Zalo riêng biệt với hồ sơ dữ liệu độc lập.").color(pal.text_secondary).size(11.8));
                                            ui.add_space(6.0);
                                            ui.horizontal(|ui| {
                                                ui.label(RichText::new("Tên hồ sơ:").color(pal.text_secondary).size(12.0));
                                                ui.add_sized(
                                                    [130.0, 30.0],
                                                    egui::TextEdit::singleline(&mut self.settings.multi_profile_name)
                                                        .vertical_align(Align::Center)
                                                        .hint_text("acc2, work, shop…"),
                                                );
                                                if settings_btn_primary(
                                                    ui,
                                                    format!("{} Mở cửa sổ Zalo mới", lucide::PLUS),
                                                    pal,
                                                )
                                                .clicked()
                                                {
                                                    spawn_multi_zalo = true;
                                                }
                                            });
                                        }
                                        SettingsTab::Privacy => {
                                            lock_now_requested |= self.render_privacy_app_lock_section(ui, ctx, pal);
                                            ui.add_space(14.0);
                                            ui.label(RichText::new("Cá nhân").color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(6.0);
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.set_min_width(card_w);
                                                ui.set_max_width(card_w);
                                                ui.horizontal(|ui| {
                                                    ui.label(RichText::new("Hiện ngày sinh").color(pal.text_primary).size(13.2));
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        egui::ComboBox::from_id_salt("setting_bday_combo")
                                                            .selected_text(&self.settings.show_birthday)
                                                            .width(170.0)
                                                            .show_ui(ui, |ui| {
                                                                ui.selectable_value(&mut self.settings.show_birthday, "Không hiện".into(), "Không hiện");
                                                                ui.selectable_value(&mut self.settings.show_birthday, "Hiện ngày, tháng, năm".into(), "Hiện ngày, tháng, năm");
                                                                ui.selectable_value(&mut self.settings.show_birthday, "Hiện ngày, tháng".into(), "Hiện ngày, tháng");
                                                            });
                                                    });
                                                });
                                                ui.add_space(8.0);
                                                ui.horizontal(|ui| {
                                                    ui.label(RichText::new("Hiển thị trạng thái truy cập").color(pal.text_primary).size(13.2));
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        render_toggle_switch(ui, &mut self.settings.show_online_status, pal);
                                                    });
                                                });
                                            });
                                            ui.add_space(14.0);
                                            ui.label(RichText::new("Quyền riêng tư nâng cao (Ctrl+Shift+P)").color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(6.0);
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.set_min_width(card_w);
                                                ui.set_max_width(card_w);
                                                let mut priv_changed = false;
                                                let toggle_text_w = (card_w - 64.0).max(140.0);
                                                ui.horizontal(|ui| {
                                                    ui.vertical(|ui| {
                                                        ui.set_max_width(toggle_text_w);
                                                        ui.label(RichText::new("Không gửi trạng thái \"Đang soạn tin\"").color(pal.text_primary).size(13.2).strong());
                                                        ui.label(RichText::new("Người khác sẽ không thấy khi bạn đang gõ phím (bạn vẫn thấy khi người khác soạn tin).").color(pal.text_secondary).size(11.5));
                                                    });
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        if render_toggle_switch(ui, &mut self.settings.block_typing, pal).changed() {
                                                            priv_changed = true;
                                                        }
                                                    });
                                                });
                                                ui.add_space(6.0);
                                                ui.separator();
                                                ui.add_space(6.0);
                                                ui.horizontal(|ui| {
                                                    ui.vertical(|ui| {
                                                        ui.set_max_width(toggle_text_w);
                                                        ui.label(RichText::new("Không gửi trạng thái \"Đã nhận\"").color(pal.text_primary).size(13.2).strong());
                                                        ui.label(RichText::new("Không gửi xác nhận đã nhận tin nhắn về máy chủ.").color(pal.text_secondary).size(11.5));
                                                    });
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        if render_toggle_switch(ui, &mut self.settings.block_delivered, pal).changed() {
                                                            priv_changed = true;
                                                        }
                                                    });
                                                });
                                                ui.add_space(6.0);
                                                ui.separator();
                                                ui.add_space(6.0);
                                                ui.horizontal(|ui| {
                                                    ui.vertical(|ui| {
                                                        ui.set_max_width(toggle_text_w);
                                                        ui.label(RichText::new("Không gửi trạng thái \"Đã xem\"").color(pal.text_primary).size(13.2).strong());
                                                        ui.label(RichText::new("Xem tin nhắn mà không gửi thông báo đã xem cho người gửi.").color(pal.text_secondary).size(11.5));
                                                    });
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        if render_toggle_switch(ui, &mut self.settings.block_seen, pal).changed() {
                                                            priv_changed = true;
                                                        }
                                                    });
                                                });
                                                if priv_changed {
                                                    self.settings.show_seen_status = !self.settings.block_seen;
                                                    crate::session::set_privacy_blocker(
                                                        self.settings.block_typing,
                                                        self.settings.block_delivered,
                                                        self.settings.block_seen,
                                                    );
                                                    self.settings.save();
                                                }
                                            });
                                            ui.add_space(14.0);

                                            ui.label(RichText::new("Tin nhắn và cuộc gọi").color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(6.0);
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.set_min_width(card_w);
                                                ui.set_max_width(card_w);
                                                ui.horizontal(|ui| {
                                                    ui.label(RichText::new("Hiện trạng thái \"Đã xem\"").color(pal.text_primary).size(13.2));
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        render_toggle_switch(ui, &mut self.settings.show_seen_status, pal);
                                                    });
                                                });
                                                ui.add_space(8.0);
                                                ui.horizontal(|ui| {
                                                    ui.label(RichText::new("Cho phép nhắn tin").color(pal.text_primary).size(13.2));
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        egui::ComboBox::from_id_salt("setting_msg_stranger_combo")
                                                            .selected_text(&self.settings.allow_message_from)
                                                            .width(170.0)
                                                            .show_ui(ui, |ui| {
                                                                ui.selectable_value(&mut self.settings.allow_message_from, "Tất cả mọi người".into(), "Tất cả mọi người");
                                                                ui.selectable_value(&mut self.settings.allow_message_from, "Chỉ bạn bè".into(), "Chỉ bạn bè");
                                                            });
                                                    });
                                                });
                                                ui.add_space(8.0);
                                                ui.horizontal(|ui| {
                                                    ui.label(RichText::new("Cho phép gọi điện").color(pal.text_primary).size(13.2));
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        egui::ComboBox::from_id_salt("setting_call_stranger_combo")
                                                            .selected_text(&self.settings.allow_call_from)
                                                            .width(220.0)
                                                            .show_ui(ui, |ui| {
                                                                ui.selectable_value(&mut self.settings.allow_call_from, "Bạn bè và người lạ từng liên hệ".into(), "Bạn bè và người lạ từng liên hệ");
                                                                ui.selectable_value(&mut self.settings.allow_call_from, "Tất cả mọi người".into(), "Tất cả mọi người");
                                                                ui.selectable_value(&mut self.settings.allow_call_from, "Chỉ bạn bè".into(), "Chỉ bạn bè");
                                                            });
                                                    });
                                                });
                                            });
                                            ui.add_space(14.0);

                                            ui.label(RichText::new("Nguồn tìm kiếm").color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(6.0);
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.set_min_width(card_w);
                                                ui.set_max_width(card_w);
                                                ui.horizontal(|ui| {
                                                    ui.vertical(|ui| {
                                                        ui.set_max_width((card_w - 64.0).max(140.0));
                                                        ui.label(RichText::new("Cho phép người lạ tìm thấy và kết bạn qua số điện thoại").color(pal.text_primary).size(13.0));
                                                    });
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        render_toggle_switch(ui, &mut self.settings.allow_search_by_phone, pal);
                                                    });
                                                });
                                                ui.add_space(8.0);
                                                ui.separator();
                                                ui.add_space(6.0);
                                                ui.label(RichText::new("Cho phép tìm kiếm và kết bạn qua:").color(pal.text_secondary).size(12.2));
                                                ui.add_space(4.0);
                                                ui.checkbox(&mut self.settings.friend_src_qr, "Mã QR của tôi");
                                                ui.checkbox(&mut self.settings.friend_src_group, "Nhóm chung");
                                                ui.checkbox(&mut self.settings.friend_src_card, "Danh thiếp Zalo");
                                            });
                                        }
                                        SettingsTab::Sync => {
                                            ui.label(RichText::new("Đồng bộ tin nhắn từ điện thoại").color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(6.0);
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.vertical(|ui| {
                                                    ui.set_min_width(card_w);
                                                    ui.set_max_width(card_w);
                                                    ui.label(
                                                        RichText::new(
                                                            "Gửi yêu cầu đến ứng dụng Zalo trên điện thoại để cập nhật tin nhắn cá nhân và nhóm gần đây về máy tính.",
                                                        )
                                                        .color(pal.text_primary)
                                                        .size(13.0),
                                                    );
                                                    ui.add_space(4.0);
                                                    ui.label(
                                                        RichText::new(
                                                            "Lưu ý: Điện thoại cần kết nối mạng và mở ứng dụng Zalo để xác nhận yêu cầu đồng bộ.",
                                                        )
                                                        .color(pal.text_secondary)
                                                        .size(12.2),
                                                    );
                                                    ui.add_space(10.0);
                                                    if crate::history_sync::PHONE_SYNC_RUNNING
                                                        .load(std::sync::atomic::Ordering::Relaxed)
                                                    {
                                                        let safe_prog = if self.phone_sync_progress.is_finite() {
                                                            self.phone_sync_progress.clamp(0.05, 1.0)
                                                        } else {
                                                            0.05
                                                        };
                                                        let pct = (safe_prog * 100.0).round() as u32;
                                                        ui.add(
                                                            egui::ProgressBar::new(safe_prog)
                                                                .text(format!("{pct}%"))
                                                                .animate(true),
                                                        );
                                                        ui.add_space(6.0);
                                                        ui.label(
                                                            RichText::new(&self.phone_sync_status)
                                                                .color(pal.text_primary)
                                                                .size(12.5),
                                                        );
                                                        ui.add_space(6.0);
                                                        if settings_btn_danger(ui, "Dừng đồng bộ điện thoại", pal).clicked() {
                                                            crate::history_sync::PHONE_SYNC_CANCEL.store(
                                                                true,
                                                                std::sync::atomic::Ordering::Relaxed,
                                                            );
                                                        }
                                                    } else {
                                                        if settings_btn_primary(
                                                            ui,
                                                            format!("{} Bắt đầu đồng bộ", lucide::REFRESH),
                                                            pal,
                                                        )
                                                        .clicked()
                                                        {
                                                            trigger_phone_sync = true;
                                                        }
                                                        if !self.phone_sync_status.is_empty() {
                                                            ui.add_space(6.0);
                                                            ui.label(
                                                                RichText::new(&self.phone_sync_status)
                                                                    .color(pal.text_secondary)
                                                                    .size(12.0),
                                                            );
                                                        }
                                                    }
                                                });
                                            });
                                            ui.add_space(14.0);
                                            ui.label(RichText::new("Đồng bộ lịch sử Nhóm & Cloud của tôi").color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(6.0);
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.vertical(|ui| {
                                                    ui.set_min_width(card_w);
                                                    ui.set_max_width(card_w);
                                                    ui.label(RichText::new("Tải lịch sử tin nhắn nhóm và Cloud của tôi từ máy chủ Zalo (tối đa 1.000 tin nhắn mỗi cuộc trò chuyện).").color(pal.text_primary).size(13.0));
                                                    ui.add_space(6.0);
                                                    let total_msgs: usize = self.threads.iter().map(|t| t.messages.len()).sum();
                                                    ui.label(RichText::new(format!("Đã lưu {} cuộc trò chuyện ({} tin nhắn) trên máy.", self.threads.len(), total_msgs)).color(pal.text_secondary).size(12.2));
                                                    ui.add_space(10.0);
                                                    if crate::history_sync::RUNNING.load(std::sync::atomic::Ordering::Relaxed) {
                                                        ui.label(RichText::new(&self.status_msg).color(pal.primary_hover).size(12.5));
                                                        ui.add_space(4.0);
                                                        if settings_btn_danger(ui, "Dừng", pal).clicked() {
                                                            crate::history_sync::CANCEL.store(true, std::sync::atomic::Ordering::Relaxed);
                                                        }
                                                    } else if settings_btn_primary(
                                                        ui,
                                                        format!("{} Đồng bộ Nhóm & Cloud", lucide::REFRESH),
                                                        pal,
                                                    )
                                                    .clicked()
                                                    {
                                                        trigger_sync = true;
                                                    }
                                                });
                                            });
                                            ui.add_space(14.0);
                                            ui.label(RichText::new("Nhập lịch sử tin nhắn").color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(6.0);
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.vertical(|ui| {
                                                    ui.set_min_width(card_w);
                                                    ui.set_max_width(card_w);
                                                    ui.label(RichText::new("Nhập dữ liệu tin nhắn từ file sao lưu (.db, .sqlite, .json) hoặc thư mục dữ liệu Zalo mà không làm mất tin nhắn hiện có.").color(pal.text_secondary).size(12.2));
                                                    ui.add_space(10.0);
                                                    ui.horizontal_wrapped(|ui| {
                                                        if settings_btn_secondary(ui, "Chọn file sao lưu để nhập…", pal).clicked() {
                                                            pick_migrate_file = true;
                                                        }
                                                        if settings_btn_secondary(ui, "Chọn thư mục dữ liệu Zalo để nhập…", pal).clicked() {
                                                            pick_migrate_dir = true;
                                                        }
                                                    });
                                                });
                                            ui.add_space(16.0);
                                            ui.label(RichText::new("Nhập bản sao lưu Zalo Desktop (.zl.zip)").color(pal.text_primary).size(13.5).strong());
                                            ui.label(RichText::new("Đăng nhập cùng tài khoản đã tạo bản sao lưu. Giá trị UIN nội bộ chỉ dùng tại máy và không được lưu.").color(pal.text_secondary).size(12.2));
                                            ui.hyperlink_to("Hướng dẫn lấy UIN từ phiên Zalo đã đăng nhập", "https://imtien.com/software-development/decrypting-zalo-desktop-backups/");
                                            ui.collapsing("Các bước trên Windows", |ui| {
                                                ui.label("1. Thoát hoàn toàn Zalo từ khay hệ thống. Mở Zalo.exe trong thư mục phiên bản với --remote-debugging-address=127.0.0.1 --remote-debugging-port=9229.");
                                                ui.label("2. Trong Chrome/Edge, mở chrome://inspect, kết nối localhost:9229, chọn trang Zalo chính. Dùng đoạn JavaScript trong hướng dẫn để lấy UIN nội bộ.");
                                                ui.label("3. Thoát phiên Zalo có debugger, mở Zalo bình thường, rồi nhập UIN vào ô bên dưới. Không chia sẻ UIN.");
                                            });
                                            let backup_busy = self.backup_operation.is_some();
                                            let backup_ready = self.is_logged_in && !self.user_uin.is_empty() && !backup_busy;
                                            if ui.add_enabled(backup_ready, egui::Button::new("Chọn bản sao lưu…")).clicked() {
                                                self.start_backup_operation("Đang chọn bản sao lưu…", |operation| WorkerCmd::PickDesktopBackup { operation });
                                            }
                                            if let Some(path) = &self.backup_file { ui.label(path.file_name().unwrap_or_default().to_string_lossy()); }
                                            ui.label("Thoát Zalo hoàn toàn từ khay hệ thống, rồi chọn Tự tìm khóa. Ứng dụng sẽ mở Zalo tạm thời và tự xác minh khóa trên máy này.");
                                            if ui.add_enabled(backup_ready && self.backup_operation.is_none() && self.backup_file.is_some(), egui::Button::new("Tự tìm khóa từ Zalo")).clicked() {
                                                if let Some(path) = self.backup_file.clone() {
                                                    self.start_backup_operation("Đang mở Zalo và tìm khóa…", |operation| WorkerCmd::RecoverDesktopBackupKey { path, operation });
                                                }
                                            }
                                            ui.add(egui::TextEdit::singleline(&mut *self.backup_key).password(true).hint_text("UIN nội bộ (32 ký tự)"));
                                            if let Some(operation) = &self.backup_operation {
                                                ui.spinner();
                                                if ui.add_enabled(!operation.is_cancelled(), egui::Button::new("Dừng tác vụ")).clicked() {
                                                    operation.cancel();
                                                    self.backup_status = "Đang dừng tác vụ…".into();
                                                }
                                            } else {
                                                let ready = backup_ready && self.backup_file.is_some() && self.backup_key.len() == 32;
                                                if ui.add_enabled(ready, egui::Button::new("Nhập bản sao lưu")).clicked() {
                                                    if let Some(path) = self.backup_file.clone() {
                                                        let key = zeroize::Zeroizing::new(std::mem::take(&mut *self.backup_key));
                                                        self.start_backup_operation("Đang nhập bản sao lưu…", |operation| WorkerCmd::ImportDesktopBackup { path, key, operation });
                                                    }
                                                }
                                            }
                                            if !self.backup_status.is_empty() { ui.label(RichText::new(&self.backup_status).color(pal.text_secondary).size(12.0)); }
                                            });
                                        }
                                        SettingsTab::DataStorage => {
                                            if crate::storage_manager::latest_snapshot().is_none()
                                                && !crate::storage_manager::is_scanning()
                                            {
                                                crate::storage_manager::trigger_scan();
                                            }
                                            let scanning = crate::storage_manager::is_scanning();
                                            if scanning {
                                                ctx.request_repaint_after(Duration::from_millis(120));
                                            }
                                            let snap = crate::storage_manager::latest_snapshot()
                                                .unwrap_or_default();
                                            let active_uin = if !self.user_uin.is_empty() {
                                                self.user_uin.clone()
                                            } else {
                                                crate::account_manager::active_uin()
                                            };

                                            let zalo_blue = Color32::from_rgb(37, 115, 255);
                                            let other_cyan = Color32::from_rgb(18, 184, 236);

                                            // Header: Dữ liệu Zalo + Big Total Size
                                            ui.label(
                                                RichText::new("Dữ liệu Zalo")
                                                    .color(pal.text_primary)
                                                    .size(13.5)
                                                    .strong(),
                                            );
                                            ui.add_space(2.0);
                                            ui.label(
                                                RichText::new(crate::storage_manager::format_bytes(
                                                    snap.zalo_total_bytes,
                                                ))
                                                .color(zalo_blue)
                                                .size(26.0)
                                                .strong(),
                                            );
                                            ui.add_space(10.0);

                                            let full_root = if snap.storage_root.as_os_str().is_empty() {
                                                crate::storage_manager::storage_root()
                                            } else {
                                                snap.storage_root.clone()
                                            };
                                            let drive_lbl = if snap.drive_label.is_empty() {
                                                full_root.display().to_string()
                                            } else {
                                                snap.drive_label.clone()
                                            };
                                            ui.horizontal(|ui| {
                                                ui.vertical(|ui| {
                                                    ui.label(
                                                        RichText::new("Vị trí lưu trữ")
                                                            .color(pal.text_secondary)
                                                            .size(12.2),
                                                    );
                                                    let drive_resp = ui.label(
                                                        RichText::new(&drive_lbl)
                                                            .color(pal.text_primary)
                                                            .size(13.2)
                                                            .strong(),
                                                    );
                                                    drive_resp.on_hover_text(format!(
                                                        "Thư mục gốc hiện tại:\n{}",
                                                        full_root.display()
                                                    ));
                                                });
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        if settings_btn_secondary(ui, "Thay đổi", pal)
                                                            .on_hover_text("Đổi ổ đĩa / thư mục lưu trữ Media và Bộ nhớ đệm")
                                                            .clicked()
                                                        {
                                                            pick_storage_root = true;
                                                        }
                                                    },
                                                );
                                            });
                                            ui.add_space(6.0);

                                            let bar_w = ui.available_width();
                                            let (bar_rect, _) = ui.allocate_exact_size(
                                                Vec2::new(bar_w, 12.0),
                                                Sense::hover(),
                                            );
                                            let track_col = if pal.is_dark {
                                                Color32::from_rgb(56, 62, 72)
                                            } else {
                                                Color32::from_rgb(218, 224, 232)
                                            };
                                            ui.painter().rect_filled(
                                                bar_rect,
                                                Rounding::same(4.0),
                                                track_col,
                                            );
                                            if snap.disk_total_bytes > 0 {
                                                let total_f = snap.disk_total_bytes as f32;
                                                let used_bytes = snap
                                                    .disk_total_bytes
                                                    .saturating_sub(snap.disk_free_bytes);
                                                let other_bytes =
                                                    used_bytes.saturating_sub(snap.zalo_total_bytes);

                                                let zalo_w = if snap.zalo_total_bytes > 0 {
                                                    ((snap.zalo_total_bytes as f32 / total_f) * bar_w)
                                                        .clamp(4.0_f32.min(bar_w), bar_w)
                                                } else {
                                                    0.0
                                                };
                                                let rem_w = (bar_w - zalo_w).max(0.0);
                                                let other_w = ((other_bytes as f32 / total_f) * bar_w)
                                                    .clamp(0.0, rem_w);

                                                if other_w > 0.5 {
                                                    let used_rect = Rect::from_min_size(
                                                        bar_rect.min,
                                                        Vec2::new(zalo_w + other_w, bar_rect.height()),
                                                    );
                                                    ui.painter().rect_filled(
                                                        used_rect,
                                                        Rounding::same(4.0),
                                                        other_cyan,
                                                    );
                                                }
                                                if zalo_w > 0.5 {
                                                    let z_rect = Rect::from_min_size(
                                                        bar_rect.min,
                                                        Vec2::new(zalo_w, bar_rect.height()),
                                                    );
                                                    ui.painter().rect_filled(
                                                        z_rect,
                                                        Rounding {
                                                            nw: 4.0,
                                                            sw: 4.0,
                                                            ne: if other_w <= 0.5 { 4.0 } else { 0.0 },
                                                            se: if other_w <= 0.5 { 4.0 } else { 0.0 },
                                                        },
                                                        zalo_blue,
                                                    );
                                                }
                                            }
                                            ui.add_space(4.0);

                                            // Legend: Zalo | Ứng dụng khác | XX GB trống
                                            ui.horizontal(|ui| {
                                                let (sq1, _) = ui.allocate_exact_size(
                                                    Vec2::splat(10.0),
                                                    Sense::hover(),
                                                );
                                                ui.painter().rect_filled(
                                                    sq1,
                                                    Rounding::same(2.0),
                                                    zalo_blue,
                                                );
                                                ui.label(
                                                    RichText::new("Zalo")
                                                        .color(pal.text_secondary)
                                                        .size(12.0),
                                                );
                                                ui.add_space(10.0);
                                                let (sq2, _) = ui.allocate_exact_size(
                                                    Vec2::splat(10.0),
                                                    Sense::hover(),
                                                );
                                                ui.painter().rect_filled(
                                                    sq2,
                                                    Rounding::same(2.0),
                                                    other_cyan,
                                                );
                                                ui.label(
                                                    RichText::new("Ứng dụng khác")
                                                        .color(pal.text_secondary)
                                                        .size(12.0),
                                                );
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        if snap.disk_total_bytes > 0 {
                                                            ui.label(
                                                                RichText::new(format!(
                                                                    "{} trống",
                                                                    crate::storage_manager::format_bytes(
                                                                        snap.disk_free_bytes
                                                                    )
                                                                ))
                                                                .color(pal.text_secondary)
                                                                .size(12.0),
                                                            );
                                                        }
                                                    },
                                                );
                                            });
                                            ui.add_space(14.0);

                                            let paint_cylinder_icon = |painter: &egui::Painter,
                                                                       center: Pos2,
                                                                       col: Color32,
                                                                       with_badge: bool| {
                                                let rx = 7.5_f32;
                                                let ry = 2.6_f32;
                                                let top_y = center.y - 5.5;
                                                let bot_y = center.y + 5.5;
                                                let stroke = Stroke::new(1.4_f32, col);
                                                let pts_top: Vec<Pos2> = (0..=20)
                                                    .map(|i| {
                                                        let a = (i as f32 / 20.0)
                                                            * std::f32::consts::TAU;
                                                        Pos2::new(
                                                            center.x + rx * a.cos(),
                                                            top_y + ry * a.sin(),
                                                        )
                                                    })
                                                    .collect();
                                                painter.add(egui::Shape::line(pts_top, stroke));
                                                // Left & right walls
                                                painter.line_segment(
                                                    [
                                                        Pos2::new(center.x - rx, top_y),
                                                        Pos2::new(center.x - rx, bot_y),
                                                    ],
                                                    stroke,
                                                );
                                                painter.line_segment(
                                                    [
                                                        Pos2::new(center.x + rx, top_y),
                                                        Pos2::new(center.x + rx, bot_y),
                                                    ],
                                                    stroke,
                                                );
                                                // Mid & bottom front arcs
                                                for y in [center.y, bot_y] {
                                                    let arc: Vec<Pos2> = (0..=12)
                                                        .map(|i| {
                                                            let a = (i as f32 / 12.0)
                                                                * std::f32::consts::PI;
                                                            Pos2::new(
                                                                center.x + rx * a.cos(),
                                                                y + ry * a.sin(),
                                                            )
                                                        })
                                                        .collect();
                                                    painter.add(egui::Shape::line(arc, stroke));
                                                }
                                                if with_badge {
                                                    let bc = Pos2::new(center.x + 5.5, center.y + 5.5);
                                                    painter.circle_filled(bc, 4.2, pal.bg_elevated);
                                                    painter.circle_stroke(bc, 3.4, Stroke::new(1.3_f32, col));
                                                }
                                            };

                                            egui::Frame::none()
                                                .fill(pal.bg_elevated)
                                                .stroke(Stroke::new(1.0_f32, pal.border))
                                                .rounding(Rounding::same(10.0))
                                                .inner_margin(Margin::symmetric(14.0, 12.0))
                                                .show(ui, |ui| {
                                                    ui.set_min_width(inner_w - 28.0);
                                                    let header_resp = ui
                                                        .horizontal(|ui| {
                                                            let (ic_r, _) = ui.allocate_exact_size(
                                                                Vec2::splat(28.0),
                                                                Sense::hover(),
                                                            );
                                                            draw_lucide_icon(
                                                                ui.painter(),
                                                                ic_r.center(),
                                                                lucide::IMAGE,
                                                                17.0,
                                                                pal.text_secondary,
                                                            );
                                                            ui.add_space(4.0);
                                                            ui.vertical(|ui| {
                                                                ui.set_max_width(
                                                                    (inner_w - 170.0).max(140.0),
                                                                );
                                                                ui.label(
                                                                    RichText::new("Tin nhắn media")
                                                                        .color(pal.text_primary)
                                                                        .size(13.5)
                                                                        .strong(),
                                                                );
                                                                ui.add_space(2.0);
                                                                ui.label(
                                                                    RichText::new("Dữ liệu ảnh, video, file, và tệp ghi âm của bạn được lưu trên máy này")
                                                                        .color(pal.text_secondary)
                                                                        .size(11.8),
                                                                );
                                                            });
                                                            ui.with_layout(
                                                                Layout::right_to_left(Align::Center),
                                                                |ui| {
                                                                    let chev = if self.storage_media_expanded {
                                                                        lucide::CHEVRON_DOWN
                                                                    } else {
                                                                        lucide::CHEVRON_RIGHT
                                                                    };
                                                                    let (ch_r, ch_resp) = ui
                                                                        .allocate_exact_size(
                                                                            Vec2::splat(24.0),
                                                                            Sense::click(),
                                                                        );
                                                                    draw_lucide_icon(
                                                                        ui.painter(),
                                                                        ch_r.center(),
                                                                        chev,
                                                                        15.0,
                                                                        pal.text_secondary,
                                                                    );
                                                                    if ch_resp
                                                                        .on_hover_cursor(
                                                                            CursorIcon::PointingHand,
                                                                        )
                                                                        .clicked()
                                                                    {
                                                                        self.storage_media_expanded =
                                                                            !self.storage_media_expanded;
                                                                    }
                                                                    ui.add_space(6.0);
                                                                    ui.label(
                                                                        RichText::new(
                                                                            crate::storage_manager::format_bytes(
                                                                                snap.media_total_bytes,
                                                                            ),
                                                                        )
                                                                        .color(pal.text_primary)
                                                                        .size(14.5)
                                                                        .strong(),
                                                                    );
                                                                },
                                                            );
                                                        })
                                                        .response;
                                                    if header_resp
                                                        .interact(Sense::click())
                                                        .on_hover_cursor(CursorIcon::PointingHand)
                                                        .clicked()
                                                    {
                                                        self.storage_media_expanded =
                                                            !self.storage_media_expanded;
                                                    }

                                                    if self.storage_media_expanded {
                                                        ui.add_space(8.0);
                                                        ui.separator();
                                                        ui.add_space(6.0);
                                                        let cats = [
                                                            (
                                                                crate::storage_manager::MediaCategory::Photos,
                                                                lucide::IMAGE,
                                                                snap.media_photos_bytes,
                                                            ),
                                                            (
                                                                crate::storage_manager::MediaCategory::Videos,
                                                                lucide::FILM,
                                                                snap.media_videos_bytes,
                                                            ),
                                                            (
                                                                crate::storage_manager::MediaCategory::Files,
                                                                lucide::FILE_TEXT,
                                                                snap.media_files_bytes,
                                                            ),
                                                            (
                                                                crate::storage_manager::MediaCategory::Voices,
                                                                lucide::MIC,
                                                                snap.media_voices_bytes,
                                                            ),
                                                        ];
                                                        for (cat, ic, bytes) in cats {
                                                            ui.horizontal(|ui| {
                                                                let (r, _) = ui.allocate_exact_size(
                                                                    Vec2::splat(20.0),
                                                                    Sense::hover(),
                                                                );
                                                                draw_lucide_icon(
                                                                    ui.painter(),
                                                                    r.center(),
                                                                    ic,
                                                                    13.5,
                                                                    pal.text_secondary,
                                                                );
                                                                ui.label(
                                                                    RichText::new(cat.label_vi())
                                                                        .color(pal.text_primary)
                                                                        .size(12.5),
                                                                );
                                                                ui.with_layout(
                                                                    Layout::right_to_left(
                                                                        Align::Center,
                                                                    ),
                                                                    |ui| {
                                                                        let open_btn = egui::Button::new(
                                                                            RichText::new(format!(
                                                                                "{} Mở",
                                                                                lucide::FOLDER_OPEN
                                                                            ))
                                                                            .size(11.8)
                                                                            .color(pal.text_primary),
                                                                        )
                                                                        .fill(settings_btn_fill_secondary(pal))
                                                                        .stroke(Stroke::new(1.0_f32, pal.border))
                                                                        .rounding(Rounding::same(7.0))
                                                                        .min_size(Vec2::new(68.0, 26.0));
                                                                        if ui
                                                                            .add(open_btn)
                                                                            .on_hover_cursor(
                                                                                CursorIcon::PointingHand,
                                                                            )
                                                                            .clicked()
                                                                        {
                                                                            open_storage_dir = Some(
                                                                                crate::storage_manager::ensure_media_category_dir(
                                                                                    &active_uin,
                                                                                    cat,
                                                                                ),
                                                                            );
                                                                        }
                                                                        ui.add_space(8.0);
                                                                        ui.label(
                                                                            RichText::new(
                                                                                crate::storage_manager::format_bytes(
                                                                                    bytes,
                                                                                ),
                                                                            )
                                                                            .color(pal.text_secondary)
                                                                            .size(12.2)
                                                                            .strong(),
                                                                        );
                                                                    },
                                                                );
                                                            });
                                                            ui.add_space(2.0);
                                                        }
                                                    }
                                                });
                                            ui.add_space(10.0);

                                            egui::Frame::none()
                                                .fill(pal.bg_elevated)
                                                .stroke(Stroke::new(1.0_f32, pal.border))
                                                .rounding(Rounding::same(10.0))
                                                .inner_margin(Margin::symmetric(14.0, 12.0))
                                                .show(ui, |ui| {
                                                    ui.set_min_width(inner_w - 28.0);
                                                    ui.horizontal(|ui| {
                                                        let (ic_r, _) = ui.allocate_exact_size(
                                                            Vec2::splat(28.0),
                                                            Sense::hover(),
                                                        );
                                                        paint_cylinder_icon(
                                                            ui.painter(),
                                                            ic_r.center(),
                                                            pal.text_secondary,
                                                            false,
                                                        );
                                                        ui.add_space(4.0);
                                                        ui.vertical(|ui| {
                                                            ui.set_max_width(
                                                                (inner_w - 175.0).max(140.0),
                                                            );
                                                            ui.label(
                                                                RichText::new("Bộ nhớ đệm")
                                                                    .color(pal.text_primary)
                                                                    .size(13.5)
                                                                    .strong(),
                                                            );
                                                            ui.add_space(2.0);
                                                            ui.label(
                                                                RichText::new("Dữ liệu tạm sinh ra để tăng tốc ứng dụng, có thể dọn dẹp để giải phóng dung lượng")
                                                                    .color(pal.text_secondary)
                                                                    .size(11.8),
                                                            );
                                                        });
                                                        ui.with_layout(
                                                            Layout::right_to_left(Align::Center),
                                                            |ui| {
                                                                let (tr_r, tr_resp) = ui
                                                                    .allocate_exact_size(
                                                                        Vec2::splat(28.0),
                                                                        Sense::click(),
                                                                    );
                                                                if tr_resp.hovered() {
                                                                    ui.painter().rect_filled(
                                                                        tr_r,
                                                                        Rounding::same(6.0),
                                                                        pal.soft_tint(pal.danger),
                                                                    );
                                                                }
                                                                draw_lucide_icon(
                                                                    ui.painter(),
                                                                    tr_r.center(),
                                                                    lucide::TRASH_2,
                                                                    15.5,
                                                                    if tr_resp.hovered() {
                                                                        pal.danger_text
                                                                    } else {
                                                                        pal.text_secondary
                                                                    },
                                                                );
                                                                if tr_resp
                                                                    .on_hover_cursor(
                                                                        CursorIcon::PointingHand,
                                                                    )
                                                                    .on_hover_text("Dọn dẹp bộ nhớ đệm")
                                                                    .clicked()
                                                                {
                                                                    clear_cache_now = true;
                                                                }
                                                                ui.add_space(6.0);
                                                                ui.label(
                                                                    RichText::new(
                                                                        crate::storage_manager::format_bytes(
                                                                            snap.cache_bytes,
                                                                        ),
                                                                    )
                                                                    .color(pal.text_primary)
                                                                    .size(14.5)
                                                                    .strong(),
                                                                );
                                                            },
                                                        );
                                                    });
                                                });
                                            ui.add_space(10.0);

                                            egui::Frame::none()
                                                .fill(pal.bg_elevated)
                                                .stroke(Stroke::new(1.0_f32, pal.border))
                                                .rounding(Rounding::same(10.0))
                                                .inner_margin(Margin::symmetric(14.0, 12.0))
                                                .show(ui, |ui| {
                                                    ui.set_min_width(inner_w - 28.0);
                                                    ui.horizontal(|ui| {
                                                        let (ic_r, _) = ui.allocate_exact_size(
                                                            Vec2::splat(28.0),
                                                            Sense::hover(),
                                                        );
                                                        paint_cylinder_icon(
                                                            ui.painter(),
                                                            ic_r.center(),
                                                            pal.text_secondary,
                                                            true,
                                                        );
                                                        ui.add_space(4.0);
                                                        ui.vertical(|ui| {
                                                            ui.set_max_width(
                                                                (inner_w - 150.0).max(140.0),
                                                            );
                                                            ui.label(
                                                                RichText::new("Dữ liệu hệ thống")
                                                                    .color(pal.text_primary)
                                                                    .size(13.5)
                                                                    .strong(),
                                                            );
                                                            ui.add_space(2.0);
                                                            ui.label(
                                                                RichText::new("Tin nhắn văn bản và dữ liệu cần thiết để vận hành ứng dụng")
                                                                    .color(pal.text_secondary)
                                                                    .size(11.8),
                                                            );
                                                        });
                                                        ui.with_layout(
                                                            Layout::right_to_left(Align::Center),
                                                            |ui| {
                                                                ui.add_space(6.0);
                                                                ui.label(
                                                                    RichText::new(
                                                                        crate::storage_manager::format_bytes(
                                                                            snap.system_bytes,
                                                                        ),
                                                                    )
                                                                    .color(pal.text_primary)
                                                                    .size(14.5)
                                                                    .strong(),
                                                                );
                                                            },
                                                        );
                                                    });
                                                });
                                            ui.add_space(12.0);

                                            // Footer: Cập nhật lần cuối lúc ... Làm mới
                                            ui.horizontal(|ui| {
                                                let ts_text = if scanning {
                                                    "Đang tính toán dung lượng dữ liệu…".to_string()
                                                } else if snap.updated_at_label.is_empty() {
                                                    "Chưa cập nhật.".to_string()
                                                } else {
                                                    format!(
                                                        "Cập nhật lần cuối lúc {}.",
                                                        snap.updated_at_label
                                                    )
                                                };
                                                ui.label(
                                                    RichText::new(ts_text)
                                                        .color(pal.text_muted)
                                                        .size(11.8),
                                                );
                                                if !scanning {
                                                    let refresh_resp = ui.add(
                                                        egui::Label::new(
                                                            RichText::new("Làm mới")
                                                                .color(pal.link_text)
                                                                .size(11.8),
                                                        )
                                                        .sense(Sense::click()),
                                                    );
                                                    if refresh_resp
                                                        .on_hover_cursor(CursorIcon::PointingHand)
                                                        .clicked()
                                                    {
                                                        crate::storage_manager::trigger_scan();
                                                        ctx.request_repaint_after(
                                                            Duration::from_millis(80),
                                                        );
                                                    }
                                                }
                                            });
                                        }
                                        SettingsTab::Appearance => {
                                            ui.label(RichText::new("Cài đặt giao diện").color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(8.0);
                                            egui::Frame::none()
                                                .fill(pal.bg_elevated)
                                                .stroke(Stroke::new(1.0_f32, pal.border))
                                                .rounding(Rounding::same(10.0))
                                                .inner_margin(Margin::symmetric(18.0, 16.0))
                                                .show(ui, |ui| {
                                                    let card_avail_w = (inner_w - 36.0).max(160.0);
                                                    ui.set_min_width(card_avail_w);
                                                    ui.set_max_width(card_avail_w);
                                                    ui.horizontal(|ui| {
                                                        let col_w = ((card_avail_w - 24.0) / 3.0)
                                                            .clamp(76.0, 132.0);
                                                        let gap = if col_w < 110.0 {
                                                            8.0_f32
                                                        } else {
                                                            18.0_f32
                                                        };
                                                        let total_w = col_w * 3.0 + gap * 2.0;
                                                        let left_pad =
                                                            ((card_avail_w - total_w) * 0.5).max(0.0);
                                                        if left_pad > 0.0 {
                                                            ui.add_space(left_pad);
                                                        }
                                                        ui.spacing_mut().item_spacing.x = gap;
                                                        for (mode_key, label, is_dark_val) in [
                                                            ("light", "Sáng", false),
                                                            ("dark", "Tối", true),
                                                            ("system", "Hệ thống", true),
                                                        ] {
                                                            let selected =
                                                                self.settings.theme_mode == mode_key;
                                                            ui.allocate_ui_with_layout(
                                                                Vec2::new(col_w, 114.0),
                                                                Layout::top_down(Align::Center),
                                                                |ui| {
                                                                    let (card_r, c_resp) =
                                                                        ui.allocate_exact_size(
                                                                            Vec2::new(col_w, 84.0),
                                                                            Sense::click(),
                                                                        );
                                                                    let stroke_col = if selected {
                                                                        pal.primary_hover
                                                                    } else if c_resp.hovered() {
                                                                        pal.text_secondary
                                                                    } else {
                                                                        pal.border
                                                                    };
                                                                    if mode_key == "system" {
                                                                        let left_half =
                                                                            Rect::from_min_max(
                                                                                card_r.min,
                                                                                Pos2::new(
                                                                                    card_r.center().x,
                                                                                    card_r.max.y,
                                                                                ),
                                                                            );
                                                                        let right_half =
                                                                            Rect::from_min_max(
                                                                                Pos2::new(
                                                                                    card_r.center().x,
                                                                                    card_r.min.y,
                                                                                ),
                                                                                card_r.max,
                                                                            );
                                                                        ui.painter().rect_filled(
                                                                            left_half,
                                                                            Rounding {
                                                                                nw: 8.0,
                                                                                sw: 8.0,
                                                                                ne: 0.0,
                                                                                se: 0.0,
                                                                            },
                                                                            Color32::from_rgb(
                                                                                229, 241, 255,
                                                                            ),
                                                                        );
                                                                        ui.painter().rect_filled(
                                                                            right_half,
                                                                            Rounding {
                                                                                nw: 0.0,
                                                                                sw: 0.0,
                                                                                ne: 8.0,
                                                                                se: 8.0,
                                                                            },
                                                                            Color32::from_rgb(
                                                                                29, 32, 37,
                                                                            ),
                                                                        );
                                                                    } else {
                                                                        ui.painter().rect_filled(
                                                                            card_r,
                                                                            Rounding::same(8.0),
                                                                            if is_dark_val {
                                                                                Color32::from_rgb(
                                                                                    29, 32, 37,
                                                                                )
                                                                            } else {
                                                                                Color32::from_rgb(
                                                                                    255, 255, 255,
                                                                                )
                                                                            },
                                                                        );
                                                                    }
                                                                    ui.painter().rect_stroke(
                                                                        card_r,
                                                                        Rounding::same(8.0),
                                                                        Stroke::new(
                                                                            if selected {
                                                                                2.0_f32
                                                                            } else {
                                                                                1.0_f32
                                                                            },
                                                                            stroke_col,
                                                                        ),
                                                                    );
                                                                    ui.painter().circle_filled(
                                                                        Pos2::new(
                                                                            card_r.left() + 18.0,
                                                                            card_r.top() + 22.0,
                                                                        ),
                                                                        5.5,
                                                                        Color32::from_rgb(
                                                                            0, 104, 255,
                                                                        ),
                                                                    );
                                                                    let mock_in = Rect::from_min_size(
                                                                        Pos2::new(
                                                                            card_r.left() + 30.0,
                                                                            card_r.top() + 15.0,
                                                                        ),
                                                                        Vec2::new(62.0, 22.0),
                                                                    );
                                                                    ui.painter().rect_filled(
                                                                        mock_in,
                                                                        Rounding::same(4.0),
                                                                        if is_dark_val
                                                                            && mode_key != "light"
                                                                        {
                                                                            Color32::from_rgb(
                                                                                40, 45, 51,
                                                                            )
                                                                        } else {
                                                                            Color32::WHITE
                                                                        },
                                                                    );
                                                                    let mock_out =
                                                                        Rect::from_min_size(
                                                                            Pos2::new(
                                                                                card_r.right() - 56.0,
                                                                                card_r.bottom() - 28.0,
                                                                            ),
                                                                            Vec2::new(44.0, 18.0),
                                                                        );
                                                                    ui.painter().rect_filled(
                                                                        mock_out,
                                                                        Rounding::same(4.0),
                                                                        Color32::from_rgb(
                                                                            0, 104, 255,
                                                                        ),
                                                                    );

                                                                    ui.add_space(6.0);
                                                                    let r_clicked =
                                                                        ui.radio(selected, label).clicked();
                                                                    if c_resp
                                                                        .on_hover_cursor(
                                                                            CursorIcon::PointingHand,
                                                                        )
                                                                        .clicked()
                                                                        || r_clicked
                                                                    {
                                                                        self.settings.theme_mode =
                                                                            mode_key.into();
                                                                        self.dark_mode =
                                                                            super::resolve_dark_mode(
                                                                                &self.settings.theme_mode,
                                                                                ui.ctx(),
                                                                            );
                                                                        theme_switched = true;
                                                                    }
                                                                },
                                                            );
                                                        }
                                                    });
                                                });
                                            ui.add_space(16.0);

                                            ui.label(RichText::new("Phông chữ & Kích thước hiển thị").color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(6.0);
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.set_min_width(card_w);
                                                ui.set_max_width(card_w);
                                                let mut font_changed = false;
                                                let mut scale_changed = false;

                                                ui.horizontal(|ui| {
                                                    ui.vertical(|ui| {
                                                        ui.set_max_width((card_w - 206.0).max(140.0));
                                                        ui.label(RichText::new("Phông chữ hiển thị").color(pal.text_primary).size(13.2).strong());
                                                        ui.label(RichText::new("Tối ưu hóa hiển thị đầy đủ ký tự tiếng Việt").color(pal.text_secondary).size(11.5));
                                                    });
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        let current_label = match self.settings.font_family.as_str() {
                                                            "segoe_ui" | "segoe" => "Segoe UI",
                                                            "arial" => "Arial",
                                                            "tahoma" => "Tahoma",
                                                            "open_sans" => "Open Sans",
                                                            _ => "Mặc định (Be Vietnam Pro)",
                                                        };
                                                        egui::ComboBox::from_id_salt("appearance_font_family_combo")
                                                            .selected_text(current_label)
                                                            .width(190.0)
                                                            .show_ui(ui, |ui| {
                                                                if ui.selectable_value(&mut self.settings.font_family, "default".into(), "Mặc định (Be Vietnam Pro)").changed() {
                                                                    font_changed = true;
                                                                }
                                                                if ui.selectable_value(&mut self.settings.font_family, "open_sans".into(), "Open Sans").changed() {
                                                                    font_changed = true;
                                                                }
                                                                if ui.selectable_value(&mut self.settings.font_family, "segoe_ui".into(), "Segoe UI").changed() {
                                                                    font_changed = true;
                                                                }
                                                                if ui.selectable_value(&mut self.settings.font_family, "arial".into(), "Arial").changed() {
                                                                    font_changed = true;
                                                                }
                                                                if ui.selectable_value(&mut self.settings.font_family, "tahoma".into(), "Tahoma").changed() {
                                                                    font_changed = true;
                                                                }
                                                            });
                                                    });
                                                });

                                                ui.add_space(10.0);
                                                ui.separator();
                                                ui.add_space(10.0);

                                                ui.label(RichText::new("Thu phóng giao diện").color(pal.text_primary).size(13.2).strong());
                                                ui.label(RichText::new("Điều chỉnh kích thước hiển thị chữ và biểu tượng").color(pal.text_secondary).size(11.5));
                                                ui.add_space(6.0);
                                                ui.horizontal_wrapped(|ui| {
                                                    for (pct_str, factor) in [
                                                        ("90%", 0.90_f32),
                                                        ("100%", 1.00_f32),
                                                        ("110%", 1.10_f32),
                                                        ("125%", 1.25_f32),
                                                    ] {
                                                        let is_sel = (self.settings.font_scale - factor).abs() < 0.01;
                                                        if settings_pill_btn(ui, pct_str, is_sel, pal).clicked() {
                                                            self.settings.font_scale = factor;
                                                            scale_changed = true;
                                                        }
                                                    }
                                                });
                                                ui.add_space(6.0);
                                                let mut pct = (self.settings.font_scale * 100.0).round();
                                                let slider = egui::Slider::new(&mut pct, 80.0_f32..=140.0_f32)
                                                    .step_by(5.0)
                                                    .fixed_decimals(0)
                                                    .suffix("%")
                                                    .show_value(true);
                                                if ui.add(slider).changed() {
                                                    self.settings.font_scale = (pct / 100.0 * 100.0).round() / 100.0;
                                                    scale_changed = true;
                                                }

                                                if font_changed {
                                                    crate::gui::theme::setup_custom_fonts_with_choice(ui.ctx(), &self.settings.font_family);
                                                    self.settings.save();
                                                    ui.ctx().request_repaint();
                                                }
                                                if scale_changed {
                                                    ui.ctx().set_zoom_factor(self.settings.normalized_font_scale());
                                                    self.settings.save();
                                                    ui.ctx().request_repaint();
                                                }
                                            });
                                            ui.add_space(14.0);

                                            ui.label(RichText::new("Hiệu ứng chuyển động").color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(6.0);
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.set_min_width(card_w);
                                                ui.set_max_width(card_w);
                                                let mut anim_changed = false;
                                                ui.horizontal_wrapped(|ui| {
                                                    if ui.checkbox(
                                                        &mut self.settings.animations_enabled,
                                                        RichText::new("Bật hiệu ứng chuyển động mượt mà khi tương tác")
                                                            .color(pal.text_primary)
                                                            .size(13.0)
                                                            .strong(),
                                                    ).changed() {
                                                        anim_changed = true;
                                                    }
                                                });
                                                ui.add_space(8.0);
                                                ui.add_enabled_ui(self.settings.animations_enabled, |ui| {
                                                    ui.horizontal_wrapped(|ui| {
                                                        ui.label(
                                                            RichText::new("Tốc độ hiệu ứng:")
                                                                .color(pal.text_secondary)
                                                                .size(12.2),
                                                        );
                                                        for (lbl, spd) in [
                                                            ("0.75x Chậm", 0.75_f32),
                                                            ("1.0x Chuẩn", 1.0_f32),
                                                            ("1.5x Nhanh", 1.5_f32),
                                                        ] {
                                                            let is_sel = (self.settings.animation_speed - spd).abs() < 0.05;
                                                            if settings_pill_btn(ui, lbl, is_sel, pal).clicked() {
                                                                self.settings.animation_speed = spd;
                                                                anim_changed = true;
                                                            }
                                                        }
                                                    });
                                                    ui.add_space(6.0);
                                                    let mut spd = self.settings.normalized_animation_speed();
                                                    let slider = egui::Slider::new(&mut spd, 0.5_f32..=2.0_f32)
                                                        .step_by(0.05)
                                                        .fixed_decimals(2)
                                                        .suffix("x")
                                                        .show_value(true);
                                                    if ui.add(slider).changed() {
                                                        self.settings.animation_speed = (spd * 20.0).round() / 20.0;
                                                        anim_changed = true;
                                                    }
                                                });
                                                if anim_changed {
                                                    self.settings.animation_speed = self.settings.normalized_animation_speed();
                                                    pal.apply_to_ctx_with_anim(
                                                        ui.ctx(),
                                                        self.settings.animations_enabled,
                                                        self.settings.animation_speed,
                                                    );
                                                    self.theme_dirty = true;
                                                    self.settings.save();
                                                    ui.ctx().request_repaint();
                                                }
                                            });
                                            ui.add_space(16.0);

                                            ui.label(RichText::new("Tùy biến màu sắc giao diện & Tin nhắn").color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(6.0);
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.set_min_width(card_w);
                                                ui.set_max_width(card_w);
                                                    let mut color_changed = false;

                                                    ui.label(RichText::new("Bảng màu gợi ý:").color(pal.text_secondary).size(12.0).strong());
                                                    ui.add_space(6.0);
                                                    ui.horizontal_wrapped(|ui| {
                                                        ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                                                        let swatches = [
                                                            ("Zalo Blue", "#0068FF", Color32::from_rgb(0, 104, 255)),
                                                            ("Atom Blue", "#528BFF", Color32::from_rgb(82, 139, 255)),
                                                            ("Emerald", "#059669", Color32::from_rgb(5, 150, 105)),
                                                            ("Violet", "#7C3AED", Color32::from_rgb(124, 58, 237)),
                                                            ("Rose", "#E11D48", Color32::from_rgb(225, 29, 72)),
                                                            ("Amber", "#D97706", Color32::from_rgb(217, 119, 6)),
                                                            ("Slate", "#475569", Color32::from_rgb(71, 85, 105)),
                                                        ];
                                                        for (name, hex, col) in swatches {
                                                            let is_active = self.settings.custom_primary_color.as_deref() == Some(hex);
                                                            let (btn_rect, btn_resp) = ui.allocate_exact_size(Vec2::new(94.0, 28.0), Sense::click());
                                                            let fill_c = if btn_resp.hovered() { pal.bg_hover } else { pal.bg_app };
                                                            let stroke_c = if is_active { pal.primary_hover } else if btn_resp.hovered() { pal.text_secondary } else { pal.border };
                                                            ui.painter().rect_filled(btn_rect, Rounding::same(6.0), fill_c);
                                                            ui.painter().rect_stroke(btn_rect, Rounding::same(6.0), Stroke::new(if is_active { 1.8_f32 } else { 1.0_f32 }, stroke_c));
                                                            let circle_center = Pos2::new(btn_rect.left() + 14.0, btn_rect.center().y);
                                                            ui.painter().circle_filled(circle_center, 6.0, col);
                                                            ui.painter().text(
                                                                Pos2::new(btn_rect.left() + 25.0, btn_rect.center().y),
                                                                egui::Align2::LEFT_CENTER,
                                                                name,
                                                                FontId::proportional(11.2),
                                                                pal.text_primary,
                                                            );
                                                            if btn_resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                                                                self.settings.custom_primary_color = Some(hex.to_string());
                                                                color_changed = true;
                                                            }
                                                        }
                                                    });

                                                    ui.add_space(12.0);
                                                    ui.separator();
                                                    ui.add_space(10.0);

                                                    ui.label(RichText::new("Tùy chỉnh màu chi tiết:").color(pal.text_secondary).size(12.0).strong());
                                                    ui.add_space(6.0);

                                                    let mut cur_primary = self.settings.custom_primary_color
                                                        .as_deref()
                                                        .and_then(crate::gui::theme::parse_hex_color)
                                                        .unwrap_or(pal.primary);
                                                    ui.horizontal(|ui| {
                                                        ui.label(RichText::new("Màu chủ đạo:").color(pal.text_primary).size(12.8));
                                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                            if self.settings.custom_primary_color.is_some() {
                                                                let rst = egui::Button::new(
                                                                    RichText::new(lucide::REFRESH).size(12.0).color(pal.text_primary),
                                                                )
                                                                .fill(settings_btn_fill_secondary(pal))
                                                                .stroke(Stroke::new(1.0_f32, pal.border))
                                                                .rounding(Rounding::same(7.0))
                                                                .min_size(Vec2::splat(28.0));
                                                                if ui.add(rst).on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Khôi phục mặc định").clicked() {
                                                                    self.settings.custom_primary_color = None;
                                                                    color_changed = true;
                                                                }
                                                            }
                                                            ui.label(RichText::new(crate::gui::theme::format_hex_color(cur_primary)).color(pal.text_secondary).monospace().size(11.5));
                                                            if ui.color_edit_button_srgba(&mut cur_primary).changed() {
                                                                self.settings.custom_primary_color = Some(crate::gui::theme::format_hex_color(cur_primary));
                                                                color_changed = true;
                                                            }
                                                        });
                                                    });
                                                    ui.add_space(6.0);

                                                    let mut cur_accent = self.settings.custom_accent_color
                                                        .as_deref()
                                                        .and_then(crate::gui::theme::parse_hex_color)
                                                        .unwrap_or(pal.accent_online);
                                                    ui.horizontal(|ui| {
                                                        ui.label(RichText::new("Màu điểm nhấn & trạng thái:").color(pal.text_primary).size(12.8));
                                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                            if self.settings.custom_accent_color.is_some() {
                                                                let rst = egui::Button::new(
                                                                    RichText::new(lucide::REFRESH).size(12.0).color(pal.text_primary),
                                                                )
                                                                .fill(settings_btn_fill_secondary(pal))
                                                                .stroke(Stroke::new(1.0_f32, pal.border))
                                                                .rounding(Rounding::same(7.0))
                                                                .min_size(Vec2::splat(28.0));
                                                                if ui.add(rst).on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Khôi phục mặc định").clicked() {
                                                                    self.settings.custom_accent_color = None;
                                                                    color_changed = true;
                                                                }
                                                            }
                                                            ui.label(RichText::new(crate::gui::theme::format_hex_color(cur_accent)).color(pal.text_secondary).monospace().size(11.5));
                                                            if ui.color_edit_button_srgba(&mut cur_accent).changed() {
                                                                self.settings.custom_accent_color = Some(crate::gui::theme::format_hex_color(cur_accent));
                                                                color_changed = true;
                                                            }
                                                        });
                                                    });
                                                    ui.add_space(6.0);

                                                    let mut cur_bubble_out = self.settings.custom_bubble_out_bg
                                                        .as_deref()
                                                        .and_then(crate::gui::theme::parse_hex_color)
                                                        .unwrap_or(pal.bubble_out_bg);
                                                    ui.horizontal(|ui| {
                                                        ui.label(RichText::new("Bong bóng tin nhắn gửi đi:").color(pal.text_primary).size(12.8));
                                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                            if self.settings.custom_bubble_out_bg.is_some() {
                                                                let rst = egui::Button::new(
                                                                    RichText::new(lucide::REFRESH).size(12.0).color(pal.text_primary),
                                                                )
                                                                .fill(settings_btn_fill_secondary(pal))
                                                                .stroke(Stroke::new(1.0_f32, pal.border))
                                                                .rounding(Rounding::same(7.0))
                                                                .min_size(Vec2::splat(28.0));
                                                                if ui.add(rst).on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Khôi phục mặc định").clicked() {
                                                                    self.settings.custom_bubble_out_bg = None;
                                                                    color_changed = true;
                                                                }
                                                            }
                                                            ui.label(RichText::new(crate::gui::theme::format_hex_color(cur_bubble_out)).color(pal.text_secondary).monospace().size(11.5));
                                                            if ui.color_edit_button_srgba(&mut cur_bubble_out).changed() {
                                                                self.settings.custom_bubble_out_bg = Some(crate::gui::theme::format_hex_color(cur_bubble_out));
                                                                color_changed = true;
                                                            }
                                                        });
                                                    });
                                                    ui.add_space(6.0);

                                                    let mut cur_bubble_in = self.settings.custom_bubble_in_bg
                                                        .as_deref()
                                                        .and_then(crate::gui::theme::parse_hex_color)
                                                        .unwrap_or(pal.bubble_in_bg);
                                                    ui.horizontal(|ui| {
                                                        ui.label(RichText::new("Bong bóng tin nhắn nhận:").color(pal.text_primary).size(12.8));
                                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                            if self.settings.custom_bubble_in_bg.is_some() {
                                                                let rst = egui::Button::new(
                                                                    RichText::new(lucide::REFRESH).size(12.0).color(pal.text_primary),
                                                                )
                                                                .fill(settings_btn_fill_secondary(pal))
                                                                .stroke(Stroke::new(1.0_f32, pal.border))
                                                                .rounding(Rounding::same(7.0))
                                                                .min_size(Vec2::splat(28.0));
                                                                if ui.add(rst).on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Khôi phục mặc định").clicked() {
                                                                    self.settings.custom_bubble_in_bg = None;
                                                                    color_changed = true;
                                                                }
                                                            }
                                                            ui.label(RichText::new(crate::gui::theme::format_hex_color(cur_bubble_in)).color(pal.text_secondary).monospace().size(11.5));
                                                            if ui.color_edit_button_srgba(&mut cur_bubble_in).changed() {
                                                                self.settings.custom_bubble_in_bg = Some(crate::gui::theme::format_hex_color(cur_bubble_in));
                                                                color_changed = true;
                                                            }
                                                        });
                                                    });

                                                    ui.add_space(12.0);
                                                    ui.separator();
                                                    ui.add_space(10.0);

                                                    ui.label(RichText::new("Xem trước giao diện:").color(pal.text_secondary).size(12.0).strong());
                                                    ui.add_space(6.0);
                                                    egui::Frame::none()
                                                        .fill(pal.bg_chat_canvas)
                                                        .stroke(Stroke::new(1.0_f32, pal.border))
                                                        .rounding(Rounding::same(8.0))
                                                        .inner_margin(Margin::symmetric(14.0, 12.0))
                                                        .show(ui, |ui| {
                                                            ui.horizontal(|ui| {
                                                                let lum_in = 0.299 * (cur_bubble_in.r() as f32) + 0.587 * (cur_bubble_in.g() as f32) + 0.114 * (cur_bubble_in.b() as f32);
                                                                let in_text_col = if lum_in > 140.0 { Color32::from_rgb(15, 23, 42) } else { Color32::from_rgb(215, 218, 224) };
                                                                let in_meta_col = if lum_in > 140.0 { Color32::from_rgb(100, 116, 139) } else { Color32::from_rgb(142, 150, 165) };
                                                                egui::Frame::none()
                                                                    .fill(cur_bubble_in)
                                                                    .stroke(Stroke::new(1.0_f32, pal.bubble_in_border))
                                                                    .rounding(Rounding::same(8.0))
                                                                    .inner_margin(Margin::symmetric(10.0, 8.0))
                                                                    .show(ui, |ui| {
                                                                        ui.vertical(|ui| {
                                                                            ui.label(RichText::new("Chào bạn! Màu sắc và font chữ mới hiển thị thế nào?").color(in_text_col).size(12.6));
                                                                            ui.label(RichText::new("10:45").color(in_meta_col).size(10.5));
                                                                        });
                                                                    });
                                                            });
                                                            ui.add_space(6.0);
                                                            ui.horizontal(|ui| {
                                                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                                    let lum_out = 0.299 * (cur_bubble_out.r() as f32) + 0.587 * (cur_bubble_out.g() as f32) + 0.114 * (cur_bubble_out.b() as f32);
                                                                    let out_text_col = if lum_out > 140.0 { Color32::from_rgb(15, 23, 42) } else { Color32::from_rgb(235, 240, 246) };
                                                                    let out_meta_col = if lum_out > 140.0 { Color32::from_rgb(71, 92, 122) } else { Color32::from_rgb(154, 171, 192) };
                                                                    egui::Frame::none()
                                                                        .fill(cur_bubble_out)
                                                                        .rounding(Rounding::same(8.0))
                                                                        .inner_margin(Margin::symmetric(10.0, 8.0))
                                                                        .show(ui, |ui| {
                                                                            ui.vertical(|ui| {
                                                                                ui.label(RichText::new("Rất đẹp mắt, giao diện cập nhật tức thì!").color(out_text_col).size(12.6));
                                                                                ui.label(RichText::new("10:46 · Đã gửi").color(out_meta_col).size(10.5));
                                                                            });
                                                                        });
                                                                });
                                                            });
                                                        });

                                                    ui.add_space(10.0);
                                                    ui.horizontal(|ui| {
                                                        if settings_btn_secondary(ui, "Khôi phục mặc định", pal).clicked() {
                                                            self.settings.font_family = "default".into();
                                                            self.settings.font_scale = 1.0;
                                                            self.settings.custom_primary_color = None;
                                                            self.settings.custom_accent_color = None;
                                                            self.settings.custom_bubble_out_bg = None;
                                                            self.settings.custom_bubble_in_bg = None;
                                                            ui.ctx().set_zoom_factor(1.0);
                                                            crate::gui::theme::setup_custom_fonts_with_choice(ui.ctx(), "default");
                                                            self.theme_dirty = true;
                                                            self.settings.save();
                                                            ui.ctx().request_repaint();
                                                            self.show_toast("Đã khôi phục cài đặt phông chữ và màu sắc về mặc định");
                                                        }
                                                    });

                                                    if color_changed {
                                                        self.theme_dirty = true;
                                                        self.settings.save();
                                                        ui.ctx().request_repaint();
                                                    }
                                                });
                                            ui.add_space(14.0);

                                            ui.label(RichText::new("Hình nền chat").color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(6.0);
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.set_min_width(card_w);
                                                ui.set_max_width(card_w);
                                                ui.horizontal(|ui| {
                                                    ui.label(RichText::new("Dùng ảnh đại diện làm hình nền trò chuyện").color(pal.text_primary).size(13.2));
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        render_toggle_switch(ui, &mut self.settings.use_avatar_as_wallpaper, pal);
                                                    });
                                                });
                                            });
                                            ui.add_space(14.0);
                                            ui.label(RichText::new("Chủ đề & Bộ nhãn dán tùy chỉnh").color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(6.0);
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.set_min_width(card_w);
                                                ui.set_max_width(card_w);
                                                ui.label(RichText::new("Tùy biến giao diện qua file chủ đề hoặc nạp thêm bộ nhãn dán tùy chỉnh.").color(pal.text_secondary).size(12.0));
                                                ui.add_space(8.0);
                                                ui.horizontal_wrapped(|ui| {
                                                    if settings_btn_secondary(ui, "Xuất mẫu theme.json", pal).clicked() {
                                                        export_theme_tpl = true;
                                                    }
                                                    if settings_btn_secondary(ui, "Tải lại theme.json", pal).clicked() {
                                                        reload_theme_json = true;
                                                    }
                                                    if settings_btn_secondary(ui, "Xuất mẫu custom_stickers.json", pal).clicked() {
                                                        export_sticker_tpl = true;
                                                    }
                                                    if settings_btn_secondary(ui, "Nạp lại Sticker Pack", pal).clicked() {
                                                        reload_sticker_json = true;
                                                    }
                                                });
                                            });
                                        }
                                        SettingsTab::Notifications => {
                                            #[cfg(target_os = "macos")]
                                            {
                                                ui.label(RichText::new("Quyền thông báo macOS").strong());
                                                let authorization = &self.notification_authorization;
                                                ui.label(if authorization.pending.is_some() {
                                                    "Đang kiểm tra quyền…".to_owned()
                                                } else {
                                                    match &authorization.result {
                                                        Some(Ok(status)) => status.label().to_owned(),
                                                        Some(Err(error)) => error.to_string(),
                                                        None => "Chưa kiểm tra quyền thông báo".to_owned(),
                                                    }
                                                });
                                                ui.label("Cho phép gửi thông báo trực tiếp qua hệ thống macOS.");
                                                let ready = authorization.pending.is_none();
                                                ui.horizontal(|ui| {
                                                    let refresh = ui.add_enabled(ready, egui::Button::new("Đọc lại quyền")).clicked();
                                                    let request = ui.add_enabled(ready, egui::Button::new("Yêu cầu quyền macOS")).clicked();
                                                    if refresh || request {
                                                        if let Some(request_id) = self.notification_authorization.begin() {
                                                            let command = if request {
                                                                WorkerCmd::RequestNotificationAuthorization { request_id }
                                                            } else {
                                                                WorkerCmd::ReadNotificationAuthorization { request_id }
                                                            };
                                                            if worker::WORKER_TX.get().map(|tx| tx.send(command).is_ok()) != Some(true) {
                                                                self.notification_authorization.finish(request_id, Err(crate::native_notifications::NotificationError::Io));
                                                            }
                                                        }
                                                    }
                                                });
                                                ui.add_space(14.0);
                                            }

                                            ui.label(RichText::new("Thông báo tin nhắn mới").color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(2.0);
                                            ui.label(RichText::new("Hiển thị thông báo khi có tin nhắn mới gửi đến").color(pal.text_secondary).size(12.2));
                                            ui.add_space(8.0);
                                            egui::Frame::none()
                                                .fill(pal.bg_elevated)
                                                .stroke(Stroke::new(1.0_f32, pal.border))
                                                .rounding(Rounding::same(8.0))
                                                .inner_margin(Margin::symmetric(14.0, 12.0))
                                                .show(ui, |ui| {
                                                    let card_avail_w = (inner_w - 28.0).max(280.0);
                                                    ui.set_min_width(card_avail_w);
                                                    ui.set_max_width(card_avail_w);
                                                    ui.horizontal(|ui| {
                                                        let col_w = ((card_avail_w - 36.0) * 0.5).clamp(110.0, 152.0);
                                                        let gap = 24.0_f32;
                                                        let total_w = col_w * 2.0 + gap;
                                                        let left_pad =
                                                            ((card_avail_w - total_w) * 0.5).max(0.0);
                                                        if left_pad > 0.0 {
                                                            ui.add_space(left_pad);
                                                        }
                                                        ui.spacing_mut().item_spacing.x = gap;
                                                        for (en_val, label) in
                                                            [(true, "Bật"), (false, "Tắt")]
                                                        {
                                                            let selected = self
                                                                .settings
                                                                .enable_notifications
                                                                == en_val;
                                                            ui.allocate_ui_with_layout(
                                                                Vec2::new(col_w, 122.0),
                                                                Layout::top_down(Align::Center),
                                                                |ui| {
                                                                    let (lap_r, l_resp) =
                                                                        ui.allocate_exact_size(
                                                                            Vec2::new(148.0, 92.0),
                                                                            Sense::click(),
                                                                        );
                                                                    let stroke_c = if selected {
                                                                        pal.primary_hover
                                                                    } else {
                                                                        pal.border
                                                                    };
                                                                    let scr_r = Rect::from_min_max(
                                                                        Pos2::new(
                                                                            lap_r.left() + 14.0,
                                                                            lap_r.top() + 6.0,
                                                                        ),
                                                                        Pos2::new(
                                                                            lap_r.right() - 14.0,
                                                                            lap_r.bottom() - 16.0,
                                                                        ),
                                                                    );
                                                                    ui.painter().rect_stroke(
                                                                        scr_r,
                                                                        Rounding::same(4.0),
                                                                        Stroke::new(1.8_f32, stroke_c),
                                                                    );
                                                                    let base_r = Rect::from_min_max(
                                                                        Pos2::new(
                                                                            lap_r.left() + 6.0,
                                                                            lap_r.bottom() - 16.0,
                                                                        ),
                                                                        Pos2::new(
                                                                            lap_r.right() - 6.0,
                                                                            lap_r.bottom() - 6.0,
                                                                        ),
                                                                    );
                                                                    ui.painter().rect_stroke(
                                                                        base_r,
                                                                        Rounding::same(4.0),
                                                                        Stroke::new(1.8_f32, stroke_c),
                                                                    );
                                                                    if en_val {
                                                                        let toast_r =
                                                                            Rect::from_min_size(
                                                                                Pos2::new(
                                                                                    scr_r.right()
                                                                                        - 62.0,
                                                                                    scr_r.top() + 8.0,
                                                                                ),
                                                                                Vec2::new(54.0, 22.0),
                                                                            );
                                                                        ui.painter().rect_filled(
                                                                            toast_r,
                                                                            Rounding::same(3.0),
                                                                            pal.bg_selected,
                                                                        );
                                                                    }
                                                                    ui.add_space(6.0);
                                                                    let r_click =
                                                                        ui.radio(selected, label).clicked();
                                                                    if l_resp
                                                                        .on_hover_cursor(
                                                                            CursorIcon::PointingHand,
                                                                        )
                                                                        .clicked()
                                                                        || r_click
                                                                    {
                                                                        self.settings
                                                                            .enable_notifications =
                                                                            en_val;
                                                                    }
                                                                },
                                                            );
                                                        }
                                                    });
                                                });
                                            ui.add_space(14.0);

                                            ui.label(RichText::new("Âm thanh thông báo").color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(6.0);
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.set_min_width(card_w);
                                                ui.set_max_width(card_w);
                                                ui.horizontal(|ui| {
                                                    ui.label(RichText::new("Phát âm thanh khi có tin nhắn mới").color(pal.text_primary).size(13.2));
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        render_toggle_switch(ui, &mut self.settings.play_notification_sound, pal);
                                                    });
                                                });
                                            });
                                            ui.add_space(14.0);

                                            ui.label(RichText::new("Bong bóng chat ở khay hệ thống").color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(2.0);
                                            ui.label(RichText::new("Chọn cách hiển thị thông báo nổi khi có tin nhắn mới ở khay hệ thống").color(pal.text_secondary).size(12.2));
                                            ui.add_space(6.0);
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.set_min_width(card_w);
                                                ui.set_max_width(card_w);
                                                ui.vertical(|ui| {
                                                    for (idx, mode) in [
                                                        super::TrayBubbleMode::Full,
                                                        super::TrayBubbleMode::Simple,
                                                        super::TrayBubbleMode::Off,
                                                    ]
                                                    .into_iter()
                                                    .enumerate()
                                                    {
                                                        if idx > 0 {
                                                            ui.add_space(8.0);
                                                        }
                                                        let resp = ui.radio_value(
                                                            &mut self.settings.tray_bubble_mode,
                                                            mode,
                                                            RichText::new(mode.label())
                                                                .color(pal.text_primary)
                                                                .size(13.2),
                                                        );
                                                        ui.horizontal(|ui| {
                                                            ui.add_space(22.0);
                                                            ui.label(
                                                                RichText::new(mode.description())
                                                                    .color(pal.text_secondary)
                                                                    .size(11.6),
                                                            );
                                                        });
                                                        if resp.changed() {
                                                            if mode == super::TrayBubbleMode::Off {
                                                                self.incoming_popup = None;
                                                            }
                                                            self.settings.save();
                                                        }
                                                    }
                                                });
                                            });
                                        }
                                        SettingsTab::Messages => {
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.set_min_width(card_w);
                                                ui.set_max_width(card_w);
                                                ui.horizontal(|ui| {
                                                    ui.label(RichText::new("Tin nhắn nhanh").color(pal.text_primary).size(13.2));
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        render_toggle_switch(ui, &mut self.settings.quick_messages_enabled, pal);
                                                    });
                                                });
                                            });
                                            ui.add_space(14.0);

                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new("Phản hồi nhanh khi từ chối cuộc gọi")
                                                        .color(pal.text_primary)
                                                        .size(13.5)
                                                        .strong(),
                                                );
                                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                    if settings_btn_secondary(ui, "Khôi phục mặc định", pal).clicked() {
                                                        self.settings.quick_reply_items =
                                                            crate::gui::default_quick_reply_items();
                                                        self.settings.save();
                                                    }
                                                });
                                            });
                                            ui.add_space(2.0);
                                            ui.label(
                                                RichText::new(
                                                    "Từ chối cuộc gọi đến kèm tin nhắn soạn sẵn (tối đa 5 mẫu)",
                                                )
                                                .color(pal.text_secondary)
                                                .size(12.0),
                                            );
                                            ui.add_space(6.0);
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.set_min_width(card_w);
                                                ui.set_max_width(card_w);
                                                ui.horizontal(|ui| {
                                                    ui.label(
                                                        RichText::new("Bật tính năng phản hồi nhanh")
                                                            .color(pal.text_primary)
                                                            .size(13.0),
                                                    );
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        render_toggle_switch(
                                                            ui,
                                                            &mut self.settings.quick_reply_enabled,
                                                            pal,
                                                        );
                                                    });
                                                });
                                                ui.add_space(8.0);
                                                let mut remove_idx: Option<usize> = None;
                                                let mut qr_changed = false;
                                                let row_gap = ui.spacing().item_spacing.x;
                                                let del_w = 30.0_f32;
                                                let input_w = (card_w - del_w - row_gap).max(120.0);
                                                for (idx, item) in
                                                    self.settings.quick_reply_items.iter_mut().enumerate()
                                                {
                                                    ui.horizontal(|ui| {
                                                        if ui
                                                            .add_sized(
                                                                [input_w, 30.0],
                                                                egui::TextEdit::singleline(item)
                                                                    .vertical_align(Align::Center)
                                                                    .char_limit(120),
                                                            )
                                                            .changed()
                                                        {
                                                            qr_changed = true;
                                                        }
                                                        if ui
                                                            .add(
                                                                egui::Button::new(
                                                                    RichText::new("×")
                                                                        .color(pal.danger_text)
                                                                        .size(14.0)
                                                                        .strong(),
                                                                )
                                                                .fill(pal.soft_tint(pal.danger))
                                                                .stroke(Stroke::new(
                                                                    1.0_f32,
                                                                    pal.soft_stroke(pal.danger),
                                                                ))
                                                                .rounding(Rounding::same(7.0))
                                                                .min_size(Vec2::new(del_w, 30.0)),
                                                            )
                                                            .on_hover_cursor(CursorIcon::PointingHand)
                                                            .on_hover_text("Xóa mẫu này")
                                                            .clicked()
                                                        {
                                                            remove_idx = Some(idx);
                                                        }
                                                    });
                                                    ui.add_space(4.0);
                                                }
                                                if qr_changed {
                                                    self.settings.save();
                                                }
                                                if let Some(ri) = remove_idx {
                                                    if ri < self.settings.quick_reply_items.len() {
                                                        self.settings.quick_reply_items.remove(ri);
                                                        self.settings.save();
                                                    }
                                                }
                                                if self.settings.quick_reply_items.len() < 5 {
                                                    let add_w = 78.0_f32;
                                                    let draft_w = (card_w - add_w - row_gap).max(120.0);
                                                    ui.horizontal(|ui| {
                                                        let resp = ui.add_sized(
                                                            [draft_w, 30.0],
                                                            egui::TextEdit::singleline(
                                                                &mut self.settings.quick_reply_draft,
                                                            )
                                                            .vertical_align(Align::Center)
                                                            .hint_text("Nhập mẫu phản hồi nhanh mới…")
                                                            .char_limit(120),
                                                        );
                                                        let enter = resp.lost_focus()
                                                            && ui.input(|i| i.key_pressed(Key::Enter));
                                                        let add_btn = egui::Button::new(
                                                            RichText::new("+ Thêm")
                                                                .size(12.5)
                                                                .color(pal.primary_fg)
                                                                .strong(),
                                                        )
                                                        .fill(pal.primary)
                                                        .stroke(Stroke::NONE)
                                                        .rounding(Rounding::same(7.0))
                                                        .min_size(Vec2::new(add_w, 30.0));
                                                        if (ui
                                                            .add(add_btn)
                                                            .on_hover_cursor(CursorIcon::PointingHand)
                                                            .clicked()
                                                            || enter)
                                                            && !self
                                                                .settings
                                                                .quick_reply_draft
                                                                .trim()
                                                                .is_empty()
                                                        {
                                                            let text = self
                                                                .settings
                                                                .quick_reply_draft
                                                                .trim()
                                                                .chars()
                                                                .take(120)
                                                                .collect::<String>();
                                                            self.settings.quick_reply_items.push(text);
                                                            self.settings.quick_reply_draft.clear();
                                                            self.settings.save();
                                                        }
                                                    });
                                                }
                                            });
                                            ui.add_space(14.0);

                                            ui.label(RichText::new("Thiết lập ẩn trò chuyện").color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(2.0);
                                            ui.label(RichText::new("Bảo vệ các cuộc trò chuyện riêng tư bằng mã PIN 4 số riêng biệt.").color(pal.text_secondary).size(12.0));
                                            ui.add_space(6.0);
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.set_min_width(card_w);
                                                ui.set_max_width(card_w);
                                                if self.settings.has_hidden_chat_pin() {
                                                    let hidden_cnt = self.settings.hidden_threads.len();
                                                    ui.label(
                                                        RichText::new("🔒 Đang bật · Đã thiết lập mã PIN 4 số")
                                                            .color(pal.accent_online)
                                                            .size(13.0)
                                                            .strong(),
                                                    );
                                                    ui.add_space(2.0);
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "Đang ẩn {hidden_cnt} cuộc trò chuyện · Gõ mã PIN hoặc tên vào ô Tìm kiếm để mở lại."
                                                        ))
                                                        .color(pal.text_secondary)
                                                        .size(11.8),
                                                    );
                                                    ui.add_space(10.0);
                                                    ui.horizontal_wrapped(|ui| {
                                                        if settings_btn_secondary(ui, "Đổi mã PIN", pal).clicked() {
                                                            self.open_hidden_pin_modal(HiddenPinAction::Change);
                                                        }
                                                        if !self.unlocked_hidden_threads.is_empty()
                                                            && settings_btn_secondary(ui, "Khoá lại ngay", pal)
                                                                .clicked()
                                                        {
                                                            self.unlocked_hidden_threads.clear();
                                                            let cur_hidden = self
                                                                .threads
                                                                .get(self.selected_thread_index)
                                                                .is_some_and(|t| {
                                                                    self.is_thread_hidden(&t.id, t.presentation.hidden)
                                                                });
                                                            if cur_hidden {
                                                                if let Some(next_idx) = self.threads.iter().position(|t| {
                                                                    !self.is_thread_hidden(&t.id, t.presentation.hidden)
                                                                }) {
                                                                    self.switch_thread_with_draft(next_idx);
                                                                }
                                                            }
                                                            self.thread_list_cache = None;
                                                            self.show_toast("🔒 Đã khoá lại các cuộc trò chuyện ẩn");
                                                        }
                                                        if settings_btn_danger(ui, "Tắt mã PIN", pal).clicked() {
                                                            self.open_hidden_pin_modal(HiddenPinAction::Disable);
                                                        }
                                                        if settings_btn_secondary(ui, "Quên mã PIN", pal).clicked() {
                                                            self.open_hidden_pin_modal(HiddenPinAction::ResetAll);
                                                        }
                                                    });
                                                } else {
                                                    ui.label(
                                                        RichText::new("Chưa thiết lập mã PIN bảo vệ cuộc trò chuyện ẩn.")
                                                            .color(pal.text_secondary)
                                                            .size(12.2),
                                                    );
                                                    ui.add_space(8.0);
                                                    if settings_btn_primary(ui, "Thiết lập mã PIN 4 số", pal).clicked() {
                                                        self.open_hidden_pin_modal(HiddenPinAction::Setup);
                                                    }
                                                }
                                            });
                                            ui.add_space(14.0);

                                            ui.label(RichText::new("Chia mục Ưu tiên và Khác").color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(2.0);
                                            ui.label(RichText::new("Phân chia danh sách trò chuyện thành hai thẻ Ưu tiên và Khác.").color(pal.text_secondary).size(12.0));
                                            ui.add_space(6.0);
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.set_min_width(card_w);
                                                ui.set_max_width(card_w);
                                                ui.horizontal(|ui| {
                                                    ui.label(RichText::new("Chia mục Ưu tiên").color(pal.text_primary).size(13.2));
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        if render_toggle_switch(ui, &mut self.settings.split_priority_inbox, pal).changed() {
                                                            let enabled = self.settings.split_priority_inbox;
                                                            self.on_split_priority_inbox_toggled(enabled, !enabled);
                                                        }
                                                    });
                                                });
                                            });
                                            ui.add_space(14.0);

                                            ui.label(RichText::new("Hiển thị nội dung file Excel").color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(2.0);
                                            ui.label(RichText::new("Định dạng hiển thị khi dán dữ liệu Excel vào khung chat:").color(pal.text_secondary).size(12.0));
                                            ui.add_space(6.0);
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.set_min_width(card_w);
                                                ui.set_max_width(card_w);
                                                for (val, lbl) in [("image", "Dạng hình ảnh"), ("text", "Dạng văn bản"), ("ask", "Luôn hỏi")] {
                                                    ui.horizontal(|ui| {
                                                        ui.label(RichText::new(lbl).color(pal.text_primary).size(13.0));
                                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                            ui.radio_value(&mut self.settings.excel_paste_mode, val.into(), "");
                                                        });
                                                    });
                                                    ui.add_space(4.0);
                                                }
                                            });
                                            ui.add_space(14.0);

                                            ui.label(RichText::new("Phím tắt gửi tin nhắn").color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(6.0);
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.set_min_width(card_w);
                                                ui.set_max_width(card_w);
                                                for (val, lbl) in [
                                                    ("enter", "Enter để gửi (Shift + Enter để xuống dòng)"),
                                                    ("cmd_enter", "Ctrl + Enter để gửi (Enter để xuống dòng)"),
                                                ] {
                                                    ui.horizontal(|ui| {
                                                        ui.label(RichText::new(lbl).color(pal.text_primary).size(13.0));
                                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                            ui.radio_value(&mut self.settings.send_message_key, val.into(), "");
                                                        });
                                                    });
                                                    ui.add_space(4.0);
                                                }
                                            });
                                            ui.add_space(14.0);

                                            ui.label(RichText::new("Cài đặt khác").color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(6.0);
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.set_min_width(card_w);
                                                ui.set_max_width(card_w);
                                                ui.horizontal(|ui| {
                                                    ui.label(RichText::new("Hỗ trợ định dạng văn bản Markdown").color(pal.text_primary).size(13.2));
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        if render_toggle_switch(ui, &mut self.settings.render_markdown, pal).changed() {
                                                            self.settings.save();
                                                        }
                                                    });
                                                });
                                                ui.add_space(8.0);
                                                ui.horizontal(|ui| {
                                                    ui.label(RichText::new("Quy tắc Zalo: *văn bản* để in đậm").color(pal.text_primary).size(13.2));
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        if render_toggle_switch(ui, &mut self.settings.zalo_single_star_bold, pal).changed() {
                                                            self.settings.save();
                                                        }
                                                    });
                                                });
                                                ui.add_space(8.0);
                                                ui.horizontal(|ui| {
                                                    ui.label(RichText::new("Nhấp đúp chuột vào tin nhắn để trả lời nhanh").color(pal.text_primary).size(13.2));
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        if render_toggle_switch(ui, &mut self.settings.double_click_to_reply, pal).changed() {
                                                            self.settings.save();
                                                        }
                                                    });
                                                });
                                                ui.add_space(8.0);
                                                ui.horizontal(|ui| {
                                                    ui.label(RichText::new("Hiển thị khi người khác đang soạn tin nhắn").color(pal.text_primary).size(13.2));
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        if render_toggle_switch(ui, &mut self.settings.show_typing_indicator, pal).changed() {
                                                            self.settings.save();
                                                        }
                                                    });
                                                });
                                                ui.add_space(8.0);
                                                ui.horizontal(|ui| {
                                                    ui.label(RichText::new("Tốc độ cuộn chuột").color(pal.text_primary).size(13.2));
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        if ui
                                                            .add(
                                                                egui::Slider::new(&mut self.settings.scroll_speed, 0.5..=4.0)
                                                                    .step_by(0.1)
                                                                    .suffix("x"),
                                                            )
                                                            .changed()
                                                        {
                                                            self.settings.save();
                                                        }
                                                    });
                                                });
                                            });
                                        }
                                        SettingsTab::Utilities => {
                                            ui.label(RichText::new("Gợi ý nhãn dán").color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(6.0);
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.set_min_width(card_w);
                                                ui.set_max_width(card_w);
                                                ui.horizontal(|ui| {
                                                    ui.label(RichText::new("Gợi ý nhãn dán phù hợp khi soạn tin nhắn").color(pal.text_primary).size(13.2));
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        render_toggle_switch(ui, &mut self.settings.suggest_stickers_while_typing, pal);
                                                    });
                                                });
                                            });
                                            ui.add_space(14.0);

                                            ui.label(RichText::new("Gợi ý khi soạn tin nhắn").color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(6.0);
                                            let util_label_w = (card_w - 96.0).max(140.0);
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.set_min_width(card_w);
                                                ui.set_max_width(card_w);
                                                ui.horizontal(|ui| {
                                                    let (b_rect, _) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::hover());
                                                    ui.painter().circle_filled(b_rect.center(), 15.0, Color32::from_rgb(224, 108, 117));
                                                    draw_lucide_icon(ui.painter(), b_rect.center(), lucide::USER, 15.0, Color32::WHITE);
                                                    ui.vertical(|ui| {
                                                        ui.set_max_width(util_label_w);
                                                        ui.label(RichText::new("Gợi ý nhắc tên").color(pal.text_primary).size(13.2).strong());
                                                        ui.label(RichText::new("Gợi ý thành viên khi gõ @").color(pal.text_secondary).size(11.8));
                                                    });
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        render_toggle_switch(ui, &mut self.settings.suggest_mentions, pal);
                                                    });
                                                });
                                                ui.add_space(10.0);
                                                ui.horizontal(|ui| {
                                                    let (b_rect, _) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::hover());
                                                    ui.painter().circle_filled(b_rect.center(), 15.0, Color32::from_rgb(82, 139, 255));
                                                    ui.painter().text(b_rect.center(), egui::Align2::CENTER_CENTER, "GIF", FontId::proportional(10.5), Color32::WHITE);
                                                    ui.vertical(|ui| {
                                                        ui.set_max_width(util_label_w);
                                                        ui.label(RichText::new("Tìm kiếm GIF").color(pal.text_primary).size(13.2).strong());
                                                        ui.label(RichText::new("Gợi ý và tìm kiếm ảnh động theo từ khóa").color(pal.text_secondary).size(11.8));
                                                    });
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        render_toggle_switch(ui, &mut self.settings.enable_gif_search, pal);
                                                    });
                                                });
                                                ui.add_space(10.0);
                                                ui.horizontal(|ui| {
                                                    let (b_rect, _) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::hover());
                                                    ui.painter().circle_filled(b_rect.center(), 15.0, Color32::from_rgb(152, 88, 178));
                                                    draw_lucide_icon(ui.painter(), b_rect.center(), lucide::SMILE, 15.5, Color32::WHITE);
                                                    ui.vertical(|ui| {
                                                        ui.set_max_width(util_label_w);
                                                        ui.label(RichText::new("Tìm sticker").color(pal.text_primary).size(13.2).strong());
                                                        ui.label(RichText::new("Gợi ý và tìm kiếm nhãn dán theo từ khóa").color(pal.text_secondary).size(11.8));
                                                    });
                                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                        render_toggle_switch(ui, &mut self.settings.enable_sticker_keyword_search, pal);
                                                    });
                                                });
                                            });
                                            ui.add_space(14.0);
                                            ui.label(RichText::new("Tự động trả lời & Tích hợp trợ lý AI").color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(6.0);
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.set_min_width(card_w);
                                                ui.set_max_width(card_w);
                                                let rules = crate::api_mcp::load_autoreply_rules();
                                                let active_cnt = rules.iter().filter(|r| r.enabled).count();
                                                ui.label(RichText::new(format!("Quy tắc trả lời tự động: {active_cnt}/{} đang hoạt động", rules.len())).color(pal.text_primary).size(12.6).strong());
                                                ui.add_space(4.0);
                                                ui.label(RichText::new("Hỗ trợ kết nối cổng API cục bộ và giao thức MCP để tích hợp với các trợ lý AI (Claude, Cursor…).").color(pal.text_secondary).size(11.8));
                                                ui.add_space(8.0);
                                                if settings_btn_secondary(ui, "Xuất file mẫu quy tắc trả lời (JSON)", pal).clicked() {
                                                    export_autoreply_tpl = true;
                                                }
                                            });
                                            ui.add_space(16.0);
                                            ui.label(RichText::new("Trợ lý AI (LLM)").color(pal.text_primary).size(13.5).strong());
                                            ui.add_space(6.0);
                                            settings_card_frame(pal).show(ui, |ui| {
                                                ui.set_min_width(card_w);
                                                ui.set_max_width(card_w);
                                                if let Some((mref, url)) = crate::llm::opencode_model_info() {
                                                    ui.label(RichText::new(format!("opencode đang dùng: {mref}")).color(pal.text_secondary).size(11.8));
                                                    ui.label(RichText::new(format!("Endpoint: {url}")).color(pal.text_secondary).size(11.8));
                                                    ui.add_space(6.0);
                                                    if settings_btn_secondary(ui, "Đồng bộ model từ opencode", pal).clicked() {
                                                        let (prov_model, base) = (mref.clone(), url.clone());
                                                        // model ref "provider/id" → giữ FULL id (kể cả có / lồng nhau).
                                                        let id = crate::llm::parse_opencode_model(&prov_model)
                                                            .map(|(_, m)| m)
                                                            .unwrap_or_default();
                                                        self.settings.llm_base_url = base;
                                                        if self.settings.llm_model.trim().is_empty() {
                                                            self.settings.llm_model = id;
                                                        }
                                                        self.settings.save();
                                                        self.show_toast("Đã đồng bộ endpoint từ opencode");
                                                    }
                                                    ui.add_space(8.0);
                                                }
                                                ui.label(RichText::new("Base URL (OpenAI-compatible)").color(pal.text_primary).size(12.2));
                                                ui.add_sized(
                                                    [card_w, 30.0],
                                                    egui::TextEdit::singleline(&mut self.settings.llm_base_url)
                                                        .vertical_align(Align::Center)
                                                        .hint_text("https://.../v1 — trống = theo opencode.json"),
                                                );
                                                ui.add_space(6.0);
                                                ui.label(RichText::new("API key").color(pal.text_primary).size(12.2));
                                                ui.add_sized(
                                                    [card_w, 30.0],
                                                    egui::TextEdit::singleline(&mut self.settings.llm_api_key)
                                                        .vertical_align(Align::Center)
                                                        .hint_text("sk-... (env CTDOZ_API_KEY ưu tiên hơn)")
                                                        .password(true),
                                                );
                                                ui.add_space(6.0);
                                                ui.label(RichText::new("Model").color(pal.text_primary).size(12.2));
                                                ui.add_sized(
                                                    [card_w, 30.0],
                                                    egui::TextEdit::singleline(&mut self.settings.llm_model)
                                                        .vertical_align(Align::Center)
                                                        .hint_text("agnes-2.0-flash — trống = theo opencode.json"),
                                                );
                                                ui.add_space(10.0);
                                                ui.horizontal(|ui| {
                                                    if settings_btn_primary(ui, "Lưu", pal).clicked() {
                                                        self.settings.save();
                                                        self.show_toast("Đã lưu cấu hình LLM");
                                                    }
                                                    if settings_btn_secondary(ui, "Kiểm tra kết nối", pal).clicked() {
                                                        let ep = crate::llm::UnifiedProvider::from_settings(
                                                            &self.settings.llm_base_url.clone(),
                                                            &self.settings.llm_api_key.clone(),
                                                            &self.settings.llm_model.clone(),
                                                        ).ep;
                                                        self.llm_test_result = Some(format!("{} · {}", ep.source, ep.model));
                                                        self.llm_test_pending = true;
                                                    }
                                                    if let Some(ref r) = self.llm_test_result {
                                                        ui.label(RichText::new(format!("→ {r}")).color(pal.text_secondary).size(11.8));
                                                    }
                                                });
                                                ui.add_space(4.0);
                                                ui.label(RichText::new("Env CTDOZ_BASE_URL / CTDOZ_API_KEY / CTDOZ_MODEL luôn thắng settings.").color(pal.text_muted).size(11.0));
                                            });
                                        }
                                        SettingsTab::Update => {
                                            let cur_ver = env!("CARGO_PKG_VERSION");
                                            let info_opt = self.update_info.clone();
                                            let has_update = info_opt
                                                .as_ref()
                                                .map(|u| u.has_update)
                                                .unwrap_or(false);
                                            let border_col = if has_update {
                                                pal.accent_online
                                            } else {
                                                pal.border
                                            };

                                            egui::Frame::none()
                                                .fill(pal.bg_elevated)
                                                .stroke(Stroke::new(1.0_f32, border_col))
                                                .rounding(Rounding::same(10.0))
                                                .inner_margin(Margin::symmetric(18.0, 16.0))
                                                .show(ui, |ui| {
                                                    let card_avail_w =
                                                        (inner_w - 36.0).max(280.0);
                                                    ui.set_min_width(card_avail_w);
                                                    ui.set_max_width(card_avail_w);

                                                    // 1) Header Row: App Icon + Title/Status + Action Button on the right
                                                    ui.horizontal(|ui| {
                                                        let (icon_r, _) = ui.allocate_exact_size(
                                                            Vec2::splat(44.0),
                                                            Sense::hover(),
                                                        );
                                                        if let Some(ref logo) =
                                                            self.app_logo_texture
                                                        {
                                                            ui.painter().image(
                                                                logo.id(),
                                                                icon_r,
                                                                Rect::from_min_max(
                                                                    Pos2::ZERO,
                                                                    Pos2::new(1.0, 1.0),
                                                                ),
                                                                Color32::WHITE,
                                                            );
                                                        } else {
                                                            ui.painter().rect_filled(
                                                                icon_r,
                                                                Rounding::same(11.0),
                                                                pal.soft_tint(pal.primary),
                                                            );
                                                            draw_lucide_icon(
                                                                ui.painter(),
                                                                icon_r.center(),
                                                                lucide::SPARKLES,
                                                                20.0,
                                                                pal.primary_hover,
                                                            );
                                                        }

                                                        ui.add_space(6.0);
                                                        ui.vertical(|ui| {
                                                            ui.horizontal(|ui| {
                                                                ui.label(
                                                                    RichText::new("ctdozlite")
                                                                        .size(15.0)
                                                                        .color(pal.text_primary)
                                                                        .strong(),
                                                                );
                                                                egui::Frame::none()
                                                                    .fill(pal.soft_tint(pal.primary))
                                                                    .stroke(Stroke::new(1.0_f32, pal.soft_stroke(pal.primary)))
                                                                    .rounding(Rounding::same(6.0))
                                                                    .inner_margin(
                                                                        Margin::symmetric(7.0, 2.0),
                                                                    )
                                                                    .show(ui, |ui| {
                                                                        ui.label(
                                                                            RichText::new(format!(
                                                                                "v{cur_ver}"
                                                                            ))
                                                                            .size(11.2)
                                                                            .color(
                                                                                pal.primary_hover,
                                                                            )
                                                                            .strong(),
                                                                        );
                                                                    });
                                                            });
                                                            ui.add_space(2.0);
                                                            let sub_txt = if self.update_checking {
                                                                "Đang kiểm tra bản cập nhật mới…"
                                                                    .to_string()
                                                            } else if let Some(ref info) = info_opt
                                                            {
                                                                if info.has_update {
                                                                    let mb = (info.asset_size
                                                                        as f64)
                                                                        / (1024.0 * 1024.0);
                                                                    if mb > 0.1 {
                                                                        format!(
                                                                            "Đã có bản cập nhật mới v{} ({mb:.1} MB)",
                                                                            info.latest_version
                                                                        )
                                                                    } else {
                                                                        format!(
                                                                            "Đã có bản cập nhật mới v{}",
                                                                            info.latest_version
                                                                        )
                                                                    }
                                                                } else {
                                                                    "Bạn đang sử dụng phiên bản mới nhất"
                                                                        .to_string()
                                                                }
                                                            } else {
                                                                "Tự động kiểm tra và nhận bản cập nhật mới"
                                                                    .to_string()
                                                            };
                                                            let sub_col = if has_update {
                                                                pal.accent_online
                                                            } else {
                                                                pal.text_secondary
                                                            };
                                                            ui.label(
                                                                RichText::new(sub_txt)
                                                                    .size(12.2)
                                                                    .color(sub_col),
                                                            );
                                                        });

                                                        ui.with_layout(
                                                            Layout::right_to_left(Align::Center),
                                                            |ui| {
                                                                if let Some(ref info) = info_opt {
                                                                    if info.has_update {
                                                                        if let (
                                                                            Some(dl_url),
                                                                            Some(asset_name),
                                                                        ) = (
                                                                            info.download_url
                                                                                .clone(),
                                                                            info.asset_name.clone(),
                                                                        ) {
                                                                            let upd_lbl = if self
                                                                                .update_downloading
                                                                            {
                                                                                "Đang cập nhật…"
                                                                                    .to_string()
                                                                            } else {
                                                                                format!(
                                                                                    "Cập nhật v{}",
                                                                                    info.latest_version
                                                                                )
                                                                            };
                                                                            let upd_btn =
                                                                                egui::Button::new(
                                                                                    RichText::new(
                                                                                        upd_lbl,
                                                                                    )
                                                                                    .size(12.5)
                                                                                    .color(
                                                                                        pal.primary_fg,
                                                                                    )
                                                                                    .strong(),
                                                                                )
                                                                                .fill(
                                                                                    pal.accent_online,
                                                                                )
                                                                                .stroke(Stroke::NONE)
                                                                                .rounding(
                                                                                    Rounding::same(
                                                                                        7.0,
                                                                                    ),
                                                                                )
                                                                                .min_size(
                                                                                    Vec2::new(
                                                                                        132.0, 30.0,
                                                                                    ),
                                                                                );
                                                                            if ui
                                                                                .add_enabled(
                                                                                    !self.update_downloading,
                                                                                    upd_btn,
                                                                                )
                                                                                .on_hover_cursor(
                                                                                    CursorIcon::PointingHand,
                                                                                )
                                                                                .clicked()
                                                                            {
                                                                                self.update_downloading =
                                                                                    true;
                                                                                self.update_progress =
                                                                                    Some((
                                                                                        0,
                                                                                        info.asset_size,
                                                                                    ));
                                                                                if let Some(tx) =
                                                                                    WORKER_TX.get()
                                                                                {
                                                                                    let _ = tx.send(
                                                                                        WorkerCmd::DownloadAndApplyUpdate {
                                                                                            download_url: dl_url,
                                                                                            asset_name,
                                                                                            target_version: info.latest_version.clone(),
                                                                                            expected_sha256: info.expected_sha256.clone(),
                                                                                        },
                                                                                    );
                                                                                }
                                                                            }
                                                                            return;
                                                                        }
                                                                    }
                                                                }

                                                                let chk_lbl = if self.update_checking
                                                                {
                                                                    "Đang kiểm tra…".to_string()
                                                                } else {
                                                                    format!(
                                                                        "{} Kiểm tra cập nhật",
                                                                        lucide::REFRESH
                                                                    )
                                                                };
                                                                let chk_btn = egui::Button::new(
                                                                    RichText::new(chk_lbl)
                                                                        .size(12.5)
                                                                        .color(pal.text_primary),
                                                                )
                                                                .fill(settings_btn_fill_secondary(pal))
                                                                .stroke(Stroke::new(
                                                                    1.0_f32, pal.border,
                                                                ))
                                                                .rounding(Rounding::same(7.0))
                                                                .min_size(Vec2::new(142.0, 30.0));
                                                                if ui
                                                                    .add_enabled(
                                                                        !self.update_checking
                                                                            && !self
                                                                                .update_downloading,
                                                                        chk_btn,
                                                                    )
                                                                    .on_hover_cursor(
                                                                        CursorIcon::PointingHand,
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    self.update_checking = true;
                                                                    self.update_status.clear();
                                                                    if let Some(tx) =
                                                                        WORKER_TX.get()
                                                                    {
                                                                        let _ = tx.send(
                                                                            WorkerCmd::CheckForUpdates {
                                                                                silent: false,
                                                                            },
                                                                        );
                                                                    }
                                                                }
                                                            },
                                                        );
                                                    });

                                                    if self.update_downloading {
                                                        ui.add_space(12.0);
                                                        let (dl_bytes, tot_bytes) =
                                                            self.update_progress.unwrap_or((0, 0));
                                                        let frac = if tot_bytes > 0 {
                                                            (dl_bytes as f32 / tot_bytes as f32)
                                                                .clamp(0.0, 1.0)
                                                        } else {
                                                            0.35
                                                        };
                                                        let dl_mb =
                                                            dl_bytes as f64 / (1024.0 * 1024.0);
                                                        let tot_mb =
                                                            tot_bytes as f64 / (1024.0 * 1024.0);
                                                        let p_txt = if tot_bytes > 0 {
                                                            format!(
                                                                "Đang tải gói cập nhật: {dl_mb:.1} / {tot_mb:.1} MB ({:.0}%)",
                                                                frac * 100.0
                                                            )
                                                        } else {
                                                            format!(
                                                                "Đang tải gói cập nhật: {dl_mb:.1} MB…"
                                                            )
                                                        };
                                                        ui.add(
                                                            egui::ProgressBar::new(frac)
                                                                .text(p_txt)
                                                                .animate(true),
                                                        );
                                                        ui.add_space(4.0);
                                                        ui.label(
                                                            RichText::new(
                                                                "Ứng dụng sẽ tự động cập nhật và khởi động lại sau khi tải xong.",
                                                            )
                                                            .size(11.2)
                                                            .color(pal.text_muted),
                                                        );
                                                    } else if self
                                                        .update_status
                                                        .starts_with("Lỗi")
                                                        || self.update_status.starts_with("⚠️")
                                                    {
                                                        ui.add_space(10.0);
                                                        ui.label(
                                                            RichText::new(&self.update_status)
                                                                .size(12.0)
                                                                .color(pal.danger),
                                                        );
                                                    }

                                                    // 3) Concise Changelog Summary (bullet items only, no images/tables)
                                                    if let Some(ref info) = info_opt {
                                                        let bullets = extract_concise_changelog(
                                                            &info.release_notes,
                                                        );
                                                        if !bullets.is_empty() {
                                                            ui.add_space(12.0);
                                                            egui::Frame::none()
                                                                .fill(pal.bg_input)
                                                                .stroke(Stroke::new(
                                                                    1.0_f32, pal.border,
                                                                ))
                                                                .rounding(Rounding::same(8.0))
                                                                .inner_margin(Margin::symmetric(
                                                                    14.0, 10.0,
                                                                ))
                                                                .show(ui, |ui| {
                                                                    ui.set_min_width(
                                                                        card_avail_w - 28.0,
                                                                    );
                                                                    ui.set_max_width(
                                                                        card_avail_w - 28.0,
                                                                    );
                                                                    let hdr = format!(
                                                                        "Thông tin bản cập nhật v{}:",
                                                                        info.latest_version
                                                                    );
                                                                    ui.label(
                                                                        RichText::new(hdr)
                                                                            .size(12.2)
                                                                            .color(pal.text_primary)
                                                                            .strong(),
                                                                    );
                                                                    ui.add_space(4.0);
                                                                    for b in bullets.iter().take(16)
                                                                    {
                                                                        if let Some(e) = render_markdown_bullet_line(
                                                                            ui,
                                                                            b,
                                                                            11.8,
                                                                            pal.primary_hover,
                                                                            pal.text_secondary,
                                                                            pal,
                                                                        ) {
                                                                            self.show_toast(format!("Lỗi: {e}"));
                                                                        }
                                                                        ui.add_space(3.0);
                                                                    }
                                                                });
                                                        }

                                                        ui.add_space(10.0);
                                                        ui.horizontal(|ui| {
                                                            if !info.published_at.is_empty() {
                                                                ui.label(
                                                                    RichText::new(format!(
                                                                        "Phát hành: {}",
                                                                        info.published_at
                                                                    ))
                                                                    .size(11.2)
                                                                    .color(pal.text_muted),
                                                                );
                                                            }
                                                            ui.with_layout(
                                                                Layout::right_to_left(
                                                                    Align::Center,
                                                                ),
                                                                |ui| {
                                                                    let link_resp = ui.add(
                                                                        egui::Label::new(
                                                                            RichText::new(format!(
                                                                                "Chi tiết bản phát hành {}",
                                                                                lucide::EXTERNAL_LINK
                                                                            ))
                                                                            .size(11.5)
                                                                            .color(
                                                                                pal.primary_hover,
                                                                            ),
                                                                        )
                                                                        .sense(Sense::click()),
                                                                    );
                                                                    if link_resp
                                                                        .on_hover_cursor(
                                                                            CursorIcon::PointingHand,
                                                                        )
                                                                        .clicked()
                                                                    {
                                                                        if let Err(e) = open_external_url(&info.html_url) {
                                                                            self.show_toast(format!("Lỗi: {e}"));
                                                                        }
                                                                    }
                                                                },
                                                            );
                                                        });
                                                    }
                                                });
                                        }
                                            }
                                        });
                                    });
                            });
                        });
                });
            });

        if do_logout {
            // Issue #130: Ask for confirmation before logging out.
            self.settings_modal_open = false;
            self.logout_confirm_open = true;
        }
        if lock_now_requested
            && self.app_lock_config.enabled
            && (self.is_logged_in || crate::account_manager::has_any_saved_credentials())
        {
            self.settings_modal_open = false;
            self.lock_now(ctx);
        }
        if let Some(target) = switch_to_uin {
            self.settings_modal_open = false;
            // Lưu note pending của acc A vào đúng DB A trước khi worker snapshot/switch.
            self.flush_group_note_pending();
            if let Some(tx) = WORKER_TX.get() {
                let _ = tx.send(WorkerCmd::SwitchAccount { target_uin: target });
            }
        }
        if add_new_account {
            self.settings_modal_open = false;
            self.begin_add_account();
        }
        if theme_switched {
            self.theme_dirty = true;
            self.settings.save();
            self.show_toast(if self.dark_mode {
                "Đã chuyển sang giao diện Tối"
            } else {
                "Đã chuyển sang giao diện Sáng"
            });
        }
        if trigger_sync {
            let threads: Vec<(String, String, bool)> = self
                .threads
                .iter()
                .filter(|t| t.is_group || t.name.contains("Cloud của tôi"))
                .map(|t| (t.id.clone(), t.name.clone(), t.is_group))
                .collect();
            let n = threads.len();
            if let Some(tx) = WORKER_TX.get() {
                let _ = tx.send(WorkerCmd::SyncHistory { threads });
            }
            self.show_toast(format!("Bắt đầu đồng bộ lịch sử {n} hội thoại nhóm/Cloud…"));
        }
        if trigger_phone_sync {
            self.phone_sync_progress = 0.05;
            self.phone_sync_status = "📲 Đang gửi yêu cầu đồng bộ tin nhắn tới điện thoại…".into();
            let threads = self.threads.clone();
            if let Some(tx) = WORKER_TX.get() {
                let _ = tx.send(WorkerCmd::SyncPhoneMessages {
                    threads,
                    send_phone_prompt: true,
                });
            }
            self.show_toast("📲 Đang yêu cầu đồng bộ tin nhắn từ điện thoại…");
            ctx.request_repaint();
        }
        if apply_proxy_now {
            let proxy_url = self.settings.proxy_url.trim().to_string();
            if let Some(tx) = WORKER_TX.get() {
                let _ = tx.send(WorkerCmd::SetProxy { proxy_url });
            }
        }
        if clear_proxy_now {
            self.settings.proxy_url.clear();
            self.settings.save();
            if let Some(tx) = WORKER_TX.get() {
                let _ = tx.send(WorkerCmd::SetProxy {
                    proxy_url: String::new(),
                });
            }
        }
        if spawn_multi_zalo {
            let profile = self.settings.multi_profile_name.trim().to_string();
            if profile.is_empty() {
                self.show_toast("⚠️ Vui lòng nhập tên Profile (ví dụ: acc2)");
            } else if let Ok(exe) = std::env::current_exe() {
                let mut cmd = std::process::Command::new(exe);
                cmd.arg("--gui").arg("--profile").arg(&profile);
                if !self.settings.proxy_url.trim().is_empty() {
                    cmd.arg("--proxy").arg(self.settings.proxy_url.trim());
                }
                match cmd.spawn() {
                    Ok(_) => {
                        self.settings.save();
                        self.show_toast(format!("🚀 Đã mở cửa sổ Zalo mới (Profile: {profile})"));
                    }
                    Err(e) => {
                        self.show_toast(format!("⚠️ Không mở được cửa sổ mới: {e}"));
                    }
                }
            }
        }
        if pick_dl_dir {
            match pick_native_folder_dialog_result("Chọn thư mục lưu file tải về") {
                FolderPick::Picked(dir_path) => {
                    self.settings.download_dir = dir_path.display().to_string();
                    self.settings.save();
                    self.show_toast(format!(
                        "Đã đổi thư mục lưu file: {}",
                        self.settings.download_dir
                    ));
                }
                FolderPick::LaunchFailed(e) => self.show_toast(format!("⚠️ {e}")),
                FolderPick::Cancelled => {}
            }
        }
        if open_dl_dir {
            let p = std::path::PathBuf::from(&self.settings.download_dir);
            crate::storage_manager::open_in_file_manager(&p);
        }
        if pick_storage_root {
            match pick_native_folder_dialog_result("Chọn vị trí lưu trữ dữ liệu Zalo (Media & Bộ nhớ đệm)") {
                FolderPick::Picked(dir_path) => {
                    match crate::storage_manager::relocate_storage_root(&dir_path) {
                        Ok(()) => {
                            self.settings.storage_root = dir_path.display().to_string();
                            self.settings.save();
                            crate::storage_manager::trigger_scan();
                            self.show_toast(format!(
                                "✅ Đã chuyển vị trí lưu trữ sang: {}",
                                dir_path.display()
                            ));
                        }
                        Err(e) => self.show_toast(format!("⚠️ {e}")),
                    }
                }
                FolderPick::LaunchFailed(e) => self.show_toast(format!("⚠️ {e}")),
                FolderPick::Cancelled => {}
            }
        }
        if clear_cache_now {
            let freed = crate::storage_manager::clear_all_caches();
            crate::storage_manager::trigger_scan();
            self.show_toast(format!(
                "🗑 Đã dọn bộ nhớ đệm (giải phóng {})",
                crate::storage_manager::format_bytes(freed)
            ));
        }
        if let Some(dir) = open_storage_dir {
            crate::storage_manager::open_in_file_manager(&dir);
        }

        if pick_migrate_file {
            if let Some(src_path) = super::attachments::pick_single_file() {
                let db_path = crate::store::db_path_for_account(&self.user_uin);
                match crate::store::import_history_from_path(&src_path, &db_path) {
                    Ok(summary) => {
                        let t_cnt = summary.threads_imported;
                        let m_cnt = summary.messages_imported;
                        crate::store::load_history_into_threads(
                            &db_path,
                            &mut self.threads,
                            crate::store::MessageStore::PRELOAD_MSGS,
                        );
                        self.persist_threads_async();
                        self.show_toast(format!(
                            "✅ Đã nhập {m_cnt} tin nhắn từ {t_cnt} hội thoại vào {db_path}"
                        ));
                    }
                    Err(e) => {
                        self.show_toast(format!("⚠️ Lỗi nhập lịch sử: {e}"));
                    }
                }
            }
        }

        if pick_migrate_dir {
            match pick_native_folder_dialog_result("Chọn thư mục dữ liệu Zalo để nhập") {
                FolderPick::Picked(src_dir) => {
                    let db_path = crate::store::db_path_for_account(&self.user_uin);
                    match crate::store::import_history_from_path(&src_dir, &db_path) {
                        Ok(summary) => {
                            let t_cnt = summary.threads_imported;
                            let m_cnt = summary.messages_imported;
                            crate::store::load_history_into_threads(
                                &db_path,
                                &mut self.threads,
                                crate::store::MessageStore::PRELOAD_MSGS,
                            );
                            self.persist_threads_async();
                            self.show_toast(format!(
                                "✅ Đã nhập {m_cnt} tin nhắn từ {t_cnt} hội thoại vào {db_path}"
                            ));
                        }
                        Err(e) => {
                            self.show_toast(format!("⚠️ Lỗi nhập lịch sử: {e}"));
                        }
                    }
                }
                FolderPick::LaunchFailed(e) => self.show_toast(format!("⚠️ {e}")),
                FolderPick::Cancelled => {}
            }
        }
        if export_theme_tpl {
            match ThemePalette::export_template("theme.json") {
                Ok(_) => self.show_toast("Đã xuất mẫu theme.json tại thư mục ứng dụng"),
                Err(e) => self.show_toast(format!("Lỗi xuất theme.json: {e}")),
            }
        }
        if reload_theme_json {
            self.theme_dirty = true;
            self.show_toast("Đã áp dụng lại bảng màu từ theme.json");
        }
        if export_sticker_tpl {
            match export_custom_stickers_template("custom_stickers.json") {
                Ok(_) => self.show_toast("Đã xuất mẫu custom_stickers.json tại thư mục ứng dụng"),
                Err(e) => self.show_toast(format!("Lỗi xuất custom_stickers.json: {e}")),
            }
        }
        if reload_sticker_json {
            let n = self.reload_custom_sticker_packs();
            self.show_toast(format!(
                "Đã nạp {n} bộ Sticker Pack tùy chỉnh từ custom_stickers.json"
            ));
        }
        if export_autoreply_tpl {
            let mut rules = crate::api_mcp::load_autoreply_rules();
            if rules.is_empty() {
                rules.push(crate::api_mcp::AutoReplyRule {
                    id: "default_busy".into(),
                    keyword: "/busy".into(),
                    match_mode: "contains".into(),
                    reply_text: "Hiện mình đang bận, mình sẽ phản hồi sớm nhé!".into(),
                    enabled: false,
                    scope: "direct".into(),
                });
            }
            let _ = crate::api_mcp::save_autoreply_rules(&rules);
            self.show_toast("Đã lưu cấu hình mẫu autoreply_rules.json");
        }

        if !open {
            self.settings_modal_open = false;
            self.settings.save();
        }
        if !self.settings_modal_open || self.settings_tab != SettingsTab::Privacy {
            self.app_lock_ui.reset_settings_drafts();
        }
    }

    pub(super) fn render_hidden_pin_modal(&mut self, ctx: &egui::Context, pal: &ThemePalette) {
        let Some(mut st) = self.hidden_pin_modal.take() else {
            return;
        };
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            return;
        }

        let mut close = false;
        let screen = ctx.screen_rect();
        egui::Area::new(Id::new("hidden_pin_modal_scrim"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter().rect_filled(
                    rect,
                    Rounding::ZERO,
                    Color32::from_black_alpha(if pal.is_dark { 170 } else { 110 }),
                );
                if resp.clicked() {
                    close = true;
                }
            });

        let sanitize_pin4 = |buf: &mut String| {
            buf.retain(|c| c.is_ascii_digit());
            if buf.len() > 4 {
                buf.truncate(4);
            }
        };

        let title = match &st.action {
            HiddenPinAction::Setup => "Thiết lập mã PIN ẩn trò chuyện",
            HiddenPinAction::Change => "Đổi mã PIN ẩn trò chuyện",
            HiddenPinAction::Disable => "Tắt mã PIN ẩn trò chuyện",
            HiddenPinAction::ResetAll => "Quên mã PIN ẩn trò chuyện?",
            HiddenPinAction::UnlockThread { .. } => "Mở khoá cuộc trò chuyện ẩn",
            HiddenPinAction::UnhideThread { .. } => "Bỏ ẩn cuộc trò chuyện",
        };

        let mw = (screen.width() - 32.0).clamp(260.0, 360.0);
        egui::Window::new("hidden_pin_modal_win")
            .id(Id::new("hidden_pin_modal_win"))
            .order(egui::Order::Foreground)
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size(Vec2::new(mw, 0.0))
            .frame(
                egui::Frame::none()
                    .fill(pal.bg_elevated)
                    .stroke(Stroke::new(1.2_f32, pal.border))
                    .rounding(Rounding::same(12.0))
                    .inner_margin(Margin::same(18.0)),
            )
            .show(ctx, |ui| {
                let iw = (mw - 36.0).max(200.0);
                ui.set_min_width(iw);
                ui.set_max_width(iw);

                ui.horizontal(|ui| {
                    ui.label(RichText::new(title).size(15.0).color(pal.text_primary).strong());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (cr, c_resp) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::click());
                        if c_resp.hovered() {
                            ui.painter().rect_filled(cr, Rounding::same(6.0), pal.bg_hover);
                        }
                        draw_lucide_icon(ui.painter(), cr.center(), lucide::X, 14.0, pal.text_secondary);
                        if c_resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                            close = true;
                        }
                    });
                });
                ui.add_space(6.0);

                let subtitle = match &st.action {
                    HiddenPinAction::Setup => {
                        "Nhập mã PIN gồm 4 chữ số để khoá riêng các cuộc trò chuyện đã ẩn."
                    }
                    HiddenPinAction::Change => {
                        "Xác nhận mã PIN hiện tại rồi nhập mã PIN 4 chữ số mới."
                    }
                    HiddenPinAction::Disable => {
                        "Nhập mã PIN hiện tại để tắt bảo vệ mã PIN cho các cuộc trò chuyện ẩn."
                    }
                    HiddenPinAction::ResetAll => {
                        "Thao tác này sẽ xoá mã PIN hiện tại và bỏ ẩn toàn bộ các cuộc trò chuyện đang ẩn trên thiết bị. Lịch sử tin nhắn vẫn được giữ nguyên."
                    }
                    HiddenPinAction::UnlockThread { .. } => {
                        "Nhập mã PIN 4 số để xem nội dung cuộc trò chuyện này."
                    }
                    HiddenPinAction::UnhideThread { .. } => {
                        "Nhập mã PIN 4 số để xác nhận bỏ ẩn cuộc trò chuyện này."
                    }
                };
                ui.label(RichText::new(subtitle).size(12.2).color(pal.text_secondary));
                ui.add_space(10.0);

                let mut enter_pressed = false;
                let need_current = matches!(
                    st.action,
                    HiddenPinAction::Change
                        | HiddenPinAction::Disable
                        | HiddenPinAction::UnlockThread { .. }
                        | HiddenPinAction::UnhideThread { .. }
                );
                let need_new = matches!(st.action, HiddenPinAction::Setup | HiddenPinAction::Change);

                if need_current {
                    let cur_lbl = match st.action {
                        HiddenPinAction::UnlockThread { .. } | HiddenPinAction::UnhideThread { .. } => {
                            "Mã PIN (4 chữ số)"
                        }
                        _ => "Mã PIN hiện tại",
                    };
                    ui.label(RichText::new(cur_lbl).size(12.0).color(pal.text_primary));
                    let resp = ui.add_sized(
                        [iw, 30.0],
                        egui::TextEdit::singleline(&mut st.current_pin)
                            .password(true)
                            .vertical_align(Align::Center)
                            .hint_text("••••"),
                    );
                    if st.focus_pending {
                        resp.request_focus();
                        st.focus_pending = false;
                    }
                    if resp.changed() {
                        sanitize_pin4(&mut st.current_pin);
                        st.error = None;
                    }
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        enter_pressed = true;
                    }
                    ui.add_space(8.0);
                }

                if need_new {
                    ui.label(RichText::new("Mã PIN mới (4 chữ số)").size(12.0).color(pal.text_primary));
                    let resp_new = ui.add_sized(
                        [iw, 30.0],
                        egui::TextEdit::singleline(&mut st.new_pin)
                            .password(true)
                            .vertical_align(Align::Center)
                            .hint_text("••••"),
                    );
                    if st.focus_pending {
                        resp_new.request_focus();
                        st.focus_pending = false;
                    }
                    if resp_new.changed() {
                        sanitize_pin4(&mut st.new_pin);
                        st.error = None;
                    }
                    ui.add_space(8.0);

                    ui.label(RichText::new("Xác nhận mã PIN").size(12.0).color(pal.text_primary));
                    let resp_cfm = ui.add_sized(
                        [iw, 30.0],
                        egui::TextEdit::singleline(&mut st.confirm_pin)
                            .password(true)
                            .vertical_align(Align::Center)
                            .hint_text("••••"),
                    );
                    if resp_cfm.changed() {
                        sanitize_pin4(&mut st.confirm_pin);
                        st.error = None;
                    }
                    if resp_cfm.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        enter_pressed = true;
                    }
                    ui.add_space(8.0);
                }

                if let Some(ref err) = st.error {
                    ui.label(RichText::new(err).size(12.0).color(pal.danger_text));
                    ui.add_space(6.0);
                }

                let mut submit = enter_pressed;
                ui.horizontal(|ui| {
                    let confirm_btn = match st.action {
                        HiddenPinAction::Setup => settings_btn_primary(ui, "Lưu mã PIN", pal),
                        HiddenPinAction::Change => settings_btn_primary(ui, "Đổi mã PIN", pal),
                        HiddenPinAction::Disable => settings_btn_danger(ui, "Tắt mã PIN", pal),
                        HiddenPinAction::ResetAll => {
                            settings_btn_danger(ui, "Xoá PIN & bỏ ẩn tất cả", pal)
                        }
                        HiddenPinAction::UnlockThread { .. } => settings_btn_primary(ui, "Mở khoá", pal),
                        HiddenPinAction::UnhideThread { .. } => settings_btn_primary(ui, "Bỏ ẩn", pal),
                    };
                    if confirm_btn.clicked() {
                        submit = true;
                    }
                    if settings_btn_secondary(ui, "Huỷ", pal).clicked() {
                        close = true;
                    }
                    if matches!(
                        st.action,
                        HiddenPinAction::UnlockThread { .. } | HiddenPinAction::UnhideThread { .. }
                    ) {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add(
                                    egui::Label::new(
                                        RichText::new("Quên mã PIN?").size(11.8).color(pal.link_text),
                                    )
                                    .sense(Sense::click()),
                                )
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .clicked()
                            {
                                st.action = HiddenPinAction::ResetAll;
                                st.current_pin.clear();
                                st.error = None;
                            }
                        });
                    }
                });

                if submit && !close {
                    match st.action.clone() {
                        HiddenPinAction::Setup => {
                            if let Err(msg) = crate::app_lock::validate_passcode(
                                crate::app_lock::PasscodeMode::Pin4,
                                &st.new_pin,
                            ) {
                                st.error = Some(msg.to_string());
                            } else if st.new_pin != st.confirm_pin {
                                st.error = Some("Mã PIN xác nhận không khớp".to_string());
                            } else {
                                match crate::app_lock::create_hidden_pin_digest(&st.new_pin) {
                                    Ok((salt, hash)) => {
                                        self.settings.hidden_chat_pin_enabled = true;
                                        self.settings.hidden_chat_pin_salt = salt;
                                        self.settings.hidden_chat_pin_hash = hash;
                                        self.unlocked_hidden_threads.clear();
                                        self.hidden_pin_search_cache = (String::new(), false);
                                        self.thread_list_cache = None;
                                        self.settings.save();
                                        self.show_toast("🔒 Đã bật mã PIN bảo vệ cuộc trò chuyện ẩn");
                                        close = true;
                                    }
                                    Err(e) => st.error = Some(e.to_string()),
                                }
                            }
                        }
                        HiddenPinAction::Change => {
                            if !crate::app_lock::verify_hidden_pin_digest(
                                &st.current_pin,
                                &self.settings.hidden_chat_pin_salt,
                                &self.settings.hidden_chat_pin_hash,
                            ) {
                                st.error = Some("Mã PIN hiện tại không đúng".to_string());
                            } else if let Err(msg) = crate::app_lock::validate_passcode(
                                crate::app_lock::PasscodeMode::Pin4,
                                &st.new_pin,
                            ) {
                                st.error = Some(msg.to_string());
                            } else if st.new_pin != st.confirm_pin {
                                st.error = Some("Mã PIN mới xác nhận không khớp".to_string());
                            } else {
                                match crate::app_lock::create_hidden_pin_digest(&st.new_pin) {
                                    Ok((salt, hash)) => {
                                        self.settings.hidden_chat_pin_enabled = true;
                                        self.settings.hidden_chat_pin_salt = salt;
                                        self.settings.hidden_chat_pin_hash = hash;
                                        self.unlocked_hidden_threads.clear();
                                        self.hidden_pin_search_cache = (String::new(), false);
                                        self.thread_list_cache = None;
                                        self.settings.save();
                                        self.show_toast("✅ Đã đổi mã PIN ẩn trò chuyện");
                                        close = true;
                                    }
                                    Err(e) => st.error = Some(e.to_string()),
                                }
                            }
                        }
                        HiddenPinAction::Disable => {
                            if !crate::app_lock::verify_hidden_pin_digest(
                                &st.current_pin,
                                &self.settings.hidden_chat_pin_salt,
                                &self.settings.hidden_chat_pin_hash,
                            ) {
                                st.error = Some("Mã PIN hiện tại không đúng".to_string());
                            } else {
                                self.settings.hidden_chat_pin_enabled = false;
                                self.settings.hidden_chat_pin_salt.clear();
                                self.settings.hidden_chat_pin_hash.clear();
                                self.unlocked_hidden_threads.clear();
                                self.hidden_pin_search_cache = (String::new(), false);
                                self.thread_list_cache = None;
                                self.settings.save();
                                self.show_toast("Đã tắt mã PIN bảo vệ trò chuyện ẩn");
                                close = true;
                            }
                        }
                        HiddenPinAction::ResetAll => {
                            let hidden_ids: Vec<(String, bool)> = self
                                .threads
                                .iter()
                                .filter(|t| self.is_thread_hidden(&t.id, t.presentation.hidden))
                                .map(|t| (t.id.clone(), t.is_group))
                                .collect();
                            self.settings.hidden_chat_pin_enabled = false;
                            self.settings.hidden_chat_pin_salt.clear();
                            self.settings.hidden_chat_pin_hash.clear();
                            self.settings.hidden_threads.clear();
                            self.unlocked_hidden_threads.clear();
                            self.hidden_pin_search_cache = (String::new(), false);
                            for t in &mut self.threads {
                                t.presentation.hidden = false;
                            }
                            self.thread_list_cache = None;
                            self.settings.save();
                            self.persist_threads_async();
                            if let Some(tx) = WORKER_TX.get() {
                                for (tid, is_group) in hidden_ids {
                                    let _ = tx.send(WorkerCmd::HideThread {
                                        thread_id: tid,
                                        is_group,
                                        hide: false,
                                    });
                                }
                            }
                            self.show_toast("Đã xoá mã PIN và bỏ ẩn tất cả cuộc trò chuyện");
                            close = true;
                        }
                        HiddenPinAction::UnlockThread {
                            idx,
                            thread_id,
                            is_group,
                        } => {
                            if !crate::app_lock::verify_hidden_pin_digest(
                                &st.current_pin,
                                &self.settings.hidden_chat_pin_salt,
                                &self.settings.hidden_chat_pin_hash,
                            ) {
                                st.error = Some("Mã PIN không đúng".to_string());
                            } else {
                                self.unlocked_hidden_threads.insert(thread_id.clone());
                                let resolved_idx = self
                                    .threads
                                    .iter()
                                    .position(|t| t.id == thread_id)
                                    .unwrap_or(idx);
                                if self.selected_thread_index != resolved_idx {
                                    self.switch_thread_with_draft(resolved_idx);
                                }
                                self.unread_counts.remove(&thread_id);
                                self.reaction_unread_counts.remove(&thread_id);
                                if let Some(t) = self.threads.get_mut(resolved_idx) {
                                    if (is_group || t.name.contains("Cloud của tôi"))
                                        && t.messages.is_empty()
                                    {
                                        if let Some(tx) = WORKER_TX.get() {
                                            let _ = tx.send(WorkerCmd::LoadGroupHistory {
                                                group_id: thread_id,
                                                is_group,
                                                have: 0,
                                                user_initiated: false,
                                            });
                                        }
                                    }
                                }
                                self.thread_list_cache = None;
                                close = true;
                            }
                        }
                        HiddenPinAction::UnhideThread {
                            thread_id,
                            is_group,
                        } => {
                            if !crate::app_lock::verify_hidden_pin_digest(
                                &st.current_pin,
                                &self.settings.hidden_chat_pin_salt,
                                &self.settings.hidden_chat_pin_hash,
                            ) {
                                st.error = Some("Mã PIN không đúng".to_string());
                            } else {
                                self.apply_hide_thread(thread_id, is_group, false);
                                close = true;
                            }
                        }
                    }
                }
            });

        if !close {
            self.hidden_pin_modal = Some(st);
        }
    }

    pub(super) fn render_update_notification_modal(
        &mut self,
        ctx: &egui::Context,
        pal: &ThemePalette,
    ) {
        if !self.update_modal_open {
            return;
        }
        let Some(info) = self.update_info.clone().filter(|u| u.has_update) else {
            self.update_modal_open = false;
            return;
        };
        if ctx.input(|i| i.key_pressed(Key::Escape)) && !self.update_downloading {
            self.update_modal_open = false;
            return;
        }

        let mut open = true;
        let mut trigger_download = false;
        let mut skip_this_version = false;
        let mut remind_later = false;

        let screen = ctx.screen_rect();
        egui::Area::new(Id::new("update_modal_backdrop"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (r, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter().rect_filled(
                    r,
                    Rounding::ZERO,
                    Color32::from_rgba_unmultiplied(0, 0, 0, if pal.is_dark { 155 } else { 95 }),
                );
                if resp.clicked() && !self.update_downloading {
                    open = false;
                }
            });

        let card_w = (screen.width() - 48.0).clamp(420.0, 560.0);
        egui::Area::new(Id::new("update_modal_card"))
            .order(egui::Order::Tooltip)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(pal.bg_elevated)
                    .rounding(Rounding::same(14.0))
                    .stroke(Stroke::new(1.2_f32, pal.border))
                    .shadow(egui::epaint::Shadow {
                        offset: Vec2::new(0.0, 12.0),
                        blur: 32.0,
                        spread: 0.0,
                        color: Color32::from_rgba_unmultiplied(0, 0, 0, 130),
                    })
                    .inner_margin(Margin::symmetric(22.0, 18.0))
                    .show(ui, |ui| {
                        let inner_w = card_w - 44.0;
                        ui.set_width(inner_w);

                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "{}  Có bản cập nhật mới từ GitHub Releases",
                                    lucide::SPARKLES
                                ))
                                .size(15.5)
                                .color(pal.text_primary)
                                .strong(),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let (x_r, x_resp) =
                                    ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
                                if x_resp.hovered() {
                                    ui.painter().rect_filled(
                                        x_r,
                                        Rounding::same(6.0),
                                        pal.bg_hover,
                                    );
                                }
                                draw_lucide_icon(
                                    ui.painter(),
                                    x_r.center(),
                                    lucide::X,
                                    15.0,
                                    if x_resp.hovered() {
                                        pal.text_primary
                                    } else {
                                        pal.text_secondary
                                    },
                                );
                                if x_resp
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text("Đóng (Esc)")
                                    .clicked()
                                    && !self.update_downloading
                                {
                                    open = false;
                                }
                            });
                        });

                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(10.0);

                        // 2. App Logo + Release Title + Version Transition Pill + Metadata
                        ui.horizontal(|ui| {
                            let (icon_r, _) =
                                ui.allocate_exact_size(Vec2::splat(46.0), Sense::hover());
                            if let Some(ref logo) = self.app_logo_texture {
                                ui.painter().image(
                                    logo.id(),
                                    icon_r,
                                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                    Color32::WHITE,
                                );
                            } else {
                                ui.painter().rect_filled(
                                    icon_r,
                                    Rounding::same(11.0),
                                    pal.primary.linear_multiply(0.20),
                                );
                            }
                            ui.add_space(8.0);
                            ui.vertical(|ui| {
                                ui.set_max_width((inner_w - 62.0).max(200.0));
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&info.release_title)
                                            .size(14.2)
                                            .color(pal.text_primary)
                                            .strong(),
                                    )
                                    .wrap(),
                                );
                                ui.add_space(5.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    egui::Frame::none()
                                        .fill(pal.primary.linear_multiply(0.18))
                                        .stroke(Stroke::new(
                                            1.0_f32,
                                            pal.primary.linear_multiply(0.45),
                                        ))
                                        .rounding(Rounding::same(6.0))
                                        .inner_margin(Margin::symmetric(8.0, 2.0))
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new(format!(
                                                    "v{}  ->  v{}",
                                                    info.current_version, info.latest_version
                                                ))
                                                .size(11.5)
                                                .color(pal.primary_hover)
                                                .strong(),
                                            );
                                        });

                                    let mut meta_parts = Vec::new();
                                    if !info.published_at.is_empty() {
                                        meta_parts.push(format!("Phát hành: {}", info.published_at));
                                    }
                                    if info.asset_size > 0 {
                                        let mb = (info.asset_size as f64) / (1024.0 * 1024.0);
                                        meta_parts.push(format!("Dung lượng: {mb:.1} MB"));
                                    }
                                    if info.expected_sha256.is_some() {
                                        meta_parts.push(format!(
                                            "{} Đã xác thực SHA-256",
                                            lucide::SHIELD_CHECK
                                        ));
                                    } else {
                                        meta_parts.push(
                                            "⚠️ Thiếu mã SHA-256 (không thể tự cập nhật)".to_string(),
                                        );
                                    }
                                    if !meta_parts.is_empty() {
                                        ui.label(
                                            RichText::new(meta_parts.join("  ·  "))
                                                .size(11.5)
                                                .color(pal.text_secondary),
                                        );
                                    }
                                });
                            });
                        });

                        // 3. Scrollable Release Notes Box (padded top & bottom so text is never clipped)
                        let bullets = extract_concise_changelog(&info.release_notes);
                        if !bullets.is_empty() {
                            ui.add_space(12.0);
                            egui::Frame::none()
                                .fill(pal.bg_input)
                                .stroke(Stroke::new(1.0_f32, pal.border))
                                .rounding(Rounding::same(10.0))
                                .inner_margin(Margin::symmetric(14.0, 12.0))
                                .show(ui, |ui| {
                                    ui.set_width(inner_w - 28.0);
                                    ui.label(
                                        RichText::new(format!(
                                            "Chi tiết cập nhật & sửa lỗi trong v{} (từ GitHub Releases API):",
                                            info.latest_version
                                        ))
                                        .size(12.2)
                                        .color(pal.text_primary)
                                        .strong(),
                                    );
                                    ui.add_space(8.0);
                                    egui::ScrollArea::vertical()
                                        .id_salt("update_modal_notes_scroll")
                                        .max_height(215.0)
                                        .auto_shrink([false, false])
                                        .show(ui, |ui| {
                                            ui.add_space(2.0);
                                            for b in bullets.iter().take(20) {
                                                if let Some(e) = render_markdown_bullet_line(
                                                    ui,
                                                    b,
                                                    12.2,
                                                    pal.accent_online,
                                                    pal.text_secondary,
                                                    pal,
                                                ) {
                                                    self.show_toast(format!("⚠️ {e}"));
                                                }
                                                ui.add_space(6.0);
                                            }
                                            ui.add_space(2.0);
                                        });
                                });
                        }

                        if self.update_downloading {
                            ui.add_space(12.0);
                            let (dl_bytes, tot_bytes) = self.update_progress.unwrap_or((0, 0));
                            let frac = if tot_bytes > 0 {
                                (dl_bytes as f32 / tot_bytes as f32).clamp(0.0, 1.0)
                            } else {
                                0.35
                            };
                            let dl_mb = dl_bytes as f64 / (1024.0 * 1024.0);
                            let tot_mb = tot_bytes as f64 / (1024.0 * 1024.0);
                            let p_txt = if tot_bytes > 0 {
                                format!(
                                    "Đang tải bản cập nhật: {dl_mb:.1} / {tot_mb:.1} MB ({:.0}%)",
                                    frac * 100.0
                                )
                            } else {
                                format!("Đang tải bản cập nhật: {dl_mb:.1} MB…")
                            };
                            ui.add(egui::ProgressBar::new(frac).text(p_txt).animate(true));
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(
                                    "Ứng dụng sẽ tự động xác thực SHA-256 và khởi động lại ngay khi tải xong.",
                                )
                                .size(11.2)
                                .color(pal.text_muted),
                            );
                        } else if self.update_status.starts_with("Lỗi")
                            || self.update_status.starts_with("⚠️")
                        {
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new(&self.update_status)
                                    .size(12.0)
                                    .color(pal.danger),
                            );
                        }

                        // 4. Bottom Action Bar (Crisp high-contrast emerald primary button)
                        ui.add_space(14.0);
                        ui.horizontal(|ui| {
                            if info.download_url.is_some() && info.asset_name.is_some() {
                                let btn_lbl = if self.update_downloading {
                                    "Đang cập nhật…".to_string()
                                } else {
                                    format!("Cập nhật ngay (v{})", info.latest_version)
                                };
                                let upd_btn = egui::Button::new(
                                    RichText::new(btn_lbl)
                                        .size(12.8)
                                        .color(Color32::WHITE)
                                        .strong(),
                                )
                                .fill(Color32::from_rgb(22, 163, 74))
                                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(34, 197, 94)))
                                .rounding(Rounding::same(8.0))
                                .min_size(Vec2::new(168.0, 36.0));
                                if ui
                                    .add_enabled(!self.update_downloading, upd_btn)
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    trigger_download = true;
                                }
                            }

                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(format!("{}  Xem trên GitHub", lucide::GLOBE))
                                            .size(12.2)
                                            .color(pal.text_primary),
                                    )
                                    .fill(pal.bg_input)
                                    .stroke(Stroke::new(1.0_f32, pal.border))
                                    .rounding(Rounding::same(8.0))
                                    .min_size(Vec2::new(134.0, 36.0)),
                                )
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .clicked()
                            {
                                if let Err(e) = open_external_url(&info.html_url) {
                                    self.show_toast(format!("⚠️ {e}"));
                                }
                            }

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .add_enabled(
                                        !self.update_downloading,
                                        egui::Button::new(
                                            RichText::new("Để sau")
                                                .size(12.2)
                                                .color(pal.text_primary),
                                        )
                                        .fill(pal.bg_input)
                                        .stroke(Stroke::new(1.0_f32, pal.border))
                                        .rounding(Rounding::same(8.0))
                                        .min_size(Vec2::new(68.0, 34.0)),
                                    )
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    remind_later = true;
                                }
                                if ui
                                    .add_enabled(
                                        !self.update_downloading,
                                        egui::Button::new(
                                            RichText::new("Bỏ qua bản này")
                                                .size(11.8)
                                                .color(pal.text_secondary),
                                        )
                                        .fill(Color32::TRANSPARENT)
                                        .rounding(Rounding::same(8.0))
                                        .min_size(Vec2::new(104.0, 34.0)),
                                    )
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    skip_this_version = true;
                                }
                            });
                        });
                    });
            });
        if trigger_download {
            if let (Some(dl_url), Some(asset_name)) =
                (info.download_url.clone(), info.asset_name.clone())
            {
                self.update_downloading = true;
                self.update_progress = Some((0, info.asset_size));
                if let Some(tx) = WORKER_TX.get() {
                    let _ = tx.send(WorkerCmd::DownloadAndApplyUpdate {
                        download_url: dl_url,
                        asset_name,
                        target_version: info.latest_version.clone(),
                        expected_sha256: info.expected_sha256.clone(),
                    });
                }
            }
        }
        if skip_this_version {
            self.settings.skipped_update_version = info.latest_version;
            self.settings.save();
            self.update_modal_open = false;
            self.update_banner_dismissed = true;
        }
        if remind_later || !open {
            self.update_modal_open = false;
        }
    }

    pub(super) fn render_schedule_modal(&mut self, ctx: &egui::Context, pal: &ThemePalette) {
        if !self.schedule_modal_open {
            return;
        }
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.schedule_modal_open = false;
            self.schedule_editing_id = None;
            return;
        }

        let mut open = true;
        let cur_thread = self
            .threads
            .get(self.selected_thread_index)
            .map(|t| (t.id.clone(), t.name.clone(), t.is_group));
        let now_ts = crate::login::unix_now() as i64;
        let mut schedule_at: Option<i64> = None;
        let mut action_send_now: Option<crate::scheduler::ScheduledMessage> = None;
        let mut action_cancel: Option<i64> = None;
        let mut action_edit: Option<crate::scheduler::ScheduledMessage> = None;

        let screen = ctx.screen_rect();
        let mut backdrop_clicked_pos: Option<Pos2> = None;
        egui::Area::new(Id::new("schedule_modal_backdrop"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (r, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter().rect_filled(
                    r,
                    Rounding::ZERO,
                    Color32::from_rgba_unmultiplied(0, 0, 0, if pal.is_dark { 155 } else { 95 }),
                );
                if resp.clicked() {
                    backdrop_clicked_pos = resp.interact_pointer_pos();
                }
            });

        let card_w = (screen.width() - 48.0).clamp(380.0, 520.0);
        let card_area = egui::Area::new(Id::new("schedule_modal_card"))
            .order(egui::Order::Tooltip)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(pal.bg_elevated)
                    .rounding(Rounding::same(14.0))
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .shadow(egui::epaint::Shadow {
                        offset: Vec2::new(0.0, 8.0),
                        blur: 24.0,
                        spread: 0.0,
                        color: Color32::from_black_alpha(if pal.is_dark { 120 } else { 40 }),
                    })
                    .inner_margin(Margin::symmetric(20.0, 16.0))
                    .show(ui, |ui| {
                        let inner_w = card_w - 40.0;
                        ui.set_width(inner_w);

                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("🕒 Hẹn giờ gửi tin nhắn & Nhắc hẹn")
                                    .size(15.5)
                                    .color(pal.text_primary)
                                    .strong(),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let (close_r, close_resp) =
                                    ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
                                if close_resp.hovered() {
                                    ui.painter().rect_filled(
                                        close_r,
                                        Rounding::same(7.0),
                                        pal.bg_hover,
                                    );
                                }
                                draw_lucide_icon(
                                    ui.painter(),
                                    close_r.center(),
                                    lucide::X,
                                    14.0,
                                    if close_resp.hovered() {
                                        pal.text_primary
                                    } else {
                                        pal.text_secondary
                                    },
                                );
                                if close_resp
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text("Đóng (Esc)")
                                    .clicked()
                                {
                                    open = false;
                                }
                            });
                        });

                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(8.0);

                        // Notice Banner: Client-side scheduling only (no remote server)
                        let (warn_bg, warn_border, warn_fg) = if pal.is_dark {
                            (
                                Color32::from_rgb(52, 41, 22),
                                Color32::from_rgb(245, 158, 11),
                                Color32::from_rgb(254, 243, 199),
                            )
                        } else {
                            (
                                Color32::from_rgb(255, 251, 235),
                                Color32::from_rgb(217, 119, 6),
                                Color32::from_rgb(146, 64, 14),
                            )
                        };
                        egui::Frame::none()
                            .fill(warn_bg)
                            .stroke(Stroke::new(1.2_f32, warn_border))
                            .rounding(Rounding::same(8.0))
                            .inner_margin(Margin::symmetric(12.0, 9.0))
                            .show(ui, |ui| {
                                ui.set_width(inner_w - 24.0);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(
                                            "⚠ Lưu ý: Hiện tại ứng dụng không sử dụng máy chủ trung gian, nên chức năng hẹn giờ gửi tin nhắn chỉ khả dụng khi đang chạy ctdozlite.",
                                        )
                                        .size(12.5)
                                        .color(warn_fg)
                                        .strong(),
                                    )
                                    .wrap(),
                                );
                            });
                        ui.add_space(8.0);

                        if let Some((_, ref tname, is_grp)) = cur_thread {
                            egui::Frame::none()
                                .fill(pal.bg_input)
                                .stroke(Stroke::new(1.0_f32, pal.border))
                                .rounding(Rounding::same(8.0))
                                .inner_margin(Margin::symmetric(12.0, 7.0))
                                .show(ui, |ui| {
                                    ui.set_width(inner_w - 24.0);
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(if is_grp {
                                                "👥 Nhóm đích:"
                                            } else {
                                                "👤 Người nhận:"
                                            })
                                            .size(12.0)
                                            .color(pal.text_secondary),
                                        );
                                        ui.label(
                                            RichText::new(truncate_chars(tname, 38))
                                                .size(12.8)
                                                .color(pal.primary_hover)
                                                .strong(),
                                        );
                                    });
                                });
                            ui.add_space(10.0);
                        }

                        ui.label(
                            RichText::new("Nội dung tin nhắn sẽ gửi:")
                                .size(12.2)
                                .color(pal.text_secondary)
                                .strong(),
                        );
                        ui.add_space(4.0);
                        egui::Frame::none()
                            .fill(pal.bg_input)
                            .stroke(Stroke::new(1.0_f32, pal.border))
                            .rounding(Rounding::same(9.0))
                            .inner_margin(Margin::symmetric(10.0, 8.0))
                            .show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::multiline(&mut self.input_message)
                                        .desired_rows(3)
                                        .frame(false)
                                        .desired_width(inner_w - 20.0)
                                        .hint_text(
                                            "Nhập nội dung tin nhắn hẹn giờ hoặc lời nhắc...",
                                        ),
                                );
                            });

                        ui.add_space(12.0);
                        ui.label(
                            RichText::new("Chọn mốc thời gian nhanh:")
                                .size(12.2)
                                .color(pal.text_secondary)
                                .strong(),
                        );
                        ui.add_space(5.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let btn_w = (inner_w - 18.0) / 4.0;
                            for (preset, short_lbl) in [
                                (crate::scheduler::SchedulePreset::In15Minutes, "⚡ +15 phút"),
                                (crate::scheduler::SchedulePreset::In1Hour, "⏱ +1 giờ"),
                                (
                                    crate::scheduler::SchedulePreset::Today18h,
                                    "🌆 Tối nay 18:00",
                                ),
                                (
                                    crate::scheduler::SchedulePreset::Tomorrow08h,
                                    "🌅 Mai 08:00",
                                ),
                            ] {
                                let btn = egui::Button::new(
                                    RichText::new(short_lbl)
                                        .size(12.0)
                                        .color(pal.text_primary)
                                        .strong(),
                                )
                                .fill(pal.bg_input)
                                .stroke(Stroke::new(1.0_f32, pal.border))
                                .rounding(Rounding::same(8.0))
                                .min_size(Vec2::new(btn_w, 32.0));
                                if ui
                                    .add(btn)
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text(preset.label())
                                    .clicked()
                                {
                                    schedule_at = Some(preset.resolve_unix_ts(now_ts));
                                }
                            }
                        });

                        ui.add_space(12.0);
                        ui.label(
                            RichText::new("Hoặc nhập giờ tùy chỉnh:")
                                .size(12.2)
                                .color(pal.text_secondary)
                                .strong(),
                        );
                        ui.add_space(5.0);
                        ui.horizontal(|ui| {
                            let action_btn_w = 114.0_f32;
                            let custom_w = (inner_w - action_btn_w - 8.0).max(160.0);
                            let te_resp = ui.add_sized(
                                [custom_w, 34.0],
                                egui::TextEdit::singleline(&mut self.schedule_custom_input)
                                    .hint_text("VD: +30m, 18:30, 25/12/2026 09:00")
                                    .margin(Margin::symmetric(10.0, 7.0)),
                            );
                            let enter_custom = te_resp.lost_focus()
                                && ui.input(|i| i.key_pressed(Key::Enter));
                            let sub_btn = egui::Button::new(
                                RichText::new(if self.schedule_editing_id.is_some() {
                                    "Cập nhật lịch"
                                } else {
                                    "🕒 Đặt lịch"
                                })
                                .size(12.5)
                                .color(Color32::WHITE)
                                .strong(),
                            )
                            .fill(pal.primary)
                            .rounding(Rounding::same(8.0))
                            .min_size(Vec2::new(action_btn_w, 34.0));
                            if ui
                                .add(sub_btn)
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .clicked()
                                || enter_custom
                            {
                                match crate::scheduler::parse_custom_schedule_input(
                                    &self.schedule_custom_input,
                                    now_ts,
                                ) {
                                    Ok(ts) => schedule_at = Some(ts),
                                    Err(e) => self.show_toast(format!("⚠️ {e}")),
                                }
                            }
                        });

                        if !self.scheduled_items.is_empty() {
                            ui.add_space(12.0);
                            ui.separator();
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(format!(
                                    "Danh sách tin nhắn đang chờ gửi ({})",
                                    self.scheduled_items.len()
                                ))
                                .size(12.5)
                                .color(pal.text_primary)
                                .strong(),
                            );
                            ui.add_space(4.0);
                            egui::ScrollArea::vertical()
                                .max_height(150.0)
                                .show(ui, |ui| {
                                    for item in &self.scheduled_items {
                                        egui::Frame::none()
                                            .fill(pal.bg_input)
                                            .stroke(Stroke::new(1.0_f32, pal.border))
                                            .rounding(Rounding::same(8.0))
                                            .inner_margin(Margin::symmetric(10.0, 7.0))
                                            .show(ui, |ui| {
                                                ui.set_width(inner_w - 20.0);
                                                ui.horizontal(|ui| {
                                                    ui.vertical(|ui| {
                                                        ui.label(
                                                            RichText::new(format!(
                                                                "{} · 🕒 {}",
                                                                truncate_chars(
                                                                    &item.thread_name,
                                                                    24
                                                                ),
                                                                crate::scheduler::format_schedule_time(
                                                                    item.deliver_at
                                                                )
                                                            ))
                                                            .size(11.5)
                                                            .color(pal.primary_hover)
                                                            .strong(),
                                                        );
                                                        ui.label(
                                                            RichText::new(truncate_chars(
                                                                &item.text, 42,
                                                            ))
                                                            .size(12.0)
                                                            .color(pal.text_primary),
                                                        );
                                                    });
                                                    ui.with_layout(
                                                        Layout::right_to_left(Align::Center),
                                                        |ui| {
                                                            if ui.small_button("Hủy").clicked() {
                                                                action_cancel = Some(item.id);
                                                            }
                                                            if ui.small_button("Sửa").clicked() {
                                                                action_edit = Some(item.clone());
                                                            }
                                                            if ui.small_button("Gửi ngay").clicked()
                                                            {
                                                                action_send_now =
                                                                    Some(item.clone());
                                                            }
                                                        },
                                                    );
                                                });
                                            });
                                        ui.add_space(4.0);
                                    }
                                });
                        }
                    });
            });
        if let Some(pos) = backdrop_clicked_pos {
            if !card_area.response.rect.contains(pos) {
                open = false;
            }
        }
        let sched_db = crate::store::db_path_for_account(&self.user_uin);
        if let Some(target_ts) = schedule_at {
            let text = self.input_message.trim().to_string();
            if text.is_empty() {
                self.show_toast("Vui lòng nhập nội dung tin nhắn trước khi hẹn giờ");
            } else if let Some((tid, tname, is_group)) = cur_thread {
                if let Some(edit_id) = self.schedule_editing_id.take() {
                    match crate::scheduler::update_scheduled_message(
                        &sched_db,
                        edit_id,
                        &text,
                        target_ts,
                    ) {
                        Ok(true) => {
                            self.input_message.clear();
                            self.refresh_scheduled_items();
                            self.show_toast(format!(
                                "✅ Đã cập nhật lịch gửi lúc {}",
                                crate::scheduler::format_schedule_time(target_ts)
                            ));
                        }
                        Ok(false) => {
                            self.refresh_scheduled_items();
                            self.show_toast(
                                "⚠️ Không thể cập nhật: tin nhắn đang gửi hoặc không còn trong hàng đợi.",
                            );
                        }
                        Err(e) => {
                            self.show_toast(format!("⚠️ Lỗi cập nhật lịch hẹn: {e}"));
                        }
                    }
                } else {
                    match crate::scheduler::schedule_message(
                        &sched_db,
                        &tid,
                        &tname,
                        is_group,
                        &text,
                        target_ts,
                        now_ts,
                    ) {
                        Ok(_) => {
                            self.input_message.clear();
                            self.refresh_scheduled_items();
                            self.show_toast(format!(
                                "✅ Đã hẹn giờ gửi tới {tname} lúc {}",
                                crate::scheduler::format_schedule_time(target_ts)
                            ));
                        }
                        Err(e) => {
                            self.show_toast(format!("⚠️ Lỗi đặt lịch hẹn giờ: {e}"));
                        }
                    }
                }
            }
        }
        if let Some(id) = action_cancel {
            let cancel_res = crate::scheduler::cancel_scheduled_message_detailed(&sched_db, id);
            self.refresh_scheduled_items();
            match cancel_res {
                Ok(crate::scheduler::CancelScheduledOutcome::Cancelled(_)) => {
                    self.show_toast("Đã hủy tin nhắn hẹn giờ")
                }
                Ok(crate::scheduler::CancelScheduledOutcome::AlreadyInFlightOrSent) => {
                    self.show_toast("⚠️ Tin nhắn hẹn giờ đang được gửi hoặc đã gửi, không thể hủy")
                }
                Ok(
                    crate::scheduler::CancelScheduledOutcome::NotFound
                    | crate::scheduler::CancelScheduledOutcome::Disallowed(_),
                ) => self.show_toast("ℹ️ Tin nhắn hẹn giờ không còn trong hàng chờ"),
                Err(e) => self.show_toast(format!("⚠️ Lỗi hủy tin nhắn hẹn giờ: {e}")),
            }
        }
        if let Some(item) = action_edit {
            self.input_message = item.text;
            self.schedule_editing_id = Some(item.id);
            self.schedule_custom_input = crate::scheduler::format_schedule_time(item.deliver_at);
        }
        if let Some(item) = action_send_now {
            let cancel_res =
                crate::scheduler::cancel_scheduled_message_detailed(&sched_db, item.id);
            self.refresh_scheduled_items();
            match cancel_res {
                Ok(crate::scheduler::CancelScheduledOutcome::Cancelled(_)) => {
                    if let Some(tx) = WORKER_TX.get() {
                        let _ = tx.send(WorkerCmd::SendMessage {
                            to_id: item.thread_id,
                            text: item.text,
                            is_group: item.is_group,
                        });
                    }
                    self.show_toast("Đang gửi ngay tin nhắn hẹn giờ…");
                }
                Ok(crate::scheduler::CancelScheduledOutcome::AlreadyInFlightOrSent) => self
                    .show_toast("⚠️ Tin nhắn hẹn giờ đang được gửi hoặc đã gửi, không gửi trùng"),
                Ok(
                    crate::scheduler::CancelScheduledOutcome::NotFound
                    | crate::scheduler::CancelScheduledOutcome::Disallowed(_),
                ) => self.show_toast("ℹ️ Tin nhắn hẹn giờ không còn trong hàng chờ"),
                Err(e) => self.show_toast(format!("⚠️ Lỗi hủy tin nhắn hẹn giờ: {e}")),
            }
        }
        if !open {
            self.schedule_modal_open = false;
            self.schedule_editing_id = None;
        }
    }
    /// Lịch sử sửa tin (WaveA3): các bản text cũ theo thời gian + bản hiện tại.
    pub(super) fn render_edit_history_modal(&mut self, ctx: &egui::Context, pal: &ThemePalette) {
        let Some((msg_id, current)) = self.edit_history_open.clone() else {
            return;
        };
        let screen = ctx.screen_rect();
        let mut open = true;
        egui::Window::new("Lịch sử sửa")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size([
                (screen.width() - 24.0).clamp(260.0, 420.0),
                (screen.height() - 32.0).clamp(220.0, 320.0),
            ])
            .show(ctx, |ui| {
                let items = self.edit_history_cache.get(&msg_id).cloned().unwrap_or_default();
                if items.is_empty() {
                    ui.label(
                        egui::RichText::new("Không tìm thấy bản cũ (có thể DB đã xóa).")
                            .size(12.5)
                            .color(pal.text_muted),
                    );
                } else {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        for (i, rec) in items.iter().enumerate() {
                            let when = crate::clock::message_time(rec.edited_at * 1000);
                            ui.label(
                                egui::RichText::new(format!("Bản {} · {}", i + 1, when))
                                    .size(11.5)
                                    .color(pal.text_muted)
                                    .strong(),
                            );
                            ui.label(
                                egui::RichText::new(&rec.old_text)
                                    .size(13.0)
                                    .color(pal.text_secondary),
                            );
                            ui.add_space(6.0);
                        }
                    });
                }
                ui.separator();
                ui.label(
                    egui::RichText::new("Bản hiện tại:")
                        .size(11.5)
                        .color(pal.text_muted)
                        .strong(),
                );
                ui.label(egui::RichText::new(&current).size(13.0).color(pal.text_primary));
            });
        if !open {
            self.edit_history_open = None;
        }
    }

    /// Quản lý Chat Folders (WaveA3): thêm/xóa/đổi tên + rule lọc.
    pub(super) fn render_folder_modal(&mut self, ctx: &egui::Context, pal: &ThemePalette) {
        if !self.folder_modal_open {
            return;
        }
        let mut open = true;
        let mut changed = false;
        let mut delete_idx: Option<usize> = None;
        let screen = ctx.screen_rect();
        egui::Window::new("Quản lý thư mục chat")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size([
                (screen.width() - 24.0).clamp(260.0, 440.0),
                (screen.height() - 32.0).clamp(240.0, 480.0),
            ])
            .show(ctx, |ui| {
                ui.label(
                    egui::RichText::new("Nhóm hội thoại thành tab lọc kiểu Telegram.")
                        .size(11.5)
                        .color(pal.text_secondary),
                );
                ui.add_space(6.0);
                // Thêm folder mới.
                ui.horizontal(|ui| {
                    // Dùng buffer cục bộ qua egui memory để giữ text giữa các frame.
                    let mut name = ui
                        .ctx()
                        .data_mut(|d| d.get_temp::<String>("folder_new_name".into()))
                        .unwrap_or_default();
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut name)
                            .desired_width(220.0)
                            .hint_text("Tên thư mục mới…"),
                    );
                    ui.ctx().data_mut(|d| {
                        d.insert_temp("folder_new_name".into(), name.clone())
                    });
                    let name_trim = name.trim().to_string();
                    let dup = self.settings.chat_folders.iter().any(|f| f.name == name_trim);
                    if ui
                        .add_enabled(!name_trim.is_empty() && !dup, egui::Button::new("＋ Thêm"))
                        .clicked()
                    {
                        self.settings.chat_folders.push(ChatFolder {
                            name: name_trim,
                            ..Default::default()
                        });
                        ui.ctx().data_mut(|d| {
                            d.insert_temp("folder_new_name".into(), String::new())
                        });
                        changed = true;
                    }
                    let _ = resp;
                });
                ui.add_space(4.0);
                ui.separator();
                if self.settings.chat_folders.is_empty() {
                    ui.add_space(20.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            egui::RichText::new("Chưa có thư mục nào.")
                                .size(12.5)
                                .color(pal.text_muted),
                        );
                    });
                    return;
                }
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let folders = self.settings.chat_folders.clone();
                    for (i, f) in folders.iter().enumerate() {
                        egui::Frame::none()
                            .fill(pal.bg_input)
                            .stroke(egui::Stroke::new(1.0_f32, pal.border))
                            .rounding(egui::Rounding::same(8.0))
                            .inner_margin(egui::Margin::symmetric(10.0, 8.0))
                            .outer_margin(egui::Margin::symmetric(2.0, 4.0))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new(format!("📁 {}", f.name))
                                            .size(13.0)
                                            .strong()
                                            .color(pal.text_primary),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui.small_button("🗑 Xóa").clicked() {
                                                delete_idx = Some(i);
                                            }
                                        },
                                    );
                                });
                                ui.add_space(2.0);
                                // Rule editors.
                                let mut fo = f.clone();
                                let mut fo_changed = false;
                                ui.horizontal(|ui| {
                                    if ui.checkbox(&mut fo.only_direct, "Chỉ 1-1").changed() {
                                        fo_changed = true;
                                    }
                                    if ui.checkbox(&mut fo.only_groups, "Chỉ nhóm").changed() {
                                        fo_changed = true;
                                    }
                                    if ui.checkbox(&mut fo.only_unread, "Chỉ chưa đọc").changed() {
                                        fo_changed = true;
                                    }
                                });
                                // Nhãn (cách nhau bởi dấu phẩy).
                                let mut labels_str = fo.labels.join(", ");
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new("Nhãn:")
                                            .size(11.5)
                                            .color(pal.text_secondary),
                                    );
                                    if ui
                                        .add(
                                            egui::TextEdit::singleline(&mut labels_str)
                                                .desired_width(260.0)
                                                .hint_text("vd: cong-viec, gia-dinh"),
                                        )
                                        .changed()
                                    {
                                        fo.labels = labels_str
                                            .split(',')
                                            .map(|s| s.trim().to_string())
                                            .filter(|s| !s.is_empty())
                                            .collect();
                                        fo_changed = true;
                                    }
                                });
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{} thread gán tay · rule rỗng = hiện tất cả",
                                        fo.thread_ids.len()
                                    ))
                                    .size(11.0)
                                    .color(pal.text_muted),
                                );
                                if fo_changed {
                                    if let Some(dst) =
                                        self.settings.chat_folders.get_mut(i)
                                    {
                                        *dst = fo;
                                        changed = true;
                                    }
                                }
                            });
                    }
                });
            });
        if delete_idx.is_some() {
            if let Some(i) = delete_idx {
                if i < self.settings.chat_folders.len() {
                    let gone = self.settings.chat_folders.remove(i);
                    if self.settings.active_chat_folder == gone.name {
                        self.settings.active_chat_folder.clear();
                    }
                    changed = true;
                }
            }
        }
        if changed {
            self.settings.save();
        }
        if !open {
            self.folder_modal_open = false;
        }
    }

    pub(super) fn render_saved_modal(&mut self, ctx: &egui::Context, pal: &ThemePalette) {
        if !self.saved_modal_open {
            return;
        }
        let mut open = true;
        let mut jump_to: Option<(usize, String)> = None;
        let mut unsave: Option<String> = None;
        let mut save_note: Option<(String, String, String, i64)> = None;
        let screen = ctx.screen_rect();
        egui::Window::new("Đã lưu")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size([
                (screen.width() - 24.0).clamp(260.0, 460.0),
                (screen.height() - 32.0).clamp(240.0, 520.0),
            ])
            .show(ctx, |ui| {
                ui.label(
                    egui::RichText::new("Tin đã lưu (mọi hội thoại). Star = lưu, đồng bộ 2 chiều.")
                        .size(11.5)
                        .color(pal.text_secondary),
                );
                ui.add_space(6.0);
                if self.saved_items.is_empty() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(30.0);
                        ui.label(egui::RichText::new("Chưa có tin nào. Bấm ⋯ trên tin nhắn → Lưu tin nhắn.").size(13.0).color(pal.text_muted));
                    });
                    return;
                }
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for item in self.saved_items.clone() {
                        egui::Frame::none()
                            .fill(pal.bg_input)
                            .stroke(egui::Stroke::new(1.0_f32, pal.border))
                            .rounding(egui::Rounding::same(8.0))
                            .inner_margin(egui::Margin::symmetric(10.0, 8.0))
                            .outer_margin(egui::Margin::symmetric(2.0, 4.0))
                            .show(ui, |ui| {
                                let title = if item.thread_name.is_empty() { item.thread_id.clone() } else { item.thread_name.clone() };
                                ui.horizontal(|ui| {
                                    ui.label(egui::RichText::new(format!("★ {}", title)).size(12.5).strong().color(pal.text_primary));
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        if ui.small_button("Bỏ lưu").clicked() {
                                            unsave = Some(item.msg_id.clone());
                                        }
                                        if ui.small_button("Nhảy tới ➜").clicked() {
                                            if let Some(idx) = self.threads.iter().position(|t| t.id == item.thread_id) {
                                                jump_to = Some((idx, item.msg_id.clone()));
                                            } else {
                                                self.show_toast("Hội thoại chưa tải trong RAM");
                                            }
                                        }
                                    });
                                });
                                let snippet = if item.text.chars().count() > 140 {
                                    format!("{}…", item.text.chars().take(140).collect::<String>())
                                } else { item.text.clone() };
                                ui.label(egui::RichText::new(snippet).size(12.5).color(pal.text_primary));
                                if !item.sender_name.is_empty() {
                                    ui.label(egui::RichText::new(format!("— {}", item.sender_name)).size(10.5).color(pal.text_muted));
                                }
                                if !item.note.is_empty() {
                                    ui.label(egui::RichText::new(format!("📝 {}", item.note)).size(11.5).color(pal.text_secondary));
                                }
                                if item.due_at > 0 {
                                    let now = chrono::Local::now().timestamp();
                                    let late = item.due_at <= now;
                                    ui.label(egui::RichText::new(format!("⏰ {} {}", if late { "TỚI HẠN" } else { "Hạn" }, crate::scheduler::format_schedule_time(item.due_at))).size(11.0).color(if late { egui::Color32::RED } else { pal.primary_hover }));
                                }
                                ui.horizontal(|ui| {
                                    let mut draft = self.saved_note_drafts.get(&item.msg_id).cloned().unwrap_or_else(|| item.note.clone());
                                    let te = ui.add(egui::TextEdit::singleline(&mut draft).hint_text("Ghi chú…").desired_width(200.0));
                                    if te.changed() {
                                        self.saved_note_drafts.insert(item.msg_id.clone(), draft.clone());
                                    }
                                    let mut due_s = self.saved_due_drafts.get(&item.msg_id).cloned().unwrap_or_default();
                                    let due_te = ui.add(egui::TextEdit::singleline(&mut due_s).hint_text("Hạn YYYY-MM-DD HH:MM").desired_width(150.0));
                                    if due_te.changed() {
                                        self.saved_due_drafts.insert(item.msg_id.clone(), due_s.clone());
                                    }
                                    if ui.small_button("Lưu").clicked() {
                                        let note = self.saved_note_drafts.get(&item.msg_id).cloned().unwrap_or_else(|| item.note.clone());
                                        let due_raw = self.saved_due_drafts.get(&item.msg_id).cloned().unwrap_or_default();
                                        let due_at = if due_raw.trim().is_empty() { item.due_at } else { crate::scheduler::parse_custom_schedule_input(&due_raw, chrono::Local::now().timestamp()).unwrap_or(item.due_at) };
                                        save_note = Some((item.msg_id.clone(), item.thread_id.clone(), note, due_at));
                                    }
                                });
                            });
                    }
                });
            });
        if let Some(mid) = unsave {
            let db = crate::store::db_path_for_account(&self.user_uin);
            if let Ok(mut st) = crate::store::MessageStore::open(&db) {
                let _ = st.unsave_message_item(&mid);
            }
            // Đồng bộ star RAM: bỏ star tin tương ứng.
            for t in self.threads.iter_mut() {
                if let Some(m) = t.messages.iter_mut().find(|m| m.id == mid) {
                    m.is_starred = false;
                }
            }
            self.persist_threads_async();
            self.refresh_saved_items();
            self.show_toast("Đã bỏ lưu tin nhắn");
        }
        if let Some((mid, tid, note, due_at)) = save_note {
            let db = crate::store::db_path_for_account(&self.user_uin);
            if let Ok(mut st) = crate::store::MessageStore::open(&db) {
                let _ = st.set_saved_note_due(&mid, &tid, &note, due_at);
            }
            self.saved_note_drafts.remove(&mid);
            self.saved_due_drafts.remove(&mid);
            self.refresh_saved_items();
            self.show_toast("Đã lưu ghi chú");
        }
        if let Some((idx, mid)) = jump_to {
            self.selected_thread_index = idx;
            self.filter_starred_only = false;
            self.in_chat_search_open = false;
            self.in_chat_search_query.clear();
            self.quote_jump = Some(crate::gui::QuoteJump {
                thread_id: self.threads.get(idx).map(|t| t.id.clone()).unwrap_or_default(),
                reference: mid,
                highlight_until: std::time::Instant::now() + std::time::Duration::from_secs(3),
                scroll_pending: true,
            });
            self.saved_modal_open = false;
            ctx.request_repaint();
        }
        if !open {
            self.saved_modal_open = false;
        }
    }

    pub(super) fn render_call_overlay(&mut self, ctx: &egui::Context, pal: &ThemePalette) {
        let Some(mut call) = self.active_call.clone() else {
            return;
        };
        // Keep timer and video textures updating smoothly while call window is open
        ctx.request_repaint_after(Duration::from_millis(66));

        let elapsed_f = call.started_at.elapsed().as_secs_f32();
        let elapsed = elapsed_f as u64;
        let mins = elapsed / 60;
        let secs = elapsed % 60;
        let timer_str = format!("{mins:02}:{secs:02}");

        let mut hangup_clicked = false;
        let mut retry_clicked = false;

        let has_err = call.error_reason.is_some();
        let is_video_stage = (call.is_video || call.is_group) && !has_err;
        let default_w = if call.is_video || call.is_group {
            860.0
        } else {
            560.0
        };
        let default_h = if call.is_video || call.is_group {
            660.0
        } else {
            520.0
        };
        let win_title = if call.is_group {
            format!("Họp nhóm Zavi — {}", call.partner_name)
        } else if call.is_video {
            format!("Zalo Video Call — {}", call.partner_name)
        } else {
            format!("Zalo Voice Call — {}", call.partner_name)
        };

        let call_ava = self
            .threads
            .iter()
            .find(|t| !call.partner_id.is_empty() && t.id == call.partner_id)
            .or_else(|| self.threads.iter().find(|t| t.name == call.partner_name))
            .and_then(|t| t.avatar.clone());

        if call.is_group
            && !self.group_members_map.contains_key(&call.partner_id)
            && self.fetching_group_members.insert(call.partner_id.clone())
        {
            if let Some(tx) = WORKER_TX.get() {
                let _ = tx.send(WorkerCmd::FetchGroupMembers {
                    group_id: call.partner_id.clone(),
                });
            }
        }
        // Extract participants for Zavi SFU group call multi-tile view (tile 0 = local user `(Bạn)`, followed by remote members)
        let mut group_remotes: Vec<(String, Option<String>)> = Vec::new();
        if call.is_group || self.sticker_textures.contains_key("call_remote_video_1") {
            let self_disp = if self.user_name.trim().is_empty() {
                "Tôi".to_string()
            } else {
                self.user_name.trim().to_string()
            };
            group_remotes.push((format!("{self_disp} (Bạn)"), self.user_avatar.clone()));
            let my_low = self.user_name.trim().to_lowercase();
            let my_tokens: Vec<&str> = my_low.split_whitespace().collect();
            let is_me = |cand: &str| -> bool {
                let c_low = cand.trim().to_lowercase();
                if c_low.is_empty() || my_low.is_empty() {
                    return false;
                }
                c_low == my_low
                    || (c_low.split_whitespace().count() >= 2
                        && c_low.split_whitespace().all(|t| my_tokens.contains(&t)))
            };
            for part in call
                .partner_name
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if !is_me(part) {
                    let p_low = part.to_lowercase();
                    let matched_ava = self
                        .threads
                        .iter()
                        .find(|t| !t.is_group && t.name.to_lowercase().contains(&p_low))
                        .and_then(|t| t.avatar.clone());
                    group_remotes.push((part.to_string(), matched_ava));
                }
            }
            if group_remotes.len() < 3 {
                if let Some(members) = self.group_members_map.get(&call.partner_id) {
                    for m in members {
                        if m.id != self.user_uin
                            && !is_me(&m.name)
                            && !group_remotes.iter().any(|(n, _)| n == &m.name)
                        {
                            group_remotes.push((m.name.clone(), m.avatar.clone()));
                        }
                    }
                }
            }
            if group_remotes.len() < 3 {
                if let Some(rest) = call_ava.as_deref().and_then(|s| s.strip_prefix("multi:")) {
                    for (idx, seg) in rest.split(';').enumerate() {
                        if idx == 0 && !seg.contains('|') {
                            continue;
                        }
                        if let Some((m_name, m_url)) = seg.split_once('|') {
                            let mn = m_name.trim();
                            if !mn.is_empty()
                                && !is_me(mn)
                                && !group_remotes.iter().any(|(n, _)| n == mn)
                            {
                                let url_opt = if m_url.trim().is_empty() {
                                    None
                                } else {
                                    Some(m_url.trim().to_string())
                                };
                                group_remotes.push((mn.to_string(), url_opt));
                            }
                        }
                    }
                }
            }
            while group_remotes.len() < 2 {
                let n = group_remotes.len();
                group_remotes.push((format!("Thành viên {n}"), None));
            }
        }
        let viewport_id = egui::ViewportId::from_hash_of("zalo_dedicated_call_window");
        let builder = egui::ViewportBuilder::default()
            .with_title(win_title)
            .with_inner_size([default_w, default_h])
            .with_min_inner_size([520.0, 460.0]);

        ctx.show_viewport_immediate(viewport_id, builder, |vp_ctx, _class| {
            if vp_ctx.input(|i| i.viewport().close_requested()) {
                hangup_clicked = true;
            }
            if vp_ctx.input(|i| i.key_pressed(Key::Escape)) && call.error_reason.is_some() {
                hangup_clicked = true;
            }

            let vp_w = vp_ctx.screen_rect().width();

            // 1. TOP TOOLBAR PANEL: Badge · Mic · Camera · Refresh (vertically centered, responsive width)
            egui::TopBottomPanel::top("call_vp_top_panel")
                .resizable(false)
                .exact_height(60.0)
                .show_separator_line(false)
                .frame(
                    egui::Frame::none()
                        .fill(pal.bg_sidebar)
                        .inner_margin(Margin {
                            left: 16.0,
                            right: 16.0,
                            top: 12.0,
                            bottom: 4.0,
                        }),
                )
                .show(vp_ctx, |ui| {
                    let max_bar_w = (vp_w - 32.0).max(320.0);
                    let badge_w = 132.0_f32;
                    let ref_w = 28.0_f32;
                    let gap = 8.0_f32;
                    let pad_x = 10.0_f32;
                    let combo_w = ((max_bar_w - badge_w - ref_w - gap * 3.0 - pad_x * 2.0) * 0.5)
                        .clamp(110.0, 195.0);
                    let bar_w = badge_w + combo_w * 2.0 + ref_w + gap * 3.0 + pad_x * 2.0;
                    let combo_chars = if combo_w < 145.0 { 13 } else { 20 };

                    ui.vertical_centered(|ui| {
                        let (bar_rect, _) =
                            ui.allocate_exact_size(Vec2::new(bar_w, 40.0), Sense::hover());
                        ui.painter().rect_filled(
                            bar_rect,
                            Rounding::same(14.0),
                            pal.bg_elevated,
                        );
                        ui.painter().rect_stroke(
                            bar_rect,
                            Rounding::same(14.0),
                            Stroke::new(1.0_f32, pal.border),
                        );

                        let item_cy = bar_rect.center().y;
                        let item_h = 28.0_f32;
                        let x0 = bar_rect.left() + pad_x;
                        let x1 = x0 + badge_w + gap;
                        let x2 = x1 + combo_w + gap;
                        let x3 = x2 + combo_w + gap;

                        let badge_rect = Rect::from_center_size(
                            Pos2::new(x0 + badge_w * 0.5, item_cy),
                            Vec2::new(badge_w, item_h),
                        );
                        let mic_rect = Rect::from_center_size(
                            Pos2::new(x1 + combo_w * 0.5, item_cy),
                            Vec2::new(combo_w, item_h),
                        );
                        let cam_rect = Rect::from_center_size(
                            Pos2::new(x2 + combo_w * 0.5, item_cy),
                            Vec2::new(combo_w, item_h),
                        );
                        let ref_rect = Rect::from_center_size(
                            Pos2::new(x3 + ref_w * 0.5, item_cy),
                            Vec2::new(ref_w, item_h),
                        );

                        let pill_col = if has_err {
                            pal.danger.linear_multiply(0.18)
                        } else {
                            pal.accent_online.linear_multiply(0.16)
                        };
                        let pill_fg = if has_err {
                            pal.danger_text
                        } else if pal.is_dark {
                            Color32::from_rgb(110, 231, 183)
                        } else {
                            Color32::from_rgb(4, 120, 87)
                        };
                        let badge_txt = if call.is_group {
                            format!("{} Họp Zavi", lucide::VIDEO)
                        } else if call.is_video {
                            format!("{} Zalo Video · ZRTP", lucide::VIDEO)
                        } else {
                            format!("{} Zalo Voice · ZRTP", lucide::SHIELD_CHECK)
                        };
                        ui.painter()
                            .rect_filled(badge_rect, Rounding::same(8.0), pill_col);
                        ui.painter().text(
                            badge_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            badge_txt,
                            FontId::proportional(11.5),
                            pill_fg,
                        );

                        let (mics, cams, call_dev_scanning) = crate::media::list_media_devices_nonblocking(false);
                        if call_dev_scanning {
                            ctx.request_repaint_after(Duration::from_millis(120));
                        }

                        let cur_mic_lbl = if self.settings.selected_mic_device.is_empty() {
                            mics.first().map(String::as_str).unwrap_or("Mic mặc định")
                        } else {
                            &self.settings.selected_mic_device
                        };
                        let mic_id = Id::new("call_vp_mic_popup");
                        let mic_resp = ui.interact(mic_rect, mic_id, Sense::click());
                        if mic_resp.clicked() {
                            ui.memory_mut(|m| m.toggle_popup(mic_id));
                        }
                        ui.painter().rect_filled(
                            mic_rect,
                            Rounding::same(8.0),
                            if mic_resp.hovered() {
                                pal.bg_hover
                            } else {
                                pal.bg_input
                            },
                        );
                        ui.painter().rect_stroke(
                            mic_rect,
                            Rounding::same(8.0),
                            Stroke::new(1.0_f32, pal.border),
                        );
                        ui.painter().text(
                            Pos2::new(mic_rect.left() + 10.0, item_cy),
                            egui::Align2::LEFT_CENTER,
                            format!(
                                "{} {}",
                                lucide::MIC,
                                truncate_chars(cur_mic_lbl, combo_chars)
                            ),
                            FontId::proportional(11.5),
                            pal.text_primary,
                        );
                        draw_lucide_icon(
                            ui.painter(),
                            Pos2::new(mic_rect.right() - 12.0, item_cy),
                            lucide::CHEVRON_DOWN,
                            11.5,
                            pal.text_secondary,
                        );
                        egui::popup::popup_below_widget(
                            ui,
                            mic_id,
                            &mic_resp,
                            egui::PopupCloseBehavior::CloseOnClick,
                            |ui| {
                                ui.set_min_width(combo_w.max(190.0));
                                if ui
                                    .selectable_label(
                                        self.settings.selected_mic_device.is_empty(),
                                        "Mặc định hệ thống",
                                    )
                                    .clicked()
                                {
                                    self.settings.selected_mic_device.clear();
                                    crate::media::set_selected_mic_device("");
                                    self.settings.save();
                                }
                                for m in &mics {
                                    if ui
                                        .selectable_label(
                                            self.settings.selected_mic_device == *m,
                                            m,
                                        )
                                        .clicked()
                                    {
                                        self.settings.selected_mic_device = m.clone();
                                        crate::media::set_selected_mic_device(m);
                                        self.settings.save();
                                    }
                                }
                            },
                        );

                        let cur_cam_lbl = crate::gui::format_call_camera_label(
                            &self.settings.selected_camera_device,
                            &cams,
                            call_dev_scanning,
                        );
                        let cam_id = Id::new("call_vp_cam_popup");
                        let cam_resp = ui.interact(cam_rect, cam_id, Sense::click());
                        if cam_resp.clicked() {
                            ui.memory_mut(|m| m.toggle_popup(cam_id));
                        }
                        ui.painter().rect_filled(
                            cam_rect,
                            Rounding::same(8.0),
                            if cam_resp.hovered() {
                                pal.bg_hover
                            } else {
                                pal.bg_input
                            },
                        );
                        ui.painter().rect_stroke(
                            cam_rect,
                            Rounding::same(8.0),
                            Stroke::new(1.0_f32, pal.border),
                        );
                        ui.painter().text(
                            Pos2::new(cam_rect.left() + 10.0, item_cy),
                            egui::Align2::LEFT_CENTER,
                            format!(
                                "{} {}",
                                lucide::VIDEO,
                                truncate_chars(cur_cam_lbl, combo_chars)
                            ),
                            FontId::proportional(11.5),
                            pal.text_primary,
                        );
                        draw_lucide_icon(
                            ui.painter(),
                            Pos2::new(cam_rect.right() - 12.0, item_cy),
                            lucide::CHEVRON_DOWN,
                            11.5,
                            pal.text_secondary,
                        );
                        egui::popup::popup_below_widget(
                            ui,
                            cam_id,
                            &cam_resp,
                            egui::PopupCloseBehavior::CloseOnClick,
                            |ui| {
                                ui.set_min_width(combo_w.max(190.0));
                                if ui
                                    .selectable_label(
                                        self.settings.selected_camera_device.is_empty(),
                                        "Tự động (Camera đầu tiên)",
                                    )
                                    .clicked()
                                {
                                    self.settings.selected_camera_device.clear();
                                    crate::media::set_selected_camera_device("");
                                    self.settings.save();
                                }
                                for c in &cams {
                                    if ui
                                        .selectable_label(
                                            self.settings.selected_camera_device == *c,
                                            c,
                                        )
                                        .clicked()
                                    {
                                        self.settings.selected_camera_device = c.clone();
                                        crate::media::set_selected_camera_device(c);
                                        self.settings.save();
                                    }
                                }
                                if cams.is_empty() {
                                    ui.label(
                                        RichText::new(if call_dev_scanning {
                                            "⏳ Đang quét thiết bị…"
                                        } else {
                                            "⚠️ Không phát hiện camera (bấm Quét lại)"
                                        })
                                        .size(11.5)
                                        .color(pal.text_muted),
                                    );
                                }
                            },
                        );

                        let ref_resp =
                            ui.interact(ref_rect, Id::new("call_vp_ref_btn"), Sense::click());
                        ui.painter().rect_filled(
                            ref_rect,
                            Rounding::same(8.0),
                            if ref_resp.hovered() {
                                pal.bg_hover
                            } else {
                                pal.bg_input
                            },
                        );
                        ui.painter().rect_stroke(
                            ref_rect,
                            Rounding::same(8.0),
                            Stroke::new(1.0_f32, pal.border),
                        );
                        draw_icon_refresh(
                            ui.painter(),
                            ref_rect.center(),
                            13.5,
                            if ref_resp.hovered() {
                                pal.text_primary
                            } else {
                                pal.text_secondary
                            },
                        );
                        if ref_resp
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .on_hover_text("Quét lại danh sách Mic & Camera")
                            .clicked()
                        {
                            let _ = crate::media::list_media_devices_nonblocking(true);
                            ctx.request_repaint_after(Duration::from_millis(120));
                        }
                    });
                });

            // 2. BOTTOM STATUS PILL + ACTION DOCK PANEL (never clipped at bottom edge)
            let bottom_panel_h = if has_err {
                142.0
            } else if call.is_incoming_ringing {
                132.0
            } else {
                138.0
            };
            egui::TopBottomPanel::bottom("call_vp_bottom_panel")
                .resizable(false)
                .exact_height(bottom_panel_h)
                .show_separator_line(false)
                .frame(
                    egui::Frame::none()
                        .fill(pal.bg_sidebar)
                        .inner_margin(Margin {
                            left: 20.0,
                            right: 20.0,
                            top: 4.0,
                            bottom: 16.0,
                        }),
                )
                .show(vp_ctx, |ui| {
                    let max_bot_w = (vp_w - 40.0).max(280.0);
                    ui.set_max_width(max_bot_w);
                    ui.vertical_centered(|ui| {
                        if let Some(err_msg) = &call.error_reason {
                            ui.label(
                                RichText::new("Cuộc gọi chưa kết nối được")
                                    .size(12.5)
                                    .color(pal.danger_text)
                                    .strong(),
                            );
                            ui.add_space(6.0);
                            let clean_err = err_msg
                                .strip_prefix("Lỗi khởi tạo cuộc gọi (401): ")
                                .unwrap_or(err_msg);
                            let banner_w = max_bot_w.min(440.0);
                            let (err_rect, _) = ui.allocate_exact_size(
                                Vec2::new(banner_w, 34.0),
                                Sense::hover(),
                            );
                            ui.painter().rect_filled(
                                err_rect,
                                Rounding::same(10.0),
                                pal.danger.linear_multiply(0.14),
                            );
                            ui.painter().rect_stroke(
                                err_rect,
                                Rounding::same(10.0),
                                Stroke::new(
                                    1.0_f32,
                                    pal.danger.linear_multiply(0.45),
                                ),
                            );
                            ui.painter().text(
                                err_rect.center(),
                                egui::Align2::CENTER_CENTER,
                                truncate_chars(clean_err, 58),
                                FontId::proportional(12.0),
                                pal.danger_text,
                            );
                        } else {
                            let status_full = format!("{}  ·  {}", call.state_label, timer_str);
                            let text_w = ui.fonts(|f| {
                                f.layout_no_wrap(
                                    status_full,
                                    FontId::proportional(13.0),
                                    pal.text_primary,
                                )
                                .size()
                                .x
                            });
                            let pill_max_w = max_bot_w.max(180.0);
                            let pill_w = if text_w.is_finite() {
                                (text_w + 32.0).clamp(180.0, pill_max_w.max(180.0))
                            } else {
                                180.0
                            };
                            let (pill_rect, _) = ui.allocate_exact_size(
                                Vec2::new(pill_w, 28.0),
                                Sense::hover(),
                            );
                            ui.painter().rect_filled(
                                pill_rect,
                                Rounding::same(14.0),
                                pal.bg_elevated,
                            );
                            ui.painter().rect_stroke(
                                pill_rect,
                                Rounding::same(14.0),
                                Stroke::new(1.0_f32, pal.border),
                            );
                            let mut job = egui::text::LayoutJob::default();
                            job.append(
                                &call.state_label,
                                0.0,
                                egui::TextFormat {
                                    font_id: FontId::proportional(12.5),
                                    color: pal.text_primary,
                                    ..Default::default()
                                },
                            );
                            job.append(
                                "  ·  ",
                                0.0,
                                egui::TextFormat {
                                    font_id: FontId::proportional(12.5),
                                    color: pal.text_muted,
                                    ..Default::default()
                                },
                            );
                            let timer_col = if pal.is_dark {
                                pal.accent_online
                            } else {
                                Color32::from_rgb(4, 120, 87)
                            };
                            job.append(
                                &timer_str,
                                0.0,
                                egui::TextFormat {
                                    font_id: FontId::monospace(13.0),
                                    color: timer_col,
                                    ..Default::default()
                                },
                            );
                            let galley = ui.fonts(|f| f.layout_job(job));
                            ui.painter().galley(
                                Pos2::new(
                                    pill_rect.center().x - galley.size().x * 0.5,
                                    pill_rect.center().y - galley.size().y * 0.5,
                                ),
                                galley,
                                Color32::WHITE,
                            );
                        }

                        ui.add_space(10.0);

                        if has_err {
                            let dock_w = 216.0_f32;
                            let (dock_rect, _) =
                                ui.allocate_exact_size(Vec2::new(dock_w, 40.0), Sense::hover());
                            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(dock_rect), |ui| {
                                ui.horizontal_centered(|ui| {
                                    ui.spacing_mut().item_spacing.x = 12.0;
                                    let retry_btn = egui::Button::new(
                                        RichText::new(format!("{} Gọi lại", lucide::PHONE_CALL))
                                            .size(12.8)
                                            .color(Color32::WHITE)
                                            .strong(),
                                    )
                                    .fill(pal.primary)
                                    .rounding(Rounding::same(18.0))
                                    .min_size(Vec2::new(104.0, 36.0));
                                    if ui
                                        .add(retry_btn)
                                        .on_hover_cursor(CursorIcon::PointingHand)
                                        .clicked()
                                    {
                                        retry_clicked = true;
                                    }

                                    let close_btn = egui::Button::new(
                                        RichText::new(format!("{} Đóng", lucide::X))
                                            .size(12.8)
                                            .color(Color32::from_rgb(226, 232, 240))
                                            .strong(),
                                    )
                                    .fill(Color32::from_rgb(30, 41, 59))
                                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(51, 65, 85)))
                                    .rounding(Rounding::same(18.0))
                                    .min_size(Vec2::new(100.0, 36.0));
                                    if ui
                                        .add(close_btn)
                                        .on_hover_cursor(CursorIcon::PointingHand)
                                        .clicked()
                                    {
                                        hangup_clicked = true;
                                    }
                                });
                            });
                        } else if call.is_incoming_ringing {
                            let can_quick_reply = !call.is_group
                                && self.settings.quick_reply_enabled
                                && !self.settings.quick_reply_items.is_empty();
                            if can_quick_reply && call.quick_reply_popover_open {
                                let mut picked_tpl: Option<String> = None;
                                egui::Frame::none()
                                    .fill(Color32::from_rgb(17, 24, 39))
                                    .rounding(Rounding::same(10.0))
                                    .stroke(Stroke::new(1.0_f32, pal.border))
                                    .inner_margin(Margin::symmetric(10.0, 8.0))
                                    .show(ui, |ui| {
                                        ui.set_max_width(340.0);
                                        ui.label(
                                            RichText::new("Chọn tin nhắn để từ chối & gửi ngay:")
                                                .size(11.5)
                                                .color(pal.text_muted),
                                        );
                                        ui.add_space(4.0);
                                        for tpl in &self.settings.quick_reply_items {
                                            let btn = egui::Button::new(
                                                RichText::new(tpl.as_str())
                                                    .size(12.5)
                                                    .color(pal.text_primary),
                                            )
                                            .fill(Color32::from_rgb(30, 41, 59))
                                            .rounding(Rounding::same(6.0))
                                            .min_size(Vec2::new(320.0, 28.0));
                                            if ui
                                                .add(btn)
                                                .on_hover_cursor(CursorIcon::PointingHand)
                                                .clicked()
                                            {
                                                picked_tpl = Some(tpl.clone());
                                            }
                                            ui.add_space(2.0);
                                        }
                                    });
                                ui.add_space(6.0);
                                if let Some(tpl) = picked_tpl {
                                    if let Some(tx) = WORKER_TX.get() {
                                        let _ = tx.send(WorkerCmd::AnswerCall {
                                            accept: false,
                                            cam_start_off: false,
                                        });
                                        let _ = tx.send(WorkerCmd::SendMessage {
                                            to_id: call.partner_id.clone(),
                                            text: tpl,
                                            is_group: false,
                                        });
                                    }
                                    self.show_toast("Đã từ chối và gửi phản hồi nhanh");
                                    self.active_call = None;
                                }
                            }

                            let n_btns = 2
                                + usize::from(call.is_video)
                                + usize::from(can_quick_reply);
                            let dock_w = match n_btns {
                                4 => 320.0_f32,
                                3 => 248.0_f32,
                                _ => 156.0_f32,
                            };
                            let (dock_rect, _) =
                                ui.allocate_exact_size(Vec2::new(dock_w, 74.0), Sense::hover());
                            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(dock_rect), |ui| {
                                ui.horizontal_centered(|ui| {
                                    ui.spacing_mut().item_spacing.x = match n_btns {
                                        4 => 22.0,
                                        3 => 28.0,
                                        _ => 44.0,
                                    };
                                    ui.vertical_centered(|ui| {
                                        let (dec_r, dec_resp) = ui.allocate_exact_size(
                                            Vec2::splat(52.0),
                                            Sense::click(),
                                        );
                                        ui.painter().circle_filled(
                                            dec_r.center(),
                                            25.0,
                                            pal.danger,
                                        );
                                        draw_lucide_icon(
                                            ui.painter(),
                                            dec_r.center(),
                                            lucide::PHONE_OFF,
                                            20.0,
                                            Color32::WHITE,
                                        );
                                        if dec_resp
                                            .on_hover_cursor(CursorIcon::PointingHand)
                                            .on_hover_text("Từ chối cuộc gọi (Esc)")
                                            .clicked()
                                            || vp_ctx.input(|i| i.key_pressed(Key::Escape))
                                        {
                                            if let Some(tx) = WORKER_TX.get() {
                                                let _ = tx.send(WorkerCmd::AnswerCall {
                                                    accept: false,
                                                    cam_start_off: false,
                                                });
                                            }
                                            self.active_call = None;
                                        }
                                        ui.label(
                                            RichText::new("Từ chối")
                                                .size(11.0)
                                                .color(pal.text_secondary),
                                        );
                                    });

                                    if can_quick_reply {
                                        ui.vertical_centered(|ui| {
                                            let (qr_r, qr_resp) = ui.allocate_exact_size(
                                                Vec2::splat(52.0),
                                                Sense::click(),
                                            );
                                            let qr_bg = if call.quick_reply_popover_open {
                                                pal.primary.linear_multiply(0.38)
                                            } else if qr_resp.hovered() {
                                                Color32::from_rgb(51, 65, 85)
                                            } else {
                                                Color32::from_rgb(30, 41, 59)
                                            };
                                            ui.painter().circle_filled(qr_r.center(), 25.0, qr_bg);
                                            ui.painter().circle_stroke(
                                                qr_r.center(),
                                                25.0,
                                                Stroke::new(1.2_f32, pal.border),
                                            );
                                            draw_lucide_icon(
                                                ui.painter(),
                                                qr_r.center(),
                                                lucide::MESSAGE_SQUARE,
                                                19.0,
                                                Color32::WHITE,
                                            );
                                            if qr_resp
                                                .on_hover_cursor(CursorIcon::PointingHand)
                                                .on_hover_text("Từ chối & gửi tin nhắn phản hồi nhanh")
                                                .clicked()
                                            {
                                                call.quick_reply_popover_open =
                                                    !call.quick_reply_popover_open;
                                            }
                                            ui.label(
                                                RichText::new("Phản hồi")
                                                    .size(11.0)
                                                    .color(pal.text_primary),
                                            );
                                        });
                                    }

                                    if call.is_video {
                                        ui.vertical_centered(|ui| {
                                            let (nc_r, nc_resp) = ui.allocate_exact_size(
                                                Vec2::splat(52.0),
                                                Sense::click(),
                                            );
                                            ui.painter().circle_filled(
                                                nc_r.center(),
                                                25.0,
                                                Color32::from_rgb(51, 65, 85),
                                            );
                                            ui.painter().circle_stroke(
                                                nc_r.center(),
                                                25.0,
                                                Stroke::new(1.2_f32, pal.primary_hover),
                                            );
                                            draw_lucide_icon(
                                                ui.painter(),
                                                nc_r.center(),
                                                lucide::VIDEO_OFF,
                                                19.5,
                                                Color32::WHITE,
                                            );
                                            if nc_resp
                                                .on_hover_cursor(CursorIcon::PointingHand)
                                                .on_hover_text("Trả lời không mở camera")
                                                .clicked()
                                            {
                                                call.is_incoming_ringing = false;
                                                call.cam_enabled = false;
                                                call.state_label = "Đang kết nối cuộc gọi…".into();
                                                if let Some(tx) = WORKER_TX.get() {
                                                    let _ = tx.send(WorkerCmd::AnswerCall {
                                                        accept: true,
                                                        cam_start_off: true,
                                                    });
                                                }
                                            }
                                            ui.label(
                                                RichText::new("Tắt sẵn cam")
                                                    .size(11.0)
                                                    .color(pal.text_primary),
                                            );
                                        });
                                    }

                                    ui.vertical_centered(|ui| {
                                        let (acc_r, acc_resp) = ui.allocate_exact_size(
                                            Vec2::splat(52.0),
                                            Sense::click(),
                                        );
                                        ui.painter().circle_filled(
                                            acc_r.center(),
                                            25.0,
                                            pal.accent_online,
                                        );
                                        draw_lucide_icon(
                                            ui.painter(),
                                            acc_r.center(),
                                            if call.is_video {
                                                lucide::VIDEO
                                            } else {
                                                lucide::PHONE_CALL
                                            },
                                            20.0,
                                            Color32::WHITE,
                                        );
                                        if acc_resp
                                            .on_hover_cursor(CursorIcon::PointingHand)
                                            .on_hover_text("Nghe máy (Enter)")
                                            .clicked()
                                            || vp_ctx.input(|i| i.key_pressed(Key::Enter))
                                        {
                                            call.is_incoming_ringing = false;
                                            call.state_label = "Đang kết nối cuộc gọi…".into();
                                            let cam_start_off = if call.is_video {
                                                let can_cam = self.probe_local_camera_readiness(true)
                                                    == crate::gui::CameraReadiness::Ready;
                                                call.cam_enabled = can_cam;
                                                !can_cam
                                            } else {
                                                call.cam_enabled = false;
                                                false
                                            };
                                            if let Some(tx) = WORKER_TX.get() {
                                                let _ = tx.send(WorkerCmd::AnswerCall {
                                                    accept: true,
                                                    cam_start_off,
                                                });
                                            }
                                        }
                                        ui.label(
                                            RichText::new(if call.is_video {
                                                "Bật cam"
                                            } else {
                                                "Nghe máy"
                                            })
                                            .size(11.0)
                                            .color(pal.accent_online),
                                        );
                                    });
                                });
                            });
                        } else {
                            let is_multi_dock = call.is_group
                                || self.sticker_textures.contains_key("call_remote_video_1");
                            let dock_w = if call.is_group {
                                320.0_f32
                            } else if is_multi_dock {
                                260.0_f32
                            } else {
                                196.0_f32
                            };
                            let (dock_rect, _) =
                                ui.allocate_exact_size(Vec2::new(dock_w, 58.0), Sense::hover());
                            ui.allocate_new_ui(egui::UiBuilder::new().max_rect(dock_rect), |ui| {
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    ui.spacing_mut().item_spacing.x = 20.0;

                                    let (mic_r, mic_resp) =
                                        ui.allocate_exact_size(Vec2::splat(48.0), Sense::click());
                                    let mic_bg = if call.mic_muted {
                                        pal.warning.linear_multiply(0.28)
                                    } else if mic_resp.hovered() {
                                        Color32::from_rgb(51, 65, 85)
                                    } else {
                                        Color32::from_rgb(30, 41, 59)
                                    };
                                    ui.painter().circle_filled(mic_r.center(), 23.0, mic_bg);
                                    ui.painter().circle_stroke(
                                        mic_r.center(),
                                        23.0,
                                        Stroke::new(
                                            1.0_f32,
                                            if call.mic_muted {
                                                pal.warning
                                            } else {
                                                Color32::from_rgb(71, 85, 105)
                                            },
                                        ),
                                    );
                                    draw_lucide_icon(
                                        ui.painter(),
                                        mic_r.center(),
                                        if call.mic_muted {
                                            lucide::MIC_OFF
                                        } else {
                                            lucide::MIC
                                        },
                                        18.5,
                                        if call.mic_muted {
                                            pal.warning
                                        } else {
                                            Color32::WHITE
                                        },
                                    );
                                    if mic_resp
                                        .on_hover_cursor(CursorIcon::PointingHand)
                                        .on_hover_text(if call.mic_muted {
                                            "Bật Mic"
                                        } else {
                                            "Tắt Mic"
                                        })
                                        .clicked()
                                    {
                                        call.mic_muted = !call.mic_muted;
                                        if let Some(tx) = WORKER_TX.get() {
                                            let _ = tx.send(WorkerCmd::SetCallMediaState {
                                                is_on_mic: !call.mic_muted,
                                                is_on_cam: call.cam_enabled,
                                            });
                                        }
                                    }

                                    // 2) Prominent Circular Red Hangup Button (dead-center of window)
                                    let (end_r, end_resp) =
                                        ui.allocate_exact_size(Vec2::splat(56.0), Sense::click());
                                    ui.painter().circle_filled(
                                        end_r.center(),
                                        27.0,
                                        if end_resp.hovered() {
                                            Color32::from_rgb(220, 38, 38)
                                        } else {
                                            pal.danger
                                        },
                                    );
                                    draw_lucide_icon(
                                        ui.painter(),
                                        end_r.center(),
                                        lucide::PHONE_OFF,
                                        21.0,
                                        Color32::WHITE,
                                    );
                                    if end_resp
                                        .on_hover_cursor(CursorIcon::PointingHand)
                                        .on_hover_text("Kết thúc cuộc gọi")
                                        .clicked()
                                    {
                                        hangup_clicked = true;
                                    }

                                    let (cam_r, cam_resp) =
                                        ui.allocate_exact_size(Vec2::splat(48.0), Sense::click());
                                    let cam_bg = if call.cam_enabled {
                                        pal.primary.linear_multiply(0.32)
                                    } else if cam_resp.hovered() {
                                        Color32::from_rgb(51, 65, 85)
                                    } else {
                                        Color32::from_rgb(30, 41, 59)
                                    };
                                    ui.painter().circle_filled(cam_r.center(), 23.0, cam_bg);
                                    ui.painter().circle_stroke(
                                        cam_r.center(),
                                        23.0,
                                        Stroke::new(
                                            1.0_f32,
                                            if call.cam_enabled {
                                                pal.primary_hover
                                            } else {
                                                Color32::from_rgb(71, 85, 105)
                                            },
                                        ),
                                    );
                                    draw_lucide_icon(
                                        ui.painter(),
                                        cam_r.center(),
                                        if call.cam_enabled {
                                            lucide::VIDEO
                                        } else {
                                            lucide::VIDEO_OFF
                                        },
                                        18.5,
                                        Color32::WHITE,
                                    );
                                    if cam_resp
                                        .on_hover_cursor(CursorIcon::PointingHand)
                                        .on_hover_text(if call.cam_enabled {
                                            "Tắt Camera"
                                        } else {
                                            "Bật Camera"
                                        })
                                        .clicked()
                                    {
                                        let prev_cam = call.cam_enabled;
                                        if !call.cam_enabled {
                                            let readiness = self.probe_local_camera_readiness(false);
                                            let (next_cam, _) = crate::gui::next_camera_toggle_state(
                                                call.cam_enabled,
                                                readiness,
                                            );
                                            if next_cam {
                                                call.cam_enabled = true;
                                                call.is_video = true;
                                            }
                                        } else {
                                            call.cam_enabled = false;
                                            crate::gui::remove_cached_texture(
                                                &mut self.sticker_textures,
                                                &mut self.texture_lru,
                                                &mut self.last_frame_textures,
                                                "call_local_video",
                                            );
                                        }
                                        if call.cam_enabled != prev_cam {
                                            if let Some(tx) = WORKER_TX.get() {
                                                let _ = tx.send(WorkerCmd::SetCallMediaState {
                                                    is_on_mic: !call.mic_muted,
                                                    is_on_cam: call.cam_enabled,
                                                });
                                            }
                                        }
                                    }
                                    if is_multi_dock {
                                        let (lay_r, lay_resp) =
                                            ui.allocate_exact_size(Vec2::splat(42.0), Sense::click());
                                        let lay_bg = if call.speaker_view {
                                            pal.primary.linear_multiply(0.32)
                                        } else if lay_resp.hovered() {
                                            Color32::from_rgb(51, 65, 85)
                                        } else {
                                            Color32::from_rgb(30, 41, 59)
                                        };
                                        ui.painter().circle_filled(lay_r.center(), 20.0, lay_bg);
                                        ui.painter().circle_stroke(
                                            lay_r.center(),
                                            20.0,
                                            Stroke::new(1.0_f32, pal.border),
                                        );
                                        draw_lucide_icon(
                                            ui.painter(),
                                            lay_r.center(),
                                            lucide::PANEL_RIGHT,
                                            16.5,
                                            Color32::WHITE,
                                        );
                                        if lay_resp
                                            .on_hover_cursor(CursorIcon::PointingHand)
                                            .on_hover_text(if call.speaker_view {
                                                "Chế độ Người nói (Bấm để chuyển sang Lưới Gallery)"
                                            } else {
                                                "Chế độ Lưới Gallery (Bấm để chuyển sang Người nói)"
                                            })
                                            .clicked()
                                        {
                                            call.speaker_view = !call.speaker_view;
                                        }
                                    }

                                    if call.is_group {
                                        let (mem_r, mem_resp) =
                                            ui.allocate_exact_size(Vec2::splat(42.0), Sense::click());
                                        let mem_bg = if call.members_popover_open {
                                            pal.primary.linear_multiply(0.35)
                                        } else if mem_resp.hovered() {
                                            Color32::from_rgb(51, 65, 85)
                                        } else {
                                            Color32::from_rgb(30, 41, 59)
                                        };
                                        ui.painter().circle_filled(mem_r.center(), 20.0, mem_bg);
                                        ui.painter().circle_stroke(
                                            mem_r.center(),
                                            20.0,
                                            Stroke::new(1.0_f32, pal.border),
                                        );
                                        ui.painter().text(
                                            mem_r.center(),
                                            egui::Align2::CENTER_CENTER,
                                            "👥",
                                            FontId::proportional(15.0),
                                            Color32::WHITE,
                                        );
                                        let cnt_pos = Pos2::new(mem_r.right() - 6.0, mem_r.top() + 6.0);
                                        ui.painter().circle_filled(cnt_pos, 8.5, pal.primary);
                                        ui.painter().text(
                                            cnt_pos,
                                            egui::Align2::CENTER_CENTER,
                                            group_remotes.len().to_string(),
                                            FontId::proportional(9.5),
                                            Color32::WHITE,
                                        );
                                        if mem_resp
                                            .on_hover_cursor(CursorIcon::PointingHand)
                                            .on_hover_text(format!(
                                                "Thành viên cuộc gọi Zavi ({}) & Mời thêm",
                                                group_remotes.len()
                                            ))
                                            .clicked()
                                        {
                                            call.members_popover_open = !call.members_popover_open;
                                        }
                                    }
                                });
                            });

                            // Live Mic Level Bar + Quick Gain Slider + Stage Pagination under dock
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                let lvl = (crate::media::mic_level_permille() as f32 / 1000.0).clamp(0.0, 1.0);
                                let (bar_r, _) = ui.allocate_exact_size(Vec2::new(76.0, 5.0), Sense::hover());
                                ui.painter().rect_filled(bar_r, Rounding::same(2.5), Color32::from_rgb(30, 41, 59));
                                if !call.mic_muted && lvl > 0.005 {
                                    let fw = (bar_r.width() * lvl).max(3.0);
                                    let fcol = if lvl > 0.85 {
                                        pal.danger
                                    } else if lvl > 0.6 {
                                        pal.warning
                                    } else {
                                        pal.accent_online
                                    };
                                    ui.painter().rect_filled(
                                        Rect::from_min_size(bar_r.min, Vec2::new(fw, bar_r.height())),
                                        Rounding::same(2.5),
                                        fcol,
                                    );
                                }
                                let mut g = self.settings.mic_gain_percent;
                                if ui
                                    .add_sized(
                                        [92.0, 16.0],
                                        egui::Slider::new(&mut g, 0..=200)
                                            .show_value(true)
                                            .suffix("%"),
                                    )
                                    .on_hover_text("Độ nhạy Micro (0% – 200%)")
                                    .changed()
                                {
                                    self.settings.mic_gain_percent = g;
                                    crate::media::set_mic_gain_percent(g);
                                    self.settings.save();
                                }

                                let per_page = compute_call_per_page((vp_w - 64.0).max(280.0));
                                let total_pages = group_remotes.len().div_ceil(per_page).max(1);
                                if total_pages > 1 {
                                    ui.add_space(10.0);
                                    if ui
                                        .add_enabled(
                                            call.call_page > 0,
                                            egui::Button::new(
                                                RichText::new("‹").size(13.0).color(pal.text_primary),
                                            )
                                            .min_size(Vec2::new(22.0, 18.0)),
                                        )
                                        .on_hover_text("Trang trước")
                                        .clicked()
                                    {
                                        call.call_page = call.call_page.saturating_sub(1);
                                    }
                                    ui.label(
                                        RichText::new(format!(
                                            "{}/{}",
                                            (call.call_page + 1).min(total_pages),
                                            total_pages
                                        ))
                                        .size(11.5)
                                        .color(pal.text_secondary),
                                    );
                                    if ui
                                        .add_enabled(
                                            call.call_page + 1 < total_pages,
                                            egui::Button::new(
                                                RichText::new("›").size(13.0).color(pal.text_primary),
                                            )
                                            .min_size(Vec2::new(22.0, 18.0)),
                                        )
                                        .on_hover_text("Trang sau")
                                        .clicked()
                                    {
                                        call.call_page = (call.call_page + 1).min(total_pages - 1);
                                    }
                                }
                            });
                        }
                    });
                });

            if call.is_group && call.members_popover_open {
                let mut popover_open = call.members_popover_open;
                let mut invited_member: Option<(String, String)> = None;
                egui::Window::new(format!(
                    "Thành viên cuộc gọi ({})",
                    group_remotes.len()
                ))
                .id(Id::new("group_call_members_popover"))
                .open(&mut popover_open)
                .collapsible(false)
                .resizable(false)
                .default_width(300.0)
                .anchor(egui::Align2::RIGHT_BOTTOM, Vec2::new(-20.0, -110.0))
                .show(vp_ctx, |ui| {
                    ui.label(
                        RichText::new("Đang trong cuộc gọi")
                            .size(11.5)
                            .color(pal.text_muted)
                            .strong(),
                    );
                    ui.add_space(4.0);
                    egui::ScrollArea::vertical()
                        .id_salt("group_call_in_call_scroll")
                        .max_height(130.0)
                        .show(ui, |ui| {
                            for (p_name, p_ava) in &group_remotes {
                                ui.horizontal(|ui| {
                                    let (av_r, _) = ui.allocate_exact_size(
                                        Vec2::splat(26.0),
                                        Sense::hover(),
                                    );
                                    paint_user_avatar(
                                        ui.painter(),
                                        av_r.center(),
                                        12.0,
                                        p_name,
                                        false,
                                        p_ava.as_deref(),
                                        &self.sticker_textures,
                                        &mut self.loading_stickers,
                                    );
                                    ui.label(
                                        RichText::new(p_name.as_str())
                                            .size(12.5)
                                            .color(pal.text_primary),
                                    );
                                });
                                ui.add_space(2.0);
                            }
                        });

                    ui.separator();
                    ui.label(
                        RichText::new("Mời thêm thành viên nhóm")
                            .size(11.5)
                            .color(pal.text_muted)
                            .strong(),
                    );
                    ui.add_space(4.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut call.invite_search_query)
                            .hint_text("Tìm tên thành viên…")
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(4.0);

                    let q_fold = call.invite_search_query.trim().to_lowercase();
                    let active_names: Vec<String> =
                        group_remotes.iter().map(|(n, _)| n.clone()).collect();
                    let members_list = self
                        .group_members_map
                        .get(&call.partner_id)
                        .cloned()
                        .unwrap_or_default();

                    egui::ScrollArea::vertical()
                        .id_salt("group_call_invite_scroll")
                        .max_height(160.0)
                        .show(ui, |ui| {
                            let mut any_shown = false;
                            for m in &members_list {
                                if m.id == self.user_uin
                                    || active_names.iter().any(|n| n == &m.name)
                                {
                                    continue;
                                }
                                if !q_fold.is_empty() && !m.name.to_lowercase().contains(&q_fold) {
                                    continue;
                                }
                                any_shown = true;
                                ui.horizontal(|ui| {
                                    let (av_r, _) = ui.allocate_exact_size(
                                        Vec2::splat(26.0),
                                        Sense::hover(),
                                    );
                                    paint_user_avatar(
                                        ui.painter(),
                                        av_r.center(),
                                        12.0,
                                        &m.name,
                                        false,
                                        m.avatar.as_deref(),
                                        &self.sticker_textures,
                                        &mut self.loading_stickers,
                                    );
                                    ui.label(
                                        RichText::new(truncate_chars(&m.name, 20))
                                            .size(12.5)
                                            .color(pal.text_primary),
                                    );
                                    ui.with_layout(
                                        Layout::right_to_left(Align::Center),
                                        |ui| {
                                            let btn = egui::Button::new(
                                                RichText::new("Mời gọi")
                                                    .size(11.5)
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(pal.primary)
                                            .rounding(Rounding::same(5.0));
                                            if ui
                                                .add(btn)
                                                .on_hover_cursor(CursorIcon::PointingHand)
                                                .clicked()
                                            {
                                                invited_member =
                                                    Some((m.id.clone(), m.name.clone()));
                                            }
                                        },
                                    );
                                });
                                ui.add_space(2.0);
                            }
                            if !any_shown {
                                ui.label(
                                    RichText::new("Không còn thành viên nào phù hợp")
                                        .size(11.5)
                                        .color(pal.text_muted),
                                );
                            }
                        });
                });
                call.members_popover_open = popover_open;
                if let Some((uid, uname)) = invited_member {
                    if let Some(tx) = WORKER_TX.get() {
                        let _ = tx.send(WorkerCmd::InviteGroupCallMembers {
                            user_ids: vec![uid],
                        });
                    }
                    if !call.partner_name.contains(&uname) {
                        call.partner_name = format!("{}, {}", call.partner_name, uname);
                    }
                    self.show_toast(format!("Đã gửi lời mời gọi nhóm tới {uname}"));
                }
            }

            // 3. CENTRAL VIDEO / AVATAR STAGE PANEL (uses exact remaining height between top & bottom panels)
            egui::CentralPanel::default()
                .frame(
                    egui::Frame::none()
                        .fill(pal.bg_sidebar)
                        .inner_margin(Margin::symmetric(20.0, 8.0)),
                )
                .show(vp_ctx, |ui| {
                    let stage_avail_w = (vp_w - 40.0).max(280.0);
                    let stage_avail_h = ui.available_height().max(180.0);
                    ui.set_max_width(stage_avail_w);

                    ui.vertical_centered(|ui| {
                        if is_video_stage {
                            let (stage_rect, _) = ui.allocate_exact_size(
                                Vec2::new(stage_avail_w, stage_avail_h),
                                Sense::hover(),
                            );
                            let painter = ui.painter();
                            painter.rect_filled(
                                stage_rect,
                                Rounding::same(16.0),
                                Color32::from_rgb(15, 20, 30),
                            );
                            painter.rect_stroke(
                                stage_rect,
                                Rounding::same(16.0),
                                Stroke::new(1.0_f32, pal.border),
                            );

                            let is_multi_stage =
                                call.is_group || self.sticker_textures.contains_key("call_remote_video_1");
                            if is_multi_stage {
                                let inner = stage_rect.shrink(12.0);
                                let per_page = compute_call_per_page(inner.width());
                                let total_pages = group_remotes.len().div_ceil(per_page).max(1);
                                if call.call_page >= total_pages {
                                    call.call_page = total_pages - 1;
                                }
                                let page_start = call.call_page * per_page;
                                let page_end = (page_start + per_page).min(group_remotes.len());
                                let page_remotes = &group_remotes[page_start..page_end];
                                let n_tiles = page_remotes.len().clamp(1, 6);
                                let gap = 10.0_f32;
                                let mut aspects = Vec::with_capacity(n_tiles);
                                for idx in 0..n_tiles {
                                    let global_idx = page_start + idx;
                                    let tk = if global_idx == 0 {
                                        "call_local_video".to_string()
                                    } else if global_idx == 1 {
                                        "call_remote_video".to_string()
                                    } else {
                                        format!("call_remote_video_{}", global_idx - 1)
                                    };
                                    let a = self
                                        .sticker_textures
                                        .get(&tk)
                                        .map(|t| {
                                            let s = t.size_vec2();
                                            if s.y > 0.0 { s.x / s.y } else { 16.0 / 9.0 }
                                        })
                                        .unwrap_or(16.0 / 9.0);
                                    aspects.push(a);
                                }
                                let tile_rects: Vec<Rect> = if call.speaker_view && n_tiles >= 2 {
                                    let (main_r, strip_rs) = compute_call_speaker_layout(
                                        n_tiles - 1,
                                        inner,
                                        gap,
                                        16.0 / 9.0,
                                    );
                                    let pinned = call.pinned_tile_idx.min(n_tiles - 1);
                                    let mut out = vec![Rect::NOTHING; n_tiles];
                                    out[pinned] = main_r;
                                    let mut s_i = 0;
                                    for i in 0..n_tiles {
                                        if i == pinned {
                                            continue;
                                        }
                                        if let Some(sr) = strip_rs.get(s_i).copied() {
                                            out[i] = sr;
                                        }
                                        s_i += 1;
                                    }
                                    out
                                } else if n_tiles <= 2 {
                                    compute_call_fit_aspects(&aspects, inner, gap)
                                } else {
                                    compute_call_gallery_tiles(n_tiles, inner, gap, 16.0 / 9.0)
                                };
                                let remote_speaking = crate::media::is_remote_speaking();
                                let local_speaking =
                                    !call.mic_muted && crate::media::mic_level_permille() > 45;

                                for idx in 0..n_tiles {
                                    let Some(tile_rect) = tile_rects
                                        .get(idx)
                                        .copied()
                                        .filter(|r| *r != Rect::NOTHING && r.is_positive())
                                    else {
                                        continue;
                                    };
                                    let global_idx = page_start + idx;
                                    let is_self_tile = global_idx == 0;
                                    let tile_resp = ui.interact(
                                        tile_rect,
                                        Id::new(("call_group_tile", global_idx)),
                                        Sense::click(),
                                    );
                                    if tile_resp
                                        .on_hover_cursor(CursorIcon::PointingHand)
                                        .on_hover_text("Bấm để ghim người này lên khung chính (Speaker View)")
                                        .clicked()
                                    {
                                        call.pinned_tile_idx = idx;
                                        call.speaker_view = true;
                                    }
                                    painter.rect_filled(
                                        tile_rect,
                                        Rounding::same(14.0),
                                        Color32::from_rgb(10, 14, 22),
                                    );
                                    let is_active_speaker = if is_self_tile {
                                        local_speaking
                                    } else {
                                        global_idx == 1 && remote_speaking
                                    };
                                    painter.rect_stroke(
                                        tile_rect,
                                        Rounding::same(14.0),
                                        Stroke::new(
                                            if is_active_speaker { 2.4_f32 } else { 1.0_f32 },
                                            if is_active_speaker {
                                                pal.accent_online
                                            } else {
                                                pal.border
                                            },
                                        ),
                                    );

                                    let tex_key = if is_self_tile {
                                        "call_local_video".to_string()
                                    } else if global_idx == 1 {
                                        "call_remote_video".to_string()
                                    } else {
                                        format!("call_remote_video_{}", global_idx - 1)
                                    };
                                    let (ref p_name, ref p_ava) = page_remotes[idx];
                                    let show_tex = (!is_self_tile || call.cam_enabled)
                                        && self.sticker_textures.contains_key(&tex_key);
                                    let has_vid = if show_tex {
                                        if let Some(vtex) = self.sticker_textures.get(&tex_key) {
                                            crate::gui::mark_texture_used(&tex_key);
                                            let t_inner = tile_rect.shrink(6.0);
                                            let tex_size = vtex.size_vec2();
                                            let tex_aspect = if tex_size.y > 0.0 {
                                                tex_size.x / tex_size.y
                                            } else {
                                                4.0 / 3.0
                                            };
                                            let box_aspect =
                                                t_inner.width() / t_inner.height().max(1.0);
                                            let draw_size = if box_aspect > tex_aspect {
                                                Vec2::new(
                                                    t_inner.height() * tex_aspect,
                                                    t_inner.height(),
                                                )
                                            } else {
                                                Vec2::new(
                                                    t_inner.width(),
                                                    t_inner.width() / tex_aspect,
                                                )
                                            };
                                            let draw_rect =
                                                Rect::from_center_size(t_inner.center(), draw_size);
                                            painter.image(
                                                vtex.id(),
                                                draw_rect,
                                                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                                Color32::WHITE,
                                            );
                                            true
                                        } else {
                                            false
                                        }
                                    } else {
                                        let center = Pos2::new(
                                            tile_rect.center().x,
                                            tile_rect.center().y - 16.0,
                                        );
                                        let pulse = ((elapsed_f * 2.6 + idx as f32).sin() * 0.5
                                            + 0.5)
                                            .clamp(0.0, 1.0);
                                        painter.circle_filled(
                                            center,
                                            40.0 + pulse * 5.0,
                                            pal.primary.linear_multiply(0.12),
                                        );
                                        painter.circle_stroke(
                                            center,
                                            37.0,
                                            Stroke::new(
                                                1.6_f32,
                                                pal.primary_hover.linear_multiply(0.8),
                                            ),
                                        );
                                        paint_user_avatar(
                                            painter,
                                            center,
                                            34.0,
                                            p_name,
                                            false,
                                            p_ava.as_deref(),
                                            &self.sticker_textures,
                                            &mut self.loading_stickers,
                                        );
                                        painter.text(
                                            Pos2::new(tile_rect.center().x, center.y + 52.0),
                                            egui::Align2::CENTER_CENTER,
                                            p_name,
                                            FontId::proportional(15.5),
                                            pal.text_primary,
                                        );
                                        let sub_status = if is_self_tile {
                                            "Trong cuộc gọi"
                                        } else {
                                            &call.state_label
                                        };
                                        painter.text(
                                            Pos2::new(tile_rect.center().x, center.y + 72.0),
                                            egui::Align2::CENTER_CENTER,
                                            sub_status,
                                            FontId::proportional(11.5),
                                            if is_self_tile {
                                                pal.accent_online
                                            } else {
                                                pal.text_muted
                                            },
                                        );
                                        false
                                    };

                                    // Participant Name Badge in bottom-left of tile
                                    let lbl_w = (p_name.chars().count() as f32 * 7.2 + 34.0)
                                        .clamp(76.0, (tile_rect.width() - 20.0).max(76.0));
                                    let tag_rect = Rect::from_min_size(
                                        Pos2::new(
                                            tile_rect.left() + 10.0,
                                            tile_rect.bottom() - 30.0,
                                        ),
                                        Vec2::new(lbl_w, 22.0),
                                    );
                                    painter.rect_filled(
                                        tag_rect,
                                        Rounding::same(11.0),
                                        Color32::from_rgba_unmultiplied(8, 11, 18, 195),
                                    );
                                    painter.circle_filled(
                                        Pos2::new(tag_rect.left() + 11.0, tag_rect.center().y),
                                        3.8,
                                        if has_vid {
                                            pal.accent_online
                                        } else {
                                            pal.warning
                                        },
                                    );
                                    painter.text(
                                        Pos2::new(tag_rect.left() + 20.0, tag_rect.center().y),
                                        egui::Align2::LEFT_CENTER,
                                        truncate_chars(p_name, 18),
                                        FontId::proportional(11.5),
                                        Color32::WHITE,
                                    );
                                }
                            } else if let Some(vtex) =
                                self.sticker_textures.get("call_remote_video")
                            {
                                crate::gui::mark_texture_used("call_remote_video");
                                let inner = stage_rect.shrink(10.0);
                                let tex_size = vtex.size_vec2();
                                let tex_aspect = if tex_size.y > 0.0 {
                                    tex_size.x / tex_size.y
                                } else {
                                    4.0 / 3.0
                                };
                                let box_aspect = inner.width() / inner.height().max(1.0);
                                let draw_size = if box_aspect > tex_aspect {
                                    Vec2::new(inner.height() * tex_aspect, inner.height())
                                } else {
                                    Vec2::new(inner.width(), inner.width() / tex_aspect)
                                };
                                let draw_rect =
                                    Rect::from_center_size(inner.center(), draw_size);
                                painter.rect_filled(
                                    draw_rect.expand(2.0),
                                    Rounding::same(12.0),
                                    Color32::from_rgb(8, 11, 18),
                                );
                                painter.image(
                                    vtex.id(),
                                    draw_rect,
                                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                    Color32::WHITE,
                                );
                                painter.rect_stroke(
                                    draw_rect.expand(1.0),
                                    Rounding::same(12.0),
                                    Stroke::new(
                                        1.2_f32,
                                        Color32::from_rgba_unmultiplied(148, 163, 184, 70),
                                    ),
                                );
                            } else {
                                let center = Pos2::new(
                                    stage_rect.center().x,
                                    stage_rect.center().y - 16.0,
                                );
                                let pulse =
                                    ((elapsed_f * 2.6).sin() * 0.5 + 0.5).clamp(0.0, 1.0);
                                painter.circle_filled(
                                    center,
                                    46.0 + pulse * 6.0,
                                    pal.primary.linear_multiply(0.12),
                                );
                                painter.circle_stroke(
                                    center,
                                    43.0,
                                    Stroke::new(1.8_f32, pal.primary_hover.linear_multiply(0.8)),
                                );
                                paint_user_avatar(
                                    painter,
                                    center,
                                    40.0,
                                    &call.partner_name,
                                    call.is_group,
                                    call_ava.as_deref(),
                                    &self.sticker_textures,
                                    &mut self.loading_stickers,
                                );
                                painter.text(
                                    Pos2::new(stage_rect.center().x, center.y + 58.0),
                                    egui::Align2::CENTER_CENTER,
                                    &call.partner_name,
                                    FontId::proportional(17.5),
                                    pal.text_primary,
                                );
                            }

                            // Local Camera Picture-in-Picture (PIP) preview in bottom-right corner (1:1 calls only; multi-stage renders self tile inside grid)
                            if !is_multi_stage {
                                let pip_w = 184.0_f32;
                                let pip_h = 138.0_f32;
                                let pip_rect = Rect::from_min_size(
                                    Pos2::new(
                                        stage_rect.right() - pip_w - 16.0,
                                        stage_rect.bottom() - pip_h - 16.0,
                                    ),
                                    Vec2::new(pip_w, pip_h),
                                );
                                painter.rect_filled(
                                    pip_rect,
                                    Rounding::same(12.0),
                                    pal.bg_elevated,
                                );
                                if call.cam_enabled {
                                    if let Some(ltex) = self.sticker_textures.get("call_local_video") {
                                        crate::gui::mark_texture_used("call_local_video");
                                        let inner_pip = pip_rect.shrink(2.0);
                                        let lsize = ltex.size_vec2();
                                        let laspect = if lsize.y > 0.0 {
                                            lsize.x / lsize.y
                                        } else {
                                            4.0 / 3.0
                                        };
                                        let paspect = inner_pip.width() / inner_pip.height().max(1.0);
                                        let uv = if laspect > paspect {
                                            let frac = paspect / laspect;
                                            let m = (1.0 - frac) * 0.5;
                                            Rect::from_min_max(Pos2::new(m, 0.0), Pos2::new(1.0 - m, 1.0))
                                        } else {
                                            let frac = laspect / paspect;
                                            let m = (1.0 - frac) * 0.5;
                                            Rect::from_min_max(Pos2::new(0.0, m), Pos2::new(1.0, 1.0 - m))
                                        };
                                        painter.image(
                                            ltex.id(),
                                            inner_pip,
                                            uv,
                                            Color32::WHITE,
                                        );
                                    } else {
                                        let self_disp = if self.user_name.is_empty() {
                                            "Tôi"
                                        } else {
                                            &self.user_name
                                        };
                                        paint_user_avatar(
                                            painter,
                                            Pos2::new(pip_rect.center().x, pip_rect.center().y - 10.0),
                                            20.0,
                                            self_disp,
                                            false,
                                            self.user_avatar.as_deref(),
                                            &self.sticker_textures,
                                            &mut self.loading_stickers,
                                        );
                                    }
                                } else {
                                    let self_disp = if self.user_name.is_empty() {
                                        "Tôi"
                                    } else {
                                        &self.user_name
                                    };
                                    paint_user_avatar(
                                        painter,
                                        Pos2::new(pip_rect.center().x, pip_rect.center().y - 10.0),
                                        20.0,
                                        self_disp,
                                        false,
                                        self.user_avatar.as_deref(),
                                        &self.sticker_textures,
                                        &mut self.loading_stickers,
                                    );
                                }
                                let pip_badge_rect = Rect::from_center_size(
                                    Pos2::new(pip_rect.center().x, pip_rect.bottom() - 14.0),
                                    Vec2::new(124.0, 20.0),
                                );
                                painter.rect_filled(
                                    pip_badge_rect,
                                    Rounding::same(10.0),
                                    Color32::from_rgba_unmultiplied(8, 11, 18, 185),
                                );
                                let pip_status = if call.cam_enabled {
                                    format!("{} Camera đang bật", lucide::VIDEO)
                                } else {
                                    format!("{} Camera đã tắt", lucide::VIDEO_OFF)
                                };
                                painter.text(
                                    pip_badge_rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    pip_status,
                                    FontId::proportional(10.5),
                                    if call.cam_enabled {
                                        pal.accent_online
                                    } else {
                                        pal.text_muted
                                    },
                                );
                                painter.rect_stroke(
                                    pip_rect,
                                    Rounding::same(12.0),
                                    Stroke::new(
                                        1.4_f32,
                                        if call.cam_enabled {
                                            pal.primary_hover
                                        } else {
                                            pal.border
                                        },
                                    ),
                                );
                            }
                        } else {
                            let top_pad = ((stage_avail_h - 150.0) * 0.45).max(16.0);
                            ui.add_space(top_pad);
                            let (av_rect, _) =
                                ui.allocate_exact_size(Vec2::splat(96.0), Sense::hover());
                            let center = av_rect.center();
                            let ring_col = if has_err {
                                pal.danger
                            } else if call.is_incoming_ringing {
                                pal.accent_online
                            } else {
                                pal.primary_hover
                            };
                            let pulse = ((elapsed_f * 2.6).sin() * 0.5 + 0.5).clamp(0.0, 1.0);
                            ui.painter().circle_filled(
                                center,
                                44.0 + pulse * 5.0,
                                ring_col.linear_multiply(0.10),
                            );
                            ui.painter().circle_stroke(
                                center,
                                42.0,
                                Stroke::new(1.8_f32, ring_col.linear_multiply(0.75)),
                            );
                            paint_user_avatar(
                                ui.painter(),
                                center,
                                38.0,
                                &call.partner_name,
                                call.is_group,
                                call_ava.as_deref(),
                                &self.sticker_textures,
                                &mut self.loading_stickers,
                            );

                            ui.add_space(12.0);
                            ui.label(
                                RichText::new(&call.partner_name)
                                    .size(18.5)
                                    .color(pal.text_primary)
                                    .strong(),
                            );
                        }
                    });
                });
        });

        if retry_clicked {
            crate::gui::clear_call_video_textures(
                &mut self.sticker_textures,
                &mut self.texture_lru,
                &mut self.last_frame_textures,
                false,
            );
            call.error_code = None;
            call.error_reason = None;
            call.started_at = std::time::Instant::now();
            call.cam_enabled = if call.is_video {
                self.probe_local_camera_readiness(true) == crate::gui::CameraReadiness::Ready
            } else {
                false
            };
            call.state_label = if call.is_video {
                "Đang kết nối cuộc gọi video…".into()
            } else {
                "Đang kết nối cuộc gọi thoại…".into()
            };
            if let Some(tx) = WORKER_TX.get() {
                let _ = tx.send(WorkerCmd::StartCall {
                    partner_id: call.partner_id.clone(),
                    partner_name: call.partner_name.clone(),
                    partner_avatar: None,
                    is_video: call.is_video,
                    is_group: call.is_group,
                });
            }
            self.active_call = Some(call);
        } else if hangup_clicked {
            self.active_call = None;
            crate::gui::clear_call_video_textures(
                &mut self.sticker_textures,
                &mut self.texture_lru,
                &mut self.last_frame_textures,
                true,
            );
            if let Some(tx) = WORKER_TX.get() {
                let _ = tx.send(WorkerCmd::EndCall);
            }
        } else if self.active_call.is_some() {
            self.active_call = Some(call);
        }
    }

    pub(super) fn render_doc_viewer_modal(&mut self, ctx: &egui::Context, pal: &ThemePalette) {
        let Some((msg_id, file_name, text)) = self.doc_viewer.clone() else {
            return;
        };
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.doc_viewer = None;
            return;
        }
        let ext = crate::chat::attachment_file_extension(&file_name);
        let is_sheet = crate::doc_preview::is_spreadsheet_ext(&ext);
        let search_id = egui::Id::new("doc_viewer_search").with(&msg_id);
        let sheet_id = egui::Id::new("doc_viewer_sheet").with(&msg_id);
        let mut query = ctx
            .data(|d| d.get_temp::<String>(search_id))
            .unwrap_or_default();
        let mut active_sheet = ctx
            .data(|d| d.get_temp::<usize>(sheet_id))
            .unwrap_or(0);

        let sheets = is_sheet.then(|| crate::doc_preview::parse_sheets_from_text(&text, &ext));
        if let Some(ref s) = sheets {
            active_sheet = active_sheet.min(s.len().saturating_sub(1));
        }

        let mut open = true;
        let mut close = false;
        let title = format!("📄 {}", truncate_chars(&file_name, 52));
        egui::Window::new(title)
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .default_width((ctx.screen_rect().width() * 0.72).clamp(420.0, 780.0))
            .default_height((ctx.screen_rect().height() * 0.76).clamp(340.0, 680.0))
            .frame(
                egui::Frame::window(&ctx.style())
                    .fill(pal.bg_elevated)
                    .rounding(Rounding::same(14.0))
                    .stroke(Stroke::new(1.2_f32, pal.primary))
                    .inner_margin(Margin::symmetric(16.0, 12.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let meta = if let Some(ref s) = sheets {
                        let rows = s.get(active_sheet).map(|sh| sh.rows.len()).unwrap_or(0);
                        format!("{} sheet · {} dòng · {} ký tự", s.len(), rows, text.chars().count())
                    } else {
                        format!("{} dòng · {} ký tự", text.lines().count(), text.chars().count())
                    };
                    ui.label(RichText::new(meta).size(11.5).color(pal.text_muted));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Sao chép").size(12.5).color(pal.primary),
                                )
                                .min_size(Vec2::new(88.0, 28.0)),
                            )
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .clicked()
                        {
                            ui.ctx().copy_text(text.clone());
                            self.show_toast("Đã sao chép nội dung xem trước.");
                        }
                        if !query.is_empty()
                            && ui
                                .add(egui::Button::new(
                                    RichText::new("✕").size(11.5).color(pal.text_muted),
                                ))
                                .on_hover_text("Xoá tìm kiếm")
                                .clicked()
                        {
                            query.clear();
                        }
                        ui.add(
                            egui::TextEdit::singleline(&mut query)
                                .hint_text("🔍 Tìm trong tài liệu…")
                                .desired_width(185.0),
                        );
                    });
                });

                if let Some(ref s) = sheets {
                    if s.len() > 1 {
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            for (idx, sheet) in s.iter().enumerate() {
                                let selected = idx == active_sheet;
                                if ui
                                    .selectable_label(
                                        selected,
                                        RichText::new(&sheet.name).size(12.0).color(if selected {
                                            pal.primary
                                        } else {
                                            pal.text_secondary
                                        }),
                                    )
                                    .clicked()
                                {
                                    active_sheet = idx;
                                }
                            }
                        });
                    }
                }

                ui.add_space(6.0);
                let body_max_h = (ui.available_height() - 42.0).max(160.0);
                let q_lower = query.trim().to_ascii_lowercase();

                if let Some(ref s) = sheets {
                    if let Some(sheet) = s.get(active_sheet) {
                        let col_count = sheet
                            .rows
                            .iter()
                            .map(|r| r.len())
                            .max()
                            .unwrap_or(0)
                            .min(crate::doc_preview::MAX_SHEET_COLS);
                        let matched: Vec<(usize, &Vec<String>)> = sheet
                            .rows
                            .iter()
                            .enumerate()
                            .filter(|(_, row)| {
                                q_lower.is_empty()
                                    || row
                                        .iter()
                                        .any(|c| c.to_ascii_lowercase().contains(&q_lower))
                            })
                            .collect();

                        egui::ScrollArea::both()
                            .max_height(body_max_h)
                            .auto_shrink([false; 2])
                            .show(ui, |ui| {
                                if matched.is_empty() {
                                    ui.label(
                                        RichText::new("Không có dòng nào khớp từ khoá.")
                                            .size(12.5)
                                            .color(pal.text_muted),
                                    );
                                    return;
                                }
                                egui::Grid::new(("doc_sheet_grid", &msg_id, active_sheet))
                                    .striped(true)
                                    .spacing([12.0, 4.0])
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new("#")
                                                .size(11.5)
                                                .strong()
                                                .color(pal.text_muted),
                                        );
                                        for col in 0..col_count {
                                            ui.label(
                                                RichText::new(Self::excel_col_label(col))
                                                    .size(11.5)
                                                    .strong()
                                                    .color(pal.primary),
                                            );
                                        }
                                        ui.end_row();

                                        for (row_idx, row) in matched {
                                            ui.label(
                                                RichText::new((row_idx + 1).to_string())
                                                    .size(11.5)
                                                    .color(pal.text_muted),
                                            );
                                            for col in 0..col_count {
                                                let cell = row
                                                    .get(col)
                                                    .map(String::as_str)
                                                    .unwrap_or("");
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(cell)
                                                            .size(12.5)
                                                            .color(pal.text_primary),
                                                    )
                                                    .selectable(true),
                                                );
                                            }
                                            ui.end_row();
                                        }
                                    });
                            });
                    } else {
                        ui.label(
                            RichText::new("Bảng tính không có dữ liệu.")
                                .size(12.5)
                                .color(pal.text_muted),
                        );
                    }
                } else {
                    egui::ScrollArea::vertical()
                        .max_height(body_max_h)
                        .auto_shrink([false; 2])
                        .show(ui, |ui| {
                            if q_lower.is_empty() {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&text).size(13.0).color(pal.text_primary),
                                    )
                                    .wrap()
                                    .selectable(true),
                                );
                            } else {
                                let matches: Vec<(usize, &str)> = text
                                    .lines()
                                    .enumerate()
                                    .filter(|(_, line)| {
                                        line.to_ascii_lowercase().contains(&q_lower)
                                    })
                                    .collect();
                                ui.label(
                                    RichText::new(format!("Tìm thấy {} dòng khớp:", matches.len()))
                                        .size(11.5)
                                        .color(pal.primary),
                                );
                                ui.add_space(4.0);
                                for (idx, line) in matches {
                                    ui.horizontal_top(|ui| {
                                        ui.label(
                                            RichText::new(format!("L{}", idx + 1))
                                                .size(11.5)
                                                .monospace()
                                                .color(pal.text_muted),
                                        );
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(line)
                                                    .size(13.0)
                                                    .color(pal.text_primary),
                                            )
                                            .wrap()
                                            .selectable(true),
                                        );
                                    });
                                }
                            }
                        });
                }

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("Đóng").size(12.5).color(pal.text_secondary),
                                )
                                .min_size(Vec2::new(92.0, 30.0)),
                            )
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .clicked()
                        {
                            close = true;
                        }
                    });
                });
            });

        ctx.data_mut(|d| {
            d.insert_temp(search_id, query);
            d.insert_temp(sheet_id, active_sheet);
        });
        if !open || close {
            self.doc_viewer = None;
        }
    }

    fn excel_col_label(mut idx: usize) -> String {
        let mut out = Vec::new();
        loop {
            out.push((b'A' + (idx % 26) as u8) as char);
            if idx < 26 {
                break;
            }
            idx = idx / 26 - 1;
        }
        out.into_iter().rev().collect()
    }

    pub(super) fn render_wipe_confirm(&mut self, ctx: &egui::Context, pal: &ThemePalette) {
        if !self.wipe_confirm_open {
            return;
        }
        let screen = ctx.screen_rect();
        let mut open = true;
        let mut confirm = false;
        let mut cancel = false;
        egui::Window::new("Xoá dữ liệu tin nhắn cục bộ")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size(Vec2::new(
                (screen.width() - 24.0).clamp(260.0, 380.0),
                (screen.height() - 32.0).clamp(150.0, 210.0),
            ))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(
                                    "Xoá zalo_history.db và threads_cache.json trên máy này. \
                                     Không thể hoàn tác, và tin nhắn cũ chỉ tải lại được từ đám mây Zalo.",
                                )
                                .size(12.5)
                                .color(pal.text_secondary),
                            )
                            .wrap(),
                        );
                        ui.add_space(4.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new("Phiên đăng nhập trong session.json giữ nguyên.")
                                    .size(12.0)
                                    .color(pal.text_muted),
                            )
                            .wrap(),
                        );
                        ui.add_space(12.0);
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .add_sized(
                                    [140.0, 30.0],
                                    egui::Button::new(
                                        RichText::new("Xoá dữ liệu")
                                            .size(12.5)
                                            .color(pal.danger_text)
                                            .strong(),
                                    )
                                    .fill(pal.danger.linear_multiply(0.12))
                                    .rounding(Rounding::same(7.0)),
                                )
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .clicked()
                            {
                                confirm = true;
                            }
                            if ui
                                .add_sized(
                                    [100.0, 30.0],
                                    egui::Button::new(
                                        RichText::new("Huỷ").size(12.5).color(pal.text_secondary),
                                    )
                                    .fill(pal.bg_input)
                                    .stroke(Stroke::new(1.0_f32, pal.border))
                                    .rounding(Rounding::same(7.0)),
                                )
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .clicked()
                            {
                                cancel = true;
                            }
                        });
                    });
            });
        if confirm {
            self.wipe_confirm_open = false;
            if let Some(tx) = WORKER_TX.get() {
                let _ = tx.send(WorkerCmd::WipeLocalData);
            }
        } else if cancel || !open {
            self.wipe_confirm_open = false;
        }
    }

    pub(super) fn render_logout_confirm(&mut self, ctx: &egui::Context, pal: &ThemePalette) {
        if !self.logout_confirm_open {
            return;
        }
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.logout_confirm_open = false;
            return;
        }
        let screen = ctx.screen_rect();
        let mut open = true;
        let mut confirm = false;
        let mut cancel = false;
        egui::Window::new("Xác nhận đăng xuất")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size(Vec2::new(
                (screen.width() - 24.0).clamp(260.0, 390.0),
                (screen.height() - 32.0).clamp(165.0, 220.0),
            ))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let acc_label = if self.user_name.trim().is_empty() {
                            "tài khoản hiện tại".to_string()
                        } else {
                            format!("tài khoản \"{}\"", self.user_name)
                        };
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("Bạn có chắc chắn muốn đăng xuất khỏi {acc_label}?"))
                                    .size(13.0)
                                    .color(pal.text_primary)
                                    .strong(),
                            )
                            .wrap(),
                        );
                        ui.add_space(6.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(
                                    "Phiên đăng nhập và lịch sử trò chuyện vẫn được lưu trong danh sách tài khoản trên thiết bị để bạn có thể đăng nhập lại chỉ với 1 cú nhấp mà không cần quét lại mã QR.",
                                )
                                .size(12.0)
                                .color(pal.text_secondary),
                            )
                            .wrap(),
                        );
                        ui.add_space(14.0);
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .add_sized(
                                    [140.0, 32.0],
                                    egui::Button::new(
                                        RichText::new("Đăng xuất")
                                            .size(12.5)
                                            .color(pal.danger_text)
                                            .strong(),
                                    )
                                    .fill(pal.danger.linear_multiply(0.14))
                                    .stroke(Stroke::new(1.0_f32, pal.danger.linear_multiply(0.45)))
                                    .rounding(Rounding::same(7.0)),
                                )
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .clicked()
                            {
                                confirm = true;
                            }
                            if ui
                                .add_sized(
                                    [105.0, 32.0],
                                    egui::Button::new(
                                        RichText::new("Hủy").size(12.5).color(pal.text_secondary),
                                    )
                                    .fill(pal.bg_input)
                                    .stroke(Stroke::new(1.0_f32, pal.border))
                                    .rounding(Rounding::same(7.0)),
                                )
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .clicked()
                            {
                                cancel = true;
                            }
                        });
                    });
            });
        if confirm {
            self.logout_confirm_open = false;
            self.settings_modal_open = false;
            self.profile_menu_open = false;
            // Lưu note pending và snapshot tài khoản hiện tại trước khi xóa session gốc (#80, #130)
            // để màn hình đăng nhập có thể đăng nhập lại 1-click mà không cần quét lại QR.
            self.flush_group_note_pending();
            if !self.user_uin.is_empty() {
                let _ = crate::account_manager::save_current_account_snapshot(&self.user_uin);
            }
            self.is_logged_in = false;
            self.clear_map_cache_and_viewer();
            self.user_name.clear();
            self.user_uin.clear();
            self.threads.clear();
            self.selected_thread_index = 0;
            self.qr_texture = None;
            self.login_status_msg.clear();
            self.qr_status = "Đang xin mã QR mới…".into();
            self.status_msg = "Đã đăng xuất".into();
            if let Some(tx) = WORKER_TX.get() {
                let _ = tx.send(WorkerCmd::Logout);
                let _ = tx.send(WorkerCmd::RequestQr);
            }
        } else if cancel || !open {
            self.logout_confirm_open = false;
        }
    }

    pub(super) fn render_saved_accounts_on_login(
        &mut self,
        ui: &mut egui::Ui,
        pal: &ThemePalette,
    ) {
        let saved = crate::account_manager::list_saved_accounts(&self.user_uin);
        if saved.is_empty() {
            return;
        }

        ui.add_space(16.0);
        let mut switch_to_uin: Option<String> = None;
        let mut delete_uin: Option<String> = None;

        egui::Frame::none()
            .fill(pal.bg_elevated)
            .rounding(Rounding::same(14.0))
            .stroke(Stroke::new(1.0_f32, pal.border))
            .inner_margin(Margin::symmetric(20.0, 16.0))
            .show(ui, |ui| {
                ui.set_width(376.0);
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.label(
                        RichText::new("Tài khoản đã lưu trên thiết bị")
                            .size(13.2)
                            .color(pal.text_primary)
                            .strong(),
                    );
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new("Chọn để đăng nhập nhanh không cần quét lại mã QR")
                            .size(11.5)
                            .color(pal.text_secondary),
                    );
                    ui.add_space(10.0);

                    for acc in &saved {
                        egui::Frame::none()
                            .fill(pal.bg_input)
                            .rounding(Rounding::same(10.0))
                            .stroke(Stroke::new(1.0_f32, pal.border))
                            .inner_margin(Margin::symmetric(10.0, 8.0))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    let (av_r, _) = ui.allocate_exact_size(
                                        Vec2::splat(36.0),
                                        Sense::hover(),
                                    );
                                    let disp_name = &acc.display_name;
                                    let av_opt = acc
                                        .avatar
                                        .as_deref()
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty());
                                    paint_user_avatar(
                                        ui.painter(),
                                        av_r.center(),
                                        18.0,
                                        disp_name,
                                        false,
                                        av_opt,
                                        &self.sticker_textures,
                                        &mut self.loading_stickers,
                                    );
                                    ui.add_space(6.0);
                                    ui.vertical(|ui| {
                                        ui.label(
                                            RichText::new(truncate_chars(disp_name, 22))
                                                .size(13.0)
                                                .color(pal.text_primary)
                                                .strong(),
                                        );
                                        ui.label(
                                            RichText::new(acc.subtitle())
                                                .size(11.0)
                                                .color(pal.text_muted),
                                        );
                                    });
                                    ui.with_layout(
                                        Layout::right_to_left(Align::Center),
                                        |ui| {
                                            let del_btn = egui::Button::new(
                                                RichText::new("🗑")
                                                    .size(12.0)
                                                    .color(pal.danger_text),
                                            )
                                            .fill(pal.soft_tint(pal.danger))
                                            .stroke(Stroke::new(
                                                0.8_f32,
                                                pal.soft_stroke(pal.danger),
                                            ))
                                            .rounding(Rounding::same(6.0))
                                            .min_size(Vec2::new(28.0, 28.0));
                                            if ui
                                                .add(del_btn)
                                                .on_hover_cursor(CursorIcon::PointingHand)
                                                .on_hover_text("Xóa tài khoản này khỏi thiết bị")
                                                .clicked()
                                            {
                                                delete_uin = Some(acc.uin.clone());
                                            }

                                            let login_btn = egui::Button::new(
                                                RichText::new("Đăng nhập")
                                                    .size(12.0)
                                                    .color(pal.primary_fg)
                                                    .strong(),
                                            )
                                            .fill(pal.primary)
                                            .rounding(Rounding::same(6.0))
                                            .min_size(Vec2::new(82.0, 28.0));
                                            if ui
                                                .add(login_btn)
                                                .on_hover_cursor(CursorIcon::PointingHand)
                                                .on_hover_text("Đăng nhập ngay bằng phiên đã lưu")
                                                .clicked()
                                            {
                                                switch_to_uin = Some(acc.uin.clone());
                                            }
                                        },
                                    );
                                });
                            });
                        ui.add_space(6.0);
                    }
                });
            });

        if let Some(target_uin) = switch_to_uin {
            self.pending_add_account_uin = None;
            self.status_msg = "Đang khôi phục phiên đăng nhập đã lưu…".into();
            if let Some(tx) = WORKER_TX.get() {
                let _ = tx.send(WorkerCmd::SwitchAccount { target_uin });
            }
        }
        if let Some(uin) = delete_uin {
            match crate::account_manager::delete_saved_account(&uin) {
                Ok(()) => self.show_toast("Đã xóa tài khoản đã lưu khỏi thiết bị"),
                Err(e) => self.show_toast(format!("⚠️ {e}")),
            }
            self.refresh_saved_credentials_cache();
        }
    }

    pub(super) fn render_forward_dialog(&mut self, ctx: &egui::Context, pal: &ThemePalette) {
        let Some(ref fwd_msg) = self.forward_msg else {
            return;
        };
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.forward_msg = None;
            self.forward_selected_ids.clear();
            self.forward_note.clear();
            self.forward_filter.clear();
            self.forward_category = None;
            return;
        }

        let is_photo_msg = fwd_msg.kind == crate::message_model::MessageKind::Photo
            || fwd_msg.text.trim().starts_with("[Hình ảnh]");
        let is_file_msg = fwd_msg.kind == crate::message_model::MessageKind::File
            || fwd_msg.text.trim().starts_with("[Tập tin]");
        let is_sticker_msg = fwd_msg.sticker_id.is_some()
            || fwd_msg.kind == crate::message_model::MessageKind::Sticker;
        let photo_tkey = if is_photo_msg {
            photo_primary_url(fwd_msg).map(crate::gui::thumb_cache_key)
        } else {
            None
        };
        let preview_title = if is_photo_msg {
            "Chia sẻ hình ảnh".to_string()
        } else if is_sticker_msg {
            "Chia sẻ nhãn dán".to_string()
        } else if is_file_msg {
            "Chia sẻ tập tin".to_string()
        } else {
            truncate_chars(fwd_msg.text.trim(), 72).into_owned()
        };
        let preview_sub = if is_photo_msg {
            fwd_msg
                .text
                .trim()
                .strip_prefix("[Hình ảnh]")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| truncate_chars(s, 64).into_owned())
        } else if is_file_msg {
            fwd_msg
                .text
                .trim()
                .strip_prefix("[Tập tin]")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| truncate_chars(s, 64).into_owned())
        } else {
            None
        };

        let q_trim = self.forward_filter.trim();
        let q_lower = q_trim.to_lowercase();
        let q_folded = fold_vn_search(q_trim);

        struct FwdCandidate {
            id: String,
            name: String,
            avatar: Option<String>,
            is_group: bool,
            is_cloud: bool,
            has_activity: bool,
            is_placeholder: bool,
            last_ts_ms: i64,
            cat_dot: Option<Color32>,
        }

        let mut candidates: Vec<FwdCandidate> = self
            .threads
            .iter()
            .filter_map(|t| {
                let hidden_locked = self.is_thread_hidden(&t.id, t.presentation.hidden)
                    && !self.unlocked_hidden_threads.contains(&t.id);
                if hidden_locked {
                    return None;
                }
                let is_cloud = t.name.contains("Cloud của tôi");
                let has_activity = !t.messages.is_empty()
                    || !t.preview.trim().is_empty()
                    || is_cloud;
                let is_placeholder = crate::chat::is_placeholder_thread_name(&t.name, &t.id);
                if is_placeholder && !has_activity {
                    return None;
                }
                match self.forward_tab {
                    1 if !t.is_group => return None,
                    2 if t.is_group || is_cloud || t.presentation.is_oa == Some(true) => {
                        return None;
                    }
                    _ => {}
                }
                let label_opt = self.settings.thread_labels.get(&t.id).map(String::as_str);
                if let Some(ref cat) = self.forward_category {
                    if label_opt != Some(cat.as_str()) {
                        return None;
                    }
                }
                if !q_lower.is_empty()
                    && !matches_vn_query(&t.name, &q_lower, &q_folded)
                    && !t.id.to_lowercase().contains(&q_lower)
                {
                    return None;
                }
                let cat_dot = label_opt.map(|lbl| match lbl {
                    "Khách hàng" => Color32::from_rgb(239, 68, 68),
                    "Gia đình" => Color32::from_rgb(34, 197, 94),
                    "Công việc" => Color32::from_rgb(249, 115, 22),
                    "Bạn bè" => Color32::from_rgb(168, 85, 247),
                    "Trả lời sau" => Color32::from_rgb(234, 179, 8),
                    _ => Color32::from_rgb(59, 130, 246),
                });
                let last_ts_ms = t
                    .messages
                    .last()
                    .map(|m| normalize_ts_ms(m.ts))
                    .unwrap_or(0);
                Some(FwdCandidate {
                    id: t.id.clone(),
                    name: t.name.clone(),
                    avatar: t.avatar.clone(),
                    is_group: t.is_group,
                    is_cloud,
                    has_activity,
                    is_placeholder,
                    last_ts_ms,
                    cat_dot,
                })
            })
            .collect();

        candidates.sort_by(|a, b| {
            b.is_cloud
                .cmp(&a.is_cloud)
                .then_with(|| b.has_activity.cmp(&a.has_activity))
                .then_with(|| a.is_placeholder.cmp(&b.is_placeholder))
                .then_with(|| b.last_ts_ms.cmp(&a.last_ts_ms))
                .then_with(|| a.name.cmp(&b.name))
        });

        let screen = ctx.screen_rect();
        let mut close_modal = false;
        let mut submit_share = false;

        egui::Area::new(Id::new("forward_share_modal_scrim"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (bg_r, bg_resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter().rect_filled(
                    bg_r,
                    Rounding::ZERO,
                    Color32::from_black_alpha(if pal.is_dark { 170 } else { 115 }),
                );
                if bg_resp.clicked() {
                    close_modal = true;
                }
            });

        let win_w = (screen.width() - 24.0).clamp(320.0, 470.0);
        let win_h = (screen.height() - 32.0).clamp(400.0, 590.0);
        egui::Window::new("forward_share_modal_win")
            .order(egui::Order::Foreground)
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .fixed_size(Vec2::new(win_w, win_h))
            .frame(
                egui::Frame::none()
                    .fill(pal.bg_elevated)
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .rounding(Rounding::same(12.0))
                    .shadow(egui::epaint::Shadow {
                        offset: Vec2::new(0.0, 14.0),
                        blur: 36.0,
                        spread: 4.0,
                        color: Color32::from_black_alpha(if pal.is_dark { 160 } else { 45 }),
                    })
                    .inner_margin(Margin::symmetric(18.0, 16.0)),
            )
            .show(ctx, |ui| {
                let inner_w = (win_w - 36.0).max(240.0);
                ui.set_min_width(inner_w);
                ui.set_max_width(inner_w);

                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Chia sẻ")
                            .size(16.0)
                            .color(pal.text_primary)
                            .strong(),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (cr, c_resp) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
                        if c_resp.hovered() {
                            ui.painter().rect_filled(cr, Rounding::same(6.0), pal.bg_hover);
                        }
                        draw_lucide_icon(
                            ui.painter(),
                            cr.center(),
                            lucide::X,
                            14.5,
                            if c_resp.hovered() {
                                pal.text_primary
                            } else {
                                pal.text_secondary
                            },
                        );
                        if c_resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                            close_modal = true;
                        }
                    });
                });
                ui.add_space(6.0);
                context_menu_divider(ui, pal);
                ui.add_space(6.0);

                egui::Frame::none()
                    .fill(pal.bg_input)
                    .stroke(Stroke::new(1.2_f32, pal.border))
                    .rounding(Rounding::same(8.0))
                    .inner_margin(Margin::symmetric(10.0, 4.0))
                    .show(ui, |ui| {
                        ui.set_min_width((inner_w - 20.0).max(160.0));
                        ui.horizontal(|ui| {
                            let (sr, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                            draw_lucide_icon(
                                ui.painter(),
                                sr.center(),
                                lucide::SEARCH,
                                13.5,
                                pal.text_muted,
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut self.forward_filter)
                                    .frame(false)
                                    .desired_width((inner_w - 48.0).max(120.0))
                                    .hint_text("Tìm kiếm…"),
                            );
                        });
                    });
                ui.add_space(8.0);

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 14.0;
                    for (tab_idx, tab_lbl) in [
                        (0_u8, "Gần đây"),
                        (1_u8, "Nhóm trò chuyện"),
                        (2_u8, "Bạn bè"),
                    ] {
                        let active = self.forward_tab == tab_idx;
                        let txt_col = if active {
                            pal.primary
                        } else {
                            pal.text_secondary
                        };
                        let galley = ui.fonts(|f| {
                            f.layout_no_wrap(
                                tab_lbl.to_string(),
                                FontId::proportional(13.0),
                                txt_col,
                            )
                        });
                        let (tr, tresp) = ui.allocate_exact_size(
                            Vec2::new(galley.size().x + 4.0, 26.0),
                            Sense::click(),
                        );
                        ui.painter().text(
                            Pos2::new(tr.center().x, tr.top() + 10.0),
                            egui::Align2::CENTER_CENTER,
                            tab_lbl,
                            FontId::proportional(13.0),
                            if tresp.hovered() && !active {
                                pal.text_primary
                            } else {
                                txt_col
                            },
                        );
                        if active {
                            let bar = Rect::from_min_max(
                                Pos2::new(tr.left(), tr.bottom() - 2.5),
                                Pos2::new(tr.right(), tr.bottom()),
                            );
                            ui.painter().rect_filled(bar, Rounding::same(1.5), pal.primary);
                        }
                        if tresp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                            self.forward_tab = tab_idx;
                        }
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let sel_cat = self.forward_category.as_deref().unwrap_or("Phân loại");
                        egui::ComboBox::from_id_salt("forward_category_filter_combo")
                            .selected_text(sel_cat)
                            .width(116.0)
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_label(self.forward_category.is_none(), "Tất cả")
                                    .clicked()
                                {
                                    self.forward_category = None;
                                }
                                for cat in [
                                    "Khách hàng",
                                    "Gia đình",
                                    "Công việc",
                                    "Bạn bè",
                                    "Trả lời sau",
                                    "Đồng nghiệp",
                                ] {
                                    let is_cur = self.forward_category.as_deref() == Some(cat);
                                    if ui.selectable_label(is_cur, cat).clicked() {
                                        self.forward_category = Some(cat.to_string());
                                    }
                                }
                            });
                    });
                });
                context_menu_divider(ui, pal);

                let list_h = (win_h - 292.0).max(130.0);
                egui::ScrollArea::vertical()
                    .id_salt("forward_share_candidates_scroll")
                    .max_height(list_h)
                    .min_scrolled_height(list_h)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_min_width(inner_w - 8.0);
                        if candidates.is_empty() {
                            ui.add_space((list_h * 0.32).max(20.0));
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new("Không tìm thấy người dùng hoặc nhóm phù hợp")
                                        .size(12.8)
                                        .color(pal.text_muted),
                                );
                            });
                        } else {
                            let row_w = (ui.available_width() - 4.0).max(200.0);
                            for c in &candidates {
                                let selected =
                                    self.forward_selected_ids.iter().any(|s| s == &c.id);
                                let (row_r, row_resp) =
                                    ui.allocate_exact_size(Vec2::new(row_w, 48.0), Sense::click());
                                if selected || row_resp.hovered() {
                                    ui.painter().rect_filled(
                                        row_r,
                                        Rounding::same(8.0),
                                        if selected {
                                            pal.bg_selected
                                        } else {
                                            pal.bg_hover
                                        },
                                    );
                                }

                                let cb_r = Rect::from_center_size(
                                    Pos2::new(row_r.left() + 14.0, row_r.center().y),
                                    Vec2::splat(17.0),
                                );
                                if selected {
                                    ui.painter().rect_filled(
                                        cb_r,
                                        Rounding::same(4.0),
                                        pal.primary,
                                    );
                                    draw_lucide_icon(
                                        ui.painter(),
                                        cb_r.center(),
                                        lucide::CHECK,
                                        11.0,
                                        pal.primary_fg,
                                    );
                                } else {
                                    ui.painter().rect_stroke(
                                        cb_r,
                                        Rounding::same(4.0),
                                        Stroke::new(1.2_f32, pal.border),
                                    );
                                }

                                let av_c = Pos2::new(row_r.left() + 48.0, row_r.center().y);
                                if c.is_cloud {
                                    ui.painter().circle_filled(av_c, 17.0, pal.primary);
                                    draw_lucide_icon(
                                        ui.painter(),
                                        av_c,
                                        lucide::FOLDER_OPEN,
                                        15.5,
                                        pal.primary_fg,
                                    );
                                } else {
                                    paint_user_avatar(
                                        ui.painter(),
                                        av_c,
                                        17.0,
                                        &c.name,
                                        c.is_group,
                                        c.avatar.as_deref(),
                                        &self.sticker_textures,
                                        &mut self.loading_stickers,
                                    );
                                }

                                let mut right_reserve = 12.0_f32;
                                if let Some(dot_col) = c.cat_dot {
                                    ui.painter().circle_filled(
                                        Pos2::new(row_r.right() - 12.0, row_r.center().y),
                                        4.5,
                                        dot_col,
                                    );
                                    right_reserve += 16.0;
                                }
                                if c.is_group {
                                    right_reserve += 42.0;
                                    ui.painter().text(
                                        Pos2::new(row_r.right() - right_reserve + 32.0, row_r.center().y),
                                        egui::Align2::RIGHT_CENTER,
                                        "Nhóm",
                                        FontId::proportional(11.0),
                                        pal.text_muted,
                                    );
                                }

                                let name_x = row_r.left() + 76.0;
                                let name_avail = (row_r.right() - name_x - right_reserve).max(40.0);
                                let name_font = FontId::proportional(13.5);
                                let disp_name = super::workspace::fit_text_to_width(
                                    ui,
                                    &c.name,
                                    &name_font,
                                    name_avail,
                                );
                                ui.painter().text(
                                    Pos2::new(name_x, row_r.center().y),
                                    egui::Align2::LEFT_CENTER,
                                    disp_name,
                                    name_font,
                                    pal.text_primary,
                                );

                                if row_resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                                    if let Some(pos) =
                                        self.forward_selected_ids.iter().position(|s| s == &c.id)
                                    {
                                        self.forward_selected_ids.remove(pos);
                                    } else {
                                        self.forward_selected_ids.push(c.id.clone());
                                    }
                                }
                            }
                        }
                    });

                ui.add_space(8.0);
                egui::Frame::none()
                    .fill(settings_btn_fill_secondary(pal))
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .rounding(Rounding::same(8.0))
                    .inner_margin(Margin::symmetric(12.0, 9.0))
                    .show(ui, |ui| {
                        ui.set_min_width((inner_w - 24.0).max(160.0));
                        ui.horizontal(|ui| {
                            let (thumb_r, _) =
                                ui.allocate_exact_size(Vec2::splat(36.0), Sense::hover());
                            let rendered_thumb = photo_tkey
                                .as_ref()
                                .and_then(|k| self.sticker_textures.get(k))
                                .is_some_and(|tex| {
                                    ui.painter().image(
                                        tex.id(),
                                        thumb_r,
                                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                        Color32::WHITE,
                                    );
                                    true
                                });
                            if !rendered_thumb {
                                ui.painter().rect_filled(
                                    thumb_r,
                                    Rounding::same(6.0),
                                    pal.soft_tint(pal.primary),
                                );
                                let ic = if is_photo_msg {
                                    lucide::IMAGE
                                } else if is_sticker_msg {
                                    lucide::SMILE
                                } else if is_file_msg {
                                    lucide::FILE_TEXT
                                } else {
                                    lucide::FORWARD
                                };
                                draw_lucide_icon(
                                    ui.painter(),
                                    thumb_r.center(),
                                    ic,
                                    16.0,
                                    pal.primary_hover,
                                );
                            }
                            ui.add_space(6.0);
                            ui.vertical(|ui| {
                                ui.set_max_width((inner_w - 86.0).max(120.0));
                                ui.label(
                                    RichText::new(&preview_title)
                                        .size(13.0)
                                        .color(pal.text_primary)
                                        .strong(),
                                );
                                if let Some(ref sub) = preview_sub {
                                    ui.label(
                                        RichText::new(sub)
                                            .size(11.8)
                                            .color(pal.text_secondary),
                                    );
                                }
                            });
                        });
                    });

                ui.add_space(8.0);
                ui.add_sized(
                    [inner_w, 34.0],
                    egui::TextEdit::singleline(&mut self.forward_note)
                        .vertical_align(Align::Center)
                        .hint_text("Nhập tin nhắn…"),
                );

                ui.add_space(8.0);
                context_menu_divider(ui, pal);
                ui.add_space(6.0);

                let sel_cnt = self.forward_selected_ids.len();
                let share_lbl = if sel_cnt > 0 {
                    format!("Chia sẻ ({sel_cnt})")
                } else {
                    "Chia sẻ".to_string()
                };
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_enabled_ui(sel_cnt > 0, |ui| {
                            if settings_btn_primary(ui, share_lbl, pal).clicked() {
                                submit_share = true;
                            }
                        });
                        if settings_btn_secondary(ui, "Huỷ", pal).clicked() {
                            close_modal = true;
                        }
                    });
                });
            });

        if submit_share {
            let selected_targets: Vec<(String, bool, String)> = self
                .forward_selected_ids
                .iter()
                .filter_map(|sid| {
                    self.threads
                        .iter()
                        .find(|t| &t.id == sid)
                        .map(|t| (t.id.clone(), t.is_group, t.name.clone()))
                })
                .collect();
            let note_text = self.forward_note.trim().to_string();
            if let (Some(msg), Some(tx)) = (self.forward_msg.take(), WORKER_TX.get()) {
                let count = selected_targets.len();
                let single_name = selected_targets.first().map(|(_, _, n)| n.clone());
                for (target_id, target_is_group, target_name) in selected_targets {
                    let _ = tx.send(WorkerCmd::Forward {
                        target_id: target_id.clone(),
                        target_is_group,
                        msg: msg.clone(),
                        target_name,
                    });
                    if !note_text.is_empty() {
                        let _ = tx.send(WorkerCmd::SendMessage {
                            to_id: target_id,
                            text: note_text.clone(),
                            is_group: target_is_group,
                        });
                    }
                }
                let toast_txt = if count == 1 {
                    format!(
                        "Đang chuyển tiếp tới {}…",
                        single_name.unwrap_or_else(|| "hội thoại".to_string())
                    )
                } else {
                    format!("Đang chuyển tiếp tới {count} hội thoại…")
                };
                self.show_toast(toast_txt.clone());
                self.status_msg = toast_txt;
                self.forward_selected_ids.clear();
                self.forward_note.clear();
                self.forward_filter.clear();
                self.forward_category = None;
                ctx.request_repaint();
            }
        } else if close_modal {
            self.forward_msg = None;
            self.forward_selected_ids.clear();
            self.forward_note.clear();
            self.forward_filter.clear();
            self.forward_category = None;
        }
    }

    pub(super) fn render_mention_profile_sheet(&mut self, ctx: &egui::Context, pal: &ThemePalette) {
        let Some(sheet) = self.mention_profile_sheet.clone() else {
            return;
        };

        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.mention_profile_sheet = None;
            return;
        }

        let screen = ctx.screen_rect();
        egui::Area::new(Id::new("mention_profile_sheet_backdrop"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (_, bg_resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter().rect_filled(
                    screen,
                    Rounding::ZERO,
                    Color32::from_rgba_unmultiplied(0, 0, 0, 125),
                );
                if bg_resp.clicked() {
                    self.mention_profile_sheet = None;
                }
            });

        let mut close_sheet = false;
        let mut action_view_profile = false;
        let mut action_open_dm = false;
        let mut action_call_free = false;
        let mut action_insert_mention = false;
        let card_w = 312.0_f32.min((screen.width() - 32.0).max(240.0));
        let is_self_account = !sheet.uid.is_empty() && sheet.uid == self.user_uin;
        let can_view_profile = !sheet.uid.is_empty();
        let can_dm_or_call = !sheet.uid.is_empty() && !is_self_account;
        let can_tag = sheet.is_group_context && !sheet.name.is_empty();

        let sheet_shadow = egui::epaint::Shadow {
            offset: Vec2::new(0.0, 12.0),
            blur: 32.0,
            spread: 2.0,
            color: Color32::from_black_alpha(if pal.is_dark { 150 } else { 42 }),
        };

        egui::Area::new(Id::new("mention_profile_sheet_card"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_width(card_w);
                ui.spacing_mut().item_spacing = Vec2::ZERO;

                egui::Frame::none()
                    .fill(pal.bg_elevated)
                    .rounding(Rounding::same(16.0))
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .shadow(sheet_shadow)
                    .inner_margin(Margin::ZERO)
                    .show(ui, |ui| {
                        ui.set_width(card_w);
                        ui.vertical_centered(|ui| {
                            ui.add_space(18.0);
                            let (av_rect, _) =
                                ui.allocate_exact_size(Vec2::splat(60.0), Sense::hover());
                            paint_user_avatar(
                                ui.painter(),
                                av_rect.center(),
                                28.0,
                                &sheet.name,
                                false,
                                sheet.avatar.as_deref(),
                                &self.sticker_textures,
                                &mut self.loading_stickers,
                            );
                            if matches!(sheet.role_kind.as_str(), "creator" | "admin") {
                                let badge_c = av_rect.center() + Vec2::new(19.0, 19.0);
                                let badge_col = if sheet.role_kind == "creator" {
                                    Color32::from_rgb(245, 158, 11)
                                } else {
                                    Color32::from_rgb(148, 163, 184)
                                };
                                ui.painter().circle_filled(badge_c, 10.0, pal.bg_elevated);
                                ui.painter().circle_filled(badge_c, 8.5, Color32::from_rgb(71, 85, 105));
                                draw_lucide_icon(ui.painter(), badge_c, lucide::SHIELD_CHECK, 9.5, badge_col);
                            }
                            ui.add_space(10.0);
                            ui.label(
                                RichText::new(&sheet.name)
                                    .size(16.5)
                                    .color(pal.text_primary)
                                    .strong(),
                            );
                            ui.add_space(3.0);
                            ui.label(
                                RichText::new(&sheet.role_label)
                                    .size(12.5)
                                    .color(pal.text_secondary),
                            );
                            ui.add_space(16.0);
                        });

                        let mut draw_row = |label: &str| -> bool {
                            let (r, resp) =
                                ui.allocate_exact_size(Vec2::new(card_w, 44.0), Sense::click());
                            ui.painter().line_segment(
                                [Pos2::new(r.left(), r.top()), Pos2::new(r.right(), r.top())],
                                Stroke::new(1.0_f32, pal.border),
                            );
                            if resp.hovered() {
                                ui.painter().rect_filled(r, Rounding::ZERO, pal.bg_hover);
                            }
                            ui.painter().text(
                                r.center(),
                                egui::Align2::CENTER_CENTER,
                                label,
                                FontId::proportional(14.5),
                                pal.link_text,
                            );
                            resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
                        };

                        if can_view_profile && draw_row("Xem trang cá nhân") {
                            action_view_profile = true;
                        }
                        if can_dm_or_call && draw_row("Nhắn tin riêng") {
                            action_open_dm = true;
                        }
                        if can_dm_or_call && draw_row("Gọi Zalo miễn phí") {
                            action_call_free = true;
                        }
                        if can_tag && draw_row("Nhắc tên trong nhóm") {
                            action_insert_mention = true;
                        }
                    });

                ui.add_space(8.0);
                egui::Frame::none()
                    .fill(pal.bg_elevated)
                    .rounding(Rounding::same(14.0))
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .shadow(sheet_shadow)
                    .inner_margin(Margin::ZERO)
                    .show(ui, |ui| {
                        let (r, resp) =
                            ui.allocate_exact_size(Vec2::new(card_w, 44.0), Sense::click());
                        if resp.hovered() {
                            ui.painter()
                                .rect_filled(r, Rounding::same(14.0), pal.bg_hover);
                        }
                        ui.painter().text(
                            r.center(),
                            egui::Align2::CENTER_CENTER,
                            "Hủy",
                            FontId::proportional(14.5),
                            pal.primary,
                        );
                        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                            close_sheet = true;
                        }
                    });
            });

        if action_view_profile {
            let uid = sheet.uid.clone();
            self.feed_modal_open = true;
            self.feed_modal_tab = FeedModalTab::Profile;
            self.feed_target_uid = uid.clone();
            self.feed_loading_profile = true;
            self.feed_profile_error = None;
            self.trigger_feed_timeline_load();
            if let Some(tx) = WORKER_TX.get() {
                let _ = tx.send(WorkerCmd::FetchSocialProfile { target_uid: uid });
            }
            close_sheet = true;
        } else if action_open_dm {
            let uid = sheet.uid.clone();
            if let Some(idx) = self.threads.iter().position(|t| t.id == uid && !t.is_group) {
                self.selected_thread_index = idx;
            } else {
                self.threads.insert(
                    0,
                    Thread {
                        presentation: Default::default(),
                        unread: Default::default(),
                        id: uid,
                        name: sheet.name.clone(),
                        preview: "Bắt đầu cuộc trò chuyện".to_string(),
                        time: crate::ui::clock(),
                        avatar: sheet.avatar.clone(),
                        is_group: false,
                        messages: Vec::new(),
                        vanish: None,
                    },
                );
                self.selected_thread_index = 0;
                self.persist_threads_async();
            }
            self.show_toast(format!("Đã mở cuộc trò chuyện với {}", sheet.name));
            close_sheet = true;
        } else if action_call_free {
            self.start_outgoing_call(
                sheet.uid.clone(),
                sheet.name.clone(),
                false,
                false,
                "Đang kết nối cuộc gọi thoại…".into(),
            );
            close_sheet = true;
        } else if action_insert_mention {
            let tag = format!("@{} ", sheet.name);
            if !self.input_message.contains(&format!("@{}", sheet.name)) {
                if !self.input_message.is_empty() && !self.input_message.ends_with(' ') {
                    self.input_message.push(' ');
                }
                self.input_message.push_str(&tag);
            }
            self.composer_focus_pending = true;
            close_sheet = true;
        }

        if close_sheet {
            self.mention_profile_sheet = None;
            ctx.request_repaint();
        }
    }

    pub(super) fn render_image_viewer_modal(&mut self, ctx: &egui::Context, pal: &ThemePalette) {
        let Some(mut viewer) = self.image_viewer.clone() else {
            return;
        };

        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            if let Some(ref hk) = viewer.hd_tex_key {
                self.sticker_textures.remove(hk);
                self.texture_lru.remove(hk);
            }
            self.image_viewer = None;
            return;
        }

        // First frame: collect the conversation's photos so the user can browse them.
        if viewer.gallery.is_empty() {
            let gallery = self.build_photo_gallery();
            match gallery.iter().position(|g| g.tex_key == viewer.tex_key) {
                Some(i) => {
                    viewer.gallery = gallery;
                    viewer.gallery_index = i;
                    self.prefetch_gallery_neighbours(&viewer);
                }
                // Opened from elsewhere (feed, media drawer…): browse just this photo.
                None => {
                    viewer.gallery = vec![GalleryPhoto {
                        tex_key: viewer.tex_key.clone(),
                        thumb_url: String::new(),
                        full_url: viewer.full_url.clone(),
                        title: viewer.title.clone(),
                        sender: viewer.sender.clone(),
                        time: viewer.time.clone(),
                    }];
                    viewer.gallery_index = 0;
                }
            }
        }
        let gallery_len = viewer.gallery.len();
        let mut go_to: Option<usize> = None;
        if gallery_len > 1 {
            let (left, right) =
                ctx.input(|i| (i.key_pressed(Key::ArrowLeft), i.key_pressed(Key::ArrowRight)));
            if left && viewer.gallery_index > 0 {
                go_to = Some(viewer.gallery_index - 1);
            } else if right && viewer.gallery_index + 1 < gallery_len {
                go_to = Some(viewer.gallery_index + 1);
            }
        }
        // Thumbnail strip: up to 11 photos centred on the current one.
        let strip: Vec<(usize, Option<egui::TextureHandle>)> = if gallery_len > 1 {
            let half = 5usize;
            let start = viewer
                .gallery_index
                .saturating_sub(half)
                .min(gallery_len.saturating_sub(half * 2 + 1));
            let end = (start + half * 2 + 1).min(gallery_len);
            (start..end)
                .map(|i| (i, self.sticker_textures.get(&viewer.gallery[i].tex_key).cloned()))
                .collect()
        } else {
            Vec::new()
        };
        let strip_missing: Vec<(String, String)> = strip
            .iter()
            .filter(|(_, t)| t.is_none())
            .map(|(i, _)| &viewer.gallery[*i])
            .filter(|g| !g.thumb_url.is_empty())
            .map(|g| (g.tex_key.clone(), g.thumb_url.clone()))
            .collect();
        for (key, url) in strip_missing {
            self.request_sticker_image(key, url);
        }

        let screen_rect = ctx.screen_rect();
        // Start below the 32px custom frameless title bar so window controls stay accessible
        let viewer_top = (screen_rect.top() + 32.0).min(screen_rect.bottom());
        let toolbar_h = 46.0_f32;
        let toolbar_rect = Rect::from_min_max(
            Pos2::new(screen_rect.left(), viewer_top),
            Pos2::new(
                screen_rect.right(),
                (viewer_top + toolbar_h).min(screen_rect.bottom()),
            ),
        );
        let stage_area_rect = Rect::from_min_max(
            Pos2::new(screen_rect.left(), toolbar_rect.bottom()),
            screen_rect.max,
        );
        let mut should_close = false;

        let active_tex = if let Some(tex) = viewer
            .hd_tex_key
            .as_ref()
            .and_then(|hk| self.sticker_textures.get(hk).map(|t| (hk.as_str(), t)))
        {
            crate::gui::mark_texture_used(tex.0);
            Some(tex.1.clone())
        } else if let Some(tex) = self.sticker_textures.get(&viewer.tex_key) {
            crate::gui::mark_texture_used(&viewer.tex_key);
            Some(tex.clone())
        } else {
            None
        };

        let max_stage_w = (stage_area_rect.width() - 48.0).max(160.0);
        let max_stage_h = (stage_area_rect.height() - 36.0).max(120.0);

        let (base_w, base_h, natural_dims) = if let Some(ref tex) = active_tex {
            let [tw, th] = tex.size();
            let tw_f = (tw.max(1)) as f32;
            let th_f = (th.max(1)) as f32;
            let fit_scale = (max_stage_w / tw_f).min(max_stage_h / th_f).min(1.5);
            (tw_f * fit_scale, th_f * fit_scale, Some((tw, th)))
        } else {
            (340.0_f32.min(max_stage_w), 220.0_f32.min(max_stage_h), None)
        };

        // Mouse-wheel zoom (zooms smoothly around cursor without clamping disp_w/disp_h to max_stage)
        let scroll_y = ctx.input(|i| {
            if i.raw_scroll_delta.y.abs() > 0.1 {
                i.raw_scroll_delta.y
            } else {
                i.smooth_scroll_delta.y
            }
        });
        if scroll_y.abs() > 0.1 {
            let old_zoom = viewer.zoom;
            let factor = if scroll_y > 0.0 { 1.15 } else { 1.0 / 1.15 };
            let new_zoom = (old_zoom * factor).clamp(0.25, 8.0);
            if let Some(ptr) = ctx.input(|i| i.pointer.hover_pos()) {
                if stage_area_rect.contains(ptr) {
                    let rel = ptr - (stage_area_rect.center() + viewer.pan);
                    viewer.pan -= rel * (new_zoom / old_zoom - 1.0);
                }
            }
            viewer.zoom = new_zoom;
        }

        let disp_w = (base_w * viewer.zoom).max(48.0);
        let disp_h = (base_h * viewer.zoom).max(48.0);

        // Clamp pan so the image stays centered when <= stage size, and pans within bounds when enlarged
        let max_pan_x = ((disp_w - stage_area_rect.width() + 40.0) * 0.5).max(0.0);
        let max_pan_y = ((disp_h - stage_area_rect.height() + 40.0) * 0.5).max(0.0);
        viewer.pan.x = viewer.pan.x.clamp(-max_pan_x, max_pan_x);
        viewer.pan.y = viewer.pan.y.clamp(-max_pan_y, max_pan_y);

        // 1. Unified Clipped Stage Canvas (never uses a floating Area at img_pos so it NEVER shifts left!)
        egui::Area::new(Id::new("image_viewer_backdrop"))
            .order(egui::Order::Foreground)
            .constrain(false)
            .fixed_pos(stage_area_rect.min)
            .show(ctx, |ui| {
                let (bg_rect, bg_resp) =
                    ui.allocate_exact_size(stage_area_rect.size(), Sense::click_and_drag());
                let painter = ui.painter().with_clip_rect(bg_rect);
                let bg_col = if pal.is_dark {
                    Color32::from_rgba_unmultiplied(24, 26, 31, 244)
                } else {
                    Color32::from_rgba_unmultiplied(24, 28, 36, 228)
                };
                painter.rect_filled(bg_rect, Rounding::ZERO, bg_col);

                let img_center = bg_rect.center() + viewer.pan;
                let img_rect = Rect::from_center_size(img_center, Vec2::new(disp_w, disp_h));

                if let Some(ref tex) = active_tex {
                    painter.image(
                        tex.id(),
                        img_rect,
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    painter.rect_stroke(img_rect, Rounding::ZERO, Stroke::new(1.0_f32, pal.border));

                    if bg_resp.dragged_by(egui::PointerButton::Primary) {
                        viewer.pan += bg_resp.drag_delta();
                        viewer.pan.x = viewer.pan.x.clamp(-max_pan_x, max_pan_x);
                        viewer.pan.y = viewer.pan.y.clamp(-max_pan_y, max_pan_y);
                        ctx.set_cursor_icon(CursorIcon::Grabbing);
                    } else if let Some(ptr) = bg_resp.hover_pos() {
                        if img_rect.contains(ptr) && (max_pan_x > 1.0 || max_pan_y > 1.0) {
                            ctx.set_cursor_icon(CursorIcon::Grab);
                        }
                    }

                    if bg_resp.double_clicked() {
                        if (viewer.zoom - 1.0).abs() < 0.05 {
                            viewer.zoom = 2.0;
                        } else {
                            viewer.zoom = 1.0;
                            viewer.pan = Vec2::ZERO;
                        }
                    } else if bg_resp.clicked() {
                        let ptr = bg_resp
                            .interact_pointer_pos()
                            .or_else(|| ctx.input(|i| i.pointer.latest_pos()));
                        if ptr.map(|p| !img_rect.contains(p)).unwrap_or(false) {
                            should_close = true;
                        }
                    }
                } else {
                    painter.rect_filled(img_rect, Rounding::same(8.0), pal.bg_elevated);
                    painter.rect_stroke(
                        img_rect,
                        Rounding::same(8.0),
                        Stroke::new(1.0_f32, pal.border),
                    );
                    painter.text(
                        img_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "Đang tải hình ảnh…",
                        FontId::proportional(13.0),
                        pal.text_primary,
                    );
                    if bg_resp.clicked() {
                        should_close = true;
                    }
                }

                // Floating close button (top-right of the stage), always visible.
                let close_r = Rect::from_center_size(
                    Pos2::new(bg_rect.right() - 30.0, bg_rect.top() + 30.0),
                    Vec2::splat(36.0),
                );
                let close_resp = ui
                    .interact(close_r, Id::new("img_viewer_float_close"), Sense::click())
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text("Đóng (Esc)");
                painter.circle_filled(
                    close_r.center(),
                    18.0,
                    Color32::from_black_alpha(if close_resp.hovered() { 200 } else { 130 }),
                );
                draw_lucide_icon(&painter, close_r.center(), lucide::X, 16.0, Color32::WHITE);
                if close_resp.clicked() {
                    should_close = true;
                }

                if gallery_len > 1 {
                    // Counter pill (top centre).
                    let counter = format!("{} / {}", viewer.gallery_index + 1, gallery_len);
                    let pill = Rect::from_center_size(
                        Pos2::new(bg_rect.center().x, bg_rect.top() + 26.0),
                        Vec2::new(72.0, 26.0),
                    );
                    painter.rect_filled(pill, Rounding::same(13.0), Color32::from_black_alpha(150));
                    painter.text(
                        pill.center(),
                        egui::Align2::CENTER_CENTER,
                        counter,
                        FontId::proportional(12.5),
                        Color32::WHITE,
                    );

                    // Prev / next arrows (vertically centred on the stage).
                    let strip_h = 72.0;
                    let mid_y = (bg_rect.top() + bg_rect.bottom() - strip_h) * 0.5;
                    for (dir, x, icon, tip) in [
                        (-1i32, bg_rect.left() + 40.0, lucide::CHEVRON_LEFT, "Ảnh trước (←)"),
                        (1i32, bg_rect.right() - 40.0, lucide::CHEVRON_RIGHT, "Ảnh sau (→)"),
                    ] {
                        let target = viewer.gallery_index as i64 + dir as i64;
                        if target < 0 || target >= gallery_len as i64 {
                            continue;
                        }
                        let r = Rect::from_center_size(Pos2::new(x, mid_y), Vec2::splat(46.0));
                        let resp = ui
                            .interact(r, Id::new(("img_viewer_nav", dir)), Sense::click())
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .on_hover_text(tip);
                        painter.circle_filled(
                            r.center(),
                            23.0,
                            Color32::from_black_alpha(if resp.hovered() { 200 } else { 120 }),
                        );
                        draw_lucide_icon(&painter, r.center(), icon, 22.0, Color32::WHITE);
                        if resp.clicked() {
                            go_to = Some(target as usize);
                        }
                    }

                    // Thumbnail strip (bottom centre).
                    let cell = 52.0_f32;
                    let gap = 6.0_f32;
                    let total_w = strip.len() as f32 * (cell + gap) - gap;
                    let strip_rect = Rect::from_center_size(
                        Pos2::new(bg_rect.center().x, bg_rect.bottom() - strip_h * 0.5),
                        Vec2::new(total_w + 16.0, cell + 12.0),
                    );
                    painter.rect_filled(strip_rect, Rounding::same(10.0), Color32::from_black_alpha(140));
                    let mut x = strip_rect.left() + 8.0;
                    for (i, tex) in &strip {
                        let r = Rect::from_min_size(
                            Pos2::new(x, strip_rect.top() + 6.0),
                            Vec2::splat(cell),
                        );
                        x += cell + gap;
                        let resp = ui
                            .interact(r, Id::new(("img_viewer_thumb", *i)), Sense::click())
                            .on_hover_cursor(CursorIcon::PointingHand);
                        match tex {
                            Some(t) => {
                                // Centre-crop to a square.
                                let [tw, th] = t.size();
                                let (tw, th) = (tw.max(1) as f32, th.max(1) as f32);
                                let uv = if tw > th {
                                    let d = (1.0 - th / tw) * 0.5;
                                    Rect::from_min_max(Pos2::new(d, 0.0), Pos2::new(1.0 - d, 1.0))
                                } else {
                                    let d = (1.0 - tw / th) * 0.5;
                                    Rect::from_min_max(Pos2::new(0.0, d), Pos2::new(1.0, 1.0 - d))
                                };
                                painter.image(t.id(), r, uv, Color32::WHITE);
                            }
                            None => {
                                painter.rect_filled(r, Rounding::same(4.0), pal.bg_elevated);
                            }
                        }
                        let current = *i == viewer.gallery_index;
                        painter.rect_stroke(
                            r,
                            Rounding::same(4.0),
                            if current {
                                Stroke::new(2.5_f32, pal.primary)
                            } else if resp.hovered() {
                                Stroke::new(1.5_f32, Color32::WHITE)
                            } else {
                                Stroke::new(1.0_f32, Color32::from_white_alpha(40))
                            },
                        );
                        if !current {
                            painter.rect_filled(r, Rounding::same(4.0), Color32::from_black_alpha(70));
                        }
                        if resp.clicked() && !current {
                            go_to = Some(*i);
                        }
                    }
                }
            });
        // 3. Clean Unified Top Toolbar Bar (docked under custom title bar, matching Atom One Dark pal.bg_sidebar)
        let clean_title = {
            let mut t = viewer.title.trim().trim_start_matches(lucide::IMAGE).trim();
            if let Some(paren_idx) = t.rfind(" (") {
                if t[paren_idx..].contains('×')
                    || t[paren_idx..].contains("KB")
                    || t[paren_idx..].contains("MB")
                {
                    t = t[..paren_idx].trim();
                }
            }
            if t.is_empty() {
                "Hình ảnh đính kèm"
            } else {
                t
            }
        };

        egui::Area::new(Id::new("image_viewer_top_bar"))
            .order(egui::Order::Tooltip)
            .fixed_pos(toolbar_rect.min)
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(pal.bg_sidebar)
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .inner_margin(Margin::symmetric(16.0, 6.0))
                    .show(ui, |ui| {
                        ui.set_min_size(Vec2::new(
                            (toolbar_rect.width() - 32.0).max(200.0),
                            toolbar_h - 12.0,
                        ));
                        ui.set_max_size(Vec2::new(
                            (toolbar_rect.width() - 32.0).max(200.0),
                            toolbar_h - 12.0,
                        ));
                        ui.horizontal_centered(|ui| {
                            // Left: Subtle icon badge + filename + sender/time/dimensions
                            let (badge_r, _) =
                                ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                            ui.painter()
                                .rect_filled(badge_r, Rounding::same(6.0), pal.bg_elevated);
                            draw_icon_image(
                                ui.painter(),
                                badge_r.center(),
                                15.0,
                                pal.primary_hover,
                            );
                            ui.add_space(4.0);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.label(
                                    RichText::new(truncate_chars(clean_title, 44))
                                        .size(13.0)
                                        .color(pal.text_primary)
                                        .strong(),
                                );
                                let dim_str = match natural_dims {
                                    Some((tw, th)) => format!(" · {tw}×{th} px"),
                                    None => String::new(),
                                };
                                let sub = if viewer.time.is_empty() {
                                    format!("{}{dim_str}", viewer.sender)
                                } else {
                                    format!(
                                        "Gửi bởi {} lúc {}{dim_str}",
                                        viewer.sender, viewer.time
                                    )
                                };
                                ui.label(RichText::new(sub).size(11.0).color(pal.text_muted));
                            });

                            // Right: Unified Zoom + Actions + Close
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;

                                // Close button (30x28, Atom One Dark style)
                                let (close_r, close_resp) =
                                    ui.allocate_exact_size(Vec2::new(30.0, 28.0), Sense::click());
                                ui.painter().rect_filled(
                                    close_r,
                                    Rounding::same(6.0),
                                    if close_resp.hovered() {
                                        pal.danger
                                    } else {
                                        pal.bg_elevated
                                    },
                                );
                                ui.painter().rect_stroke(
                                    close_r,
                                    Rounding::same(6.0),
                                    Stroke::new(1.0_f32, pal.border),
                                );
                                draw_lucide_icon(
                                    ui.painter(),
                                    close_r.center(),
                                    lucide::X,
                                    14.5,
                                    if close_resp.hovered() {
                                        Color32::WHITE
                                    } else {
                                        pal.text_secondary
                                    },
                                );
                                if close_resp
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text("Đóng xem ảnh (Esc)")
                                    .clicked()
                                {
                                    should_close = true;
                                }

                                if !viewer.full_url.is_empty() {
                                    let save_btn = egui::Button::new(
                                        RichText::new(format!("{} Tải về", lucide::DOWNLOAD))
                                            .size(11.8)
                                            .color(pal.text_primary),
                                    )
                                    .fill(pal.bg_elevated)
                                    .stroke(Stroke::new(1.0_f32, pal.border))
                                    .rounding(Rounding::same(6.0))
                                    .min_size(Vec2::new(72.0, 28.0));
                                    if ui
                                        .add(save_btn)
                                        .on_hover_cursor(CursorIcon::PointingHand)
                                        .on_hover_text("Tải ảnh về máy (thư mục Downloads)")
                                        .clicked()
                                    {
                                        self.save_media(
                                            viewer.full_url.clone(),
                                            viewer.title.clone(),
                                        );
                                    }

                                    let ext_btn = egui::Button::new(
                                        RichText::new(format!("{} Mở gốc", lucide::EXTERNAL_LINK))
                                            .size(11.8)
                                            .color(pal.text_primary),
                                    )
                                    .fill(pal.bg_elevated)
                                    .stroke(Stroke::new(1.0_f32, pal.border))
                                    .rounding(Rounding::same(6.0))
                                    .min_size(Vec2::new(72.0, 28.0));
                                    if ui
                                        .add(ext_btn)
                                        .on_hover_cursor(CursorIcon::PointingHand)
                                        .on_hover_text(&viewer.full_url)
                                        .clicked()
                                    {
                                        if let Err(e) = open_external_url(&viewer.full_url) {
                                            self.show_toast(format!("⚠️ {e}"));
                                        }
                                    }

                                    let copy_btn = egui::Button::new(
                                        RichText::new(format!("{} Sao chép", lucide::COPY))
                                            .size(11.8)
                                            .color(pal.text_secondary),
                                    )
                                    .fill(pal.bg_elevated)
                                    .stroke(Stroke::new(1.0_f32, pal.border))
                                    .rounding(Rounding::same(6.0))
                                    .min_size(Vec2::new(78.0, 28.0));
                                    if ui
                                        .add(copy_btn)
                                        .on_hover_cursor(CursorIcon::PointingHand)
                                        .clicked()
                                    {
                                        ui.ctx().copy_text(viewer.full_url.clone());
                                        self.show_toast("Đã sao chép đường dẫn ảnh vào bộ nhớ tạm");
                                    }
                                }

                                let zin_btn = egui::Button::new(
                                    RichText::new(lucide::PLUS)
                                        .size(12.5)
                                        .color(pal.text_secondary),
                                )
                                .fill(pal.bg_elevated)
                                .stroke(Stroke::new(1.0_f32, pal.border))
                                .rounding(Rounding::same(6.0))
                                .min_size(Vec2::new(28.0, 28.0));
                                if ui
                                    .add(zin_btn)
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text("Phóng to (+25%)")
                                    .clicked()
                                {
                                    viewer.zoom = (viewer.zoom + 0.25).min(8.0);
                                }

                                let zoom_pct = format!("{:.0}%", viewer.zoom * 100.0);
                                let zreset_btn = egui::Button::new(
                                    RichText::new(zoom_pct)
                                        .size(11.8)
                                        .color(pal.primary_hover)
                                        .strong(),
                                )
                                .fill(pal.bg_input)
                                .stroke(Stroke::new(1.0_f32, pal.border))
                                .rounding(Rounding::same(6.0))
                                .min_size(Vec2::new(50.0, 28.0));
                                if ui
                                    .add(zreset_btn)
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text("Đặt lại 100% (hoặc nhấp đúp vào ảnh)")
                                    .clicked()
                                {
                                    viewer.zoom = 1.0;
                                    viewer.pan = Vec2::ZERO;
                                }

                                let zout_btn = egui::Button::new(
                                    RichText::new(lucide::MINUS)
                                        .size(12.5)
                                        .color(pal.text_secondary),
                                )
                                .fill(pal.bg_elevated)
                                .stroke(Stroke::new(1.0_f32, pal.border))
                                .rounding(Rounding::same(6.0))
                                .min_size(Vec2::new(28.0, 28.0));
                                if ui
                                    .add(zout_btn)
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text("Thu nhỏ (-25%)")
                                    .clicked()
                                {
                                    viewer.zoom = (viewer.zoom - 0.25).max(0.25);
                                    if viewer.zoom <= 1.0 {
                                        viewer.pan = Vec2::ZERO;
                                    }
                                }
                            });
                        });
                    });
            });

        if let Some(idx) = go_to.filter(|_| !should_close) {
            self.show_gallery_photo(&mut viewer, idx);
        }
        if should_close {
            if let Some(ref hk) = viewer.hd_tex_key {
                self.sticker_textures.remove(hk);
                self.texture_lru.remove(hk);
            }
            self.image_viewer = None;
        } else {
            self.image_viewer = Some(viewer);
        }
    }

    /// Photos of the open conversation in display order, as gallery entries.
    fn build_photo_gallery(&self) -> Vec<GalleryPhoto> {
        let Some(thread) = self.threads.get(self.selected_thread_index) else {
            return Vec::new();
        };
        thread
            .messages
            .iter()
            .filter(|m| m.text.trim() != crate::chat::VANISH_EXPIRED_TEXT)
            .filter(|m| is_zalo_photo_message(m))
            .filter_map(|m| {
                let thumb = photo_primary_url(m)?;
                Some(GalleryPhoto {
                    tex_key: crate::gui::thumb_cache_key(thumb),
                    thumb_url: thumb.to_string(),
                    full_url: photo_open_target(m, thumb),
                    title: m.link_title.clone().unwrap_or_else(|| "Hình ảnh".to_string()),
                    sender: if m.is_outgoing { "Bạn".to_string() } else { m.sender.clone() },
                    time: m.time.clone(),
                })
            })
            .collect()
    }

    /// Switch the viewer to gallery entry `idx` (reset zoom, load HD, prefetch neighbours).
    fn show_gallery_photo(&mut self, viewer: &mut ImageViewerModal, idx: usize) {
        let Some(photo) = viewer.gallery.get(idx).cloned() else {
            return;
        };
        viewer.gallery_index = idx;
        viewer.tex_key = photo.tex_key.clone();
        viewer.full_url = photo.full_url.clone();
        viewer.title = photo.title;
        viewer.sender = photo.sender;
        viewer.time = photo.time;
        viewer.zoom = 1.0;
        viewer.pan = Vec2::ZERO;
        if !photo.thumb_url.is_empty() {
            self.request_sticker_image(photo.tex_key, photo.thumb_url);
        }
        viewer.hd_tex_key = self.request_hd_texture(&photo.full_url);
        self.prefetch_gallery_neighbours(viewer);
    }

    /// Start loading the previous and next photos so stepping feels instant.
    fn prefetch_gallery_neighbours(&mut self, viewer: &ImageViewerModal) {
        let i = viewer.gallery_index;
        for n in [i.checked_sub(1), i.checked_add(1)].into_iter().flatten() {
            if let Some(g) = viewer.gallery.get(n) {
                if !g.thumb_url.is_empty() {
                    self.request_sticker_image(g.tex_key.clone(), g.thumb_url.clone());
                }
            }
        }
    }

    pub(super) fn render_map_viewer_modal(&mut self, ctx: &egui::Context, pal: &ThemePalette) {
        let Some(mut viewer) = self.map_viewer.clone() else {
            return;
        };

        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.map_viewer = None;
            return;
        }

        let screen_rect = ctx.screen_rect();
        let viewer_top = (screen_rect.top() + 32.0).min(screen_rect.bottom());
        let toolbar_h = 46.0_f32;
        let toolbar_rect = Rect::from_min_max(
            Pos2::new(screen_rect.left(), viewer_top),
            Pos2::new(
                screen_rect.right(),
                (viewer_top + toolbar_h).min(screen_rect.bottom()),
            ),
        );
        let stage_area_rect = Rect::from_min_max(
            Pos2::new(screen_rect.left(), toolbar_rect.bottom()),
            screen_rect.max,
        );
        let mut should_close = false;

        let scroll_y = ctx.input(|i| {
            if i.raw_scroll_delta.y.abs() > 0.1 {
                i.raw_scroll_delta.y
            } else {
                i.smooth_scroll_delta.y
            }
        });
        if scroll_y.abs() > 0.1 {
            if let Some(ptr) = ctx.input(|i| i.pointer.hover_pos()) {
                if stage_area_rect.contains(ptr) {
                    if scroll_y > 0.0 {
                        viewer.zoom = (viewer.zoom + 1).clamp(3, 18);
                    } else {
                        viewer.zoom = viewer.zoom.saturating_sub(1).clamp(3, 18);
                    }
                    viewer.drag_offset = Vec2::ZERO;
                }
            }
        }

        let raw_w = (stage_area_rect.width() - 48.0).clamp(320.0, 768.0).round() as u32;
        let raw_h = (stage_area_rect.height() - 48.0)
            .clamp(240.0, 512.0)
            .round() as u32;
        let map_w = ((raw_w / 32) * 32).clamp(320, 768);
        let map_h = ((raw_h / 32) * 32).clamp(224, 512);
        let tex_key = crate::location::map_preview_cache_key(
            viewer.center_lat,
            viewer.center_lon,
            viewer.zoom,
            map_w,
            map_h,
        );

        if !self.map_textures.contains_key(&tex_key)
            && !self.failed_maps.contains_key(&tex_key)
            && self.loading_maps.insert(tex_key.clone())
        {
            let sent = WORKER_TX.get().is_some_and(|tx| {
                tx.send(WorkerCmd::FetchMapPreview {
                    key: tex_key.clone(),
                    lat: viewer.center_lat,
                    lon: viewer.center_lon,
                    zoom: viewer.zoom,
                    width: map_w,
                    height: map_h,
                })
                .is_ok()
            });
            if !sent {
                self.loading_maps.remove(&tex_key);
                self.failed_maps
                    .insert(tex_key.clone(), "Kết nối nền không khả dụng".to_string());
            }
        }

        let active_tex = self.map_textures.get(&tex_key).cloned();
        let failed_err = self.failed_maps.get(&tex_key).cloned();
        let coords_text = crate::location::format_coords(viewer.lat, viewer.lon);

        egui::Area::new(Id::new("map_viewer_backdrop"))
            .order(egui::Order::Foreground)
            .constrain(false)
            .fixed_pos(stage_area_rect.min)
            .show(ctx, |ui| {
                let (bg_rect, bg_resp) =
                    ui.allocate_exact_size(stage_area_rect.size(), Sense::click_and_drag());
                let painter = ui.painter().with_clip_rect(bg_rect);
                let bg_col = if pal.is_dark {
                    Color32::from_rgba_unmultiplied(24, 26, 31, 244)
                } else {
                    Color32::from_rgba_unmultiplied(24, 28, 36, 228)
                };
                painter.rect_filled(bg_rect, Rounding::ZERO, bg_col);

                let map_rect =
                    Rect::from_center_size(bg_rect.center(), Vec2::new(map_w as f32, map_h as f32));
                let map_painter = ui.painter().with_clip_rect(map_rect);

                if bg_resp.dragged() {
                    viewer.drag_offset += bg_resp.drag_delta();
                    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                } else if bg_resp.drag_stopped() && viewer.drag_offset.length_sq() > 1.0 {
                    let (cx, cy) = crate::location::lat_lon_to_world_px(
                        viewer.center_lat,
                        viewer.center_lon,
                        viewer.zoom,
                    );
                    let (new_lat, new_lon) = crate::location::world_px_to_lat_lon(
                        cx - viewer.drag_offset.x as f64,
                        cy - viewer.drag_offset.y as f64,
                        viewer.zoom,
                    );
                    viewer.center_lat = new_lat;
                    viewer.center_lon = new_lon;
                    viewer.drag_offset = Vec2::ZERO;
                } else if bg_resp.clicked() {
                    if let Some(ptr) = bg_resp.interact_pointer_pos() {
                        if !map_rect.contains(ptr) {
                            should_close = true;
                        }
                    }
                }

                if let Some(ref tex) = active_tex {
                    let shifted_rect = map_rect.translate(viewer.drag_offset);
                    map_painter.rect_filled(
                        map_rect,
                        Rounding::same(10.0),
                        Color32::from_rgb(226, 232, 240),
                    );
                    map_painter.image(
                        tex.id(),
                        shifted_rect,
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );
                } else {
                    messages::paint_map_fallback_grid(&map_painter, map_rect, pal.is_dark);
                    let status_text = failed_err.as_deref().unwrap_or("Đang tải bản đồ chi tiết…");
                    let galley = ui.fonts(|f| {
                        f.layout_no_wrap(
                            status_text.to_string(),
                            FontId::proportional(13.0),
                            Color32::WHITE,
                        )
                    });
                    let badge_rect = Rect::from_center_size(
                        Pos2::new(map_rect.center().x, map_rect.bottom() - 28.0),
                        galley.size() + Vec2::new(20.0, 10.0),
                    );
                    map_painter.rect_filled(
                        badge_rect,
                        Rounding::same(12.0),
                        Color32::from_rgba_unmultiplied(15, 23, 42, 200),
                    );
                    map_painter.galley(
                        badge_rect.min + Vec2::new(10.0, 5.0),
                        galley,
                        Color32::WHITE,
                    );
                }

                let (pin_wx, pin_wy) =
                    crate::location::lat_lon_to_world_px(viewer.lat, viewer.lon, viewer.zoom);
                let (ctr_wx, ctr_wy) = crate::location::lat_lon_to_world_px(
                    viewer.center_lat,
                    viewer.center_lon,
                    viewer.zoom,
                );
                let world_size = (1u64 << viewer.zoom.min(crate::location::MAX_ZOOM)) as f64
                    * crate::location::TILE_SIZE as f64;
                let half_world = world_size * 0.5;
                let mut dx = pin_wx - ctr_wx;
                if dx > half_world {
                    dx -= world_size;
                } else if dx < -half_world {
                    dx += world_size;
                }
                let pin_pos = map_rect.center()
                    + Vec2::new(dx as f32, (pin_wy - ctr_wy) as f32)
                    + viewer.drag_offset;
                messages::paint_map_pin(&map_painter, pin_pos);

                let attr_galley = ui.fonts(|f| {
                    f.layout_no_wrap(
                        "© OpenStreetMap contributors".to_string(),
                        FontId::proportional(10.5),
                        Color32::from_rgb(30, 41, 59),
                    )
                });
                let pill_size = attr_galley.size() + Vec2::new(10.0, 6.0);
                let pill_rect = Rect::from_min_size(
                    Pos2::new(
                        map_rect.right() - pill_size.x - 8.0,
                        map_rect.bottom() - pill_size.y - 8.0,
                    ),
                    pill_size,
                );
                map_painter.rect_filled(
                    pill_rect,
                    Rounding::same(4.0),
                    Color32::from_rgba_unmultiplied(255, 255, 255, 215),
                );
                map_painter.galley(
                    pill_rect.min + Vec2::new(5.0, 3.0),
                    attr_galley,
                    Color32::from_rgb(30, 41, 59),
                );

                painter.rect_stroke(
                    map_rect,
                    Rounding::same(10.0),
                    Stroke::new(1.5_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 70)),
                );
            });

        egui::Area::new(Id::new("map_viewer_toolbar"))
            .order(egui::Order::Foreground)
            .constrain(false)
            .fixed_pos(toolbar_rect.min)
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(Color32::from_rgba_unmultiplied(15, 23, 42, 240))
                    .inner_margin(Margin::symmetric(14.0, 6.0))
                    .show(ui, |ui| {
                        ui.set_min_size(Vec2::new(toolbar_rect.width(), toolbar_h - 12.0));
                        ui.horizontal(|ui| {
                            let heading = viewer
                                .title
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .unwrap_or("Bản đồ vị trí");
                            ui.label(
                                RichText::new(format!("{} {heading}", lucide::PIN))
                                    .size(14.0)
                                    .strong()
                                    .color(Color32::WHITE),
                            );
                            let mut meta_parts =
                                vec![format!("({coords_text}) · z{}", viewer.zoom)];
                            if let Some(addr) = viewer
                                .address
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                            {
                                meta_parts.push(addr.to_string());
                            }
                            if !viewer.sender.is_empty() {
                                let by = if viewer.time.is_empty() {
                                    viewer.sender.clone()
                                } else {
                                    format!("{} · {}", viewer.sender, viewer.time)
                                };
                                meta_parts.push(by);
                            }
                            ui.label(
                                RichText::new(meta_parts.join(" · "))
                                    .size(12.0)
                                    .color(Color32::from_rgb(186, 200, 220)),
                            );

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.button(format!("{} Đóng", lucide::X)).clicked() {
                                    should_close = true;
                                }
                                if ui
                                    .button(format!("{} Sao chép tọa độ", lucide::COPY))
                                    .clicked()
                                {
                                    ctx.copy_text(coords_text.clone());
                                    self.show_toast("Đã sao chép tọa độ".to_string());
                                }
                                if ui
                                    .button(format!("{} OpenStreetMap", lucide::GLOBE))
                                    .clicked()
                                {
                                    let _ =
                                        messages::open_external_url(&crate::location::osm_web_url(
                                            viewer.lat,
                                            viewer.lon,
                                            viewer.zoom,
                                        ));
                                }
                                if ui
                                    .button(format!("{} Google Maps", lucide::EXTERNAL_LINK))
                                    .clicked()
                                {
                                    let _ = messages::open_external_url(
                                        &crate::location::google_maps_url(viewer.lat, viewer.lon),
                                    );
                                }
                                if ui.button(format!("{} Về ghim", lucide::PIN)).clicked() {
                                    viewer.center_lat = viewer.lat;
                                    viewer.center_lon = viewer.lon;
                                    viewer.drag_offset = Vec2::ZERO;
                                }
                                if failed_err.is_some()
                                    && ui.button(format!("{} Thử lại", lucide::REFRESH)).clicked()
                                {
                                    self.failed_maps.remove(&tex_key);
                                    if self.loading_maps.insert(tex_key.clone()) {
                                        let sent = WORKER_TX.get().is_some_and(|tx| {
                                            tx.send(WorkerCmd::FetchMapPreview {
                                                key: tex_key.clone(),
                                                lat: viewer.center_lat,
                                                lon: viewer.center_lon,
                                                zoom: viewer.zoom,
                                                width: map_w,
                                                height: map_h,
                                            })
                                            .is_ok()
                                        });
                                        if !sent {
                                            self.loading_maps.remove(&tex_key);
                                            self.failed_maps.insert(
                                                tex_key.clone(),
                                                "Kết nối nền không khả dụng".to_string(),
                                            );
                                        }
                                    }
                                }
                                if ui.button(lucide::PLUS).on_hover_text("Phóng to").clicked() {
                                    viewer.zoom = (viewer.zoom + 1).clamp(3, 18);
                                    viewer.drag_offset = Vec2::ZERO;
                                }
                                if ui.button(lucide::MINUS).on_hover_text("Thu nhỏ").clicked() {
                                    viewer.zoom = viewer.zoom.saturating_sub(1).clamp(3, 18);
                                    viewer.drag_offset = Vec2::ZERO;
                                }
                            });
                        });
                    });
            });

        if should_close {
            self.map_viewer = None;
        } else {
            self.map_viewer = Some(viewer);
        }
    }

    pub(super) fn render_video_player_modal(&mut self, ctx: &egui::Context, pal: &ThemePalette) {
        let Some(mut viewer) = self.video_player.clone() else {
            return;
        };

        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.video_player = None;
            return;
        }

        let screen_rect = ctx.screen_rect();
        // Start below the 32px custom frameless title bar so window controls stay accessible
        let viewer_top = (screen_rect.top() + 32.0).min(screen_rect.bottom());
        let toolbar_h = 46.0_f32;
        let toolbar_rect = Rect::from_min_max(
            Pos2::new(screen_rect.left(), viewer_top),
            Pos2::new(
                screen_rect.right(),
                (viewer_top + toolbar_h).min(screen_rect.bottom()),
            ),
        );
        let stage_area_rect = Rect::from_min_max(
            Pos2::new(screen_rect.left(), toolbar_rect.bottom()),
            screen_rect.max,
        );
        let mut should_close = false;
        let mut trigger_play = ctx.input(|i| i.key_pressed(Key::Space) || i.key_pressed(Key::Enter));

        // Check if video file has finished downloading to media/videos dir
        if !viewer.is_downloaded {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
            let hash = crate::crypto::md5_hex(&viewer.url);
            let temp_file = crate::storage_manager::ensure_media_category_dir(
                &self.user_uin,
                crate::storage_manager::MediaCategory::Videos,
            )
            .join(format!("zlite_video_{hash}.mp4"));
            if temp_file.exists()
                && std::fs::metadata(&temp_file).map(|m| m.len() > 0).unwrap_or(false)
            {
                viewer.cached_path = Some(temp_file.clone());
                viewer.is_downloaded = true;
                viewer.is_downloading = false;
                if viewer.play_on_download {
                    viewer.play_on_download = false;
                    let _ = open_external_url(temp_file.to_str().unwrap_or(&viewer.url));
                    self.show_toast("🎬 Đang phát video bằng Windows Media Player…");
                }
            }
        }

        let active_tex = viewer
            .thumb_key
            .as_ref()
            .and_then(|k| self.sticker_textures.get(k))
            .cloned();

        let max_stage_w = (stage_area_rect.width() - 48.0).max(160.0);
        let max_stage_h = (stage_area_rect.height() - 96.0).max(120.0);

        let (disp_w, disp_h) = if let Some(ref tex) = active_tex {
            let [tw, th] = tex.size();
            let tw_f = (tw.max(1)) as f32;
            let th_f = (th.max(1)) as f32;
            let fit_scale = (max_stage_w / tw_f).min(max_stage_h / th_f).min(2.0);
            (tw_f * fit_scale, th_f * fit_scale)
        } else {
            (480.0_f32.min(max_stage_w), 270.0_f32.min(max_stage_h))
        };

        egui::Area::new(Id::new("video_player_backdrop"))
            .order(egui::Order::Foreground)
            .constrain(false)
            .fixed_pos(stage_area_rect.min)
            .show(ctx, |ui| {
                let (bg_rect, bg_resp) =
                    ui.allocate_exact_size(stage_area_rect.size(), Sense::click());
                let painter = ui.painter().with_clip_rect(bg_rect);
                let bg_col = Color32::from_rgba_unmultiplied(12, 14, 18, 248);
                painter.rect_filled(bg_rect, Rounding::ZERO, bg_col);

                let video_center = Pos2::new(bg_rect.center().x, bg_rect.center().y - 28.0);
                let video_rect = Rect::from_center_size(video_center, Vec2::new(disp_w, disp_h));

                if let Some(ref tex) = active_tex {
                    painter.image(
                        tex.id(),
                        video_rect,
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    painter.rect_stroke(
                        video_rect,
                        Rounding::same(8.0),
                        Stroke::new(1.0_f32, pal.border),
                    );

                    let center_btn_r =
                        Rect::from_center_size(video_rect.center(), Vec2::splat(68.0));
                    let is_hovered = bg_resp
                        .hover_pos()
                        .map(|p| video_rect.contains(p))
                        .unwrap_or(false);

                    let btn_col = if is_hovered {
                        pal.primary
                    } else {
                        Color32::from_black_alpha(150)
                    };
                    painter.circle_filled(center_btn_r.center(), 34.0, btn_col);
                    painter.circle_stroke(
                        center_btn_r.center(),
                        34.0,
                        Stroke::new(1.5_f32, Color32::WHITE),
                    );
                    draw_icon_play(
                        &painter,
                        center_btn_r.center() + Vec2::new(3.0, 0.0),
                        28.0,
                        Color32::WHITE,
                    );

                    let hint_pos = center_btn_r.center() + Vec2::new(0.0, 48.0);
                    painter.text(
                        hint_pos,
                        egui::Align2::CENTER_CENTER,
                        if viewer.is_downloading { "⏳ Đang tải video…" } else { "▶ Bấm để phát video" },
                        FontId::proportional(13.0),
                        Color32::WHITE,
                    );

                    if bg_resp.clicked() {
                        let ptr = bg_resp
                            .interact_pointer_pos()
                            .or_else(|| ctx.input(|i| i.pointer.latest_pos()));
                        if let Some(p) = ptr {
                            if video_rect.contains(p) {
                                trigger_play = true;
                            } else {
                                should_close = true;
                            }
                        }
                    }
                } else {
                    painter.rect_filled(video_rect, Rounding::same(8.0), pal.bg_elevated);
                    painter.rect_stroke(
                        video_rect,
                        Rounding::same(8.0),
                        Stroke::new(1.0_f32, pal.border),
                    );
                    painter.text(
                        video_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        if viewer.is_downloading { "⏳ Đang tải video…" } else { "▶ Bấm để phát video" },
                        FontId::proportional(14.0),
                        pal.text_primary,
                    );
                    if bg_resp.clicked() {
                        trigger_play = true;
                    }
                }
            });

        let controls_w = (stage_area_rect.width() - 48.0).clamp(320.0, 520.0);
        let controls_h = 48.0_f32;
        let controls_pos = Pos2::new(
            stage_area_rect.center().x - controls_w * 0.5,
            (stage_area_rect.bottom() - controls_h - 20.0).max(stage_area_rect.top() + 60.0),
        );

        egui::Area::new(Id::new("video_player_controls"))
            .order(egui::Order::Tooltip)
            .fixed_pos(controls_pos)
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(Color32::from_rgba_unmultiplied(26, 29, 36, 240))
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .rounding(Rounding::same(24.0))
                    .inner_margin(Margin::symmetric(14.0, 6.0))
                    .show(ui, |ui| {
                        ui.set_min_size(Vec2::new(controls_w - 28.0, controls_h - 12.0));
                        ui.set_max_size(Vec2::new(controls_w - 28.0, controls_h - 12.0));
                        ui.horizontal_centered(|ui| {
                            let play_label = if viewer.is_downloading {
                                "⏳ Đang tải video…"
                            } else {
                                "▶  Phát video"
                            };
                            let play_btn = egui::Button::new(
                                RichText::new(play_label)
                                    .size(13.0)
                                    .color(pal.primary_fg)
                                    .strong(),
                            )
                            .fill(pal.primary)
                            .stroke(Stroke::new(1.0_f32, pal.primary_hover))
                            .rounding(Rounding::same(16.0))
                            .min_size(Vec2::new(130.0, 32.0));
                            if ui
                                .add(play_btn)
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .on_hover_text("Phát video đầy đủ âm thanh và hình ảnh (Windows Media Player)")
                                .clicked()
                            {
                                trigger_play = true;
                            }

                            ui.add_space(8.0);

                            let status_text = if viewer.is_downloaded {
                                "✅ Đã tải về bộ nhớ đệm"
                            } else {
                                "⏳ Đang kết nối máy chủ…"
                            };
                            ui.label(
                                RichText::new(status_text)
                                    .size(12.0)
                                    .color(pal.text_muted),
                            );

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;

                                // Close button [Esc]
                                let close_dock_btn = egui::Button::new(
                                    RichText::new("✕ Đóng")
                                        .size(11.8)
                                        .color(pal.text_secondary),
                                )
                                .fill(pal.bg_elevated)
                                .stroke(Stroke::new(1.0_f32, pal.border))
                                .rounding(Rounding::same(14.0))
                                .min_size(Vec2::new(64.0, 28.0));
                                if ui
                                    .add(close_dock_btn)
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text("Đóng xem video (Esc)")
                                    .clicked()
                                {
                                    should_close = true;
                                }

                                let os_btn = egui::Button::new(
                                    RichText::new(format!("{} Mở trình phát máy", lucide::EXTERNAL_LINK))
                                        .size(11.8)
                                        .color(pal.text_primary),
                                )
                                .fill(pal.bg_elevated)
                                .stroke(Stroke::new(1.0_f32, pal.border))
                                .rounding(Rounding::same(14.0))
                                .min_size(Vec2::new(130.0, 28.0));
                                if ui
                                    .add(os_btn)
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    trigger_play = true;
                                }
                            });
                        });
                    });
            });

        // Handle Play request (from click, space, enter, dock)
        if trigger_play {
            if let Some(ref cp) = viewer.cached_path {
                let _ = open_external_url(cp.to_str().unwrap_or(&viewer.url));
                self.show_toast("🎬 Đang phát video bằng Windows Media Player…");
            } else {
                let hash = crate::crypto::md5_hex(&viewer.url);
                let temp_path = crate::storage_manager::ensure_media_category_dir(
                    &self.user_uin,
                    crate::storage_manager::MediaCategory::Videos,
                )
                .join(format!("zlite_video_{hash}.mp4"));
                if temp_path.exists()
                    && std::fs::metadata(&temp_path).map(|m| m.len() > 0).unwrap_or(false)
                {
                    viewer.cached_path = Some(temp_path.clone());
                    viewer.is_downloaded = true;
                    viewer.is_downloading = false;
                    let _ = open_external_url(temp_path.to_str().unwrap_or(&viewer.url));
                    self.show_toast("🎬 Đang phát video bằng Windows Media Player…");
                } else {
                    viewer.play_on_download = true;
                    self.show_toast("⏳ Đang tải video để phát… Vui lòng đợi trong giây lát");
                }
            }
        }

        let clean_title = if viewer.title.trim().is_empty() || viewer.title == "Video" {
            "Xem Video".to_string()
        } else {
            truncate_chars(&viewer.title, 40).to_string()
        };

        egui::Area::new(Id::new("video_player_top_bar"))
            .order(egui::Order::Tooltip)
            .fixed_pos(toolbar_rect.min)
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(pal.bg_sidebar)
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .inner_margin(Margin::symmetric(16.0, 6.0))
                    .show(ui, |ui| {
                        ui.set_min_size(Vec2::new(
                            (toolbar_rect.width() - 32.0).max(200.0),
                            toolbar_h - 12.0,
                        ));
                        ui.set_max_size(Vec2::new(
                            (toolbar_rect.width() - 32.0).max(200.0),
                            toolbar_h - 12.0,
                        ));
                        ui.horizontal_centered(|ui| {
                            let (badge_r, _) =
                                ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                            ui.painter()
                                .rect_filled(badge_r, Rounding::same(6.0), pal.bg_elevated);
                            draw_lucide_icon(
                                ui.painter(),
                                badge_r.center(),
                                lucide::FILM,
                                15.0,
                                pal.primary_hover,
                            );
                            ui.add_space(4.0);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.label(
                                    RichText::new(&clean_title)
                                        .size(13.0)
                                        .color(pal.text_primary)
                                        .strong(),
                                );
                                let sub = if viewer.time.is_empty() {
                                    viewer.sender.clone()
                                } else {
                                    format!("Gửi bởi {} lúc {}", viewer.sender, viewer.time)
                                };
                                ui.label(RichText::new(sub).size(11.0).color(pal.text_muted));
                            });

                            // Right controls: Save to disk + Copy link + Close
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;

                                // Close button [X]
                                let (close_r, close_resp) =
                                    ui.allocate_exact_size(Vec2::new(30.0, 28.0), Sense::click());
                                ui.painter().rect_filled(
                                    close_r,
                                    Rounding::same(6.0),
                                    if close_resp.hovered() {
                                        pal.danger
                                    } else {
                                        pal.bg_elevated
                                    },
                                );
                                ui.painter().rect_stroke(
                                    close_r,
                                    Rounding::same(6.0),
                                    Stroke::new(1.0_f32, pal.border),
                                );
                                draw_lucide_icon(
                                    ui.painter(),
                                    close_r.center(),
                                    lucide::X,
                                    14.5,
                                    if close_resp.hovered() {
                                        Color32::WHITE
                                    } else {
                                        pal.text_secondary
                                    },
                                );
                                if close_resp
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text("Đóng xem video (Esc)")
                                    .clicked()
                                {
                                    should_close = true;
                                }

                                let save_btn = egui::Button::new(
                                    RichText::new("📥 Lưu về máy")
                                        .size(11.8)
                                        .color(pal.text_primary),
                                )
                                .fill(pal.bg_elevated)
                                .stroke(Stroke::new(1.0_f32, pal.border))
                                .rounding(Rounding::same(6.0))
                                .min_size(Vec2::new(88.0, 28.0));
                                if ui
                                    .add(save_btn)
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text("Lưu video vào thư mục Downloads")
                                    .clicked()
                                {
                                    let download_dir = crate::account_manager::os_downloads_dir();
                                    let _ = std::fs::create_dir_all(&download_dir);
                                    let dest_name = if viewer.title.ends_with(".mp4") {
                                        viewer.title.clone()
                                    } else {
                                        format!("zlite_video_{}.mp4", crate::login::unix_now())
                                    };
                                    let dest_path = download_dir.join(dest_name);

                                    if let Some(ref cp) = viewer.cached_path {
                                        if std::fs::copy(cp, &dest_path).is_ok() {
                                            self.show_toast(format!(
                                                "Đã lưu video vào {}",
                                                dest_path.display()
                                            ));
                                        } else {
                                            self.show_toast("Lỗi khi lưu video vào máy");
                                        }
                                    } else {
                                        self.save_media(viewer.url.clone(), viewer.title.clone());
                                    }
                                }

                                if !viewer.url.is_empty() {
                                    let copy_btn = egui::Button::new(
                                        RichText::new(format!("{} Sao chép", lucide::COPY))
                                            .size(11.8)
                                            .color(pal.text_secondary),
                                    )
                                    .fill(pal.bg_elevated)
                                    .stroke(Stroke::new(1.0_f32, pal.border))
                                    .rounding(Rounding::same(6.0))
                                    .min_size(Vec2::new(78.0, 28.0));
                                    if ui
                                        .add(copy_btn)
                                        .on_hover_cursor(CursorIcon::PointingHand)
                                        .clicked()
                                    {
                                        ui.ctx().copy_text(viewer.url.clone());
                                        self.show_toast(
                                            "Đã sao chép liên kết video vào bộ nhớ tạm",
                                        );
                                    }
                                }
                            });
                        });
                    });
            });

        if should_close {
            self.video_player = None;
        } else {
            self.video_player = Some(viewer);
        }
    }

    /// Detect an `http://` or `https://` URL in `self.input_message` and asynchronously fetch its
    /// OpenGraph / Zalo `parselink` metadata (`title`, `desc`, `thumb`, `src`).
    pub(super) fn resolve_composer_link_preview(
        &mut self,
        ctx: &egui::Context,
    ) -> Option<crate::chat::LinkMetadata> {
        let Some(url) = crate::chat::extract_first_url(&self.input_message) else {
            self.dismissed_link_preview_for.clear();
            return None;
        };
        if self.dismissed_link_preview_for == url {
            return None;
        }
        let elapsed = self.last_composer_edit_at.elapsed();
        let debounce = Duration::from_millis(200);
        if elapsed < debounce {
            ctx.request_repaint_after(debounce - elapsed + Duration::from_millis(15));
            return self.link_metadata_cache.get(&url).cloned();
        }
        if let Some(cached) = self.link_metadata_cache.get(&url).cloned() {
            return Some(cached);
        }
        if self.loading_link_previews.insert(url.clone()) {
            if let Some(tx) = WORKER_TX.get() {
                let _ = tx.send(WorkerCmd::ParseLinkPreview { url: url.clone() });
            }
        }
        let domain = url
            .split("://")
            .nth(1)
            .and_then(|r| r.split('/').next())
            .unwrap_or("Liên kết")
            .to_string();
        Some(crate::chat::LinkMetadata {
            url,
            title: "Đang tải thông tin liên kết…".into(),
            desc: String::new(),
            thumb: String::new(),
            src: domain,
        })
    }

    /// Render a floating Link Preview card (`egui::Area`) anchored directly above `composer_rect`
    /// when the user types or pastes a URL into the composer input.
    pub(super) fn render_composer_link_preview_popover(
        &mut self,
        ctx: &egui::Context,
        composer_rect: Rect,
        meta: &crate::chat::LinkMetadata,
        pal: &ThemePalette,
    ) {
        let strip_h = 72.0_f32;
        let strip_w = composer_rect.width().max(220.0);
        let pos = Pos2::new(
            composer_rect.left(),
            (composer_rect.top() - strip_h).max(48.0),
        );
        let mut dismiss_clicked = false;

        egui::Area::new(Id::new("zalo_composer_link_preview_popover"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(if pal.is_dark {
                        Color32::from_rgba_unmultiplied(33, 37, 43, 248)
                    } else {
                        Color32::from_rgba_unmultiplied(255, 255, 255, 250)
                    })
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .rounding(Rounding {
                        nw: 12.0,
                        ne: 12.0,
                        sw: 0.0,
                        se: 0.0,
                    })
                    .shadow(egui::epaint::Shadow {
                        offset: Vec2::new(0.0, -3.0),
                        blur: 12.0,
                        spread: 0.0,
                        color: Color32::from_black_alpha(if pal.is_dark { 85 } else { 24 }),
                    })
                    .inner_margin(Margin::symmetric(14.0, 8.0))
                    .show(ui, |ui| {
                        let inner_w = (strip_w - 28.0).max(160.0);
                        ui.set_min_width(inner_w);
                        ui.set_max_width(inner_w);
                        ui.set_max_height(54.0);
                        ui.horizontal(|ui| {
                            let thumb_key = if !meta.thumb.is_empty() {
                                Some(crate::gui::thumb_cache_key(&meta.thumb))
                            } else {
                                None
                            };
                            if let Some(tkey) = thumb_key.as_deref() {
                                if let Some(tex) = self.sticker_textures.get(tkey) {
                                    ui.add(
                                        egui::Image::new(tex)
                                            .fit_to_exact_size(Vec2::new(48.0, 48.0))
                                            .rounding(Rounding::same(7.0)),
                                    );
                                    ui.add_space(6.0);
                                }
                            }
                            let text_w = (inner_w - 94.0).max(100.0);
                            ui.vertical(|ui| {
                                ui.set_max_width(text_w);
                                ui.label(
                                    RichText::new(format!(
                                        "{} {}",
                                        lucide::GLOBE,
                                        truncate_chars(&meta.title, 54)
                                    ))
                                    .size(12.5)
                                    .color(pal.primary_hover)
                                    .strong(),
                                );
                                let sub = if !meta.desc.is_empty() {
                                    truncate_chars(&meta.desc, 68).into_owned()
                                } else {
                                    clean_display_url(&meta.url, 48)
                                };
                                ui.label(RichText::new(sub).size(11.3).color(pal.text_secondary));
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui
                                    .small_button(lucide::X)
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text("Ẩn xem trước liên kết")
                                    .clicked()
                                {
                                    dismiss_clicked = true;
                                }
                            });
                        });
                    });
            });

        if dismiss_clicked {
            self.dismissed_link_preview_for = meta.url.clone();
        }
    }

    pub(super) fn render_dev_logs(&mut self, ui: &mut egui::Ui) {
        let entries = logger::get_entries();
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width(360.0);
                egui::ScrollArea::vertical()
                    .id_salt("dev_logs_list_scroll")
                    .show(ui, |ui| {
                        for e in entries.iter().rev() {
                            let st_str = e
                                .status
                                .map(|s| s.to_string())
                                .unwrap_or_else(|| "ERR".into());
                            let row = ui.selectable_label(
                                self.selected_log
                                    .as_ref()
                                    .map(|s| s.id == e.id)
                                    .unwrap_or(false),
                                format!(
                                    "[{}] {} {} ({}ms)",
                                    e.timestamp, e.method, st_str, e.latency_ms
                                ),
                            );
                            if row.clicked() {
                                self.selected_log = Some(e.clone());
                            }
                        }
                    });
            });

            ui.separator();

            ui.vertical(|ui| {
                if let Some(e) = &self.selected_log {
                    ui.strong(format!("{} {}", e.method, e.url));
                    ui.label(format!(
                        "Thời gian: {} · Độ trễ: {}ms · HTTP: {:?}",
                        e.timestamp, e.latency_ms, e.status
                    ));
                    if let Some(err) = &e.error_msg {
                        ui.colored_label(Color32::RED, format!("Lỗi: {err}"));
                    }
                    ui.separator();

                    egui::ScrollArea::vertical()
                        .id_salt("dev_logs_detail_scroll")
                        .show(ui, |ui| {
                            if let Some(dec) = &e.decrypted_preview {
                                ui.label("Dữ liệu giải mã (Decrypted Payload):");
                                ui.code(dec);
                            } else {
                                ui.label("Payload:");
                                ui.code(&e.payload_preview);
                            }
                        });
                } else {
                    ui.label("Chọn một request bên trái để kiểm tra chi tiết.");
                }
            });
        });
    }

    pub(super) fn render_dev_scanner(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .id_salt("dev_scanner_scroll")
            .show(ui, |ui| {
                ui.heading("Báo cáo quét chẩn đoán tự động:");
                ui.add_space(6.0);

                if self.scanner_findings.is_empty() {
                    ui.label("Bấm 'Làm mới quét' để chạy kiểm tra.");
                }

                for f in &self.scanner_findings {
                    let (badge_text, color) = match f.level {
                        FindingLevel::Info => ("INFO", Color32::from_rgb(40, 167, 69)),
                        FindingLevel::Warning => ("CẢNH BÁO", Color32::from_rgb(255, 193, 7)),
                        FindingLevel::Critical => ("NGHIÊM TRỌNG", Color32::RED),
                    };

                    egui::Frame::group(ui.style())
                        .stroke(Stroke::new(1.0_f32, color))
                        .inner_margin(8.0)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.colored_label(color, format!("[{badge_text}]"));
                                ui.strong(&f.title);
                            });
                            ui.label(&f.detail);
                            ui.label(
                                RichText::new(format!("Khắc phục: {}", f.suggestion))
                                    .color(Color32::from_rgb(0, 104, 255)),
                            );
                        });
                    ui.add_space(6.0);
                }
            });
    }

    pub(super) fn render_dev_crypto(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .id_salt("dev_crypto_scroll")
            .show(ui, |ui| {
                ui.heading("Thông số mật mã & Khung giao thức:");
                ui.add_space(8.0);

                egui::Grid::new("crypto_grid").striped(true).show(ui, |ui| {
                    ui.label("API Version (zpw_ver):");
                    ui.code(crate::session::ZPW_VER);
                    ui.end_row();

                    ui.label("API Type (zpw_type):");
                    ui.code(crate::session::ZPW_TYPE);
                    ui.end_row();

                    ui.label("ParamCipher Master Key:");
                    ui.code(format!("{:02X?}", crate::param_cipher::PARAM_CIPHER_KEY));
                    ui.end_row();

                    ui.label("Zero IV:");
                    ui.code("00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 (16 zero bytes)");
                    ui.end_row();

                    ui.label("Thuật toán mã hoá:");
                    ui.label("AES-128-CBC / AES-256-CBC with PKCS7 padding");
                    ui.end_row();

                    ui.label("Chữ ký SignKey:");
                    ui.code("md5('zsecure' + tag + sorted_values)");
                    ui.end_row();
                });
            });
    }

    pub(super) fn render_contacts_page(&mut self, ctx: &egui::Context, pal: &ThemePalette) {
        // 1. Left Contacts Menu Sidebar (300px, matching Zalo PC Danh bạ screenshot)
        egui::SidePanel::left("contacts_left_sidebar")
            .resizable(false)
            .exact_width(300.0)
            .frame(
                egui::Frame::none()
                    .fill(pal.bg_sidebar)
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .inner_margin(Margin::symmetric(12.0, 14.0)),
            )
            .show(ctx, |ui| {
                // Search bar + Add friend / Create group buttons (matching Chat Sidebar header)
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let sbox_w = (ui.available_width() - 74.0).max(120.0);
                    let (sbox_rect, _) =
                        ui.allocate_exact_size(Vec2::new(sbox_w, 32.0), Sense::hover());
                    let has_q = !self.contacts_search_query.is_empty();
                    ui.painter()
                        .rect_filled(sbox_rect, Rounding::same(8.0), pal.bg_input);
                    ui.painter().rect_stroke(
                        sbox_rect,
                        Rounding::same(8.0),
                        Stroke::new(
                            1.0_f32,
                            if has_q {
                                pal.primary.linear_multiply(0.65)
                            } else {
                                pal.border
                            },
                        ),
                    );
                    draw_icon_search(
                        ui.painter(),
                        Pos2::new(sbox_rect.left() + 15.0, sbox_rect.center().y),
                        13.5,
                        if has_q {
                            pal.primary_hover
                        } else {
                            pal.text_muted
                        },
                    );
                    let edit_min_x = sbox_rect.left() + 28.0;
                    let edit_max_x = (sbox_rect.right() - 8.0).max(edit_min_x + 24.0);
                    let edit_rect = Rect::from_min_max(
                        Pos2::new(edit_min_x, sbox_rect.top() + 4.0),
                        Pos2::new(edit_max_x, sbox_rect.bottom() - 4.0),
                    );
                    let mut edit_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(edit_rect)
                            .layout(Layout::left_to_right(Align::Center)),
                    );
                    edit_ui.set_clip_rect(edit_rect.intersect(ui.clip_rect()));
                    edit_ui.add(
                        egui::TextEdit::singleline(&mut self.contacts_search_query)
                            .id(Id::new("contacts_sidebar_search"))
                            .frame(false)
                            .clip_text(true)
                            .hint_text("Tìm kiếm")
                            .desired_width(edit_rect.width()),
                    );

                    let (add_r, add_resp) =
                        ui.allocate_exact_size(Vec2::new(31.0, 32.0), Sense::click());
                    if add_resp.hovered() {
                        ui.painter()
                            .rect_filled(add_r, Rounding::same(7.0), pal.bg_hover);
                    }
                    draw_icon_user_plus(
                        ui.painter(),
                        add_r.center(),
                        16.5,
                        if add_resp.hovered() {
                            pal.primary_hover
                        } else {
                            pal.text_secondary
                        },
                    );
                    if add_resp
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text("Thêm bạn qua số điện thoại")
                        .clicked()
                    {
                        self.phone_modal_open = true;
                    }

                    let (grp_r, grp_resp) =
                        ui.allocate_exact_size(Vec2::new(31.0, 32.0), Sense::click());
                    if grp_resp.hovered() {
                        ui.painter()
                            .rect_filled(grp_r, Rounding::same(7.0), pal.bg_hover);
                    }
                    draw_icon_contacts(
                        ui.painter(),
                        grp_r.center(),
                        16.5,
                        if grp_resp.hovered() {
                            pal.primary_hover
                        } else {
                            pal.text_secondary
                        },
                    );
                    if grp_resp
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text("Danh sách nhóm và cộng đồng")
                        .clicked()
                    {
                        self.contacts_sub_tab = ContactsSubTab::Groups;
                    }
                });

                ui.add_space(12.0);

                let active_row_bg = if pal.is_dark {
                    Color32::from_rgb(28, 56, 98) // Solid dark Zalo blue highlight (like Zalo PC screenshot)
                } else {
                    Color32::from_rgb(229, 241, 255)
                };

                for (tab, icon, label) in [
                    (ContactsSubTab::Friends, lucide::USER, "Danh sách bạn bè"),
                    (
                        ContactsSubTab::Groups,
                        lucide::USERS,
                        "Danh sách nhóm và cộng đồng",
                    ),
                    (
                        ContactsSubTab::FriendRequests,
                        lucide::USER_PLUS,
                        "Lời mời kết bạn",
                    ),
                    (
                        ContactsSubTab::GroupInvites,
                        lucide::USERS,
                        "Lời mời vào nhóm và cộng đồng",
                    ),
                ] {
                    let active = self.contacts_sub_tab == tab;
                    let (row_r, row_resp) = ui
                        .allocate_exact_size(Vec2::new(ui.available_width(), 44.0), Sense::click());
                    if active {
                        ui.painter()
                            .rect_filled(row_r, Rounding::same(8.0), active_row_bg);
                    } else if row_resp.hovered() {
                        ui.painter()
                            .rect_filled(row_r, Rounding::same(8.0), pal.bg_hover);
                    }
                    draw_lucide_icon(
                        ui.painter(),
                        Pos2::new(row_r.left() + 20.0, row_r.center().y),
                        icon,
                        17.0,
                        if active {
                            Color32::WHITE
                        } else {
                            pal.text_secondary
                        },
                    );
                    ui.painter().text(
                        Pos2::new(row_r.left() + 44.0, row_r.center().y),
                        egui::Align2::LEFT_CENTER,
                        label,
                        FontId::proportional(13.5),
                        if active {
                            Color32::WHITE
                        } else {
                            pal.text_primary
                        },
                    );
                    if row_resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        self.contacts_sub_tab = tab;
                    }
                    ui.add_space(4.0);
                }
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(pal.bg_chat_canvas))
            .show(ctx, |ui| {
                let (header_icon, header_title) = match self.contacts_sub_tab {
                    ContactsSubTab::Friends => (lucide::USER, "Danh sách bạn bè"),
                    ContactsSubTab::Groups => (lucide::USERS, "Danh sách nhóm và cộng đồng"),
                    ContactsSubTab::FriendRequests => (lucide::USER_PLUS, "Lời mời kết bạn"),
                    ContactsSubTab::GroupInvites => {
                        (lucide::USERS, "Lời mời vào nhóm và cộng đồng")
                    }
                };

                // Full-width Top Header Bar (stretches 100% across CentralPanel)
                let (hdr_rect, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 56.0), Sense::hover());
                ui.painter()
                    .rect_filled(hdr_rect, Rounding::ZERO, pal.bg_sidebar);
                ui.painter().line_segment(
                    [hdr_rect.left_bottom(), hdr_rect.right_bottom()],
                    Stroke::new(1.0_f32, pal.border),
                );
                draw_lucide_icon(
                    ui.painter(),
                    Pos2::new(hdr_rect.left() + 30.0, hdr_rect.center().y),
                    header_icon,
                    18.5,
                    pal.text_primary,
                );
                ui.painter().text(
                    Pos2::new(hdr_rect.left() + 54.0, hdr_rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    header_title,
                    FontId::proportional(15.5),
                    pal.text_primary,
                );

                let q_low = self.contacts_search_query.trim().to_lowercase();
                let q_fold = fold_vn_search(&q_low);
                let mut open_thread_id: Option<(String, bool)> = None;

                egui::ScrollArea::vertical()
                    .id_salt(("contacts_main_scroll", self.contacts_sub_tab as u8))
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::none()
                            .inner_margin(Margin::symmetric(24.0, 18.0))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                match self.contacts_sub_tab {
                                    ContactsSubTab::Friends | ContactsSubTab::Groups => {
                                        let want_group =
                                            self.contacts_sub_tab == ContactsSubTab::Groups;
                                        let mut items: Vec<(String, String, Option<String>, bool)> =
                                            self.threads
                                                .iter()
                                                .filter(|t| {
                                                    t.is_group == want_group
                                                        && !t.name.contains("Cloud của tôi")
                                                        && matches_vn_query(
                                                            &t.name, &q_low, &q_fold,
                                                        )
                                                })
                                                .map(|t| {
                                                    (
                                                        t.id.clone(),
                                                        t.name.clone(),
                                                        t.avatar.clone(),
                                                        t.is_group,
                                                    )
                                                })
                                                .collect();
                                        items.sort_by(|a, b| {
                                            fold_vn_search(&a.1).cmp(&fold_vn_search(&b.1))
                                        });

                                        ui.label(
                                            RichText::new(if want_group {
                                                format!("Nhóm và cộng đồng ({})", items.len())
                                            } else {
                                                format!("Bạn bè ({})", items.len())
                                            })
                                            .size(13.5)
                                            .color(pal.text_primary)
                                            .strong(),
                                        );
                                        ui.add_space(10.0);

                                        egui::Frame::none()
                                            .fill(pal.bg_sidebar)
                                            .stroke(Stroke::new(1.0_f32, pal.border))
                                            .rounding(Rounding::same(10.0))
                                            .inner_margin(Margin::symmetric(20.0, 16.0))
                                            .show(ui, |ui| {
                                                ui.set_width(ui.available_width());
                                                // Filter Toolbar Row (`🔍 Tìm bạn...` | `Tên (A-Z) ▾` | `Tất cả ▾`)
                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 10.0;
                                                    let fb_w = 270.0_f32;
                                                    let (fb_rect, _) = ui.allocate_exact_size(
                                                        Vec2::new(fb_w, 34.0),
                                                        Sense::hover(),
                                                    );
                                                    ui.painter().rect_filled(
                                                        fb_rect,
                                                        Rounding::same(8.0),
                                                        pal.bg_input,
                                                    );
                                                    ui.painter().rect_stroke(
                                                        fb_rect,
                                                        Rounding::same(8.0),
                                                        Stroke::new(1.0_f32, pal.border),
                                                    );
                                                    draw_icon_search(
                                                        ui.painter(),
                                                        Pos2::new(
                                                            fb_rect.left() + 15.0,
                                                            fb_rect.center().y,
                                                        ),
                                                        13.5,
                                                        pal.text_muted,
                                                    );
                                                    let fb_min_x = fb_rect.left() + 29.0;
                                                    let fb_max_x = (fb_rect.right() - 8.0).max(fb_min_x + 24.0);
                                                    let fb_edit = Rect::from_min_max(
                                                        Pos2::new(
                                                            fb_min_x,
                                                            fb_rect.top() + 5.0,
                                                        ),
                                                        Pos2::new(
                                                            fb_max_x,
                                                            fb_rect.bottom() - 5.0,
                                                        ),
                                                    );
                                                    let mut fb_ui = ui.new_child(
                                                        egui::UiBuilder::new()
                                                            .max_rect(fb_edit)
                                                            .layout(Layout::left_to_right(Align::Center)),
                                                    );
                                                    fb_ui.set_clip_rect(fb_edit.intersect(ui.clip_rect()));
                                                    fb_ui.add(
                                                        egui::TextEdit::singleline(
                                                            &mut self.contacts_search_query,
                                                        )
                                                        .id(Id::new("contacts_main_filter_input"))
                                                        .frame(false)
                                                        .clip_text(true)
                                                        .hint_text(if want_group {
                                                            "Tìm nhóm..."
                                                        } else {
                                                            "Tìm bạn..."
                                                        })
                                                        .desired_width(fb_edit.width()),
                                                    );

                                                    for pill_txt in [
                                                        format!(
                                                            "Tên (A-Z)  {}",
                                                            lucide::CHEVRON_DOWN
                                                        ),
                                                        format!(
                                                            "{}  Tất cả  {}",
                                                            lucide::SLIDERS,
                                                            lucide::CHEVRON_DOWN
                                                        ),
                                                    ] {
                                                        let btn = egui::Button::new(
                                                            RichText::new(pill_txt)
                                                                .size(12.2)
                                                                .color(pal.text_primary),
                                                        )
                                                        .fill(pal.bg_input)
                                                        .stroke(Stroke::new(1.0_f32, pal.border))
                                                        .rounding(Rounding::same(8.0))
                                                        .min_size(Vec2::new(126.0, 34.0));
                                                        let _ = ui.add(btn);
                                                    }
                                                });

                                                ui.add_space(10.0);

                                                let mut current_letter = String::new();
                                                for (tid, tname, tava, is_grp) in items {
                                                    let first_ch = tname
                                                        .trim()
                                                        .chars()
                                                        .next()
                                                        .unwrap_or('#')
                                                        .to_uppercase()
                                                        .to_string();
                                                    if !want_group && first_ch != current_letter {
                                                        current_letter = first_ch.clone();
                                                        ui.add_space(10.0);
                                                        ui.label(
                                                            RichText::new(&current_letter)
                                                                .size(13.2)
                                                                .color(pal.text_secondary)
                                                                .strong(),
                                                        );
                                                        ui.add_space(4.0);
                                                    }

                                                    let row_w = ui.available_width();
                                                    let (r, resp) = ui.allocate_exact_size(
                                                        Vec2::new(row_w, 60.0),
                                                        Sense::click(),
                                                    );
                                                    if resp.hovered() {
                                                        ui.painter().rect_filled(
                                                            r,
                                                            Rounding::same(8.0),
                                                            pal.bg_hover,
                                                        );
                                                    }
                                                    paint_user_avatar(
                                                        ui.painter(),
                                                        Pos2::new(r.left() + 26.0, r.center().y),
                                                        21.0,
                                                        &tname,
                                                        is_grp,
                                                        tava.as_deref(),
                                                        &self.sticker_textures,
                                                        &mut self.loading_stickers,
                                                    );
                                                    ui.painter().text(
                                                        Pos2::new(r.left() + 60.0, r.center().y),
                                                        egui::Align2::LEFT_CENTER,
                                                        &tname,
                                                        FontId::proportional(14.2),
                                                        pal.text_primary,
                                                    );
                                                    ui.painter().text(
                                                        Pos2::new(r.right() - 16.0, r.center().y),
                                                        egui::Align2::RIGHT_CENTER,
                                                        "•••",
                                                        FontId::proportional(13.0),
                                                        pal.text_muted,
                                                    );
                                                    ui.painter().line_segment(
                                                        [
                                                            Pos2::new(r.left() + 60.0, r.bottom()),
                                                            Pos2::new(r.right() - 8.0, r.bottom()),
                                                        ],
                                                        Stroke::new(
                                                            1.0_f32,
                                                            pal.border.linear_multiply(0.45),
                                                        ),
                                                    );
                                                    if resp
                                                        .on_hover_cursor(CursorIcon::PointingHand)
                                                        .on_hover_text("Bấm để mở cuộc trò chuyện")
                                                        .clicked()
                                                    {
                                                        open_thread_id = Some((tid, is_grp));
                                                    }
                                                }
                                            });
                                    }
                                    ContactsSubTab::FriendRequests
                                    | ContactsSubTab::GroupInvites => {
                                        ui.vertical_centered(|ui| {
                                            ui.add_space(60.0);
                                            ui.label(
                                                RichText::new(
                                                    "Chưa có lời mời mới nào đang chờ xử lý.",
                                                )
                                                .size(14.0)
                                                .color(pal.text_muted),
                                            );
                                            ui.add_space(10.0);
                                            if ui
                                                .button(
                                                    RichText::new(format!(
                                                        "{} Tìm bạn qua số điện thoại",
                                                        lucide::SEARCH
                                                    ))
                                                    .size(12.5),
                                                )
                                                .clicked()
                                            {
                                                self.phone_modal_open = true;
                                            }
                                        });
                                    }
                                }
                            });
                    });

                if let Some((tid, is_grp)) = open_thread_id {
                    if let Some(idx) = self.threads.iter().position(|t| t.id == tid) {
                        let have = self.threads[idx].messages.len();
                        self.selected_thread_index = idx;
                        self.contacts_view_open = false;
                        self.thread_filter = ThreadFilter::All;
                        if is_grp {
                            if let Some(tx) = WORKER_TX.get() {
                                let _ = tx.send(WorkerCmd::LoadGroupHistory {
                                    group_id: tid,
                                    is_group: true,
                                    have,
                                    user_initiated: false,
                                });
                            }
                        }
                    }
                }
            });
    }

    pub(super) fn trigger_feed_timeline_load(&mut self) {
        if self.feed_loading_timeline {
            return;
        }
        self.feed_loading_timeline = true;
        let (friend_uids, shared_media_by_uid) =
            collect_friend_shared_media_from_threads(&self.threads, &self.user_uin);
        if let Some(tx) = WORKER_TX.get() {
            let _ = tx.send(WorkerCmd::FetchTimelineFeed {
                friend_uids,
                shared_media_by_uid,
            });
        }
    }

    pub(super) fn render_feed_page(&mut self, ctx: &egui::Context, pal: &ThemePalette) {
        egui::SidePanel::left("feed_friends_sidebar")
            .resizable(false)
            .exact_width(292.0)
            .frame(
                egui::Frame::none()
                    .fill(pal.bg_sidebar)
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .inner_margin(Margin::symmetric(14.0, 14.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Tường nhà")
                            .size(17.5)
                            .color(pal.text_primary)
                            .strong(),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let refresh_btn = egui::Button::new(
                            RichText::new(format!("{} Làm mới", lucide::REFRESH))
                                .size(12.0)
                                .color(pal.text_primary),
                        )
                        .fill(pal.bg_elevated)
                        .stroke(Stroke::new(1.0_f32, pal.border))
                        .rounding(Rounding::same(8.0))
                        .min_size(Vec2::new(82.0, 28.0));
                        if ui
                            .add_enabled(!self.feed_loading_timeline, refresh_btn)
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .clicked()
                        {
                            self.trigger_feed_timeline_load();
                        }
                    });
                });
                ui.add_space(10.0);

                // Search bar (matching Chat / Contacts sidebar search box)
                let has_q = !self.feed_search_query.is_empty();
                let (sbox_rect, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::hover());
                ui.painter()
                    .rect_filled(sbox_rect, Rounding::same(8.0), pal.bg_input);
                ui.painter().rect_stroke(
                    sbox_rect,
                    Rounding::same(8.0),
                    Stroke::new(
                        1.0_f32,
                        if has_q {
                            pal.primary.linear_multiply(0.65)
                        } else {
                            pal.border
                        },
                    ),
                );
                draw_icon_search(
                    ui.painter(),
                    Pos2::new(sbox_rect.left() + 15.0, sbox_rect.center().y),
                    13.0,
                    if has_q {
                        pal.primary_hover
                    } else {
                        pal.text_muted
                    },
                );
                let edit_min_x = sbox_rect.left() + 31.0;
                let edit_max_x = (sbox_rect.right() - 8.0).max(edit_min_x + 24.0);
                let edit_rect = Rect::from_min_max(
                    Pos2::new(edit_min_x, sbox_rect.top() + 4.0),
                    Pos2::new(edit_max_x, sbox_rect.bottom() - 4.0),
                );
                let mut edit_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(edit_rect)
                        .layout(Layout::left_to_right(Align::Center)),
                );
                edit_ui.set_clip_rect(edit_rect.intersect(ui.clip_rect()));
                edit_ui.add(
                    egui::TextEdit::singleline(&mut self.feed_search_query)
                        .id(Id::new("feed_sidebar_search"))
                        .frame(false)
                        .clip_text(true)
                        .hint_text("Tìm kiếm bạn bè trên Nhật ký…")
                        .desired_width(edit_rect.width()),
                );
                ui.add_space(10.0);

                let all_selected = self.feed_target_uid.is_empty();
                let all_btn = egui::Button::new(
                    RichText::new(format!("{}  Nhật ký tất cả mọi người", lucide::GLOBE))
                        .size(12.8)
                        .color(if all_selected {
                            Color32::WHITE
                        } else {
                            pal.text_primary
                        })
                        .strong(),
                )
                .fill(if all_selected {
                    pal.primary
                } else {
                    pal.bg_elevated
                })
                .stroke(if all_selected {
                    Stroke::NONE
                } else {
                    Stroke::new(1.0_f32, pal.border)
                })
                .rounding(Rounding::same(8.0))
                .min_size(Vec2::new(ui.available_width(), 34.0));
                if ui
                    .add(all_btn)
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .clicked()
                {
                    self.feed_target_uid.clear();
                    self.feed_profile = None;
                }

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!(
                        "BẠN BÈ TRÊN TƯỜNG NHÀ ({})",
                        self.feed_friend_profiles.len()
                    ))
                    .size(11.0)
                    .color(pal.text_muted)
                    .strong(),
                );
                ui.add_space(6.0);

                let q_low = self.feed_search_query.trim().to_lowercase();
                let q_fold = fold_vn_search(&q_low);
                let profiles_snap = self.feed_friend_profiles.clone();
                egui::ScrollArea::vertical()
                    .id_salt("feed_friends_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        for prof in &profiles_snap {
                            let (resolved_name, resolved_ava) = resolve_feed_author_identity(
                                &prof.uid,
                                &prof.display_name,
                                &prof.zalo_name,
                                &prof.avatar_url,
                                &self.user_uin,
                                &self.user_name,
                                self.user_avatar.as_deref(),
                                &profiles_snap,
                                &self.threads,
                                &self.group_members_map,
                            );
                            if !matches_vn_query(&resolved_name, &q_low, &q_fold)
                                && !matches_vn_query(&prof.status, &q_low, &q_fold)
                            {
                                continue;
                            }
                            let is_sel = self.feed_target_uid == prof.uid;
                            let (row_rect, row_resp) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), 52.0),
                                Sense::click(),
                            );
                            if is_sel {
                                let active_bg = if pal.is_dark {
                                    Color32::from_rgb(28, 56, 98)
                                } else {
                                    pal.primary.linear_multiply(0.16)
                                };
                                ui.painter()
                                    .rect_filled(row_rect, Rounding::same(8.0), active_bg);
                                ui.painter().rect_stroke(
                                    row_rect,
                                    Rounding::same(8.0),
                                    Stroke::new(1.0_f32, pal.primary.linear_multiply(0.55)),
                                );
                            } else if row_resp.hovered() {
                                ui.painter().rect_filled(
                                    row_rect,
                                    Rounding::same(8.0),
                                    pal.bg_hover,
                                );
                            }
                            let av_c = Pos2::new(row_rect.left() + 26.0, row_rect.center().y);
                            paint_user_avatar(
                                ui.painter(),
                                av_c,
                                18.0,
                                &resolved_name,
                                false,
                                (!resolved_ava.is_empty()).then_some(resolved_ava.as_str()),
                                &self.sticker_textures,
                                &mut self.loading_stickers,
                            );
                            ui.painter().text(
                                Pos2::new(row_rect.left() + 52.0, row_rect.top() + 17.0),
                                egui::Align2::LEFT_CENTER,
                                truncate_chars(&resolved_name, 22),
                                FontId::proportional(13.2),
                                if is_sel && pal.is_dark {
                                    Color32::WHITE
                                } else {
                                    pal.text_primary
                                },
                            );
                            let sub_raw = prof.status.replace('\n', " ");
                            let sub_trim = sub_raw.trim();
                            let sub_line = if !sub_trim.is_empty() {
                                truncate_chars(sub_trim, 24).into_owned()
                            } else if !prof.sdob.is_empty() {
                                format!("Sinh nhật: {}", prof.sdob)
                            } else {
                                "Xem tường cá nhân".to_string()
                            };
                            ui.painter().text(
                                Pos2::new(row_rect.left() + 52.0, row_rect.top() + 36.0),
                                egui::Align2::LEFT_CENTER,
                                sub_line,
                                FontId::proportional(11.3),
                                if is_sel && pal.is_dark {
                                    Color32::from_rgb(190, 212, 248)
                                } else {
                                    pal.text_secondary
                                },
                            );
                            if row_resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                                self.feed_target_uid = prof.uid.clone();
                                let mut resolved_prof = prof.clone();
                                resolved_prof.display_name = resolved_name;
                                resolved_prof.avatar_url = resolved_ava;
                                self.feed_profile = Some(resolved_prof);
                            }
                        }
                    });
            });

        // Main Central Panel — Social Timeline Stream
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(pal.bg_chat_canvas))
            .show(ctx, |ui| {
                let (hdr_rect, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 54.0), Sense::hover());
                ui.painter()
                    .rect_filled(hdr_rect, Rounding::ZERO, pal.bg_sidebar);
                ui.painter().line_segment(
                    [
                        Pos2::new(hdr_rect.left(), hdr_rect.bottom()),
                        Pos2::new(hdr_rect.right(), hdr_rect.bottom()),
                    ],
                    Stroke::new(1.0_f32, pal.border),
                );
                let tab_inner = Rect::from_min_max(
                    Pos2::new(hdr_rect.left() + 24.0, hdr_rect.top() + 10.0),
                    Pos2::new(hdr_rect.right() - 24.0, hdr_rect.bottom() - 10.0),
                );
                ui.allocate_new_ui(egui::UiBuilder::new().max_rect(tab_inner), |ui| {
                    ui.horizontal_centered(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        for (tab, icon, title) in [
                            (FeedModalTab::Profile, lucide::GLOBE, "Nhật Ký"),
                            (FeedModalTab::Avatars, lucide::IMAGE, "Kho Ảnh Cá Nhân"),
                            (
                                FeedModalTab::Packet50001,
                                lucide::FILE_TEXT,
                                "Giao thức Feed (Cmd 50001)",
                            ),
                        ] {
                            let active = self.feed_modal_tab == tab;
                            let btn = egui::Button::new(
                                RichText::new(format!("{icon}  {title}"))
                                    .size(13.2)
                                    .color(if active {
                                        Color32::WHITE
                                    } else {
                                        pal.text_secondary
                                    })
                                    .strong(),
                            )
                            .fill(if active { pal.primary } else { pal.bg_elevated })
                            .stroke(if active {
                                Stroke::NONE
                            } else {
                                Stroke::new(1.0_f32, pal.border)
                            })
                            .rounding(Rounding::same(8.0))
                            .min_size(Vec2::new(145.0, 34.0));
                            if ui
                                .add(btn)
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .clicked()
                            {
                                self.feed_modal_tab = tab;
                                if tab == FeedModalTab::Avatars
                                    && self.feed_avatars.is_empty()
                                    && !self.feed_loading_avatars
                                {
                                    self.feed_loading_avatars = true;
                                    if let Some(tx) = WORKER_TX.get() {
                                        let _ = tx.send(WorkerCmd::FetchMySocialAvatars {
                                            page: 1,
                                            count: 20,
                                        });
                                    }
                                }
                            }
                        }
                    });
                });

                egui::ScrollArea::vertical()
                    .id_salt("main_social_feed_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let avail = ui.available_width();
                        let feed_col_w = if avail.is_finite() {
                            (avail - 48.0).clamp(420.0, 680.0)
                        } else {
                            520.0
                        };
                        let side_pad = ((avail - feed_col_w) * 0.5).max(16.0);
                        ui.add_space(18.0);
                        ui.horizontal(|ui| {
                            ui.add_space(side_pad);
                            ui.vertical(|ui| {
                                ui.set_width(feed_col_w);
                                match self.feed_modal_tab {
                                    FeedModalTab::Profile => {
                                        self.render_feed_timeline_column(ui, pal, feed_col_w);
                                    }
                                    FeedModalTab::Avatars => {
                                        self.render_feed_avatars_column(ui, pal, feed_col_w);
                                    }
                                    FeedModalTab::Packet50001 => {
                                        self.render_feed_packet_column(ui, pal, feed_col_w);
                                    }
                                }
                                ui.add_space(32.0);
                            });
                        });
                    });
            });
    }

    fn render_feed_timeline_column(&mut self, ui: &mut egui::Ui, pal: &ThemePalette, col_w: f32) {
        // 1. Selected Friend Header Banner (if filtering by a specific friend)
        if let Some(prof) = self.feed_profile.clone() {
            let (prof_name, prof_ava) = resolve_feed_author_identity(
                &prof.uid,
                &prof.display_name,
                &prof.zalo_name,
                &prof.avatar_url,
                &self.user_uin,
                &self.user_name,
                self.user_avatar.as_deref(),
                &self.feed_friend_profiles,
                &self.threads,
                &self.group_members_map,
            );
            egui::Frame::none()
                .fill(pal.bg_elevated)
                .stroke(Stroke::new(1.0_f32, pal.border))
                .rounding(Rounding::same(14.0))
                .inner_margin(Margin::same(18.0))
                .show(ui, |ui| {
                    ui.set_width(col_w - 36.0);
                    if !prof.cover_url.is_empty() && !prof.cover_url.ends_with("/default") {
                        let ckey = format!("cov_{}", crate::crypto::md5_hex(&prof.cover_url));
                        if !self.sticker_textures.contains_key(&ckey)
                            && self.loading_stickers.insert(ckey.clone())
                        {
                            if let Some(tx) = WORKER_TX.get() {
                                let _ = tx.send(WorkerCmd::FetchStickerImage {
                                    key: ckey.clone(),
                                    url: prof.cover_url.clone(),
                                });
                            }
                        }
                        if let Some(tex) = self.sticker_textures.get(&ckey) {
                            crate::gui::mark_texture_used(&ckey);
                            let w = ui.available_width().max(120.0);
                            let ts = tex.size_vec2();
                            let uv = feed_cover_uv(ts.x, ts.y, w, 180.0);
                            let resp = ui.add(
                                egui::Image::new(tex)
                                    .uv(uv)
                                    .fit_to_exact_size(Vec2::new(w, 180.0))
                                    .maintain_aspect_ratio(false)
                                    .rounding(Rounding::same(10.0))
                                    .sense(Sense::click()),
                            );
                            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                                let hd = self.request_hd_texture(&prof.cover_url);
                                self.image_viewer = Some(ImageViewerModal {
                                    tex_key: ckey,
                                    hd_tex_key: hd,
                                    full_url: prof.cover_url.clone(),
                                    title: format!("Ảnh bìa của {prof_name}"),
                                    sender: prof_name.clone(),
                                    time: String::new(),
                                    zoom: 1.0,
                                    pan: Vec2::ZERO,
                                    gallery: Vec::new(),
                                    gallery_index: 0,
                                });
                            }
                            ui.add_space(12.0);
                        }
                    }
                    ui.horizontal(|ui| {
                        let (av_r, _) = ui.allocate_exact_size(Vec2::splat(56.0), Sense::hover());
                        paint_user_avatar(
                            ui.painter(),
                            av_r.center(),
                            28.0,
                            &prof_name,
                            false,
                            (!prof_ava.is_empty()).then_some(prof_ava.as_str()),
                            &self.sticker_textures,
                            &mut self.loading_stickers,
                        );
                        ui.add_space(6.0);
                        ui.vertical(|ui| {
                            ui.label(
                                RichText::new(&prof_name)
                                    .size(16.5)
                                    .color(pal.text_primary)
                                    .strong(),
                            );
                            if !prof.status.is_empty() {
                                ui.label(
                                    RichText::new(&prof.status)
                                        .size(13.0)
                                        .color(pal.text_secondary),
                                );
                            }
                            ui.label(
                                RichText::new(format!(
                                    "UID: {}  ·  Ngày sinh: {}",
                                    prof.uid,
                                    if prof.sdob.is_empty() {
                                        "Ẩn"
                                    } else {
                                        &prof.sdob
                                    }
                                ))
                                .size(11.8)
                                .color(pal.text_muted),
                            );
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let back_btn = egui::Button::new(
                                RichText::new("Xem tất cả mọi người")
                                    .size(12.2)
                                    .color(pal.text_primary),
                            )
                            .fill(pal.bg_input)
                            .stroke(Stroke::new(1.0_f32, pal.border))
                            .rounding(Rounding::same(8.0))
                            .min_size(Vec2::new(140.0, 32.0));
                            if ui
                                .add(back_btn)
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .clicked()
                            {
                                self.feed_target_uid.clear();
                                self.feed_profile = None;
                            }
                        });
                    });
                });
            ui.add_space(14.0);
        }

        egui::Frame::none()
            .fill(pal.bg_elevated)
            .stroke(Stroke::new(1.0_f32, pal.border))
            .rounding(Rounding::same(12.0))
            .inner_margin(Margin::symmetric(16.0, 12.0))
            .show(ui, |ui| {
                ui.set_width(col_w - 32.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "{}  Dòng thời gian Nhật ký ({} bài đăng)",
                            lucide::GLOBE,
                            self.feed_items.len()
                        ))
                        .size(13.2)
                        .color(pal.text_primary)
                        .strong(),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let btn = egui::Button::new(
                            RichText::new(format!("{}  Kho ảnh cá nhân", lucide::IMAGE))
                                .size(12.0)
                                .color(pal.text_primary),
                        )
                        .fill(pal.bg_input)
                        .stroke(Stroke::new(1.0_f32, pal.border))
                        .rounding(Rounding::same(8.0))
                        .min_size(Vec2::new(130.0, 28.0));
                        if ui
                            .add(btn)
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .clicked()
                        {
                            self.feed_modal_tab = FeedModalTab::Avatars;
                            if self.feed_avatars.is_empty() && !self.feed_loading_avatars {
                                self.feed_loading_avatars = true;
                                if let Some(tx) = WORKER_TX.get() {
                                    let _ = tx.send(WorkerCmd::FetchMySocialAvatars {
                                        page: 1,
                                        count: 20,
                                    });
                                }
                            }
                        }
                    });
                });
            });

        ui.add_space(14.0);

        if self.feed_loading_timeline && self.feed_items.is_empty() {
            ui.label(
                RichText::new("Đang đồng bộ Nhật ký & bài đăng của bạn bè…")
                    .size(13.5)
                    .color(pal.text_secondary),
            );
            return;
        }

        let q_low = self.feed_search_query.trim().to_lowercase();
        let q_fold = fold_vn_search(&q_low);
        let target_filter = crate::feed::clean_feed_uid(&self.feed_target_uid);
        let mut clicked_image: Option<(String, String, String, String)> = None;
        let mut select_author: Option<(String, String, String)> = None;

        let items_len = self.feed_items.len();
        let mut rendered_count = 0;
        for idx in 0..items_len {
            let item = self.feed_items[idx].clone();
            let item_uid = crate::feed::clean_feed_uid(&item.author.uid);
            let (resolved_author_name, resolved_author_ava) = resolve_feed_author_identity(
                &item_uid,
                &item.author.display_name,
                "",
                &item.author.avatar_url,
                &self.user_uin,
                &self.user_name,
                self.user_avatar.as_deref(),
                &self.feed_friend_profiles,
                &self.threads,
                &self.group_members_map,
            );
            if !target_filter.is_empty() && item_uid != target_filter {
                let matches_name = self
                    .feed_profile
                    .as_ref()
                    .map(|p| {
                        let p_uid = crate::feed::clean_feed_uid(&p.uid);
                        p_uid == target_filter
                            && (p.display_name
                                .trim()
                                .eq_ignore_ascii_case(resolved_author_name.trim())
                                || p.zalo_name
                                    .trim()
                                    .eq_ignore_ascii_case(resolved_author_name.trim()))
                    })
                    .unwrap_or(false);
                if !matches_name {
                    continue;
                }
            }
            if !matches_vn_query(&resolved_author_name, &q_low, &q_fold)
                && !matches_vn_query(&item.content, &q_low, &q_fold)
            {
                continue;
            }
            rendered_count += 1;
            let resolved_date = resolve_shared_media_date_str(
                &item.feed_id,
                &item_uid,
                &item.media_list,
                &item.date_str,
                &self.threads,
            );

            egui::Frame::none()
                .fill(pal.bg_elevated)
                .stroke(Stroke::new(1.0_f32, pal.border))
                .rounding(Rounding::same(14.0))
                .inner_margin(Margin::same(18.0))
                .show(ui, |ui| {
                    ui.set_width(col_w - 36.0);

                    ui.horizontal(|ui| {
                        let (av_r, av_resp) =
                            ui.allocate_exact_size(Vec2::splat(42.0), Sense::click());
                        paint_user_avatar(
                            ui.painter(),
                            av_r.center(),
                            21.0,
                            &resolved_author_name,
                            false,
                            (!resolved_author_ava.is_empty())
                                .then_some(resolved_author_ava.as_str()),
                            &self.sticker_textures,
                            &mut self.loading_stickers,
                        );
                        if av_resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                            select_author = Some((
                                item_uid.clone(),
                                resolved_author_name.clone(),
                                resolved_author_ava.clone(),
                            ));
                        }
                        ui.add_space(4.0);
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                let name_resp = ui.add(
                                    egui::Label::new(
                                        RichText::new(&resolved_author_name)
                                            .size(14.5)
                                            .color(pal.primary_hover)
                                            .strong(),
                                    )
                                    .sense(Sense::click()),
                                );
                                if name_resp
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .clicked()
                                {
                                    select_author = Some((
                                        item_uid.clone(),
                                        resolved_author_name.clone(),
                                        resolved_author_ava.clone(),
                                    ));
                                }
                                if let Some(badge) = &item.status_badge {
                                    ui.label(
                                        RichText::new(format!("· {badge}"))
                                            .size(11.8)
                                            .color(pal.text_muted),
                                    );
                                }
                            });
                            ui.label(
                                RichText::new(&resolved_date)
                                    .size(11.8)
                                    .color(pal.text_muted),
                            );
                        });
                    });

                    if !item.content.trim().is_empty() {
                        ui.add_space(12.0);
                        ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                            ui.label(
                                RichText::new(&item.content)
                                    .size(14.2)
                                    .color(pal.text_primary),
                            );
                        });
                    }

                    if !item.media_list.is_empty() {
                        ui.add_space(12.0);
                        let media_cnt = item.media_list.len();
                        let avail_w = ui.available_width();
                        if media_cnt == 1 {
                            let m = &item.media_list[0];
                            let mkey = format!("fmed_{}", crate::crypto::md5_hex(&m.thumbnail));
                            if !self.sticker_textures.contains_key(&mkey)
                                && self.loading_stickers.insert(mkey.clone())
                            {
                                if let Some(tx) = WORKER_TX.get() {
                                    let _ = tx.send(WorkerCmd::FetchStickerImage {
                                        key: mkey.clone(),
                                        url: m.thumbnail.clone(),
                                    });
                                }
                            }
                            let tex_size = self
                                .sticker_textures
                                .get(&mkey)
                                .map(|t| t.size_vec2())
                                .filter(|s| s.x > 2.0 && s.y > 2.0);
                            let disp = feed_single_image_size(
                                tex_size,
                                (m.width, m.height),
                                avail_w,
                                420.0,
                            );
                            let mut clicked_single = false;
                            ui.horizontal(|ui| {
                                let safe_w = if avail_w.is_finite() { avail_w } else { disp.x };
                                let left_pad = ((safe_w - disp.x) * 0.5).max(0.0);
                                if left_pad > 0.0 {
                                    ui.add_space(left_pad);
                                }
                                if let Some(tex) = self
                                    .sticker_textures
                                    .get(&mkey)
                                    .filter(|t| t.size()[0] > 2 && t.size()[1] > 2)
                                {
                                    crate::gui::mark_texture_used(&mkey);
                                    let resp = ui.add(
                                        egui::Image::new(tex)
                                            .fit_to_exact_size(disp)
                                            .maintain_aspect_ratio(false)
                                            .rounding(Rounding::same(10.0))
                                            .sense(Sense::click()),
                                    );
                                    ui.painter().rect_stroke(
                                        resp.rect,
                                        Rounding::same(10.0),
                                        Stroke::new(
                                            if resp.hovered() { 1.5_f32 } else { 1.0_f32 },
                                            if resp.hovered() {
                                                pal.primary
                                            } else {
                                                pal.border
                                            },
                                        ),
                                    );
                                    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                                        clicked_single = true;
                                    }
                                } else {
                                    let (r, resp) = ui.allocate_exact_size(disp, Sense::click());
                                    ui.painter().rect_filled(
                                        r,
                                        Rounding::same(10.0),
                                        pal.bg_input,
                                    );
                                    draw_icon_image(
                                        ui.painter(),
                                        r.center(),
                                        24.0,
                                        pal.text_muted,
                                    );
                                    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                                        clicked_single = true;
                                    }
                                }
                            });
                            if clicked_single {
                                clicked_image = Some((
                                    mkey,
                                    m.url.clone(),
                                    item.content.clone(),
                                    resolved_author_name.clone(),
                                ));
                            }
                        } else {
                            let visible_count = media_cnt.min(6);
                            let cols = feed_grid_columns(visible_count);
                            let gap = 6.0_f32;
                            let safe_w = if avail_w.is_finite() {
                                avail_w.max(96.0)
                            } else {
                                420.0
                            };
                            let cell_w =
                                ((safe_w - gap * (cols as f32 - 1.0)) / cols as f32).max(96.0);
                            let cell_h = if cols == 2 {
                                (cell_w * 0.78).min(260.0)
                            } else {
                                cell_w
                            };
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = gap;
                                for row in item.media_list.iter().take(6).collect::<Vec<_>>().chunks(cols) {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing = Vec2::new(gap, gap);
                                        for m in row {
                                            let mkey = format!(
                                                "fmed_{}",
                                                crate::crypto::md5_hex(&m.thumbnail)
                                            );
                                            if !self.sticker_textures.contains_key(&mkey)
                                                && self.loading_stickers.insert(mkey.clone())
                                            {
                                                if let Some(tx) = WORKER_TX.get() {
                                                    let _ = tx.send(WorkerCmd::FetchStickerImage {
                                                        key: mkey.clone(),
                                                        url: m.thumbnail.clone(),
                                                    });
                                                }
                                            }
                                            let tile_size = Vec2::new(cell_w, cell_h);
                                            let resp = if let Some(tex) = self
                                                .sticker_textures
                                                .get(&mkey)
                                                .filter(|t| t.size()[0] > 2 && t.size()[1] > 2)
                                            {
                                                crate::gui::mark_texture_used(&mkey);
                                                let ts = tex.size_vec2();
                                                let uv = feed_cover_uv(ts.x, ts.y, cell_w, cell_h);
                                                let resp = ui.add(
                                                    egui::Image::new(tex)
                                                        .uv(uv)
                                                        .fit_to_exact_size(tile_size)
                                                        .maintain_aspect_ratio(false)
                                                        .rounding(Rounding::same(8.0))
                                                        .sense(Sense::click()),
                                                );
                                                if resp.hovered() {
                                                    ui.painter().rect_stroke(
                                                        resp.rect,
                                                        Rounding::same(8.0),
                                                        Stroke::new(1.5_f32, pal.primary),
                                                    );
                                                }
                                                resp
                                            } else {
                                                let (r, resp) =
                                                    ui.allocate_exact_size(tile_size, Sense::click());
                                                ui.painter().rect_filled(
                                                    r,
                                                    Rounding::same(8.0),
                                                    pal.bg_input,
                                                );
                                                draw_icon_image(
                                                    ui.painter(),
                                                    r.center(),
                                                    20.0,
                                                    pal.text_muted,
                                                );
                                                resp
                                            };
                                            if resp
                                                .on_hover_cursor(CursorIcon::PointingHand)
                                                .clicked()
                                            {
                                                clicked_image = Some((
                                                    mkey,
                                                    m.url.clone(),
                                                    item.content.clone(),
                                                    resolved_author_name.clone(),
                                                ));
                                            }
                                        }
                                    });
                                }
                            });
                        }
                    }

                    ui.add_space(12.0);
                    ui.separator();
                    ui.add_space(8.0);

                    // Reaction & Comment Footer Pills (clean vector glyphs, no tofu boxes)
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        egui::Frame::none()
                            .fill(pal.bg_input)
                            .stroke(Stroke::new(1.0_f32, pal.border))
                            .rounding(Rounding::same(16.0))
                            .inner_margin(Margin::symmetric(12.0, 5.0))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 5.0;
                                    ui.label(
                                        RichText::new("♥")
                                            .size(13.5)
                                            .color(Color32::from_rgb(239, 68, 68)),
                                    );
                                    ui.label(
                                        RichText::new(format!(
                                            "{} lượt thích",
                                            item.reaction.like_count
                                        ))
                                        .size(12.2)
                                        .color(pal.text_secondary)
                                        .strong(),
                                    );
                                });
                            });

                        egui::Frame::none()
                            .fill(pal.bg_input)
                            .stroke(Stroke::new(1.0_f32, pal.border))
                            .rounding(Rounding::same(16.0))
                            .inner_margin(Margin::symmetric(12.0, 5.0))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    ui.label(
                                        RichText::new(lucide::MESSAGE_SQUARE)
                                            .size(12.5)
                                            .color(pal.primary_hover),
                                    );
                                    ui.label(
                                        RichText::new(format!(
                                            "{} bình luận",
                                            item.reaction.comment_count
                                        ))
                                        .size(12.2)
                                        .color(pal.text_secondary)
                                        .strong(),
                                    );
                                });
                            });
                    });
                });

            ui.add_space(14.0);
        }

        if rendered_count == 0 && !self.feed_items.is_empty() {
            ui.add_space(28.0);
            egui::Frame::none()
                .fill(pal.bg_elevated)
                .stroke(Stroke::new(1.0_f32, pal.border))
                .rounding(Rounding::same(14.0))
                .inner_margin(Margin::symmetric(24.0, 28.0))
                .show(ui, |ui| {
                    ui.set_width(col_w - 48.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("Người dùng này chưa có bài viết nào trên Nhật ký")
                                .size(14.5)
                                .color(pal.text_secondary)
                                .strong(),
                        );
                        ui.add_space(10.0);
                        if !target_filter.is_empty() {
                            let all_b = egui::Button::new(
                                RichText::new("Xem Nhật ký tất cả mọi người")
                                    .size(12.5)
                                    .color(Color32::WHITE)
                                    .strong(),
                            )
                            .fill(pal.primary)
                            .rounding(Rounding::same(8.0))
                            .min_size(Vec2::new(200.0, 34.0));
                            if ui
                                .add(all_b)
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .clicked()
                            {
                                self.feed_target_uid.clear();
                                self.feed_profile = None;
                            }
                        }
                    });
                });
        }

        if let Some((uid, fallback_name, fallback_ava)) = select_author {
            self.feed_target_uid = uid.clone();
            if let Some(mut p) = self
                .feed_friend_profiles
                .iter()
                .find(|p| crate::feed::clean_feed_uid(&p.uid) == uid)
                .cloned()
            {
                if crate::feed::is_placeholder_author_name(&p.display_name, &p.uid) {
                    p.display_name = fallback_name;
                }
                if p.avatar_url.trim().is_empty() && !fallback_ava.is_empty() {
                    p.avatar_url = fallback_ava;
                }
                self.feed_profile = Some(p);
            } else {
                self.feed_profile = Some(crate::feed::SocialUserProfile {
                    uid: uid.clone(),
                    username: String::new(),
                    display_name: fallback_name,
                    zalo_name: String::new(),
                    avatar_url: fallback_ava,
                    cover_url: String::new(),
                    gender: 0,
                    sdob: String::new(),
                    status: String::new(),
                    is_friend: true,
                    last_action_time: None,
                });
                if let Some(tx) = WORKER_TX.get() {
                    let _ = tx.send(WorkerCmd::FetchSocialProfile { target_uid: uid });
                }
            }
        }
        if let Some((tkey, full_u, title, sender)) = clicked_image {
            let hd = self.request_hd_texture(&full_u);
            self.image_viewer = Some(ImageViewerModal {
                tex_key: tkey,
                hd_tex_key: hd,
                full_url: full_u,
                title,
                sender,
                time: String::new(),
                zoom: 1.0,
                pan: Vec2::ZERO,
                gallery: Vec::new(),
                gallery_index: 0,
            });
        }
    }

    fn render_feed_avatars_column(&mut self, ui: &mut egui::Ui, pal: &ThemePalette, col_w: f32) {
        egui::Frame::none()
            .fill(pal.bg_elevated)
            .stroke(Stroke::new(1.0_f32, pal.border))
            .rounding(Rounding::same(14.0))
            .inner_margin(Margin::same(16.0))
            .show(ui, |ui| {
                ui.set_width(col_w - 32.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "Kho ảnh Nhật ký cá nhân ({} ảnh)",
                            self.feed_avatars.len()
                        ))
                        .size(14.5)
                        .color(pal.text_primary)
                        .strong(),
                    );
                    if ui
                        .add_enabled(
                            !self.feed_loading_avatars,
                            egui::Button::new(RichText::new("Làm mới").size(12.0)),
                        )
                        .clicked()
                    {
                        self.feed_loading_avatars = true;
                        if let Some(tx) = WORKER_TX.get() {
                            let _ = tx.send(WorkerCmd::FetchMySocialAvatars { page: 1, count: 20 });
                        }
                    }
                });
                ui.add_space(10.0);
                let avatars_snap = self.feed_avatars.clone();
                ui.horizontal_wrapped(|ui| {
                    for item in &avatars_snap {
                        let tkey = format!("fava_{}", crate::crypto::md5_hex(&item.thumbnail));
                        if !self.sticker_textures.contains_key(&tkey)
                            && self.loading_stickers.insert(tkey.clone())
                        {
                            if let Some(tx) = WORKER_TX.get() {
                                let _ = tx.send(WorkerCmd::FetchStickerImage {
                                    key: tkey.clone(),
                                    url: item.thumbnail.clone(),
                                });
                            }
                        }
                        let resp = if let Some(tex) = self
                            .sticker_textures
                            .get(&tkey)
                            .filter(|t| t.size()[0] > 2 && t.size()[1] > 2)
                        {
                            crate::gui::mark_texture_used(&tkey);
                            let ts = tex.size_vec2();
                            let uv = feed_cover_uv(ts.x, ts.y, 130.0, 130.0);
                            ui.add(
                                egui::Image::new(tex)
                                    .uv(uv)
                                    .fit_to_exact_size(Vec2::splat(130.0))
                                    .maintain_aspect_ratio(false)
                                    .rounding(Rounding::same(8.0))
                                    .sense(Sense::click()),
                            )
                        } else {
                            let (r, resp) = ui.allocate_exact_size(Vec2::splat(130.0), Sense::click());
                            ui.painter()
                                .rect_filled(r, Rounding::same(8.0), pal.bg_input);
                            draw_icon_image(ui.painter(), r.center(), 20.0, pal.text_muted);
                            resp
                        };
                        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                            let hd = self.request_hd_texture(&item.url);
                            self.image_viewer = Some(ImageViewerModal {
                                tex_key: tkey,
                                hd_tex_key: hd,
                                full_url: item.url.clone(),
                                title: format!("Ảnh Nhật ký ({})", item.photo_id),
                                sender: self.user_name.clone(),
                                time: String::new(),
                                zoom: 1.0,
                                pan: Vec2::ZERO,
                                gallery: Vec::new(),
                                gallery_index: 0,
                            });
                        }
                    }
                });
            });
    }

    fn render_feed_packet_column(&mut self, ui: &mut egui::Ui, pal: &ThemePalette, col_w: f32) {
        egui::Frame::none()
            .fill(pal.bg_elevated)
            .stroke(Stroke::new(1.0_f32, pal.border))
            .rounding(Rounding::same(14.0))
            .inner_margin(Margin::same(16.0))
            .show(ui, |ui| {
                ui.set_width(col_w - 32.0);
                ui.horizontal(|ui| {
                    ui.label("Owner UID:");
                    ui.add_sized(
                        [140.0, 26.0],
                        egui::TextEdit::singleline(&mut self.feed_pkt_owner_id),
                    );
                    ui.label("Viewer UID:");
                    ui.add_sized(
                        [140.0, 26.0],
                        egui::TextEdit::singleline(&mut self.feed_pkt_viewer_id),
                    );
                });
                ui.add_space(6.0);
                let owner_u64 = self.feed_pkt_owner_id.trim().parse::<u64>().unwrap_or(0);
                let viewer_u64 = self.feed_pkt_viewer_id.trim().parse::<u64>().unwrap_or(0);
                let payload = crate::feed::packet::build_get_feed_payload(
                    owner_u64,
                    viewer_u64,
                    self.feed_pkt_tab,
                    self.feed_pkt_page,
                    self.feed_pkt_count,
                );
                let req_pkt = crate::feed::packet::build_request_packet(
                    crate::feed::packet::CMD_FEED_TIMELINE,
                    crate::feed::packet::SUBCMD_GET_FEED,
                    &payload,
                );
                let hex_str: String = req_pkt
                    .iter()
                    .map(|b| format!("{b:02X}"))
                    .collect::<Vec<_>>()
                    .join(" ");
                ui.code(&hex_str);
                if ui
                    .button(format!("{} Sao chép Hex Packet", lucide::COPY))
                    .clicked()
                {
                    ui.ctx().copy_text(hex_str);
                    self.show_toast("Đã sao chép gói tin Command 50001 vào clipboard");
                }
            });
    }
}

/// Fit a single feed photo inside `(max_w, max_h)` while preserving its aspect ratio.
fn feed_single_image_size(
    tex_size: Option<Vec2>,
    meta_dims: (u32, u32),
    max_w: f32,
    max_h: f32,
) -> Vec2 {
    let safe_max_w = if max_w.is_finite() && max_w > 1.0 {
        max_w
    } else {
        420.0
    };
    let safe_max_h = if max_h.is_finite() && max_h > 1.0 {
        max_h
    } else {
        420.0
    };
    let intrinsic = tex_size
        .filter(|s| s.x.is_finite() && s.y.is_finite() && s.x > 2.0 && s.y > 2.0)
        .or_else(|| {
            (meta_dims.0 > 0 && meta_dims.1 > 0)
                .then(|| Vec2::new(meta_dims.0 as f32, meta_dims.1 as f32))
        });
    let Some(dims) = intrinsic else {
        return Vec2::new(safe_max_w.min(360.0), safe_max_h.min(240.0));
    };
    let scale = (safe_max_w / dims.x).min(safe_max_h / dims.y).min(2.0);
    Vec2::new((dims.x * scale).max(1.0), (dims.y * scale).max(1.0))
}

/// Compute center-crop UV coordinates so an image fills `target_w x target_h` without stretching.
fn feed_cover_uv(tex_w: f32, tex_h: f32, target_w: f32, target_h: f32) -> Rect {
    if !tex_w.is_finite()
        || !tex_h.is_finite()
        || !target_w.is_finite()
        || !target_h.is_finite()
        || tex_w <= 0.0
        || tex_h <= 0.0
        || target_w <= 0.0
        || target_h <= 0.0
    {
        return Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    }
    let src_aspect = tex_w / tex_h;
    let dst_aspect = target_w / target_h;
    if src_aspect > dst_aspect {
        let span = (dst_aspect / src_aspect).clamp(0.0, 1.0);
        let start = (1.0 - span) * 0.5;
        Rect::from_min_max(Pos2::new(start, 0.0), Pos2::new(start + span, 1.0))
    } else {
        let span = (src_aspect / dst_aspect).clamp(0.0, 1.0);
        let start = (1.0 - span) * 0.5;
        Rect::from_min_max(Pos2::new(0.0, start), Pos2::new(1.0, start + span))
    }
}

/// Choose feed collage columns so 2 or 4 photos sit two-wide and 3/5/6 sit three-wide.
fn feed_grid_columns(count: usize) -> usize {
    match count {
        0..=2 | 4 => 2,
        _ => 3,
    }
}

fn is_usable_feed_avatar(url: &str) -> bool {
    let trimmed = url.trim();
    !trimmed.is_empty()
        && !trimmed.ends_with("/default")
        && !trimmed.contains("default_avatar")
        && !trimmed.contains("avatar_default")
        && (trimmed.starts_with("http://") || trimmed.starts_with("https://"))
}

/// Resolve a feed author's display name and avatar URL against local profiles, threads, and member caches.
#[allow(clippy::too_many_arguments)]
fn resolve_feed_author_identity(
    uid: &str,
    raw_display_name: &str,
    raw_zalo_name: &str,
    raw_avatar_url: &str,
    my_uin: &str,
    my_name: &str,
    my_avatar: Option<&str>,
    profiles: &[crate::feed::SocialUserProfile],
    threads: &[Thread],
    group_members_map: &HashMap<String, Vec<crate::chat::SidebarMember>>,
) -> (String, String) {
    let clean_uid = crate::feed::clean_feed_uid(uid);
    let clean_my_uin = crate::feed::clean_feed_uid(my_uin);

    let mut best_name = if !crate::feed::is_placeholder_author_name(raw_display_name, &clean_uid) {
        raw_display_name.trim().to_string()
    } else if !crate::feed::is_placeholder_author_name(raw_zalo_name, &clean_uid) {
        raw_zalo_name.trim().to_string()
    } else {
        String::new()
    };

    let mut best_ava = if is_usable_feed_avatar(raw_avatar_url) {
        crate::feed::normalize_social_media_url(raw_avatar_url)
    } else {
        String::new()
    };

    if clean_uid == "0" || (!clean_my_uin.is_empty() && clean_uid == clean_my_uin) {
        if best_name.is_empty() && !crate::feed::is_placeholder_author_name(my_name, &clean_my_uin)
        {
            best_name = my_name.trim().to_string();
        }
        if best_ava.is_empty() {
            if let Some(ava) = my_avatar.filter(|u| is_usable_feed_avatar(u)) {
                best_ava = crate::feed::normalize_social_media_url(ava);
            }
        }
    }

    if (best_name.is_empty() || best_ava.is_empty()) && !clean_uid.is_empty() {
        if let Some(prof) = profiles
            .iter()
            .find(|p| crate::feed::clean_feed_uid(&p.uid) == clean_uid)
        {
            if best_name.is_empty() {
                if !crate::feed::is_placeholder_author_name(&prof.display_name, &clean_uid) {
                    best_name = prof.display_name.trim().to_string();
                } else if !crate::feed::is_placeholder_author_name(&prof.zalo_name, &clean_uid) {
                    best_name = prof.zalo_name.trim().to_string();
                } else if !crate::feed::is_placeholder_author_name(&prof.username, &clean_uid) {
                    best_name = prof.username.trim().to_string();
                }
            }
            if best_ava.is_empty() && is_usable_feed_avatar(&prof.avatar_url) {
                best_ava = crate::feed::normalize_social_media_url(&prof.avatar_url);
            }
        }
    }

    if (best_name.is_empty() || best_ava.is_empty()) && !clean_uid.is_empty() {
        if let Some(t) = threads
            .iter()
            .find(|t| !t.is_group && crate::feed::clean_feed_uid(&t.id) == clean_uid)
        {
            if best_name.is_empty()
                && !t.name.contains("Cloud của tôi")
                && !crate::feed::is_placeholder_author_name(&t.name, &clean_uid)
            {
                best_name = t.name.trim().to_string();
            }
            if best_ava.is_empty() {
                if let Some(ava) = t.avatar.as_deref().filter(|u| is_usable_feed_avatar(u)) {
                    best_ava = crate::feed::normalize_social_media_url(ava);
                }
            }
        }
    }

    if (best_name.is_empty() || best_ava.is_empty()) && !clean_uid.is_empty() {
        let all_members = group_members_map
            .values()
            .flatten()
            .chain(threads.iter().flat_map(|t| t.presentation.members.iter()));
        for m in all_members {
            if crate::feed::clean_feed_uid(&m.id) != clean_uid {
                continue;
            }
            if best_name.is_empty() && !crate::feed::is_placeholder_author_name(&m.name, &clean_uid)
            {
                best_name = m.name.trim().to_string();
            }
            if best_ava.is_empty() {
                if let Some(ava) = m.avatar.as_deref().filter(|u| is_usable_feed_avatar(u)) {
                    best_ava = crate::feed::normalize_social_media_url(ava);
                }
            }
            if !best_name.is_empty() && !best_ava.is_empty() {
                break;
            }
        }
    }

    if best_name.is_empty() {
        best_name = "Người dùng Zalo".to_string();
    }

    (best_name, best_ava)
}

/// Resolve the true timestamp string for a chat-derived `shared_media_` card when `m.ts` exists.
fn resolve_shared_media_date_str(
    feed_id: &str,
    author_uid: &str,
    media_list: &[crate::feed::FeedMedia],
    default_date: &str,
    threads: &[Thread],
) -> String {
    if !feed_id.starts_with("shared_media_") {
        return default_date.to_string();
    }
    let clean_uid = crate::feed::clean_feed_uid(author_uid);
    if let Some(thread) = threads
        .iter()
        .find(|t| !t.is_group && crate::feed::clean_feed_uid(&t.id) == clean_uid)
    {
        let mut best_ts: i64 = 0;
        for med in media_list {
            if let Some(msg) = thread.messages.iter().find(|m| m.id == med.photo_id) {
                let norm = crate::clock::normalize_ts_ms(msg.ts);
                if norm > best_ts {
                    best_ts = norm;
                }
            }
        }
        if best_ts > 0 {
            let formatted = crate::feed::format_vn_timestamp_ms(best_ts);
            if !formatted.is_empty() {
                return formatted;
            }
        }
    }
    default_date.to_string()
}

/// Collect incoming 1-1 friend photos for feed preview without attributing outgoing user photos to friends.
fn collect_friend_shared_media_from_threads(
    threads: &[Thread],
    my_uin: &str,
) -> (Vec<String>, HashMap<String, Vec<crate::feed::FeedMedia>>) {
    let mut friend_uids = Vec::new();
    let mut shared_media_by_uid: HashMap<String, Vec<crate::feed::FeedMedia>> = HashMap::new();
    let clean_my_uin = crate::feed::clean_feed_uid(my_uin);
    for t in threads {
        let tid = crate::feed::clean_feed_uid(&t.id);
        let looks_like_group = tid.starts_with("group_")
            || (tid.starts_with('g')
                && tid.len() > 1
                && tid[1..].chars().all(|c| c.is_ascii_digit()));
        if t.is_group
            || tid.is_empty()
            || tid == "0"
            || (!clean_my_uin.is_empty() && tid == clean_my_uin)
            || looks_like_group
            || t.name.contains("Cloud của tôi")
        {
            continue;
        }
        friend_uids.push(tid.clone());
        let mut photos = Vec::new();
        for m in t.messages.iter().rev() {
            if m.is_outgoing
                || m.kind == crate::message_model::MessageKind::Delete
                || m.sender.trim() == "Tôi"
                || m.sender.trim() == "Zalo"
            {
                continue;
            }
            let trimmed_text = m.text.trim();
            if trimmed_text == "[Tin nhắn đã thu hồi]"
                || trimmed_text.starts_with("[Đã thu hồi]")
            {
                continue;
            }
            let wire_sender = m
                .wire_ref
                .sender
                .as_ref()
                .and_then(|v| {
                    v.as_str()
                        .map(|s| crate::feed::clean_feed_uid(s))
                        .or_else(|| v.as_u64().map(|n| n.to_string()))
                        .or_else(|| v.as_i64().map(|n| n.to_string()))
                })
                .unwrap_or_default();
            if wire_sender == "0" || (!clean_my_uin.is_empty() && wire_sender == clean_my_uin) {
                continue;
            }
            let is_photo = m.link_src.as_deref() == Some("Hình ảnh Zalo")
                || trimmed_text == "[Hình ảnh]"
                || trimmed_text.starts_with("[Hình ảnh] ");
            if !is_photo {
                continue;
            }
            if let Some(thumb) = m
                .link_thumb
                .as_deref()
                .or(m.link_url.as_deref())
                .filter(|u| !u.is_empty())
            {
                let full = m.link_url.as_deref().unwrap_or(thumb).to_string();
                photos.push(crate::feed::FeedMedia {
                    photo_id: m.id.clone(),
                    media_type: "image".to_string(),
                    url: full,
                    thumbnail: thumb.to_string(),
                    width: 0,
                    height: 0,
                });
                if photos.len() >= 6 {
                    break;
                }
            }
        }
        if !photos.is_empty() {
            shared_media_by_uid.insert(tid, photos);
        }
    }
    (friend_uids, shared_media_by_uid)
}

/// Extract up to 6 concise changelog bullet lines from a GitHub Release body,
/// skipping images (`![...]`), tables (`|...|`), code blocks (` ``` `), and OS install instructions.
fn extract_concise_changelog(markdown: &str) -> Vec<String> {
    let mut bullets: Vec<String> = Vec::new();
    let mut in_code = false;
    let mut in_install_section = false;

    for line in markdown.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code || trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('#') {
            let h_low = trimmed.to_lowercase();
            in_install_section = h_low.contains("bản cài đặt")
                || h_low.contains("hướng dẫn cài")
                || h_low.contains("installation");
            continue;
        }
        if in_install_section {
            continue;
        }
        if let Some(b) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            let b_clean = b.trim();
            let b_low = b_clean.to_lowercase();
            if b_clean.is_empty()
                || b_low.starts_with("bộ cài đặt:")
                || b_low.starts_with("bản chạy ngay")
                || b_low.contains("sudo apt")
                || b_low.contains("sudo dnf")
                || b_low.contains(".deb")
                || b_low.contains(".rpm")
                || b_low.contains(".dmg")
                || b_low.contains(".appimage")
            {
                continue;
            }
            bullets.push(b_clean.to_string());
        }
    }
    bullets
}

/// Render a single bullet item containing `**bold**`, `` `code` ``, and `[label](url)` links
/// into one unified wrapped `LayoutJob` so the bullet `• ` and text never collide or clip.
fn render_markdown_bullet_line(
    ui: &mut egui::Ui,
    text: &str,
    size: f32,
    bullet_color: Color32,
    base_color: Color32,
    pal: &ThemePalette,
) -> Option<String> {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        "•  ",
        0.0,
        egui::TextFormat {
            font_id: FontId::proportional(size + 0.5),
            color: bullet_color,
            ..Default::default()
        },
    );
    let first_link = append_markdown_inline_to_job(&mut job, text, size, base_color, pal);
    if let Some(url) = first_link {
        let resp = ui.add(egui::Label::new(job).wrap().sense(Sense::click()));
        if resp
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(&url)
            .clicked()
        {
            if let Err(e) = open_external_url(&url) {
                return Some(e);
            }
        }
        None
    } else {
        ui.add(egui::Label::new(job).wrap());
        None
    }
}

fn find_next_markdown_link(s: &str) -> Option<(usize, usize, usize)> {
    let mut search_from = 0;
    while let Some(rel_lb) = s[search_from..].find('[') {
        let lb = search_from + rel_lb;
        let after_lb = &s[lb + 1..];
        if let Some(rb) = after_lb.find("](") {
            let label_part = &after_lb[..rb];
            if !label_part.contains('[') && !label_part.contains('\n') {
                let after_rb = &after_lb[rb + 2..];
                if let Some(rp) = after_rb.find(')') {
                    let url_part = &after_rb[..rp];
                    if !url_part.contains(' ') && !url_part.contains('\n') {
                        return Some((lb, lb + 1 + rb, lb + 1 + rb + 2 + rp));
                    }
                }
            }
        }
        search_from = lb + 1;
    }
    None
}

fn append_markdown_inline_to_job(
    job: &mut egui::text::LayoutJob,
    text: &str,
    size: f32,
    base_color: Color32,
    pal: &ThemePalette,
) -> Option<String> {
    let mut first_link: Option<String> = None;
    let mut rest = text;

    while !rest.is_empty() {
        let next_bold = rest.find("**");
        let next_code = rest.find('`');
        let next_link = find_next_markdown_link(rest);

        let min_pos = [next_bold, next_code, next_link.map(|(lb, _, _)| lb)]
            .into_iter()
            .flatten()
            .min();

        let Some(pos) = min_pos else {
            job.append(
                rest,
                0.0,
                egui::TextFormat {
                    font_id: FontId::proportional(size),
                    color: base_color,
                    ..Default::default()
                },
            );
            break;
        };

        if pos > 0 {
            job.append(
                &rest[..pos],
                0.0,
                egui::TextFormat {
                    font_id: FontId::proportional(size),
                    color: base_color,
                    ..Default::default()
                },
            );
            rest = &rest[pos..];
            continue;
        }

        if let Some((0, rb_idx, rp_idx)) = next_link {
            let label = &rest[1..rb_idx];
            let url = &rest[rb_idx + 2..rp_idx];
            if first_link.is_none() && (url.starts_with("http://") || url.starts_with("https://")) {
                first_link = Some(url.to_string());
            }
            let clean_lbl = label.trim_matches('*').trim_matches('`');
            job.append(
                clean_lbl,
                0.0,
                egui::TextFormat {
                    font_id: FontId::proportional(size),
                    color: pal.primary_hover,
                    underline: Stroke::new(1.0_f32, pal.primary_hover),
                    ..Default::default()
                },
            );
            rest = &rest[rp_idx + 1..];
            continue;
        }

        if rest.starts_with("**") {
            let after = &rest[2..];
            if let Some(end_b) = after.find("**") {
                let bold_txt = &after[..end_b];
                let clean_bold = extract_markdown_links_inline(bold_txt);
                job.append(
                    &clean_bold,
                    0.0,
                    egui::TextFormat {
                        font_id: FontId::proportional(size + 0.3),
                        color: pal.text_primary,
                        ..Default::default()
                    },
                );
                rest = &after[end_b + 2..];
                continue;
            }
        }

        if rest.starts_with('`') {
            let after = &rest[1..];
            if let Some(end_c) = after.find('`') {
                let code_txt = &after[..end_c];
                job.append(
                    code_txt,
                    0.0,
                    egui::TextFormat {
                        font_id: FontId::monospace((size - 0.6).max(10.5)),
                        color: pal.primary_hover,
                        background: pal.bg_input,
                        ..Default::default()
                    },
                );
                rest = &after[end_c + 1..];
                continue;
            }
        }

        let mut chars = rest.chars();
        if let Some(ch) = chars.next() {
            let mut buf = [0u8; 4];
            job.append(
                ch.encode_utf8(&mut buf),
                0.0,
                egui::TextFormat {
                    font_id: FontId::proportional(size),
                    color: base_color,
                    ..Default::default()
                },
            );
            rest = chars.as_str();
        } else {
            break;
        }
    }

    first_link
}

/// Collapse `[label](url)` inside a bold segment into `label` so raw URLs never leak.
fn extract_markdown_links_inline(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while !rest.is_empty() {
        if let Some((lb, rb, rp)) = find_next_markdown_link(rest) {
            out.push_str(&rest[..lb]);
            out.push_str(&rest[lb + 1..rb]);
            rest = &rest[rp + 1..];
        } else {
            out.push_str(rest);
            break;
        }
    }
    out
}
