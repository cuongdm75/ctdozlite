use super::*;

/// Thread (id, name, is_group) list the poll timer maps incoming messages onto; the GUI
/// republishes it whenever its threads change.
pub(super) static KNOWN_THREADS: std::sync::Mutex<Vec<(String, String, bool)>> =
    std::sync::Mutex::new(Vec::new());

/// Cache thread-id có bật vanish (memory-only) để sweep tick 2s early-return ngay
/// khi không thread nào bật — KHÔNG query DB mỗi tick.
pub(super) static VANISH_THREADS: std::sync::Mutex<Vec<String>> =
    std::sync::Mutex::new(Vec::new());

/// True when `s` belongs to the currently active account in `account_manager::active_uin()`.
pub(super) fn session_matches_active(s: &Session) -> bool {
    let uin = s.login.as_ref().map(|l| l.uin.as_str()).unwrap_or_default();
    !uin.is_empty() && uin == crate::account_manager::active_uin()
}

/// Download, decrypt, and import a single Sync V2 message batch (`batchType == 1`),
/// releasing `inflight` before computing final completion status.
async fn process_sync_v2_msg_batch(
    s: &Session,
    uin: &str,
    sync_id: &str,
    url: &str,
    is_last: bool,
    gui_tx: &GuiTx,
    ctx: &egui::Context,
    inflight: Option<crate::history_sync::SyncV2InflightGuard>,
) {
    let note = "📥 Đang tải và giải mã gói tin nhắn từ điện thoại…".to_string();
    if !crate::history_sync::is_sync_v2_last_seen() {
        crate::history_sync::set_last_mobile_sync_status(Some(note.clone()));
    }
    let _ = gui_tx.send(GuiEvent::StatusUpdate(note));
    ctx.request_repaint();

    crate::logger::log_sync(&format!("batch msg về: sync={} last={}", sync_id, is_last));
    match crate::history_sync::import_sync_v2_messages_inner(s, url, Some(sync_id), is_last).await {
        Ok(count) => {
            let total = crate::history_sync::add_sync_v2_imported_count(count);
            crate::logger::log_sync(&format!(
                "msg OK: sync={} count={} total={} last={}",
                sync_id, count, total, is_last
            ));
            if is_last {
                crate::history_sync::mark_sync_v2_last_seen();
            }
            drop(inflight);
            let all_done = crate::history_sync::is_sync_v2_last_seen()
                && crate::history_sync::sync_v2_inflight_count() == 0
                && crate::history_sync::pending_sync_v2_batch_count(sync_id) == 0;
            let fin = if all_done {
                format!(
                    "🎉 Đã giải mã & đồng bộ thành công {total} tin nhắn từ điện thoại vào ứng dụng!"
                )
            } else if crate::history_sync::is_sync_v2_last_seen() {
                format!(
                    "📥 Đã giải mã {total} tin nhắn (+{count} tin) — đang hoàn tất các gói cuối từ điện thoại…"
                )
            } else {
                format!(
                    "📥 Đã giải mã {total} tin nhắn (+{count} tin) — đang chờ gói tin tiếp theo từ điện thoại…"
                )
            };
            crate::history_sync::set_last_mobile_sync_status(Some(fin.clone()));
            if session_matches_active(s) {
                let _ = gui_tx.send(GuiEvent::StatusUpdate(fin));
                let updated = crate::chat::load_threads_cache_for(uin);
                let _ = gui_tx.send(GuiEvent::ThreadsUpdated(updated));
            }
        }
        Err(e) => {
            drop(inflight);
            crate::logger::log_sync(&format!("msg FAIL: sync={} err={}", sync_id, e));
            let err = format!("⚠️ Lỗi giải mã tin nhắn Sync v2 ({sync_id}): {e}");
            crate::history_sync::set_last_mobile_sync_status(Some(err.clone()));
            let _ = gui_tx.send(GuiEvent::StatusUpdate(err));
        }
    }
    ctx.request_repaint();
}

/// Xử lý tuần tự các control event đồng bộ điện thoại (từ WebSocket hoặc `lp_ctl`).
/// Sắp xếp `SyncV2Batch { batch_type: 2 }` trước `batch_type: 1`, khoá bằng
/// `sync_v2_batch_lock()`, chống trùng URL giữa WS & `lp_ctl`, và xếp hàng
/// `batch_type: 1` nếu tới trước metadata để giải mã ngay khi metadata về.
pub(super) async fn handle_mobile_sync_controls(
    mut events: Vec<crate::chat::MobileSyncControlEvent>,
    s: Session,
    gui_tx: GuiTx,
    ctx: egui::Context,
    trigger_sync_on_login: bool,
) {
    if events.is_empty() || !session_matches_active(&s) {
        return;
    }
    let uin = s
        .login
        .as_ref()
        .map(|l| l.uin.as_str())
        .unwrap_or_default()
        .to_string();
    // Meta (batch_type == 2) luôn chạy trước message batch (batch_type == 1)
    // nếu cùng nằm trong 1 payload.
    events.sort_by_key(|ev| match ev {
        crate::chat::MobileSyncControlEvent::SyncV2Batch { batch_type: 2, .. } => 0u8,
        crate::chat::MobileSyncControlEvent::SyncV2Batch { batch_type: 1, .. } => 2u8,
        _ => 1u8,
    });

    for sync_ev in events {
        if !session_matches_active(&s) {
            return;
        }
        match sync_ev {
            crate::chat::MobileSyncControlEvent::TransferAfterLogin { temp_key } => {
                crate::history_sync::set_latest_mobile_temp_key(&temp_key);
                if trigger_sync_on_login {
                    let known = crate::chat::load_threads_cache_for(&uin);
                    if let Some(wtx) = WORKER_TX.get() {
                        let _ = wtx.send(WorkerCmd::SyncPhoneMessages {
                            threads: known,
                            send_phone_prompt: false,
                        });
                    }
                }
            }
            crate::chat::MobileSyncControlEvent::WaitingConfirmOnPhone { sync_id } => {
                if !sync_id.is_empty()
                    && crate::history_sync::active_v2_sync_id().as_deref()
                        != Some(sync_id.as_str())
                {
                    crate::logger::log_sync(&format!(
                        "bỏ qua WaitingConfirmOnPhone session cũ: sync={sync_id}"
                    ));
                    continue;
                }
                let note = "📲 Đang chờ bạn bấm 'Đồng bộ' trên màn hình Zalo điện thoại…".to_string();
                crate::history_sync::set_last_mobile_sync_status(Some(note.clone()));
                let _ = gui_tx.send(GuiEvent::StatusUpdate(note));
                ctx.request_repaint();
            }
            crate::chat::MobileSyncControlEvent::MobileBusyRestoring => {
                let note = if trigger_sync_on_login {
                    "⚠️ Điện thoại đang bận sao lưu/khôi phục phiên trước — hãy mở Zalo trên điện thoại xác nhận hoặc thử lại sau ít phút".to_string()
                } else {
                    "⏳ Điện thoại đang nén và chuẩn bị dữ liệu tin nhắn…".to_string()
                };
                crate::history_sync::set_last_mobile_sync_status(Some(note.clone()));
                let _ = gui_tx.send(GuiEvent::StatusUpdate(note));
                ctx.request_repaint();
            }
            crate::chat::MobileSyncControlEvent::UserConfirmed => {
                let note = "📲 Điện thoại đã xác nhận đồng bộ — đang nén và đóng gói tin nhắn…".to_string();
                crate::history_sync::set_last_mobile_sync_status(Some(note.clone()));
                let _ = gui_tx.send(GuiEvent::StatusUpdate(note));
                ctx.request_repaint();
            }
            crate::chat::MobileSyncControlEvent::UserRejected => {
                let note = "⚠️ Bạn đã từ chối yêu cầu đồng bộ tin nhắn trên điện thoại".to_string();
                crate::history_sync::set_last_mobile_sync_status(Some(note.clone()));
                let _ = gui_tx.send(GuiEvent::StatusUpdate(note));
                ctx.request_repaint();
            }
            crate::chat::MobileSyncControlEvent::BackupReady {
                url,
                file_name,
                encrypted_key,
                ..
            } => {
                if !crate::history_sync::mark_backup_url_seen(&url) {
                    crate::logger::log_sync(&format!("bỏ qua BackupReady trùng: {file_name}"));
                    continue;
                }
                let status_dl = format!("📥 Đang tải và giải mã gói đồng bộ tin nhắn ({file_name})…");
                crate::history_sync::set_last_mobile_sync_status(Some(status_dl.clone()));
                let _ = gui_tx.send(GuiEvent::StatusUpdate(status_dl));
                ctx.request_repaint();

                match crate::history_sync::import_mobile_backup_container(&s, &url, &encrypted_key).await {
                    Ok(count) => {
                        let total = crate::history_sync::add_sync_v2_imported_count(count);
                        let note = format!("🎉 Đã giải mã & đồng bộ thành công {total} tin nhắn từ điện thoại vào ứng dụng!");
                        crate::history_sync::set_last_mobile_sync_status(Some(note.clone()));
                        if session_matches_active(&s) {
                            let _ = gui_tx.send(GuiEvent::StatusUpdate(note));
                            let updated = crate::chat::load_threads_cache_for(&uin);
                            let _ = gui_tx.send(GuiEvent::ThreadsUpdated(updated));
                        }
                    }
                    Err(e) => {
                        let err_note = format!("⚠️ Không thể giải mã gói đồng bộ ({file_name}): {e}");
                        crate::history_sync::set_last_mobile_sync_status(Some(err_note.clone()));
                        if session_matches_active(&s) {
                            let _ = gui_tx.send(GuiEvent::StatusUpdate(err_note));
                        }
                    }
                }
                ctx.request_repaint();
            }
            crate::chat::MobileSyncControlEvent::SyncV2Batch {
                url,
                sync_id,
                batch_type,
                is_last,
            } => {
                if crate::history_sync::active_v2_sync_id().as_deref() != Some(sync_id.as_str()) {
                    // Send `cmd 591` (OutDated) at most once per stale session; replayed `603_1`
                    // batches would otherwise flood the socket with duplicate dispose frames.
                    if crate::history_sync::mark_stale_sync_v2_disposed(&sync_id) {
                        crate::logger::log_sync(&format!(
                            "bỏ qua + dọn 591 batch cũ: sync={} type={}",
                            sync_id, batch_type
                        ));
                        crate::socket::send_sync_ack_delete(
                            &sync_id,
                            crate::socket::SYNC_DISPOSE_OUTDATED,
                        );
                    }
                    continue;
                }

                if !crate::history_sync::mark_sync_v2_batch_seen(&sync_id, batch_type, &url) {
                    crate::logger::log_sync(&format!(
                        "bỏ qua batch trùng: sync={} type={}",
                        sync_id, batch_type
                    ));
                    continue;
                }

                if batch_type == 2 {
                    let _guard = crate::history_sync::sync_v2_batch_lock().lock().await;
                    let note = "📥 Đang giải mã thông tin phiên đồng bộ từ điện thoại…".to_string();
                    crate::history_sync::set_last_mobile_sync_status(Some(note.clone()));
                    let _ = gui_tx.send(GuiEvent::StatusUpdate(note));
                    ctx.request_repaint();
                    crate::logger::log_sync(&format!("batch meta về: sync={}", sync_id));
                    match crate::history_sync::import_sync_v2_meta(&s, &url).await {
                        Ok(meta) => {
                            crate::history_sync::record_sync_v2_session(&sync_id, &meta.session_id);
                            crate::logger::log_sync(&format!(
                                "meta OK: sync={} session={}",
                                sync_id, meta.session_id
                            ));
                            let pending = crate::history_sync::drain_pending_sync_v2_batches(&sync_id);
                            if pending.is_empty() {
                                let ok_note = "📲 Đã giải mã thông tin phiên từ điện thoại — đang chờ gói tin nhắn…".to_string();
                                crate::history_sync::set_last_mobile_sync_status(Some(ok_note.clone()));
                                let _ = gui_tx.send(GuiEvent::StatusUpdate(ok_note));
                            } else {
                                let pending_len = pending.len();
                                crate::logger::log_sync(&format!(
                                    "meta OK -> giải mã {pending_len} batch msg đã xếp hàng: sync={sync_id}"
                                ));
                                let mut drain_inflight =
                                    Some(crate::history_sync::SyncV2InflightGuard::enter());
                                for (idx, (pending_url, pending_is_last)) in
                                    pending.into_iter().enumerate()
                                {
                                    let tail_guard = if idx + 1 == pending_len {
                                        drain_inflight.take()
                                    } else {
                                        None
                                    };
                                    process_sync_v2_msg_batch(
                                        &s,
                                        &uin,
                                        &sync_id,
                                        &pending_url,
                                        pending_is_last,
                                        &gui_tx,
                                        &ctx,
                                        tail_guard,
                                    )
                                    .await;
                                }
                            }
                        }
                        Err(e) => {
                            let err = format!("⚠️ Lỗi giải mã phiên Sync v2 ({sync_id}): {e}");
                            crate::logger::log_sync(&format!("meta FAIL: sync={} err={}", sync_id, e));
                            crate::history_sync::set_last_mobile_sync_status(Some(err.clone()));
                            let _ = gui_tx.send(GuiEvent::StatusUpdate(err));
                        }
                    }
                    ctx.request_repaint();
                } else if batch_type == 1 {
                    let inflight = crate::history_sync::SyncV2InflightGuard::enter();
                    let _guard = crate::history_sync::sync_v2_batch_lock().lock().await;
                    if !crate::history_sync::has_sync_v2_session(&sync_id) {
                        let queued = crate::history_sync::enqueue_pending_sync_v2_batch(
                            &sync_id,
                            &url,
                            is_last,
                        );
                        crate::logger::log_sync(&format!(
                            "batch msg xếp hàng chờ meta: sync={} queued={} last={}",
                            sync_id, queued, is_last
                        ));
                        let wait_note = format!(
                            "⏳ Đã nhận {queued} gói tin nhắn từ điện thoại — đang chờ gói khóa phiên (metadata)…"
                        );
                        crate::history_sync::set_last_mobile_sync_status(Some(wait_note.clone()));
                        let _ = gui_tx.send(GuiEvent::StatusUpdate(wait_note));
                        ctx.request_repaint();
                        drop(inflight);
                        continue;
                    }
                    process_sync_v2_msg_batch(
                        &s,
                        &uin,
                        &sync_id,
                        &url,
                        is_last,
                        &gui_tx,
                        &ctx,
                        Some(inflight),
                    )
                    .await;
                } else {
                    crate::logger::log_sync(&format!(
                        "batch unknown type: sync={} type={} last={}",
                        sync_id, batch_type, is_last
                    ));
                }
            }
            crate::chat::MobileSyncControlEvent::SyncV2EmptyDone { sync_id } => {
                if !sync_id.is_empty()
                    && crate::history_sync::active_v2_sync_id().as_deref() != Some(sync_id.as_str())
                {
                    continue;
                }
                crate::logger::log_sync(&format!(
                    "sync v2 empty done (isLast=1, no url): sync={sync_id}"
                ));
                crate::history_sync::mark_sync_v2_last_seen();
                let fin = "🎉 Đã đồng bộ thành công (không có tin nhắn mới cần tải thêm từ điện thoại)!".to_string();
                crate::history_sync::set_last_mobile_sync_status(Some(fin.clone()));
                let _ = gui_tx.send(GuiEvent::StatusUpdate(fin));
                ctx.request_repaint();
            }
            crate::chat::MobileSyncControlEvent::SyncV2MobileIdle { sync_id } => {
                if !sync_id.is_empty()
                    && crate::history_sync::active_v2_sync_id().as_deref() != Some(sync_id.as_str())
                {
                    continue;
                }
                let woke = if !sync_id.is_empty() {
                    crate::socket::send_mobile_wakeup(&sync_id)
                } else {
                    false
                };
                crate::logger::log_sync(&format!(
                    "phone idle (status=2): sync={sync_id} wakeup_592={woke}"
                ));
                let note = "📱 Zalo trên điện thoại đang tạm nghỉ (nền) — hãy giữ màn hình Zalo trên điện thoại mở để tiếp tục gửi tin nhắn…".to_string();
                crate::history_sync::set_last_mobile_sync_status(Some(note.clone()));
                let _ = gui_tx.send(GuiEvent::StatusUpdate(note));
                ctx.request_repaint();
            }
            crate::chat::MobileSyncControlEvent::SyncV1Status {
                pc_name,
                public_key,
                status,
            } => {
                use crate::chat::MobileSyncV1Status;

                if !crate::history_sync::PHONE_SYNC_V1_REQUESTED
                    .load(std::sync::atomic::Ordering::Acquire)
                    || pc_name != s.computer_name
                    || crate::history_sync::get_sync_public_key().as_deref()
                        != Some(public_key.as_str())
                {
                    continue;
                }
                crate::logger::log_sync(&format!("V1 phone status: {status:?}"));
                if let MobileSyncV1Status::Failed(code) = status {
                    let note = format!("⚠️ Lỗi đồng bộ V1 từ điện thoại (mã {code})");
                    crate::history_sync::set_last_mobile_sync_status(Some(note.clone()));
                    let _ = gui_tx.send(GuiEvent::StatusUpdate(note));
                    ctx.request_repaint();
                }
            }
            crate::chat::MobileSyncControlEvent::SyncV2Error {
                sync_id,
                err,
                message,
                is_last,
            } => {
                if !sync_id.is_empty()
                    && crate::history_sync::active_v2_sync_id().as_deref() != Some(sync_id.as_str())
                {
                    crate::logger::log_sync(&format!(
                        "bỏ qua SyncV2Error session cũ: sync={sync_id} err={err} last={is_last}"
                    ));
                    continue;
                }
                // Unscoped V2 errors must not overwrite UI status when
                // no phone sync is active so they do not overwrite the UI status on reconnect.
                if sync_id.is_empty()
                    && !crate::history_sync::PHONE_SYNC_RUNNING
                        .load(std::sync::atomic::Ordering::Relaxed)
                {
                    continue;
                }
                crate::logger::log_sync(&format!(
                    "sync v2 error: sync={sync_id} err={err} last={is_last} msg={message}"
                ));
                let total = crate::history_sync::sync_v2_imported_count();
                let note = if !is_last {
                    // Cảnh báo cục bộ 1 phân vùng (vd OA `errorCode: 502`, `isLast: 0`):
                    // không đặt chữ "Lỗi" để tiến trình đồng bộ tiếp tục chờ các batch thật phía sau.
                    format!(
                        "⏳ Điện thoại bỏ qua 1 phân vùng (mã {err}) — đang tiếp tục nhận các gói tin còn lại…"
                    )
                } else if total > 0 {
                    format!(
                        "🎉 Đã giải mã & đồng bộ thành công {total} tin nhắn từ điện thoại vào ứng dụng!"
                    )
                } else {
                    format!("⚠️ Lỗi đồng bộ từ điện thoại (mã {err}): {message}")
                };
                crate::history_sync::set_last_mobile_sync_status(Some(note.clone()));
                let _ = gui_tx.send(GuiEvent::StatusUpdate(note));
                ctx.request_repaint();
            }
        }
    }
}

pub enum WorkerCmd {
    /// Select a Desktop backup without blocking the GUI.
    PickDesktopBackup {
        operation: std::sync::Arc<BackupOperation>,
    },
    /// Recover a verified key from the locally signed-in Zalo app.
    RecoverDesktopBackupKey {
        path: std::path::PathBuf,
        operation: std::sync::Arc<BackupOperation>,
    },
    /// Import a Desktop backup for the active account.
    ImportDesktopBackup {
        path: std::path::PathBuf,
        key: zeroize::Zeroizing<String>,
        operation: std::sync::Arc<BackupOperation>,
    },
    /// Read OS authorization without prompting.
    ReadNotificationAuthorization {
        request_id: u64,
    },
    /// Request OS authorization following an explicit Settings click.
    RequestNotificationAuthorization {
        request_id: u64,
    },
    RequestQr,
    LoginPassword {
        phone: String,
        pass: String,
    },
    RefreshThreads,
    RefreshThreadsManual,
    PollMessages {
        known_threads: Vec<(String, String, bool)>,
    },
    LoadGroupHistory {
        group_id: String,
        is_group: bool,
        /// Messages the GUI already holds. SQLite is read `have + 300` deep, so each
        /// "Tải thêm" reaches further back instead of re-reading the same newest 500.
        have: usize,
        /// `true` when triggered by an explicit user click ("Tải thêm" / "Đồng bộ"),
        /// `false` for background auto-hydration on thread open.
        user_initiated: bool,
    },
    /// Page group / Cloud history back from the server into SQLite: (id, name, is_group).
    SyncHistory {
        threads: Vec<(String, String, bool)>,
    },
    SendMessage {
        to_id: String,
        text: String,
        is_group: bool,
    },
    SendQuote {
        to_id: String,
        text: String,
        quoted: ChatMessage,
        is_group: bool,
    },
    Forward {
        target_id: String,
        target_is_group: bool,
        msg: ChatMessage,
        target_name: String,
    },
    React {
        to_id: String,
        is_group: bool,
        msg: ChatMessage,
        reaction: String,
    },
    DeleteForMe {
        to_id: String,
        is_group: bool,
        msg: ChatMessage,
    },
    RecallMessage {
        to_id: String,
        is_group: bool,
        msg: ChatMessage,
    },
    /// Sửa tin (WaveA3): recall tin cũ rồi gửi tin mới; worker báo
    /// `GuiEvent::MessageEdited` để GUI gắn cờ + lưu bản cũ.
    EditMessageCommit {
        to_id: String,
        is_group: bool,
        old_msg: ChatMessage,
        new_text: String,
    },
    SendSticker {
        to_id: String,
        sticker_id: u64,
        cate_id: u64,
        sticker_type: u32,
        is_group: bool,
    },
    /// Open a native picker and queue the chosen files in the composer.
    PickAttachments {
        mode: super::attachments::PickMode,
    },
    /// Decode previews for already-known paths (clipboard file list, drag-and-drop).
    PrepareAttachments {
        paths: Vec<std::path::PathBuf>,
    },
    /// Upload and send queued files one after another. Still photos are moved together to
    /// the first photo's position (see `attachments::album_send_order`) so they form one
    /// album; everything else keeps its order. `caption` goes on the first photo, or, when
    /// the queue has no photo, is sent as a text message after the files.
    SendAttachments {
        to_id: String,
        is_group: bool,
        paths: Vec<std::path::PathBuf>,
        caption: String,
        original_hd: bool,
    },
    TriggerScreenshot,
    SendVoice {
        to_id: String,
        is_group: bool,
        voice_path: std::path::PathBuf,
        voice_dir: Option<std::path::PathBuf>,
        mime: String,
        duration_secs: u64,
    },
    SendTyping {
        thread_id: String,
        is_group: bool,
    },
    FetchStickerImage {
        key: String,
        url: String,
    },
    /// Decode a restored image for the originating account's cache generation.
    FetchBackupImage {
        scope: std::sync::Arc<BackupMediaScope>,
        key: String,
        media_id: String,
    },
    FetchZInstantCard {
        msg_id: String,
        url: String,
        base_card: crate::chat::OaRichCard,
    },
    /// Fetch and stitch a cookieless OpenStreetMap raster preview centered on `(lat, lon)`.
    FetchMapPreview {
        key: String,
        lat: f64,
        lon: f64,
        zoom: u8,
        width: u32,
        height: u32,
    },
    FetchStickerStore,
    FetchStickerPack {
        cate_id: u64,
        name: String,
    },
    SearchStickers {
        keyword: String,
    },
    SuggestComposerStickers {
        keyword: String,
    },
    ParseLinkPreview {
        url: String,
    },
    TranslateMessage {
        thread_id: String,
        msg_id: String,
        text: String,
        target_lang: String,
        /// Nguồn do user chọn ("auto" = heuristic), đi kèm để worker báo đúng.
        source_lang: String,
        /// Generation do GUI cấp, tăng mỗi lần bấm Dịch trên cùng tin.
        generation: u64,
    },
    LookupPhone {
        phone: String,
    },
    StartCall {
        partner_id: String,
        partner_name: String,
        partner_avatar: Option<String>,
        is_video: bool,
        is_group: bool,
    },
    AnswerCall {
        accept: bool,
        cam_start_off: bool,
    },
    SetCallMediaState {
        is_on_mic: bool,
        is_on_cam: bool,
    },
    InviteGroupCallMembers {
        user_ids: Vec<String>,
    },
    EndCall,
    AddFriend {
        user_id: String,
        user_name: String,
    },
    CheckFriendStatus {
        user_id: String,
    },
    AcceptFriend {
        user_id: String,
        user_name: String,
    },
    RejectFriend {
        user_id: String,
        user_name: String,
    },
    UndoFriend {
        user_id: String,
        user_name: String,
    },
    PersistThreads {
        uin: String,
        threads: Vec<Thread>,
    },
    CheckForUpdates {
        silent: bool,
    },
    DownloadAndApplyUpdate {
        download_url: String,
        asset_name: String,
        target_version: String,
        expected_sha256: Option<String>,
    },
    Logout,
    /// Clear active credentials, `app_lock.json`, and all multi-account session snapshots,
    /// then sign out without preserving credentials (`Forgot passcode` flow).
    ForgetLockAndSignOutAll,
    /// Delete local message data (`zalo_history.db` + `threads_cache.json`) without
    /// touching credentials. Separate from [`WorkerCmd::Logout`] by design (#21).
    WipeLocalData,
    PinThread {
        thread_id: String,
        is_group: bool,
        pin: bool,
    },
    /// Reload pinned board items for one conversation (server is the source of truth).
    RefreshBoardPins {
        thread_id: String,
        is_group: bool,
    },
    /// Fetch one group poll (`/api/poll/detail`); answered by `GuiEvent::PollDetailLoaded`.
    FetchPoll {
        poll_id: String,
    },
    /// Submit the full new selection for a poll, then re-read it. Answered by
    /// `GuiEvent::PollVoted`, followed by `GuiEvent::PollDetailLoaded` when the vote succeeded.
    VotePoll {
        poll_id: String,
        option_ids: Vec<i64>,
    },
    /// Pin/unpin a single chat message through the group-board API (#119 follow-up).
    PinMessage {
        thread_id: String,
        is_group: bool,
        msg: crate::chat::ChatMessage,
        pin: bool,
        /// Board topic id, required to unpin a previously pinned message.
        topic_id: String,
    },
    MarkThreadUnread {
        thread_id: String,
        is_group: bool,
        unread: bool,
    },
    MuteThread {
        thread_id: String,
        is_group: bool,
        duration_sec: i64,
        mute: bool,
    },
    HideThread {
        thread_id: String,
        is_group: bool,
        hide: bool,
    },
    /// Toggle `archivedChatStatus` (`split_priority_inbox`) via `/api/setting/update`.
    SetSplitPriorityInbox {
        uin: String,
        activation_gen: u64,
        enabled: bool,
        previous: bool,
        op_seq: u64,
    },
    /// Move a conversation between "Ưu tiên" and "Khác" via `/api/archivedchat/update`.
    UpdateArchivedThread {
        uin: String,
        activation_gen: u64,
        thread_id: String,
        is_group: bool,
        archive: bool,
        previous_archived: bool,
        version: i64,
        op_seq: u64,
    },
    /// Bật/tắt tin nhắn tự xoá local-only (`duration_sec <= 0` = tắt).
    SetThreadVanish {
        thread_id: String,
        duration_sec: i64,
    },
    DeleteThread {
        thread_id: String,
        is_group: bool,
        last_cli_msg_id: String,
    },
    /// Rời nhóm Zalo (endpoint `/api/group/leave`, cmd 11189)
    LeaveGroup {
        uin: String,
        activation_gen: u64,
        group_id: String,
        silent: bool,
    },
    FetchSocialProfile {
        target_uid: String,
    },
    FetchGroupMembers {
        group_id: String,
    },
    FetchMySocialAvatars {
        page: u32,
        count: u32,
    },
    FetchTimelineFeed {
        friend_uids: Vec<String>,
        shared_media_by_uid: std::collections::HashMap<String, Vec<crate::feed::FeedMedia>>,
    },
    SyncPhoneMessages {
        threads: Vec<Thread>,
        send_phone_prompt: bool,
    },
    SetProxy {
        proxy_url: String,
    },
    DownloadFile {
        url: String,
        file_name: String,
        download_dir: String,
        backup_scope: std::sync::Arc<BackupMediaScope>,
    },
    /// Save a photo or video into the OS user's Downloads folder
    /// ([`crate::account_manager::os_downloads_dir`]); answered with `GuiEvent::MediaSaved`.
    SaveMedia {
        url: String,
        /// Display name or title; used as the file name when it looks like one.
        file_name: String,
        backup_scope: std::sync::Arc<BackupMediaScope>,
    },
    /// Tải bytes tài liệu (giới hạn 10MB) + trích text xem trước trong app.
    FetchDocPreview {
        msg_id: String,
        url: String,
        file_name: String,
    },
    FetchVideoThumbnail {
        key: String,
        url: String,
    },
    SendSeen {
        thread_id: String,
        is_group: bool,
        last_msg_id: String,
    },
    SwitchAccount {
        target_uin: String,
    },
}

static BACKUP_RUNNING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub(super) static WORKER_TX: std::sync::OnceLock<tokio::sync::mpsc::UnboundedSender<WorkerCmd>> =
    std::sync::OnceLock::new();

static QR_LOGIN_ACTIVE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Cached idle auto-lock timeout in seconds (`0` suppresses non-wake watchdog repaints).
static IDLE_LOCK_TIMEOUT_SECS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

/// Update the worker watchdog's cached idle auto-lock timeout (`0` disables idle ticks).
pub(super) fn set_idle_lock_timeout_secs(secs: u64) {
    IDLE_LOCK_TIMEOUT_SECS.store(secs, std::sync::atomic::Ordering::Relaxed);
}

/// Monotonic generation counter bumped whenever poll cursors are reset or a new login starts.
static POLL_RESET_EPOCH: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

/// Increment and return the current poll-cursor reset generation.
fn bump_poll_reset_epoch() -> u64 {
    POLL_RESET_EPOCH
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        .wrapping_add(1)
}

/// Return the current poll-cursor reset generation.
fn current_poll_reset_epoch() -> u64 {
    POLL_RESET_EPOCH.load(std::sync::atomic::Ordering::SeqCst)
}

static QR_COOLDOWN_UNTIL: std::sync::OnceLock<std::sync::Mutex<Option<std::time::Instant>>> =
    std::sync::OnceLock::new();

fn qr_cooldown_remaining_secs() -> Option<u64> {
    let lock = QR_COOLDOWN_UNTIL.get_or_init(|| std::sync::Mutex::new(None));
    let mut guard = lock.lock().ok()?;
    let until = (*guard)?;
    let now = std::time::Instant::now();
    if until > now {
        Some((until - now).as_secs().max(1))
    } else {
        *guard = None;
        None
    }
}

fn set_qr_cooldown(secs: u64) {
    let lock = QR_COOLDOWN_UNTIL.get_or_init(|| std::sync::Mutex::new(None));
    if let Ok(mut guard) = lock.lock() {
        *guard = Some(std::time::Instant::now() + std::time::Duration::from_secs(secs.max(1)));
    }
}

fn build_qr_color_image(q: &crate::qr::QrLogin) -> Option<egui::ColorImage> {
    if let Some(payload) = q.payload() {
        if let Ok(code) = qrcode::QrCode::new(payload.as_bytes()) {
            let w = code.width();
            let quiet_zone = 4;
            let total_w = w + quiet_zone * 2;
            let mut pixels = Vec::with_capacity(total_w * total_w * 4);
            for y in 0..total_w {
                for x in 0..total_w {
                    let in_qr = x >= quiet_zone
                        && x < quiet_zone + w
                        && y >= quiet_zone
                        && y < quiet_zone + w;
                    let dark = in_qr
                        && (code[(x - quiet_zone, y - quiet_zone)] == qrcode::Color::Dark);
                    let c = if dark {
                        [15, 23, 42, 255]
                    } else {
                        [255, 255, 255, 255]
                    };
                    pixels.extend_from_slice(&c);
                }
            }
            return Some(egui::ColorImage::from_rgba_unmultiplied(
                [total_w, total_w],
                &pixels,
            ));
        }
    }
    if let Some(b64_raw) = q.base64_png.as_deref() {
        use base64::{engine::general_purpose::STANDARD as B64, Engine};
        let b64 = b64_raw
            .trim()
            .strip_prefix("data:image/png;base64,")
            .unwrap_or(b64_raw.trim());
        if let Ok(bytes) = B64.decode(b64) {
            if let Ok(dyn_img) = image::load_from_memory(&bytes) {
                let rgba = dyn_img.to_rgba8();
                let size = [rgba.width() as usize, rgba.height() as usize];
                return Some(egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()));
            }
        }
    }
    None
}

pub(super) fn extract_msg_id(resp: &serde_json::Value) -> String {
    resp.get("data")
        .and_then(|d| d.get("msgId"))
        .and_then(|v| match v {
            serde_json::Value::String(s) => Some(s.clone()),
            serde_json::Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
        .unwrap_or_default()
}

pub(super) fn resp_error_code(resp: &serde_json::Value) -> Option<i64> {
    resp.get("error_code")
        .and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
        })
        .filter(|c| *c != 0)
}

/// Fetch `/api/social/profile/getmute`, merge into `threads`, and emit `MuteSnapshotSynced`
/// only when `getmute` succeeds (`error_code == 0`) for the currently active account.
pub(super) async fn sync_mute_snapshot_for_session(
    s: &Session,
    threads: &mut [crate::chat::Thread],
    gui_tx: &GuiTx,
) {
    if let Ok(mute_resp) = crate::chat::get_mute_conversations(s).await {
        if resp_error_code(&mute_resp).is_none() {
            crate::unread::merge_mute_metadata(threads, &mute_resp);
            if session_matches_active(s) {
                if let Some(mute_map) = crate::unread::extract_mute_map(
                    &mute_resp,
                    crate::login::unix_now() as i64,
                ) {
                    let _ = gui_tx.send(GuiEvent::MuteSnapshotSynced(mute_map));
                }
            }
        }
    }
}

static ARCHIVED_CHAT_VERSION: std::sync::atomic::AtomicI64 =
    std::sync::atomic::AtomicI64::new(0);
static ARCHIVED_STATUS_EPOCH: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
static ARCHIVED_LIST_EPOCH: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
struct ArchivedResyncController {
    state: crate::chat::ArchivedResyncState,
    retry_abort: Option<tokio::task::AbortHandle>,
}

impl ArchivedResyncController {
    const fn new() -> Self {
        Self {
            state: crate::chat::ArchivedResyncState::new(),
            retry_abort: None,
        }
    }

    fn complete_external_snapshot(&mut self, activation_gen: u64, snapshot_version: i64) -> bool {
        let completed = self
            .state
            .complete_with_snapshot(activation_gen, snapshot_version, true);
        if completed {
            if let Some(handle) = self.retry_abort.take() {
                handle.abort();
            }
            self.state.cancel_active_retry(activation_gen);
        }
        completed
    }

    fn reset_for_activation(&mut self, activation_gen: u64) {
        if let Some(handle) = self.retry_abort.take() {
            handle.abort();
        }
        self.state.reset_for_activation(activation_gen);
    }
}

static ARCHIVED_RESYNC_CTRL: std::sync::Mutex<ArchivedResyncController> =
    std::sync::Mutex::new(ArchivedResyncController::new());

struct ArchivedStatusMutationCmd {
    uin: String,
    activation_gen: u64,
    enabled: bool,
    previous: bool,
    op_seq: u64,
}

struct ArchivedThreadMutationCmd {
    uin: String,
    activation_gen: u64,
    thread_id: String,
    is_group: bool,
    archive: bool,
    previous_archived: bool,
    version: i64,
    op_seq: u64,
}

fn reset_archived_chat_version() {
    ARCHIVED_STATUS_EPOCH.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    ARCHIVED_LIST_EPOCH.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    if let Ok(mut ctrl) = ARCHIVED_RESYNC_CTRL.lock() {
        ARCHIVED_CHAT_VERSION.store(0, std::sync::atomic::Ordering::SeqCst);
        ctrl.reset_for_activation(crate::account_manager::account_epoch());
    } else {
        ARCHIVED_CHAT_VERSION.store(0, std::sync::atomic::Ordering::SeqCst);
    }
}

fn active_session_uin(s: &Session) -> String {
    s.login
        .as_ref()
        .map(|l| l.uin.clone())
        .unwrap_or_default()
}

fn session_matches_activation(s: &Session, expected_uin: &str, expected_gen: u64) -> bool {
    let session_uin = active_session_uin(s);
    session_uin == expected_uin
        && crate::chat::matches_account_activation(
            expected_uin,
            expected_gen,
            &crate::account_manager::active_uin(),
            crate::account_manager::account_epoch(),
        )
}

async fn sync_archived_chat_status_for_session(
    s: &Session,
    gui_tx: &GuiTx,
    ctx: &egui::Context,
) {
    let uin = active_session_uin(s);
    let activation_gen = crate::account_manager::account_epoch();
    if !session_matches_activation(s, &uin, activation_gen) {
        return;
    }
    let start_epoch = ARCHIVED_STATUS_EPOCH.load(std::sync::atomic::Ordering::SeqCst);
    let status_res = tokio::time::timeout(
        Duration::from_secs(15),
        crate::chat::get_archived_chat_status(s),
    )
    .await;
    match status_res {
        Ok(Ok(Some(enabled))) => {
            let current_epoch = ARCHIVED_STATUS_EPOCH.load(std::sync::atomic::Ordering::SeqCst);
            if session_matches_activation(s, &uin, activation_gen)
                && crate::chat::is_archived_status_epoch_current(start_epoch, current_epoch)
            {
                let _ = gui_tx.send(GuiEvent::ArchivedChatStatusSynced {
                    uin,
                    activation_gen,
                    enabled,
                });
                ctx.request_repaint();
            }
        }
        Ok(Ok(None)) => {}
        Ok(Err(e)) => {
            crate::logger::log_error("gui::archived_status_sync", &e.to_string());
        }
        Err(_) => {
            crate::logger::log_error("gui::archived_status_sync", "request timed out");
        }
    }
}

async fn sync_archived_chat_list_for_session(
    s: &Session,
    gui_tx: &GuiTx,
    ctx: &egui::Context,
) {
    let uin = active_session_uin(s);
    let activation_gen = crate::account_manager::account_epoch();
    if !session_matches_activation(s, &uin, activation_gen) {
        return;
    }
    let start_epoch = ARCHIVED_LIST_EPOCH.load(std::sync::atomic::Ordering::SeqCst);
    let res = tokio::time::timeout(
        Duration::from_secs(15),
        crate::chat::get_archived_chat_list(s, 0),
    )
    .await;
    match res {
        Ok(Ok(snap)) => {
            let has_items = snap.items.is_some();
            let should_emit = {
                let Ok(mut ctrl) = ARCHIVED_RESYNC_CTRL.lock() else {
                    return;
                };
                if !session_matches_activation(s, &uin, activation_gen)
                    || ARCHIVED_LIST_EPOCH.load(std::sync::atomic::Ordering::SeqCst) != start_epoch
                {
                    false
                } else {
                    let cur_ver = ARCHIVED_CHAT_VERSION.load(std::sync::atomic::Ordering::SeqCst);
                    let pending_ver = ctrl.state.pending_version(activation_gen);
                    if !crate::chat::should_emit_archived_list_sync(
                        cur_ver,
                        pending_ver,
                        snap.version,
                        has_items,
                    ) {
                        false
                    } else {
                        ARCHIVED_CHAT_VERSION.fetch_max(
                            snap.version.max(0),
                            std::sync::atomic::Ordering::SeqCst,
                        );
                        if has_items {
                            ctrl.complete_external_snapshot(activation_gen, snap.version);
                        }
                        true
                    }
                }
            };
            if !should_emit {
                return;
            }
            let _ = gui_tx.send(GuiEvent::ArchivedChatListSynced {
                uin,
                activation_gen,
                items: snap.items,
                version: snap.version,
            });
            ctx.request_repaint();
        }
        Ok(Err(e)) => {
            crate::logger::log_error("gui::archived_list_sync", &e.to_string());
        }
        Err(_) => {
            crate::logger::log_error("gui::archived_list_sync", "request timed out");
        }
    }
}

fn schedule_archived_resync_retry(
    s: &Session,
    uin: &str,
    activation_gen: u64,
    required_version: i64,
    gui_tx: &GuiTx,
    ctx: &egui::Context,
) {
    let retry_id = ARCHIVED_RESYNC_CTRL.lock().ok().and_then(|mut ctrl| {
        if !session_matches_activation(s, uin, activation_gen) {
            return None;
        }
        ctrl.state.mark_pending(required_version, activation_gen)
    });
    let Some(retry_id) = retry_id else {
        return;
    };
    let s_clone = s.clone();
    let uin_clone = uin.to_string();
    let gui_tx_clone = gui_tx.clone();
    let ctx_clone = ctx.clone();
    let handle = tokio::spawn(async move {
        let delays = [1u64, 2, 4, 8, 15];
        for delay_secs in delays {
            tokio::time::sleep(Duration::from_secs(delay_secs)).await;
            if !session_matches_activation(&s_clone, &uin_clone, activation_gen) {
                break;
            }
            let still_pending = ARCHIVED_RESYNC_CTRL
                .lock()
                .ok()
                .and_then(|ctrl| ctrl.state.pending_version(activation_gen))
                .is_some();
            if !still_pending {
                break;
            }
            let start_epoch = ARCHIVED_LIST_EPOCH.load(std::sync::atomic::Ordering::SeqCst);
            let res = tokio::time::timeout(
                Duration::from_secs(15),
                crate::chat::get_archived_chat_list(&s_clone, 0),
            )
            .await;
            if let Ok(Ok(snap)) = res {
                enum RetryOutcome {
                    Break,
                    Continue,
                    Emit {
                        items: Vec<crate::chat::ArchivedChatItem>,
                        snapshot_version: i64,
                        completed: bool,
                    },
                }
                let outcome = {
                    let Ok(mut ctrl) = ARCHIVED_RESYNC_CTRL.lock() else {
                        break;
                    };
                    if !session_matches_activation(&s_clone, &uin_clone, activation_gen) {
                        RetryOutcome::Break
                    } else if ARCHIVED_LIST_EPOCH.load(std::sync::atomic::Ordering::SeqCst)
                        != start_epoch
                    {
                        RetryOutcome::Continue
                    } else if let Some(cur_pending) = ctrl.state.pending_version(activation_gen) {
                        let min_ver = cur_pending.max(
                            ARCHIVED_CHAT_VERSION.load(std::sync::atomic::Ordering::SeqCst),
                        );
                        match crate::chat::evaluate_archived_resync_snapshot(min_ver, snap) {
                            crate::chat::ArchivedResyncEval::Apply {
                                items,
                                snapshot_version,
                            } => {
                                ARCHIVED_CHAT_VERSION.fetch_max(
                                    snapshot_version.max(0),
                                    std::sync::atomic::Ordering::SeqCst,
                                );
                                let completed = ctrl.state.complete_with_snapshot(
                                    activation_gen,
                                    snapshot_version,
                                    true,
                                );
                                RetryOutcome::Emit {
                                    items,
                                    snapshot_version,
                                    completed,
                                }
                            }
                            crate::chat::ArchivedResyncEval::StillPending => RetryOutcome::Continue,
                        }
                    } else {
                        RetryOutcome::Break
                    }
                };
                match outcome {
                    RetryOutcome::Break => break,
                    RetryOutcome::Continue => continue,
                    RetryOutcome::Emit {
                        items,
                        snapshot_version,
                        completed,
                    } => {
                        let _ = gui_tx_clone.send(GuiEvent::ArchivedChatListSynced {
                            uin: uin_clone.clone(),
                            activation_gen,
                            items: Some(items),
                            version: snapshot_version,
                        });
                        ctx_clone.request_repaint();
                        if completed {
                            break;
                        }
                    }
                }
            } else if !session_matches_activation(&s_clone, &uin_clone, activation_gen) {
                break;
            }
        }
        if let Ok(mut ctrl) = ARCHIVED_RESYNC_CTRL.lock() {
            if ctrl.state.finish_retry_loop(activation_gen, retry_id) {
                ctrl.retry_abort = None;
            }
        }
    });
    if let Ok(mut ctrl) = ARCHIVED_RESYNC_CTRL.lock() {
        if ctrl.state.active_retry_id(activation_gen) == Some(retry_id) {
            ctrl.retry_abort = Some(handle.abort_handle());
        } else {
            handle.abort();
        }
    }
}

fn spawn_archived_chat_sync_for_session(s: &Session, gui_tx: &GuiTx, ctx: &egui::Context) {
    let s_clone = s.clone();
    let gui_tx_clone = gui_tx.clone();
    let ctx_clone = ctx.clone();
    tokio::spawn(async move {
        tokio::join!(
            sync_archived_chat_status_for_session(&s_clone, &gui_tx_clone, &ctx_clone),
            sync_archived_chat_list_for_session(&s_clone, &gui_tx_clone, &ctx_clone),
        );
    });
}

fn dispatch_archived_control_events(
    archived_evs: Vec<crate::chat::ArchivedChatControlEvent>,
    status_evs: Vec<crate::chat::ArchivedChatStatusEvent>,
    s_snap: &Session,
    activation_gen: u64,
    gui_tx: &GuiTx,
    ctx: &egui::Context,
) {
    let uin = active_session_uin(s_snap);
    if !session_matches_activation(s_snap, &uin, activation_gen) {
        return;
    }
    let mut needs_list_sync = false;
    if let Some(last_status) = status_evs.last() {
        ARCHIVED_STATUS_EPOCH.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let _ = gui_tx.send(GuiEvent::ArchivedChatStatusSynced {
            uin,
            activation_gen,
            enabled: last_status.enabled,
        });
        ctx.request_repaint();
        if last_status.enabled {
            needs_list_sync = true;
        }
    }
    if !archived_evs.is_empty() {
        let max_ver = archived_evs.iter().map(|e| e.version).max().unwrap_or(0);
        let local_ver = ARCHIVED_CHAT_VERSION.load(std::sync::atomic::Ordering::SeqCst);
        let resync_pending = ARCHIVED_RESYNC_CTRL
            .lock()
            .ok()
            .and_then(|ctrl| ctrl.state.pending_version(activation_gen))
            .is_some();
        if max_ver > local_ver || local_ver == 0 || max_ver == 0 || resync_pending {
            needs_list_sync = true;
        }
    }
    if needs_list_sync {
        let s_clone = s_snap.clone();
        let gui_tx_clone = gui_tx.clone();
        let ctx_clone = ctx.clone();
        tokio::spawn(async move {
            sync_archived_chat_list_for_session(&s_clone, &gui_tx_clone, &ctx_clone).await;
        });
    }
}

/// Immediately decode any disk-cached sticker thumbnails (`<media cache>/stk_{cid}_{sid}.png`)
/// and push `GuiEvent::StickerImageReady` *before* sending sticker list metadata, returning any
/// missing `(key, url, cache_path)` entries for concurrent network prefetching.
pub(super) fn preload_disk_sticker_thumbnails(
    items: &[crate::chat::StickerItem],
    gui_tx: &GuiTx,
    limit: usize,
) -> Vec<(String, String, std::path::PathBuf)> {
    let cache_dir = crate::account_manager::ensure_media_cache_dir();

    let mut missing = Vec::new();
    for item in items.iter().take(limit) {
        let key = format!("stk_{}_{}", item.cate_id, item.sticker_id);
        let cache_path = cache_dir.join(format!("{key}.png"));
        if let Ok(disk_bytes) = std::fs::read(&cache_path) {
            if let Ok(dyn_img) = image::load_from_memory(&disk_bytes) {
                let rgba = dyn_img.to_rgba8();
                let size = [rgba.width() as usize, rgba.height() as usize];
                let pixels = rgba.as_flat_samples();
                let color_img = egui::ColorImage::from_rgba_unmultiplied(size, pixels.as_slice());
                let _ = gui_tx.send(GuiEvent::StickerImageReady {
                    key,
                    image: color_img,
                });
                continue;
            } else {
                let _ = std::fs::remove_file(&cache_path);
            }
        }
        let url = if item.cate_id == 0 && (1..=30).contains(&item.sticker_id) {
            format!(
                "https://stc-chat.zdn.vn/images/stickers/default/thumb/{}.png",
                item.sticker_id
            )
        } else {
            format!(
                "https://api.zaloapp.com/api/emoticon/sticker/webpc?eid={}&size=130",
                item.sticker_id
            )
        };
        missing.push((key, url, cache_path));
    }
    missing
}

/// Concurrently download, cache, and decode missing sticker thumbnails so the popover and search
/// grid render smoothly without waiting for frame-by-frame lazy requests.
async fn prefetch_missing_sticker_thumbnails(
    http: &reqwest::Client,
    missing: Vec<(String, String, std::path::PathBuf)>,
    gui_tx: &GuiTx,
    egui_ctx: &egui::Context,
) {
    if missing.is_empty() {
        return;
    }
    let futs = missing.into_iter().map(|(key, url, cache_path)| {
        let client = http.clone();
        let tx = gui_tx.clone();
        let ctx = egui_ctx.clone();
        async move {
            if let Ok(resp) = client.get(&url).send().await {
                if resp.status().is_success() {
                    if let Ok(b) = resp.bytes().await {
                        let vec = b.to_vec();
                        if let Ok(dyn_img) = image::load_from_memory(&vec) {
                            let _ = std::fs::write(&cache_path, &vec);
                            let rgba = dyn_img.to_rgba8();
                            let size = [rgba.width() as usize, rgba.height() as usize];
                            let pixels = rgba.as_flat_samples();
                            let color_img =
                                egui::ColorImage::from_rgba_unmultiplied(size, pixels.as_slice());
                            let _ = tx.send(GuiEvent::StickerImageReady {
                                key,
                                image: color_img,
                            });
                            ctx.request_repaint();
                        }
                    }
                }
            }
        }
    });
    futures_util::future::join_all(futs).await;
}

/// Abort any in-flight QR or password login background task.
fn abort_pending_login_tasks(
    current_qr_task: &mut Option<tokio::task::JoinHandle<()>>,
    current_password_task: &mut Option<tokio::task::JoinHandle<()>>,
) {
    if let Some(task) = current_qr_task.take() {
        task.abort();
    }
    if let Some(task) = current_password_task.take() {
        task.abort();
    }
}

/// Clear in-memory thread caches, history sync state, and legacy root caches under `data_dir`.
fn clear_thread_and_legacy_caches_in(data_dir: &std::path::Path) {
    if let Ok(mut kt) = KNOWN_THREADS.lock() {
        kt.clear();
    }
    crate::history_sync::reset_for_account_switch();
    crate::account_manager::remove_legacy_shared_caches_in(data_dir);
}

/// Clear in-memory thread caches, history sync state, legacy root caches, and poll cursors.
async fn reset_poll_and_thread_caches(
    poll_state: &tokio::sync::Mutex<crate::chat::PollState>,
    ctrl_poll_state: &tokio::sync::Mutex<crate::call::CtrlPollState>,
) {
    clear_thread_and_legacy_caches_in(std::path::Path::new("."));
    bump_poll_reset_epoch();
    {
        let mut ps = poll_state.lock().await;
        *ps = crate::chat::PollState::default();
    }
    {
        let mut cps = ctrl_poll_state.lock().await;
        *cps = crate::call::CtrlPollState::default();
    }
}

/// Reset worker session state, cached thread lists, legacy root caches, and poll cursors.
async fn reset_worker_session_state(
    session: &tokio::sync::Mutex<Session>,
    poll_state: &tokio::sync::Mutex<crate::chat::PollState>,
    ctrl_poll_state: &tokio::sync::Mutex<crate::call::CtrlPollState>,
) {
    reset_archived_chat_version();
    {
        let mut s = session.lock().await;
        s.logout();
    }
    reset_poll_and_thread_caches(poll_state, ctrl_poll_state).await;
}

/// Clear call session, caches, active identity, memory session, and disk credentials under
/// `data_dir`, then emit `GuiEvent::ForgotLockSignedOut` immediately without waiting on
/// 35-second HTTP long-poll mutexes.
#[allow(clippy::too_many_arguments)]
async fn forget_lock_and_sign_out_all_in(
    data_dir: &std::path::Path,
    current_qr_task: &mut Option<tokio::task::JoinHandle<()>>,
    current_password_task: &mut Option<tokio::task::JoinHandle<()>>,
    call_bridge: &crate::call::CallBridge,
    session: &tokio::sync::Mutex<Session>,
    poll_state: &std::sync::Arc<tokio::sync::Mutex<crate::chat::PollState>>,
    ctrl_poll_state: &std::sync::Arc<tokio::sync::Mutex<crate::call::CtrlPollState>>,
    gui_tx: &GuiTx,
    egui_ctx: &egui::Context,
) {
    QR_LOGIN_ACTIVE.store(false, std::sync::atomic::Ordering::SeqCst);
    abort_pending_login_tasks(current_qr_task, current_password_task);
    clear_thread_and_legacy_caches_in(data_dir);
    call_bridge.end_call();
    crate::account_manager::set_active_uin("");
    reset_archived_chat_version();
    {
        let mut s = session.lock().await;
        s.logout();
    }
    let _ = crate::account_manager::wipe_all_saved_session_credentials_in(data_dir);
    crate::background_accounts::request_reconcile();

    let reset_epoch = bump_poll_reset_epoch();
    let poll_cleared = if let Ok(mut ps) = poll_state.try_lock() {
        *ps = crate::chat::PollState::default();
        true
    } else {
        false
    };
    let ctrl_cleared = if let Ok(mut cps) = ctrl_poll_state.try_lock() {
        *cps = crate::call::CtrlPollState::default();
        true
    } else {
        false
    };
    if !poll_cleared || !ctrl_cleared {
        let poll_clone = std::sync::Arc::clone(poll_state);
        let ctrl_clone = std::sync::Arc::clone(ctrl_poll_state);
        tokio::spawn(async move {
            if !poll_cleared {
                let mut ps = poll_clone.lock().await;
                if current_poll_reset_epoch() == reset_epoch {
                    *ps = crate::chat::PollState::default();
                }
            }
            if !ctrl_cleared {
                let mut cps = ctrl_clone.lock().await;
                if current_poll_reset_epoch() == reset_epoch {
                    *cps = crate::call::CtrlPollState::default();
                }
            }
        });
    }

    let _ = gui_tx.send(GuiEvent::ForgotLockSignedOut);
    egui_ctx.request_repaint();
}

/// Clear active call, caches, identity, in-memory session, and disk credentials, then emit
/// `GuiEvent::ForgotLockSignedOut` without blocking behind long-poll mutexes.
#[allow(clippy::too_many_arguments)]
async fn forget_lock_and_sign_out_all(
    current_qr_task: &mut Option<tokio::task::JoinHandle<()>>,
    current_password_task: &mut Option<tokio::task::JoinHandle<()>>,
    call_bridge: &crate::call::CallBridge,
    session: &tokio::sync::Mutex<Session>,
    poll_state: &std::sync::Arc<tokio::sync::Mutex<crate::chat::PollState>>,
    ctrl_poll_state: &std::sync::Arc<tokio::sync::Mutex<crate::call::CtrlPollState>>,
    gui_tx: &GuiTx,
    egui_ctx: &egui::Context,
) {
    forget_lock_and_sign_out_all_in(
        std::path::Path::new("."),
        current_qr_task,
        current_password_task,
        call_bridge,
        session,
        poll_state,
        ctrl_poll_state,
        gui_tx,
        egui_ctx,
    )
    .await;
}

#[cfg(windows)]
pub enum SettingsRequest {
    Save(String),
    Flush,
}

#[cfg(windows)]
static SETTINGS_TX: std::sync::OnceLock<std::sync::mpsc::Sender<SettingsRequest>> =
    std::sync::OnceLock::new();

#[cfg(windows)]
pub fn save_app_settings_with(
    slot: &std::sync::OnceLock<std::sync::mpsc::Sender<SettingsRequest>>,
    json: String,
    fallback_path: &std::path::Path,
) {
    let mut unsent_json = Some(json);
    if let Some(tx) = slot.get() {
        if let Some(payload) = unsent_json.take() {
            match tx.send(SettingsRequest::Save(payload)) {
                Ok(()) => return,
                Err(std::sync::mpsc::SendError(SettingsRequest::Save(returned))) => {
                    unsent_json = Some(returned);
                }
                Err(_) => {}
            }
        }
    }
    if let Some(payload) = unsent_json {
        if let Err(err) = crate::data_dir::write_private_atomic(fallback_path, payload.as_bytes()) {
            crate::logger::log_error("gui::save_app_settings", &err.to_string());
        }
    }
}

/// Queue a complete settings snapshot for ordered persistence on Windows.
#[cfg(windows)]
pub(super) fn save_app_settings(json: String) {
    save_app_settings_with(&SETTINGS_TX, json, std::path::Path::new("app_settings.json"));
}

#[cfg(windows)]
pub fn flush_app_settings_with(
    slot: &std::sync::OnceLock<std::sync::mpsc::Sender<SettingsRequest>>,
) -> bool {
    slot.get()
        .is_some_and(|tx| tx.send(SettingsRequest::Flush).is_ok())
}

/// Request an acknowledgment after the settings writer drains its queued saves.
#[cfg(windows)]
pub(super) fn flush_app_settings() -> bool {
    flush_app_settings_with(&SETTINGS_TX)
}

#[cfg(windows)]
pub fn write_app_settings(
    requests: std::sync::mpsc::Receiver<SettingsRequest>,
    gui_tx: GuiTx,
    path: &std::path::Path,
) {
    for request in requests {
        match request {
            SettingsRequest::Save(json) => {
                if crate::data_dir::write_private_atomic(path, json.as_bytes()).is_err() {
                    crate::logger::log_error("gui::save_app_settings", "Could not persist settings");
                    let _ = gui_tx.send(GuiEvent::SettingsSaveFailed);
                }
            }
            SettingsRequest::Flush => {
                let _ = gui_tx.send(GuiEvent::SettingsFlushed);
                break;
            }
        }
    }
}

#[cfg(windows)]
pub fn start_settings_writer_with(
    slot: &std::sync::OnceLock<std::sync::mpsc::Sender<SettingsRequest>>,
    gui_tx: &GuiTx,
    path: std::path::PathBuf,
) {
    if slot.get().is_some() {
        return;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let writer_tx = gui_tx.clone();
    match std::thread::Builder::new()
        .name("zalo-settings".into())
        .spawn(move || write_app_settings(rx, writer_tx, &path))
    {
        Ok(_) => {
            let _ = slot.set(tx);
        }
        Err(err) => {
            crate::logger::log_error("gui::start_settings_writer", &err.to_string());
            let _ = gui_tx.send(GuiEvent::SettingsSaveFailed);
        }
    }
}

/// Start the Windows settings writer once at GUI startup; subsequent calls are no-ops.
#[cfg(windows)]
pub(super) fn start_settings_writer(gui_tx: &GuiTx) {
    start_settings_writer_with(
        &SETTINGS_TX,
        gui_tx,
        std::path::PathBuf::from("app_settings.json"),
    );
}

pub(super) fn spawn_session_worker(
    session: Session,
    gui_tx: GuiTx,
    egui_ctx: egui::Context,
    app_locked_shared: Arc<std::sync::atomic::AtomicBool>,
) {
    let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::unbounded_channel::<WorkerCmd>();
    let _ = WORKER_TX.set(cmd_tx);
    #[cfg(windows)]
    start_settings_writer(&gui_tx);

    let session = std::sync::Arc::new(tokio::sync::Mutex::new(session));
    let poll_state =
        std::sync::Arc::new(tokio::sync::Mutex::new(crate::chat::PollState::default()));
    let ctrl_poll_state = std::sync::Arc::new(tokio::sync::Mutex::new(
        crate::call::CtrlPollState::default(),
    ));
    let map_http_client = crate::location::build_map_http_client().ok();
    let map_tile_sem = std::sync::Arc::new(tokio::sync::Semaphore::new(
        crate::media_resources::ACTIVE_JOBS,
    ));

    let gui_tx_spawn_err = gui_tx.clone();
    if let Err(err) = std::thread::Builder::new()
        .name("zalo-worker".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(err) => {
                    let _ = gui_tx.send(GuiEvent::StatusUpdate(format!(
                        "Không thể khởi tạo runtime nền: {err}"
                    )));
                    return;
                }
            };

            rt.block_on(async move {
                let (archived_status_tx, archived_status_rx) =
                    tokio::sync::mpsc::unbounded_channel::<ArchivedStatusMutationCmd>();
                let (archived_update_tx, archived_update_rx) =
                    tokio::sync::mpsc::unbounded_channel::<ArchivedThreadMutationCmd>();
                {
                    let session_status = session.clone();
                    let gui_tx_status = gui_tx.clone();
                    let ctx_status = egui_ctx.clone();
                    tokio::spawn(crate::chat::process_fifo_channel(
                        archived_status_rx,
                        move |cmd| {
                            let session_clone = session_status.clone();
                            let gui_tx_clone = gui_tx_status.clone();
                            let ctx_clone = ctx_status.clone();
                            async move {
                                let s = session_clone.lock().await.clone();
                                if !session_matches_activation(&s, &cmd.uin, cmd.activation_gen) {
                                    return;
                                }
                                let res = tokio::time::timeout(
                                    Duration::from_secs(20),
                                    crate::chat::update_archived_chat_status(&s, cmd.enabled),
                                )
                                .await
                                .unwrap_or_else(|_| Err(anyhow::anyhow!("hết thời gian chờ")));
                                if !session_matches_activation(&s, &cmd.uin, cmd.activation_gen) {
                                    return;
                                }
                                match res {
                                    Ok(()) => {
                                        ARCHIVED_STATUS_EPOCH
                                            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                                        let _ = gui_tx_clone.send(
                                            GuiEvent::ArchivedChatStatusUpdated {
                                                uin: cmd.uin,
                                                activation_gen: cmd.activation_gen,
                                                enabled: cmd.enabled,
                                                previous: cmd.previous,
                                                op_seq: cmd.op_seq,
                                                error: None,
                                            },
                                        );
                                        ctx_clone.request_repaint();
                                        if cmd.enabled {
                                            tokio::spawn(async move {
                                                sync_archived_chat_list_for_session(
                                                    &s,
                                                    &gui_tx_clone,
                                                    &ctx_clone,
                                                )
                                                .await;
                                            });
                                        }
                                    }
                                    Err(err) => {
                                        crate::logger::log_error(
                                            "gui::archived_status_update",
                                            &err.to_string(),
                                        );
                                        let _ = gui_tx_clone.send(
                                            GuiEvent::ArchivedChatStatusUpdated {
                                                uin: cmd.uin,
                                                activation_gen: cmd.activation_gen,
                                                enabled: cmd.enabled,
                                                previous: cmd.previous,
                                                op_seq: cmd.op_seq,
                                                error: Some(err.to_string()),
                                            },
                                        );
                                        ctx_clone.request_repaint();
                                    }
                                }
                            }
                        },
                    ));
                }
                {
                    let session_upd = session.clone();
                    let gui_tx_upd = gui_tx.clone();
                    let ctx_upd = egui_ctx.clone();
                    tokio::spawn(crate::chat::process_fifo_channel(
                        archived_update_rx,
                        move |cmd| {
                            let session_clone = session_upd.clone();
                            let gui_tx_clone = gui_tx_upd.clone();
                            let ctx_clone = ctx_upd.clone();
                            async move {
                                let s = session_clone.lock().await.clone();
                                if !session_matches_activation(&s, &cmd.uin, cmd.activation_gen) {
                                    return;
                                }
                                let req_ver = ARCHIVED_CHAT_VERSION
                                    .load(std::sync::atomic::Ordering::SeqCst)
                                    .max(cmd.version);
                                let res = tokio::time::timeout(
                                    Duration::from_secs(20),
                                    crate::chat::update_archived_chat_list(
                                        &s,
                                        &cmd.thread_id,
                                        cmd.is_group,
                                        cmd.archive,
                                        req_ver,
                                    ),
                                )
                                .await
                                .unwrap_or_else(|_| Err(anyhow::anyhow!("hết thời gian chờ")));
                                if !session_matches_activation(&s, &cmd.uin, cmd.activation_gen) {
                                    return;
                                }
                                match res {
                                    Ok(upd) => {
                                        let ack_ver = upd.version.max(req_ver);
                                        {
                                            let Ok(mut ctrl) = ARCHIVED_RESYNC_CTRL.lock() else {
                                                return;
                                            };
                                            if !session_matches_activation(
                                                &s,
                                                &cmd.uin,
                                                cmd.activation_gen,
                                            ) {
                                                return;
                                            }
                                            if upd.need_sync {
                                                ctrl.state
                                                    .record_pending(ack_ver, cmd.activation_gen);
                                            }
                                            if ack_ver > 0 {
                                                ARCHIVED_CHAT_VERSION.fetch_max(
                                                    ack_ver,
                                                    std::sync::atomic::Ordering::SeqCst,
                                                );
                                            }
                                        }
                                        let mut synced_snapshot = None;
                                        let mut needs_retry = false;
                                        if upd.need_sync {
                                            let follow_res = tokio::time::timeout(
                                                Duration::from_secs(15),
                                                crate::chat::get_archived_chat_list(&s, 0),
                                            )
                                            .await;
                                            match follow_res {
                                                Ok(Ok(snap)) => {
                                                    let Ok(mut ctrl) = ARCHIVED_RESYNC_CTRL.lock()
                                                    else {
                                                        return;
                                                    };
                                                    if !session_matches_activation(
                                                        &s,
                                                        &cmd.uin,
                                                        cmd.activation_gen,
                                                    ) {
                                                        return;
                                                    }
                                                    if let Some(pending_ver) = ctrl
                                                        .state
                                                        .pending_version(cmd.activation_gen)
                                                    {
                                                        let min_ver = ack_ver.max(pending_ver).max(
                                                            ARCHIVED_CHAT_VERSION.load(
                                                                std::sync::atomic::Ordering::SeqCst,
                                                            ),
                                                        );
                                                        match crate::chat::evaluate_archived_resync_snapshot(
                                                            min_ver, snap,
                                                        ) {
                                                            crate::chat::ArchivedResyncEval::Apply {
                                                                items,
                                                                snapshot_version,
                                                            } => {
                                                                ARCHIVED_CHAT_VERSION.fetch_max(
                                                                    snapshot_version.max(0),
                                                                    std::sync::atomic::Ordering::SeqCst,
                                                                );
                                                                let completed = ctrl
                                                                    .complete_external_snapshot(
                                                                        cmd.activation_gen,
                                                                        snapshot_version,
                                                                    );
                                                                if !completed {
                                                                    needs_retry = true;
                                                                }
                                                                synced_snapshot = Some((
                                                                    items,
                                                                    snapshot_version,
                                                                ));
                                                            }
                                                            crate::chat::ArchivedResyncEval::StillPending => {
                                                                needs_retry = true;
                                                            }
                                                        }
                                                    }
                                                }
                                                Ok(Err(err)) => {
                                                    if !session_matches_activation(
                                                        &s,
                                                        &cmd.uin,
                                                        cmd.activation_gen,
                                                    ) {
                                                        return;
                                                    }
                                                    crate::logger::log_error(
                                                        "gui::archived_thread_resync",
                                                        &err.to_string(),
                                                    );
                                                    needs_retry = ARCHIVED_RESYNC_CTRL
                                                        .lock()
                                                        .ok()
                                                        .and_then(|ctrl| {
                                                            ctrl.state
                                                                .pending_version(cmd.activation_gen)
                                                        })
                                                        .is_some();
                                                }
                                                Err(_) => {
                                                    if !session_matches_activation(
                                                        &s,
                                                        &cmd.uin,
                                                        cmd.activation_gen,
                                                    ) {
                                                        return;
                                                    }
                                                    crate::logger::log_error(
                                                        "gui::archived_thread_resync",
                                                        "request timed out",
                                                    );
                                                    needs_retry = ARCHIVED_RESYNC_CTRL
                                                        .lock()
                                                        .ok()
                                                        .and_then(|ctrl| {
                                                            ctrl.state
                                                                .pending_version(cmd.activation_gen)
                                                        })
                                                        .is_some();
                                                }
                                            }
                                        }
                                        ARCHIVED_LIST_EPOCH
                                            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                                        let _ = gui_tx_clone.send(
                                            GuiEvent::ArchivedThreadUpdated {
                                                uin: cmd.uin.clone(),
                                                activation_gen: cmd.activation_gen,
                                                thread_id: cmd.thread_id,
                                                is_group: cmd.is_group,
                                                archived: cmd.archive,
                                                previous_archived: cmd.previous_archived,
                                                op_seq: cmd.op_seq,
                                                version: ack_ver,
                                                synced_snapshot,
                                                error: None,
                                            },
                                        );
                                        ctx_clone.request_repaint();
                                        if needs_retry {
                                            schedule_archived_resync_retry(
                                                &s,
                                                &cmd.uin,
                                                cmd.activation_gen,
                                                ack_ver,
                                                &gui_tx_clone,
                                                &ctx_clone,
                                            );
                                        }
                                    }
                                    Err(err) => {
                                        crate::logger::log_error(
                                            "gui::archived_thread_update",
                                            &err.to_string(),
                                        );
                                        let _ = gui_tx_clone.send(
                                            GuiEvent::ArchivedThreadUpdated {
                                                uin: cmd.uin,
                                                activation_gen: cmd.activation_gen,
                                                thread_id: cmd.thread_id,
                                                is_group: cmd.is_group,
                                                archived: cmd.archive,
                                                previous_archived: cmd.previous_archived,
                                                op_seq: cmd.op_seq,
                                                version: req_ver,
                                                synced_snapshot: None,
                                                error: Some(err.to_string()),
                                            },
                                        );
                                        ctx_clone.request_repaint();
                                    }
                                }
                            }
                        },
                    ));
                }
                {
                    let s = session.lock().await.clone();
                    if let Some(li) = s.login.as_ref() {
                        if !li.uin.is_empty() {
                            crate::account_manager::set_active_uin(&li.uin);
                        }
                    }
                    let _ = crate::login::get_server_info(&s).await;
                }
                // Message poll timer (HTTP `lp_chat` fallback). Match Zalo PC native behavior:
                // when the real-time `zpw_ws` WebSocket is connected & authenticated, let WS
                // carry live/offline pushes instead of hammering HTTP `lp_chat` every 1.2 s.
                tokio::spawn(async {
                    let mut tick = tokio::time::interval(Duration::from_millis(1200));
                    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                    loop {
                        tick.tick().await;
                        if crate::socket::is_connected() {
                            continue;
                        }
                        let known_threads =
                            KNOWN_THREADS.lock().map(|k| k.clone()).unwrap_or_default();
                        if let Some(tx) = WORKER_TX.get() {
                            let _ = tx.send(WorkerCmd::PollMessages { known_threads });
                        }
                    }
                });

                // Scheduled messages worker (#38) + optional HTTP REST API server (#35)
                if let Ok(port_str) = std::env::var("CTDOZLITE_API_PORT") {
                    if let Ok(port) = port_str.parse::<u16>() {
                        if port > 0 {
                            let s_api = session.clone();
                            let lock_flag = Arc::clone(&app_locked_shared);
                            tokio::spawn(async move {
                                let _ = crate::api_mcp::run_local_http_server_with_app_lock(
                                    s_api,
                                    port,
                                    String::new(),
                                    Some(lock_flag),
                                )
                                .await;
                            });
                        }
                    }
                }
                {
                    let s_sched = session.clone();
                    let gui_tx_sched = gui_tx.clone();
                    let ctx_sched = egui_ctx.clone();
                    tokio::spawn(async move {
                        let mut tick = tokio::time::interval(Duration::from_secs(2));
                        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                        let mut last_recovery = std::collections::HashMap::<String, i64>::new();
                        loop {
                            tick.tick().await;
                            let cur_uin = crate::account_manager::active_uin();
                            if cur_uin.is_empty() {
                                continue;
                            }
                            let db_path = crate::store::db_path_for_account(&cur_uin);
                            let now_ts = crate::login::unix_now();
                            let recovered_count = match last_recovery.get(&db_path).copied() {
                                None => {
                                    let db_for_rec = db_path.clone();
                                    match tokio::task::spawn_blocking(move || {
                                        crate::scheduler::recover_stale_sending_messages(&db_for_rec)
                                    })
                                    .await
                                    {
                                        Ok(Ok(n)) => {
                                            last_recovery.insert(db_path.clone(), now_ts);
                                            n
                                        }
                                        _ => 0,
                                    }
                                }
                                Some(last_ts) if now_ts - last_ts >= 30 => {
                                    let db_for_rec = db_path.clone();
                                    let cutoff = now_ts - crate::scheduler::FOREIGN_STALE_CLAIM_SECS;
                                    match tokio::task::spawn_blocking(move || {
                                        crate::scheduler::recover_aged_foreign_sending_messages(
                                            &db_for_rec,
                                            "gui",
                                            cutoff,
                                        )
                                    })
                                    .await
                                    {
                                        Ok(Ok(n)) => {
                                            last_recovery.insert(db_path.clone(), now_ts);
                                            n
                                        }
                                        _ => 0,
                                    }
                                }
                                Some(_) => 0,
                            };
                            if recovered_count > 0 {
                                let _ = gui_tx_sched.send(GuiEvent::ScheduledListUpdated);
                                ctx_sched.request_repaint();
                            }
                            let due = crate::scheduler::claim_due_scheduled_messages(
                                &db_path,
                                now_ts,
                            )
                            .unwrap_or_default();
                            if due.is_empty() {
                                continue;
                            }
                            let s = s_sched.lock().await.clone();
                            if s.login.is_none() || !session_matches_active(&s) {
                                for item in due {
                                    let _ = crate::scheduler::mark_scheduled_failed_for_owner(
                                        &db_path,
                                        item.id,
                                        "gui",
                                        "Chưa đăng nhập phiên Zalo",
                                    );
                                }
                                let _ = gui_tx_sched.send(GuiEvent::ScheduledListUpdated);
                                ctx_sched.request_repaint();
                                continue;
                            }
                            for item in due {
                                let client_id = crate::chat::next_client_message_id();
                                let send_fut = async {
                                    if item.is_group {
                                        crate::chat::send_group_message_with_client_id(
                                            &s,
                                            &item.thread_id,
                                            &item.text,
                                            client_id,
                                        )
                                        .await
                                    } else {
                                        crate::chat::send_message_with_client_id(
                                            &s,
                                            &item.thread_id,
                                            &item.text,
                                            client_id,
                                        )
                                        .await
                                    }
                                };
                                let send_res = match tokio::time::timeout(
                                    Duration::from_secs(crate::scheduler::SCHEDULED_SEND_TIMEOUT_SECS),
                                    send_fut,
                                )
                                .await
                                {
                                    Ok(r) => r,
                                    Err(_) => Err(anyhow::anyhow!(
                                        "Quá thời gian gửi tin nhắn hẹn giờ"
                                    )),
                                };
                                match send_res {
                                    Ok(resp) => {
                                        if let Some(code) = resp_error_code(&resp) {
                                            let _ = crate::scheduler::mark_scheduled_failed_for_owner(
                                                &db_path,
                                                item.id,
                                                "gui",
                                                &format!("Mã lỗi Zalo {code}"),
                                            );
                                        } else {
                                            let msg_id = extract_msg_id(&resp);
                                            let _ = crate::scheduler::mark_scheduled_sent_for_owner(
                                                &db_path,
                                                item.id,
                                                "gui",
                                            );
                                            let _ = gui_tx_sched.send(GuiEvent::MessageSent {
                                                client_message_id: client_id.to_string(),
                                                thread_id: item.thread_id.clone(),
                                                text: item.text.clone(),
                                                msg_id,
                                            });
                                        }
                                    }
                                    Err(e) => {
                                        let _ = crate::scheduler::mark_scheduled_failed_for_owner(
                                            &db_path,
                                            item.id,
                                            "gui",
                                            &e.to_string(),
                                        );
                                    }
                                }
                            }
                            let _ = gui_tx_sched.send(GuiEvent::ScheduledListUpdated);
                            ctx_sched.request_repaint();
                        }
                    });
                }
                {
                    // Vanish sweep (tin nhắn tự xoá local-only): nhịp tick 2s riêng.
                    // RẺ: early-return ngay khi `VANISH_THREADS` rỗng (cache memory, không
                    // query DB mỗi tick). Chỉ thread có vanish mới đọc SQLite + gửi event.
                    let gui_tx_vanish = gui_tx.clone();
                    let ctx_vanish = egui_ctx.clone();
                    tokio::spawn(async move {
                        let mut tick = tokio::time::interval(Duration::from_secs(2));
                        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                        loop {
                            tick.tick().await;
                            let cur_uin = crate::account_manager::active_uin();
                            if cur_uin.is_empty() {
                                continue;
                            }
                            let watch: Vec<String> = VANISH_THREADS
                                .lock()
                                .map(|v| v.clone())
                                .unwrap_or_default();
                            if watch.is_empty() {
                                continue;
                            }
                            let db_path = crate::store::db_path_for_account(&cur_uin);
                            let now_ms = crate::login::unix_now().saturating_mul(1000);
                            let swept: Vec<(String, Vec<String>)> =
                                tokio::task::spawn_blocking(move || {
                                    let mut out = Vec::new();
                                    let Ok(store) =
                                        crate::store::MessageStore::open(&db_path)
                                    else {
                                        return out;
                                    };
                                    for tid in watch {
                                        let Ok(msgs) = store.messages_for(&tid, 500) else {
                                            continue;
                                        };
                                        if msgs.is_empty() {
                                            continue;
                                        }
                                        let Some((dur, start)) =
                                            store.load_thread_vanish(&tid)
                                        else {
                                            continue;
                                        };
                                        let setting = crate::chat::VanishSetting {
                                            duration_sec: dur,
                                            started_at_sec: start,
                                        };
                                        let dur_ms = dur.saturating_mul(1000);
                                        let start_ms = start.saturating_mul(1000);
                                        let mut expired_ids = Vec::new();
                                        for sm in msgs {
                                            // Tombstone đã persist (text + marker): bỏ qua,
                                            // không gửi event lại mỗi 2s (#1908).
                                            if sm.text.trim()
                                                == crate::chat::VANISH_EXPIRED_TEXT
                                                || sm.raw_json.trim()
                                                    == crate::store::VANISH_TOMBSTONE_JSON
                                            {
                                                continue;
                                            }
                                            let ts =
                                                crate::clock::normalize_ts_ms(sm.ts);
                                            if ts < start_ms {
                                                continue;
                                            }
                                            if now_ms.saturating_sub(ts) >= dur_ms
                                                && setting.is_expired(ts, now_ms)
                                            {
                                                expired_ids.push(sm.msg_id.clone());
                                            }
                                        }
                                        if !expired_ids.is_empty() {
                                            out.push((tid, expired_ids));
                                        }
                                    }
                                    out
                                })
                                .await
                                .unwrap_or_default();
                            if swept.is_empty() {
                                continue;
                            }
                            for (tid, ids) in swept {
                                let _ = gui_tx_vanish.send(GuiEvent::VanishExpired {
                                    thread_id: tid,
                                    expired_ids: ids,
                                });
                            }
                            ctx_vanish.request_repaint();
                        }
                    });
                }
                {
                    // Reminder tick (WaveA1): ké nhịp 2s của vanish sweep — claim
                    // message_reminders tới hạn qua mọi DB acc rồi bắn ReminderDue 1 lần.
                    // Không early-return theo VANISH_THREADS (reminder độc lập vanish).
                    let gui_tx_rem = gui_tx.clone();
                    let ctx_rem = egui_ctx.clone();
                    tokio::spawn(async move {
                        let mut tick = tokio::time::interval(Duration::from_secs(2));
                        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                        loop {
                            tick.tick().await;
                            let cur_uin = crate::account_manager::active_uin();
                            if cur_uin.is_empty() {
                                continue;
                            }
                            let now_sec = crate::login::unix_now() as i64;
                            let due: Vec<crate::store::ReminderItem> =
                                tokio::task::spawn_blocking(move || {
                                    let mut out = Vec::new();
                                    let db = crate::store::db_path_for_account(&cur_uin);
                                    if let Ok(mut store) = crate::store::MessageStore::open(&db) {
                                        out.extend(store.claim_due_reminders(now_sec));
                                    }
                                    out.sort_by_key(|r| r.due_at);
                                    out
                                })
                                .await
                                .unwrap_or_default();
                            if due.is_empty() {
                                continue;
                            }
                            let _ = gui_tx_rem.send(GuiEvent::ReminderDue(due));
                            ctx_rem.request_repaint();
                        }
                    });
                }
                {
                    // Script per-thread trigger on_interval: nhịp 60s, chỉ DB acc đang dùng.
                    // RẺ: mở DB 1 lần/tick, chỉ chạy script tới hạn; outbox drain qua SendMessage.
                    let gui_tx_script = gui_tx.clone();
                    let ctx_script = egui_ctx.clone();
                    tokio::spawn(async move {
                        let mut tick = tokio::time::interval(Duration::from_secs(60));
                        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                        loop {
                            tick.tick().await;
                            let login_uin = crate::account_manager::active_uin();
                            if login_uin.is_empty() {
                                continue;
                            }
                            let now_sec = crate::login::unix_now();
                            let due: Vec<(
                                String,
                                String,
                                Vec<crate::chat::Thread>,
                                Vec<crate::thread_script::ThreadScript>,
                            )> = tokio::task::spawn_blocking({
                                let login_uin = login_uin.clone();
                                move || {
                                    let mut out = Vec::new();
                                    // DB của acc đang dùng (per-acc path).
                                    let db = crate::store::db_path_for_account(&login_uin);
                                    {
                                        let store = match crate::store::MessageStore::open(&db) {
                                            Ok(s) => s,
                                            Err(_) => return out,
                                        };
                                        let enabled = store.all_enabled_scripts();
                                        if enabled.is_empty() {
                                            return out;
                                        }
                                        // RAM snapshot threads từ cache disk (không block UI).
                                        let threads = crate::chat::load_threads_cache_for(&login_uin);
                                        // Gom theo thread: chỉ script interval + tới hạn.
                                        let mut by_thread: std::collections::HashMap<
                                            String,
                                            Vec<crate::thread_script::ThreadScript>,
                                        > = std::collections::HashMap::new();
                                        for s in enabled {
                                            if let crate::thread_script::TriggerKind::OnInterval(
                                                every,
                                            ) = crate::thread_script::parse_trigger(
                                                &s.trigger,
                                                &s.trigger_arg,
                                            ) {
                                                let last: i64 = store
                                                    .thread_kv_get(
                                                        &s.thread_id,
                                                        &crate::thread_script::last_run_key(s.id),
                                                    )
                                                    .and_then(|v| v.parse().ok())
                                                    .unwrap_or(0);
                                                if crate::thread_script::interval_due(
                                                    last, every, now_sec,
                                                ) {
                                                    by_thread
                                                        .entry(s.thread_id.clone())
                                                        .or_default()
                                                        .push(s);
                                                }
                                            }
                                        }
                                        for (tid, scripts) in by_thread {
                                            out.push((db.clone(), tid, threads.clone(), scripts));
                                        }
                                    }
                                    out
                                }
                            })
                            .await
                            .unwrap_or_default();
                            for (db, tid, snapshot, scripts) in due {
                                let ev = crate::thread_script::ScriptEvent::interval();
                                for s in &scripts {
                                    match crate::thread_script::run_script(
                                        &db, &snapshot, &tid, s, &ev,
                                    ) {
                                        Ok(res) => {
                                            for o in res.outbox {
                                                if let Some(wtx) = WORKER_TX.get() {
                                                    let is_group = snapshot
                                                        .iter()
                                                        .find(|t| t.id == o.thread_id)
                                                        .map(|t| t.is_group)
                                                        .unwrap_or(false);
                                                    // Drain outbox qua SendMessage có sẵn.
                                                    let _ = wtx.send(WorkerCmd::SendMessage {
                                                        to_id: o.thread_id.clone(),
                                                        text: o.text.clone(),
                                                        is_group,
                                                    });
                                                }
                                            }
                                            for t in res.toasts {
                                                let _ = gui_tx_script.send(
                                                    GuiEvent::ScriptToast {
                                                        thread_id: tid.clone(),
                                                        message: t,
                                                    },
                                                );
                                            }
                                            let _ = gui_tx_script.send(
                                                GuiEvent::ScriptLogsUpdated { thread_id: tid.clone() },
                                            );
                                            ctx_script.request_repaint();
                                        }
                                        Err(e) => {
                                            crate::thread_script::persist_error_log(
                                                &db,
                                                &tid,
                                                &s.name,
                                                &e.to_string(),
                                            );
                                            let _ = gui_tx_script.send(
                                                GuiEvent::ScriptLogsUpdated { thread_id: tid.clone() },
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    });
                }
                {
                    let s_kw = session.clone();
                    let gui_tx_kw = gui_tx.clone();
                    let ctx_kw = egui_ctx.clone();
                    tokio::spawn(async move {
                        let s = s_kw.lock().await.clone();
                        if s.login.is_some() {
                            if let Some(tx) = WORKER_TX.get() {
                                let _ = tx.send(WorkerCmd::RefreshThreads);
                            }
                            if let Ok(kws) = crate::chat::fetch_sticker_suggest_keywords(&s).await {
                                if !kws.is_empty() {
                                    let _ = gui_tx_kw
                                        .send(GuiEvent::StickerSuggestKeywordsLoaded(kws));
                                    ctx_kw.request_repaint();
                                }
                            }
                        }
                    });
                }

                let call_bridge = std::sync::Arc::new(crate::call::CallBridge::spawn(
                    session.clone(),
                    gui_tx.clone(),
                    egui_ctx.clone(),
                ));

                // 1) Real-time `zpw_ws` WebSocket loop for instant chat messages + VoIP events
                {
                    let s_ws = session.clone();
                    let cb = call_bridge.clone();
                    let gui_tx_ws = gui_tx.clone();
                    let ctx_ws = egui_ctx.clone();
                    tokio::spawn(async move {
                        let mut ws_rx: Option<
                            tokio::sync::mpsc::UnboundedReceiver<crate::socket::WsEvent>,
                        > = None;
                        let mut ws_sek = String::new();
                        let mut ws_uin = String::new();
                        loop {
                            let s_snap = s_ws.lock().await.clone();
                            if s_snap.login.is_some() {
                                let cur_sek = s_snap.zpw_sek.clone().unwrap_or_default();
                                let cur_uin = s_snap
                                    .login
                                    .as_ref()
                                    .map(|l| l.uin.as_str())
                                    .unwrap_or_default()
                                    .to_string();
                                if !cur_sek.is_empty()
                                    && (ws_rx.is_none() || ws_sek != cur_sek || ws_uin != cur_uin)
                                {
                                    ws_sek = cur_sek;
                                    ws_uin = cur_uin;
                                    ws_rx = Some(crate::socket::spawn(s_snap.clone()));
                                }
                                if let Some(rx) = ws_rx.as_mut() {
                                    let ws_gen = crate::account_manager::account_epoch();
                                    match tokio::time::timeout(
                                        Duration::from_millis(1500),
                                        rx.recv(),
                                    )
                                    .await
                                    {
                                        Ok(Some(ev)) => {
                                            crate::reactions::trace_ws_payload(
                                                ev.cmd,
                                                ev.sub_cmd,
                                                &ev.payload,
                                            );
                                            let data_node = ev
                                                .payload
                                                .get("data")
                                                .unwrap_or(&ev.payload);
                                            for voip_ev in
                                                crate::call::extract_voip_controls(data_node)
                                            {
                                                cb.handle_control_event(voip_ev);
                                            }
                                            crate::chat::dispatch_file_done_controls(data_node);
                                            let mute_evs = crate::chat::extract_mute_controls(
                                                data_node,
                                                crate::login::unix_now() as i64,
                                            );
                                            if !mute_evs.is_empty() {
                                                let _ = gui_tx_ws
                                                    .send(GuiEvent::MuteEventsReceived(mute_evs));
                                                ctx_ws.request_repaint();
                                            }
                                            let (typing_evs, seen_evs) =
                                                crate::chat::extract_typing_and_seen_controls(data_node);
                                            if !typing_evs.is_empty() {
                                                let _ = gui_tx_ws.send(GuiEvent::TypingEventsReceived(typing_evs));
                                                ctx_ws.request_repaint();
                                            }
                                            if !seen_evs.is_empty() {
                                                let _ = gui_tx_ws.send(GuiEvent::SeenEventsReceived(seen_evs));
                                                ctx_ws.request_repaint();
                                            }
                                            let react_evs =
                                                crate::reactions::parse_reaction_events(data_node);
                                            if !react_evs.is_empty() {
                                                let _ = gui_tx_ws
                                                    .send(GuiEvent::ReactionEventsReceived(react_evs));
                                                ctx_ws.request_repaint();
                                            }
                                            let archived_evs =
                                                crate::chat::extract_archived_chat_controls(data_node);
                                            let archived_status_evs =
                                                crate::chat::extract_archived_chat_status_controls(
                                                    data_node,
                                                );
                                            if !archived_evs.is_empty()
                                                || !archived_status_evs.is_empty()
                                            {
                                                dispatch_archived_control_events(
                                                    archived_evs,
                                                    archived_status_evs,
                                                    &s_snap,
                                                    ws_gen,
                                                    &gui_tx_ws,
                                                    &ctx_ws,
                                                );
                                            }

                                            let sync_evs =
                                                crate::chat::extract_mobile_sync_controls(data_node);
                                            if !sync_evs.is_empty() {
                                                let s_sync = s_snap.clone();
                                                let gui_tx_sync = gui_tx_ws.clone();
                                                let ctx_sync = ctx_ws.clone();
                                                tokio::spawn(async move {
                                                    handle_mobile_sync_controls(
                                                        sync_evs,
                                                        s_sync,
                                                        gui_tx_sync,
                                                        ctx_sync,
                                                        true,
                                                    )
                                                    .await;
                                                });
                                            }
                                            if ev.is_chat_ish() {
                                                let mut ws_threads = Vec::new();
                                                if let Some(li) = s_snap.login.as_ref() {
                                                    if !li.send2me_id.is_empty() {
                                                        ws_threads.push(Thread {
                                                            presentation: Default::default(),
                                                            unread: Default::default(),
                                                            id: li.send2me_id.clone(),
                                                            name: "Cloud của tôi (Lưu trữ)"
                                                                .into(),
                                                            preview: String::new(),
                                                            time: String::new(),
                                                            avatar: None,
                                                            is_group: false,
                                                            messages: Vec::new(),
                                                            vanish: None,
                                                        });
                                                    }
                                                }
                                                if let Ok(known) = KNOWN_THREADS.lock() {
                                                    for (id, name, is_group) in known.iter() {
                                                        if !ws_threads.iter().any(|t| &t.id == id) {
                                                            ws_threads.push(Thread {
                                                                presentation: Default::default(),
                                                                unread: Default::default(),
                                                                id: id.clone(),
                                                                name: name.clone(),
                                                                preview: String::new(),
                                                                time: String::new(),
                                                                avatar: None,
                                                                is_group: *is_group,
                                                                messages: Vec::new(),
                                                                vanish: None,
                                                            });
                                                        }
                                                    }
                                                }
                                                crate::chat::merge_previews(
                                                    &mut ws_threads,
                                                    &ev.payload,
                                                );
                                                ws_threads.retain(|t| !t.messages.is_empty());
                                                if !ws_threads.is_empty() && session_matches_active(&s_snap) {
                                                    // Deliver incoming messages to UI immediately (0ms network wait)
                                                    let _ = gui_tx_ws.send(
                                                        GuiEvent::LiveThreadsUpdated(ws_threads.clone()),
                                                    );
                                                    ctx_ws.request_repaint();
                                                    let needs_resolve = ws_threads.iter().any(|t| {
                                                        !t.presentation.contact_name
                                                            && (t.name.is_empty()
                                                                || crate::chat::is_placeholder_thread_name(&t.name, &t.id)
                                                                || crate::chat::is_generic_thread_name(&t.name))
                                                    });
                                                    if needs_resolve {
                                                        let s_bg = s_snap.clone();
                                                        let gui_tx_bg = gui_tx_ws.clone();
                                                        let ctx_bg = ctx_ws.clone();
                                                        tokio::spawn(async move {
                                                            let mut resolved = ws_threads;
                                                            crate::chat::resolve_thread_names(
                                                                &s_bg,
                                                                &mut resolved,
                                                            )
                                                            .await;
                                                            if session_matches_active(&s_bg) {
                                                                let _ = gui_tx_bg.send(
                                                                    GuiEvent::ThreadsUpdated(resolved),
                                                                );
                                                                ctx_bg.request_repaint();
                                                            }
                                                        });
                                                    }
                                                }
                                            }
                                        }
                                        Ok(None) => {
                                            ws_rx = None;
                                            tokio::time::sleep(Duration::from_secs(2)).await;
                                        }
                                        Err(_) => {}
                                    }
                                } else {
                                    tokio::time::sleep(Duration::from_secs(2)).await;
                                }
                            } else {
                                ws_rx = None;
                                ws_sek.clear();
                                ws_uin.clear();
                                tokio::time::sleep(Duration::from_secs(3)).await;
                            }
                        }
                    });
                }

                // 2) Background HTTP long-poll fallback for VoIP & mute control events (`lp_control`)
                {
                    let s_ctrl = session.clone();
                    let cps = ctrl_poll_state.clone();
                    let cb = call_bridge.clone();
                    let gui_tx_ctrl = gui_tx.clone();
                    let ctx_ctrl = egui_ctx.clone();
                    tokio::spawn(async move {
                        let mut last_ctrl_uin = String::new();
                        let mut last_ctrl_epoch = current_poll_reset_epoch();
                        loop {
                            let cur_epoch = current_poll_reset_epoch();
                            if cur_epoch != last_ctrl_epoch {
                                last_ctrl_epoch = cur_epoch;
                                last_ctrl_uin.clear();
                            }
                            let s_snap = s_ctrl.lock().await.clone();
                            if s_snap.login.is_some() {
                                let cur_uin = s_snap
                                    .login
                                    .as_ref()
                                    .map(|l| l.uin.as_str())
                                    .unwrap_or_default()
                                    .to_string();
                                if cur_uin != last_ctrl_uin {
                                    last_ctrl_uin = cur_uin.clone();
                                    *cps.lock().await = crate::call::CtrlPollState::default();
                                }
                                let poll_gen = crate::account_manager::account_epoch();
                                let ctrl_res = {
                                    let mut st = cps.lock().await;
                                    crate::call::poll_control_events_full(&s_snap, &mut st).await
                                };
                                if let Ok(batch) = ctrl_res {
                                    for ev in batch.voip {
                                        cb.handle_control_event(ev);
                                    }
                                    if !batch.mute.is_empty() && session_matches_active(&s_snap) {
                                        let _ = gui_tx_ctrl
                                            .send(GuiEvent::MuteEventsReceived(batch.mute));
                                        ctx_ctrl.request_repaint();
                                    }
                                    if !batch.typing.is_empty() && session_matches_active(&s_snap) {
                                        let _ = gui_tx_ctrl
                                            .send(GuiEvent::TypingEventsReceived(batch.typing));
                                        ctx_ctrl.request_repaint();
                                    }
                                    if !batch.seen.is_empty() && session_matches_active(&s_snap) {
                                        let _ = gui_tx_ctrl
                                            .send(GuiEvent::SeenEventsReceived(batch.seen));
                                        ctx_ctrl.request_repaint();
                                    }
                                    if !batch.archived_chat.is_empty()
                                        || !batch.archived_chat_status.is_empty()
                                    {
                                        dispatch_archived_control_events(
                                            batch.archived_chat,
                                            batch.archived_chat_status,
                                            &s_snap,
                                            poll_gen,
                                            &gui_tx_ctrl,
                                            &ctx_ctrl,
                                        );
                                    }
                                    if batch.archived_status_needs_resync
                                        && session_matches_activation(&s_snap, &cur_uin, poll_gen)
                                    {
                                        let s_status = s_snap.clone();
                                        let gui_tx_status = gui_tx_ctrl.clone();
                                        let ctx_status = ctx_ctrl.clone();
                                        tokio::spawn(async move {
                                            sync_archived_chat_status_for_session(
                                                &s_status,
                                                &gui_tx_status,
                                                &ctx_status,
                                            )
                                            .await;
                                        });
                                    }
                                    if !batch.sync.is_empty() && session_matches_active(&s_snap) {
                                        let s_sync = s_snap.clone();
                                        let gui_tx_sync = gui_tx_ctrl.clone();
                                        let ctx_sync = ctx_ctrl.clone();
                                        tokio::spawn(async move {
                                            handle_mobile_sync_controls(
                                                batch.sync,
                                                s_sync,
                                                gui_tx_sync,
                                                ctx_sync,
                                                false,
                                            )
                                            .await;
                                        });
                                    }
                                } else {
                                    tokio::time::sleep(Duration::from_secs(5)).await;
                                }
                            } else {
                                last_ctrl_uin.clear();
                                *cps.lock().await = crate::call::CtrlPollState::default();
                                tokio::time::sleep(Duration::from_secs(3)).await;
                            }
                        }
                    });
                }

                // 3) Periodic GitHub Releases API update checker (polls every 30 minutes)
                {
                    let gui_tx_upd = gui_tx.clone();
                    let ctx_upd = egui_ctx.clone();
                    tokio::spawn(async move {
                        let mut ticker = tokio::time::interval(Duration::from_secs(30 * 60));
                        // First tick fires immediately; skip it because ZaloGuiApp::new already
                        // dispatches an initial CheckForUpdates on startup.
                        ticker.tick().await;
                        loop {
                            ticker.tick().await;
                            let res = fetch_github_latest_release().await;
                            let _ = gui_tx_upd.send(GuiEvent::UpdateCheckFinished {
                                result: res,
                                silent: true,
                            });
                            ctx_upd.request_repaint();
                        }
                    });
                }

                // Inactive accounts keep a passive socket so they still notify (multi-account).
                {
                    let gui_tx_bg = gui_tx.clone();
                    let ctx_bg = egui_ctx.clone();
                    let sink: crate::background_accounts::ActivitySink =
                        std::sync::Arc::new(move |activity| {
                            // A closed UI channel means the app is shutting down.
                            let _ = gui_tx_bg.send(GuiEvent::BackgroundAccountActivity(activity));
                            ctx_bg.request_repaint();
                        });
                    tokio::spawn(crate::background_accounts::supervise(session.clone(), sink));
                }

                {
                    let gui_tx_lock = gui_tx.clone();
                    let ctx_lock = egui_ctx.clone();
                    tokio::spawn(async move {
                        let mut tick = tokio::time::interval(Duration::from_secs(5));
                        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                        tick.tick().await;
                        let mut last_wall = crate::login::unix_now();
                        loop {
                            tick.tick().await;
                            let now_wall = crate::login::unix_now();
                            if let Some(jump_secs) =
                                crate::app_lock::classify_sleep_jump(last_wall, now_wall, true)
                            {
                                let _ = gui_tx_lock.send(GuiEvent::SystemWakeDetected { jump_secs });
                                ctx_lock.request_repaint();
                            } else if IDLE_LOCK_TIMEOUT_SECS
                                .load(std::sync::atomic::Ordering::Relaxed)
                                > 0
                            {
                                let _ = gui_tx_lock.send(GuiEvent::LockWatchdogTick);
                                ctx_lock.request_repaint();
                            }
                            last_wall = now_wall;
                        }
                    });
                }

                let mut current_qr_task: Option<tokio::task::JoinHandle<()>> = None;
                let mut current_password_task: Option<tokio::task::JoinHandle<()>> = None;
                let mut backup_operation: Option<std::sync::Arc<BackupOperation>> = None;

                let media_decode_sem = std::sync::Arc::new(tokio::sync::Semaphore::new(
                    crate::media_resources::ACTIVE_JOBS,
                ));
                let media_fetch_sem = std::sync::Arc::new(tokio::sync::Semaphore::new(16));
                #[derive(Clone, Copy)]
                struct HistoryLoadRequest {
                    is_group: bool,
                    have: usize,
                    user_initiated: bool,
                }
                struct HistoryLoadInflightEntry {
                    owner_id: u64,
                    followup_explicit: Option<HistoryLoadRequest>,
                    followup_refresh: Option<HistoryLoadRequest>,
                }
                let history_load_seq =
                    std::sync::Arc::new(std::sync::atomic::AtomicU64::new(1));
                let history_wipe_gen =
                    std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
                let history_wipe_gate = std::sync::Arc::new(std::sync::Mutex::new(()));
                // Tier 4 locks for LoadGroupHistory coalescing, DB window, cloud resume, and pending writes.
                let history_load_inflight = std::sync::Arc::new(std::sync::Mutex::new(
                    std::collections::HashMap::<(u64, u64, String), HistoryLoadInflightEntry>::new(),
                ));
                let history_db_min_window = std::sync::Arc::new(std::sync::Mutex::new(
                    std::collections::HashMap::<(u64, u64, String), usize>::new(),
                ));
                let history_cloud_resume = std::sync::Arc::new(std::sync::Mutex::new(
                    std::collections::HashMap::<(u64, u64, String), (String, bool)>::new(),
                ));
                let history_pending_persist = std::sync::Arc::new(std::sync::Mutex::new(
                    std::collections::HashMap::<(u64, u64, String), Thread>::new(),
                ));
                // Each permit covers the BLOB, decode, and result until the GUI consumes it.
                let backup_image_sem = std::sync::Arc::new(tokio::sync::Semaphore::new(2));
                while let Some(cmd) = cmd_rx.recv().await {
                    match cmd {
                        WorkerCmd::PickDesktopBackup { operation } => {
                            backup_operation = Some(operation.clone());
                            let tx = gui_tx.clone();
                            let ctx = egui_ctx.clone();
                            tokio::task::spawn_blocking(move || {
                                let path = if operation.is_cancelled() {
                                    None
                                } else {
                                    super::attachments::pick_single_file()
                                };
                                let _ = tx.send(GuiEvent::BackupFileSelected { operation, path });
                                ctx.request_repaint();
                            });
                        }
                        WorkerCmd::RecoverDesktopBackupKey { path, operation } => {
                            backup_operation = Some(operation.clone());
                            let tx = gui_tx.clone();
                            let ctx = egui_ctx.clone();
                            let session = session.clone();
                            tokio::spawn(async move {
                                let valid = session.lock().await.login.as_ref()
                                    .is_some_and(|login| login.uin == operation.account_id);
                                let result = if valid && !operation.is_cancelled() {
                                    crate::backup_recovery::recover(path, &operation.cancelled).await
                                } else {
                                    Err("Đã hủy tìm khóa".into())
                                };
                                let _ = tx.send(GuiEvent::BackupKeyRecovered { operation, result });
                                ctx.request_repaint();
                            });
                        }
                        WorkerCmd::ImportDesktopBackup { path, key, operation } => {
                            use std::sync::atomic::Ordering;
                            if BACKUP_RUNNING.swap(true, Ordering::SeqCst) {
                                let _ = gui_tx.send(GuiEvent::BackupImportFinished {
                                    operation,
                                    result: Err("Đang có bản sao lưu khác được nhập".into()),
                                });
                                egui_ctx.request_repaint();
                                continue;
                            }

                            backup_operation = Some(operation.clone());
                            let tx = gui_tx.clone();
                            let ctx = egui_ctx.clone();
                            let session_clone = session.clone();
                            tokio::spawn(async move {
                                let valid = session_clone.lock().await.login.as_ref()
                                    .is_some_and(|login| login.uin == operation.account_id);
                                let result = if !valid {
                                    Err("Tài khoản đã thay đổi".into())
                                } else {
                                    let task = operation.clone();
                                    let progress_tx = tx.clone();
                                    let progress_ctx = ctx.clone();
                                    tokio::task::spawn_blocking(move || {
                                        if task.is_cancelled() {
                                            return Err("Đã hủy nhập bản sao lưu".into());
                                        }
                                        let file = std::fs::File::open(path).map_err(|_| "Không thể mở tệp sao lưu".to_string())?;
                                        let mut store = crate::store::MessageStore::open_for_backup_account(&task.account_id)
                                            .map_err(|_| "Không thể mở dữ liệu cục bộ".to_string())?;
                                        let report = crate::backup::import_encrypted_backup_with_progress(
                                            file, &key, &task.account_id, &mut store, &task.cancelled, &|phase| {
                                                let _ = progress_tx.send(GuiEvent::BackupProgress {
                                                    operation: task.clone(),
                                                    phase: phase.to_owned(),
                                                });
                                                progress_ctx.request_repaint();
                                            },
                                        ).map_err(|e| e.to_string())?;
                                        let mut threads = Vec::new();
                                        let refreshed = store.hydrate_threads(&mut threads, crate::store::MessageStore::PRELOAD_MSGS).is_ok();
                                        Ok((report, threads, refreshed))
                                    }).await.unwrap_or_else(|_| Err("Tác vụ nhập kết thúc ngoài dự kiến".into()))
                                };
                                // Wipe must see the import's terminal event before publishing its own.
                                let _ = tx.send(GuiEvent::BackupImportFinished { operation, result });
                                BACKUP_RUNNING.store(false, Ordering::SeqCst);
                                ctx.request_repaint();
                            });
                        }
                        WorkerCmd::ReadNotificationAuthorization { request_id }
                        | WorkerCmd::RequestNotificationAuthorization { request_id } => {
                            let request = matches!(
                                cmd, WorkerCmd::RequestNotificationAuthorization { .. }
                            );
                            let tx = gui_tx.clone();
                            tokio::spawn(async move {
                                let result = if request {
                                    crate::native_notifications::request_if_user_action(true).await
                                } else {
                                    crate::native_notifications::status().await
                                };
                                // Closing the UI receiver is normal during shutdown.
                                let _ = tx.send(GuiEvent::NotificationAuthorization {
                                    request_id, result,
                                });
                            });
                        }
                        WorkerCmd::PersistThreads {
                            uin,
                            threads: threads_snapshot,
                        } => {
                            if uin.is_empty() || uin != crate::account_manager::active_uin() {
                                continue;
                            }
                            let db_path = crate::store::db_path_for_account(&uin);
                            tokio::task::spawn_blocking(move || {
                                if uin != crate::account_manager::active_uin() {
                                    return;
                                }
                                if let Ok(mut store) = crate::store::MessageStore::open(&db_path) {
                                    let _ = crate::store::persist_threads(
                                        &mut store,
                                        &threads_snapshot,
                                    );
                                }
                                crate::chat::save_threads_cache_for(&uin, &threads_snapshot);
                            });
                        }
                        WorkerCmd::Logout => {
                            if let Some(operation) = backup_operation.take() {
                                operation.cancel();
                            }
                            let cur_uin = {
                                let s = session.lock().await;
                                s.login.as_ref().map(|l| l.uin.clone()).unwrap_or_default()
                            };
                            if !cur_uin.is_empty() {
                                // Snapshot acc cũ vào accounts/ trước khi QR acc mới đè session.json (#1008).
                                let _ = crate::account_manager::save_current_account_snapshot(&cur_uin);
                            }
                            abort_pending_login_tasks(
                                &mut current_qr_task,
                                &mut current_password_task,
                            );
                            let _ = std::fs::remove_file("session.json");
                            crate::account_manager::set_active_uin("");
                            reset_worker_session_state(&session, &poll_state, &ctrl_poll_state)
                                .await;
                            let _ = gui_tx.send(GuiEvent::LoggedOut);
                            egui_ctx.request_repaint();
                        }
                        WorkerCmd::ForgetLockAndSignOutAll => {
                            if let Some(operation) = backup_operation.take() {
                                operation.cancel();
                            }
                            forget_lock_and_sign_out_all(
                                &mut current_qr_task,
                                &mut current_password_task,
                                &call_bridge,
                                &session,
                                &poll_state,
                                &ctrl_poll_state,
                                &gui_tx,
                                &egui_ctx,
                            )
                            .await;
                        }
                        WorkerCmd::SwitchAccount { target_uin } => {
                            if let Some(operation) = backup_operation.take() {
                                operation.cancel();
                            }
                            // A login left pending by "add account" must not sign in
                            // after the user went back to an existing account.
                            QR_LOGIN_ACTIVE.store(false, std::sync::atomic::Ordering::SeqCst);
                            if let Some(task) = current_qr_task.take() {
                                task.abort();
                            }
                            if let Some(task) = current_password_task.take() {
                                task.abort();
                            }
                            let cur_uin = {
                                let s = session.lock().await;
                                s.login.as_ref().map(|l| l.uin.clone()).unwrap_or_default()
                            };
                            if let Err(e) = crate::account_manager::switch_to_account(&cur_uin, &target_uin) {
                                let _ = gui_tx.send(GuiEvent::StatusUpdate(format!("⚠️ Lỗi chuyển tài khoản: {e}")));
                                egui_ctx.request_repaint();
                            } else {
                                if let Ok(mut kt) = KNOWN_THREADS.lock() {
                                    kt.clear();
                                }
                                reset_archived_chat_version();
                                crate::history_sync::reset_for_account_switch();
                                let mut s = session.lock().await;
                                if s.load_from_file("session.json").is_ok() {
                                    let uin = s.login.as_ref().map(|l| l.uin.clone()).unwrap_or_default();
                                    let name = s.login.as_ref().map(|l| l.display_name.clone()).unwrap_or_default();
                                    let ava = s.login.as_ref().and_then(|l| if l.avatar.is_empty() { None } else { Some(l.avatar.clone()) });
                                    crate::account_manager::set_active_uin(&uin);
                                    reset_archived_chat_version();
                                    let mut threads = crate::chat::load_threads_cache_for(&uin);
                                    let db_path = crate::store::db_path_for_account(&uin);
                                    if let Ok(store) = crate::store::MessageStore::open(&db_path) {
                                        let _ = store.hydrate_threads(&mut threads, 50);
                                    }
                                    // An in-flight poll holds `poll_state` across a request;
                                    // release the session first so it cannot stall behind us.
                                    drop(s);
                                    bump_poll_reset_epoch();
                                    // Long-poll cursors belong to the previous account.
                                    *poll_state.lock().await = crate::chat::PollState::default();
                                    *ctrl_poll_state.lock().await = crate::call::CtrlPollState::default();
                                    crate::background_accounts::request_reconcile();
                                    let _ = gui_tx.send(GuiEvent::AccountSwitched {
                                        uin,
                                        name,
                                        avatar: ava,
                                        threads,
                                    });
                                    if let Some(wtx) = WORKER_TX.get() {
                                        let _ = wtx.send(WorkerCmd::RefreshThreads);
                                    }
                                }
                                egui_ctx.request_repaint();
                            }
                        }
                        WorkerCmd::WipeLocalData => {
                            if let Some(operation) = backup_operation.take() {
                                operation.cancel();
                            }
                            while BACKUP_RUNNING.load(std::sync::atomic::Ordering::SeqCst) {
                                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                            }
                            let cur_uin = {
                                let s = session.lock().await;
                                s.login.as_ref().map(|l| l.uin.clone()).unwrap_or_default()
                            };
                            {
                                let _wipe_lock = history_wipe_gate
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner());
                                history_wipe_gen
                                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                                if crate::account_manager::is_safe_uin(&cur_uin) {
                                    let db = crate::store::db_path_for_account(&cur_uin);
                                    let _ = std::fs::remove_file(&db);
                                    let _ = std::fs::remove_file(format!("{db}-wal"));
                                    let _ = std::fs::remove_file(format!("{db}-shm"));
                                    let _ = std::fs::remove_file(
                                        crate::account_manager::threads_snapshot_path(&cur_uin),
                                    );
                                }
                                crate::account_manager::remove_legacy_shared_caches();
                                history_cloud_resume
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .clear();
                                history_db_min_window
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .clear();
                                history_pending_persist
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .clear();
                                let _ = gui_tx.send(GuiEvent::LocalDataWiped);
                            }
                            egui_ctx.request_repaint();
                        }
                        WorkerCmd::RefreshBoardPins {
                            thread_id,
                            is_group,
                        } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                let result =
                                    crate::chat::list_board_topics(&s, &thread_id, is_group).await;
                                let (topics, error) = match result {
                                    Ok(list) => (list, None),
                                    Err(e) => (Vec::new(), Some(e.to_string())),
                                };
                                let _ = gui_tx_clone.send(GuiEvent::BoardPinsUpdated {
                                    thread_id,
                                    topics,
                                    error,
                                });
                            });
                        }
                        WorkerCmd::FetchPoll { poll_id } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx = egui_ctx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                let result = tokio::time::timeout(
                                    Duration::from_secs(20),
                                    crate::chat::get_poll_detail(&s, &poll_id),
                                )
                                .await
                                .unwrap_or_else(|_| Err(anyhow::anyhow!("hết thời gian chờ")))
                                .map_err(|e| e.to_string());
                                let _ =
                                    gui_tx_clone.send(GuiEvent::PollDetailLoaded { poll_id, result });
                                ctx.request_repaint();
                            });
                        }
                        WorkerCmd::VotePoll {
                            poll_id,
                            option_ids,
                        } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx = egui_ctx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                // A vote is not retried: resending after a timeout could
                                // apply a selection the user has since changed.
                                let result = tokio::time::timeout(
                                    Duration::from_secs(20),
                                    crate::chat::vote_poll(&s, &poll_id, &option_ids),
                                )
                                .await
                                .unwrap_or_else(|_| Err(anyhow::anyhow!("hết thời gian chờ")))
                                .map_err(|e| e.to_string());
                                let voted = result.is_ok();
                                let _ = gui_tx_clone.send(GuiEvent::PollVoted {
                                    poll_id: poll_id.clone(),
                                    result,
                                });
                                ctx.request_repaint();
                                if voted {
                                    let result = tokio::time::timeout(
                                        Duration::from_secs(20),
                                        crate::chat::get_poll_detail(&s, &poll_id),
                                    )
                                    .await
                                    .unwrap_or_else(|_| Err(anyhow::anyhow!("hết thời gian chờ")))
                                    .map_err(|e| e.to_string());
                                    let _ = gui_tx_clone
                                        .send(GuiEvent::PollDetailLoaded { poll_id, result });
                                    ctx.request_repaint();
                                }
                            });
                        }
                        WorkerCmd::PinMessage {
                            thread_id,
                            is_group,
                            msg,
                            pin,
                            topic_id,
                        } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                let result = if pin {
                                    crate::chat::pin_message(&s, &thread_id, is_group, &msg).await
                                } else {
                                    crate::chat::unpin_message(&s, &thread_id, is_group, &topic_id)
                                        .await
                                };
                                match result {
                                    Ok(v) => {
                                        // The server answers with the board topic; keep its id so a
                                        // later unpin targets the right item. `data` may be a JSON
                                        // object or a JSON string, depending on the endpoint.
                                        let data = match v.get("data") {
                                            Some(serde_json::Value::String(txt)) => {
                                                serde_json::from_str::<serde_json::Value>(txt)
                                                    .unwrap_or(serde_json::Value::Null)
                                            }
                                            Some(other) => other.clone(),
                                            None => serde_json::Value::Null,
                                        };
                                        let pick = |val: &serde_json::Value| {
                                            val.as_str()
                                                .map(str::to_string)
                                                .or_else(|| val.as_i64().map(|n| n.to_string()))
                                        };
                                        let topic = pick(&data)
                                            .or_else(|| data.pointer("/topic/id").and_then(pick))
                                            .or_else(|| data.pointer("/id").and_then(pick))
                                            .or_else(|| data.pointer("/topicId").and_then(pick))
                                            .unwrap_or_default();
                                        let _ = gui_tx_clone.send(GuiEvent::MessagePinResult {
                                            thread_id,
                                            msg_id: msg.id.clone(),
                                            pin,
                                            topic_id: topic,
                                            error: None,
                                        });
                                    }
                                    Err(e) => {
                                        let _ = gui_tx_clone.send(GuiEvent::MessagePinResult {
                                            thread_id,
                                            msg_id: msg.id.clone(),
                                            pin,
                                            topic_id: String::new(),
                                            error: Some(e.to_string()),
                                        });
                                    }
                                }
                            });
                        }
                        WorkerCmd::PinThread {
                            thread_id,
                            is_group,
                            pin,
                        } => {
                            let session_clone = session.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                let _ = crate::chat::update_pinned_conversation(
                                    &s, &thread_id, is_group, pin,
                                )
                                .await;
                            });
                        }
                        WorkerCmd::MarkThreadUnread {
                            thread_id,
                            is_group,
                            unread,
                        } => {
                            let session_clone = session.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                let _ =
                                    crate::chat::set_unread_mark(&s, &thread_id, is_group, unread)
                                        .await;
                            });
                        }
                        WorkerCmd::MuteThread {
                            thread_id,
                            is_group,
                            duration_sec,
                            mute,
                        } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                let action_now = crate::login::unix_now() as i64;
                                let set_ok = match crate::chat::set_mute_conversation(
                                    &s,
                                    &thread_id,
                                    is_group,
                                    duration_sec,
                                    mute,
                                )
                                .await
                                {
                                    Ok(resp) => {
                                        if let Some(code) = resp_error_code(&resp) {
                                            let msg = format!(
                                                "Cập nhật thông báo thất bại (mã {code})"
                                            );
                                            crate::logger::log_error("gui::mute", &msg);
                                            let _ = gui_tx_clone
                                                .send(GuiEvent::StatusUpdate(msg));
                                            ctx_clone.request_repaint();
                                            false
                                        } else {
                                            true
                                        }
                                    }
                                    Err(err) => {
                                        let msg = format!("Cập nhật thông báo thất bại: {err}");
                                        crate::logger::log_error("gui::mute", &msg);
                                        let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(msg));
                                        ctx_clone.request_repaint();
                                        false
                                    }
                                };
                                if let Ok(mute_resp) = crate::chat::get_mute_conversations(&s).await
                                {
                                    if resp_error_code(&mute_resp).is_none() && session_matches_active(&s) {
                                        let sync_now = crate::login::unix_now() as i64;
                                        if let Some(mut mute_map) = crate::unread::extract_mute_map(
                                            &mute_resp,
                                            sync_now,
                                        ) {
                                            if set_ok {
                                                crate::unread::reconcile_post_setmute_snapshot(
                                                    &mut mute_map,
                                                    &thread_id,
                                                    is_group,
                                                    mute,
                                                    duration_sec,
                                                    action_now,
                                                );
                                            }
                                            let _ = gui_tx_clone
                                                .send(GuiEvent::MuteSnapshotSynced(mute_map));
                                            ctx_clone.request_repaint();
                                        }
                                    }
                                }
                            });
                        }
                        WorkerCmd::HideThread {
                            thread_id,
                            is_group,
                            hide,
                        } => {
                            let session_clone = session.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                let _ = crate::chat::set_hidden_conversation(
                                    &s, &thread_id, is_group, hide,
                                )
                                .await;
                            });
                        }
                        WorkerCmd::SetSplitPriorityInbox {
                            uin,
                            activation_gen,
                            enabled,
                            previous,
                            op_seq,
                        } => {
                            ARCHIVED_STATUS_EPOCH
                                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            let _ = archived_status_tx.send(ArchivedStatusMutationCmd {
                                uin,
                                activation_gen,
                                enabled,
                                previous,
                                op_seq,
                            });
                        }
                        WorkerCmd::UpdateArchivedThread {
                            uin,
                            activation_gen,
                            thread_id,
                            is_group,
                            archive,
                            previous_archived,
                            version,
                            op_seq,
                        } => {
                            ARCHIVED_LIST_EPOCH.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            let _ = archived_update_tx.send(ArchivedThreadMutationCmd {
                                uin,
                                activation_gen,
                                thread_id,
                                is_group,
                                archive,
                                previous_archived,
                                version,
                                op_seq,
                            });
                        }
                        WorkerCmd::SetThreadVanish {
                            thread_id,
                            duration_sec,
                        } => {
                            // Vanish là local-only: không gọi server, chỉ persist SQLite + báo GUI
                            // để apply ngay vào thread đang hiển thị. Ghi vào BOTH DB:
                            // account DB (theo uin, nguồn thật cho sweep/hydrate) VÀ
                            // active `zalo_history.db` (worker sweep/hydrate đọc path này;
                            // chỉ ghi history DB thì sweep skip vì active DB không có
                            // setting → tin đủ hạn vẫn hiển thị, #1156). Lỗi persist
                            // chỉ log, GUI vẫn giữ trạng thái RAM.
                            let db_path = {
                                let s = session.lock().await;
                                let uin =
                                    s.login.as_ref().map(|l| l.uin.clone()).unwrap_or_default();
                                crate::store::db_path_for_account(&uin)
                            };
                            let now_sec = crate::login::unix_now();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::task::spawn_blocking(move || {
                                if let Ok(mut store) =
                                    crate::store::MessageStore::open(&db_path)
                                {
                                    if duration_sec > 0 {
                                        let _ = store.upsert_thread_vanish(
                                            &thread_id,
                                            duration_sec,
                                            now_sec,
                                        );
                                    } else {
                                        let _ = store
                                            .upsert_thread_vanish(&thread_id, 0, 0);
                                    }
                                }
                                let _ = gui_tx_clone.send(GuiEvent::VanishSettingChanged {
                                    thread_id,
                                    duration_sec,
                                    started_at_sec: if duration_sec > 0 {
                                        now_sec
                                    } else {
                                        0
                                    },
                                });
                                ctx_clone.request_repaint();
                            });
                        }
                        WorkerCmd::DeleteThread {
                            thread_id,
                            is_group,
                            last_cli_msg_id,
                        } => {
                            let session_clone = session.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                let _ = crate::chat::delete_conversation(
                                    &s,
                                    &thread_id,
                                    is_group,
                                    &last_cli_msg_id,
                                )
                                .await;
                            });
                        }
                        WorkerCmd::LeaveGroup {
                            uin,
                            activation_gen,
                            group_id,
                            silent,
                        } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let egui_ctx_clone = egui_ctx.clone();
                            let gid = group_id.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                if !session_matches_activation(&s, &uin, activation_gen) {
                                    return;
                                }
                                let res = crate::chat::leave_group(&s, &gid, silent).await;
                                if !session_matches_activation(&s, &uin, activation_gen) {
                                    return;
                                }
                                match res {
                                    Ok(_) => {
                                        let _ = gui_tx_clone.send(GuiEvent::GroupLeft {
                                            uin,
                                            activation_gen,
                                            group_id: gid,
                                            success: true,
                                            error: None,
                                        });
                                        egui_ctx_clone.request_repaint();
                                    }
                                    Err(e) => {
                                        let _ = gui_tx_clone.send(GuiEvent::GroupLeft {
                                            uin,
                                            activation_gen,
                                            group_id: gid,
                                            success: false,
                                            error: Some(e.to_string()),
                                        });
                                        egui_ctx_clone.request_repaint();
                                    }
                                }
                            });
                        }
                        WorkerCmd::RequestQr => {
                            if let Some(rem) = qr_cooldown_remaining_secs() {
                                let _ = gui_tx.send(GuiEvent::LoginFailed(format!(
                                    "Zalo đang giới hạn tạo mã QR — vui lòng đợi {rem} giây rồi thử lại (18012)"
                                )));
                                egui_ctx.request_repaint();
                                continue;
                            }
                            QR_LOGIN_ACTIVE.store(true, std::sync::atomic::Ordering::SeqCst);
                            crate::account_manager::set_active_uin("");
                            reset_archived_chat_version();
                            if let Some(task) = current_qr_task.take() {
                                task.abort();
                            }
                            let session_clone = session.clone();
                            let poll_clone = poll_state.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();

                            let handle = tokio::spawn(async move {
                                {
                                    let mut s = session_clone.lock().await;
                                    s.logout();
                                }
                                {
                                    let mut ps = poll_clone.lock().await;
                                    *ps = crate::chat::PollState::default();
                                }
                                let _ = gui_tx_clone
                                    .send(GuiEvent::StatusUpdate("Đang xin mã QR mới…".into()));
                                ctx_clone.request_repaint();

                                let s_snap = { session_clone.lock().await.clone() };
                                let q_res = crate::qr::request_qr(&s_snap, "vi").await;

                                match q_res {
                                    Ok(q) => {
                                        let Some(img) = build_qr_color_image(&q) else {
                                            let _ = gui_tx_clone.send(GuiEvent::LoginFailed(
                                                "Không thể tạo ảnh mã QR từ phản hồi máy chủ".into(),
                                            ));
                                            ctx_clone.request_repaint();
                                            return;
                                        };
                                        let _ = gui_tx_clone.send(GuiEvent::QrReady {
                                            qr_login: q.clone(),
                                            qr_image: img,
                                        });
                                        ctx_clone.request_repaint();

                                        match crate::qr::wait_for_scan(&s_snap, &q).await {
                                            Ok(scanned) => {
                                                let scanned_name = scanned
                                                    .get("display_name")
                                                    .or_else(|| scanned.get("displayName"))
                                                    .and_then(|v| v.as_str())
                                                    .map(str::trim)
                                                    .unwrap_or_default()
                                                    .to_string();
                                                let scanned_avatar = scanned
                                                    .get("avatar")
                                                    .and_then(|v| v.as_str())
                                                    .map(str::trim)
                                                    .unwrap_or_default()
                                                    .to_string();
                                                let name = if scanned_name.is_empty() {
                                                    "Zalo User"
                                                } else {
                                                    scanned_name.as_str()
                                                };
                                                let _ =
                                                    gui_tx_clone.send(GuiEvent::QrScanned {
                                                        name: name.to_string(),
                                                    });
                                                ctx_clone.request_repaint();

                                                match crate::qr::confirm(&s_snap, &q).await {
                                                    Ok(resp) => {
                                                        QR_LOGIN_ACTIVE.store(false, std::sync::atomic::Ordering::SeqCst);
                                                        bump_poll_reset_epoch();
                                                        let mut s = session_clone.lock().await;
                                                        if let Some(sek) =
                                                            crate::qr::extract_zpw_sek(&resp)
                                                        {
                                                            s.set_zpw_sek(sek);
                                                        }
                                                        if let Some(data) = resp.get("data") {
                                                            crate::login::apply_login_config(
                                                                &mut s, data,
                                                            );
                                                        }
                                                        let _ = s.save_to_file("session.json");

                                                        if let Ok(info) =
                                                            crate::login::get_login_info(&s).await
                                                        {
                                                            if let Some(cfg) = info.get("data") {
                                                                crate::login::apply_login_config(
                                                                    &mut s, cfg,
                                                                );
                                                                s.apply_server_info(cfg);
                                                            }
                                                        }
                                                        let _ = s.sync_profile_me().await;
                                                        // name; the scan result already named the
                                                        // account, so keep it rather than leaving
                                                        // the account labelled by its id.
                                                        if let Some(ref mut li) = s.login {
                                                            if li.display_name.trim().is_empty() {
                                                                li.display_name = scanned_name.clone();
                                                            }
                                                            if li.avatar.trim().is_empty() {
                                                                li.avatar = scanned_avatar.clone();
                                                            }
                                                        }
                                                        let _ = s.save_to_file("session.json");

                                                        let uin = s
                                                            .login
                                                            .as_ref()
                                                            .map(|l| l.uin.clone())
                                                            .unwrap_or_default();
                                                        crate::account_manager::set_active_uin(&uin);
                                                        reset_archived_chat_version();
                                                        crate::history_sync::reset_for_account_switch();
                                                        if let Ok(mut kt) = KNOWN_THREADS.lock() {
                                                            kt.clear();
                                                        }
                                                        // Best effort: list the account in the
                                                        // account menu before its first switch.
                                                        let _ = crate::account_manager::save_current_account_snapshot(&uin);
                                                        crate::background_accounts::request_reconcile();
                                                        let dname = s
                                                            .login
                                                            .as_ref()
                                                            .map(|l| l.display_name.clone())
                                                            .unwrap_or_default();
                                                        let u_ava = s
                                                            .login
                                                            .as_ref()
                                                            .map(|l| l.avatar.clone())
                                                            .filter(|a| !a.is_empty());
                                                        let _ = gui_tx_clone.send(
                                                            GuiEvent::LoginSuccess {
                                                                name: dname,
                                                                uin: uin.clone(),
                                                                avatar: u_ava,
                                                            },
                                                        );
                                                        ctx_clone.request_repaint();

                                                        let mut list: Vec<Thread> = Vec::new();
                                                        if let Ok(friends) =
                                                            crate::chat::get_friends(&s).await
                                                        {
                                                            for ft in friends {
                                                                if let Some(ex) = list
                                                                    .iter_mut()
                                                                    .find(|t| t.id == ft.id)
                                                                {
                                                                    crate::chat::adopt_thread_name(
                                                                        ex,
                                                                        ft.name,
                                                                        ft.presentation.contact_name,
                                                                    );
                                                                    if crate::chat::should_replace_avatar(
                                                                        ex.avatar.as_deref(),
                                                                        ft.avatar.as_deref(),
                                                                    ) {
                                                                        ex.avatar = ft.avatar;
                                                                    }
                                                                    ex.is_group =
                                                                        ex.is_group || ft.is_group;
                                                                } else {
                                                                    list.push(ft);
                                                                }
                                                            }
                                                        }
                                                        if let Ok(groups) =
                                                            crate::chat::get_groups(&s).await
                                                        {
                                                            for gt in groups {
                                                                if let Some(ex) = list
                                                                    .iter_mut()
                                                                    .find(|t| t.id == gt.id)
                                                                {
                                                                    if !gt.name.is_empty() {
                                                                        ex.name = gt.name;
                                                                    }
                                                                    if crate::chat::should_replace_avatar(
                                                                        ex.avatar.as_deref(),
                                                                        gt.avatar.as_deref(),
                                                                    ) {
                                                                        ex.avatar = gt.avatar;
                                                                    }
                                                                    ex.presentation.posting_restricted = gt.presentation.posting_restricted;
                                                                    ex.is_group = true;
                                                                } else {
                                                                    list.push(gt);
                                                                }
                                                            }
                                                        }
                                                        let db_path = crate::store::db_path_for_account(&uin);
                                                        crate::store::load_history_into_threads(
                                                            &db_path,
                                                            &mut list,
                                                            crate::store::MessageStore::PRELOAD_MSGS,
                                                        );
                                                        {
                                                            let mut ps = poll_clone.lock().await;
                                                            let _ = crate::chat::poll_new_messages(
                                                                &s, &mut ps, &mut list,
                                                            )
                                                            .await;
                                                        }
                                                        sync_mute_snapshot_for_session(
                                                            &s,
                                                            &mut list,
                                                            &gui_tx_clone,
                                                        )
                                                        .await;
                                                        if let Ok(pinned_resp) = crate::chat::get_pinned(&s).await {
                                                            let pids = crate::chat::parse_pinned_conversations(&pinned_resp);
                                                            crate::chat::apply_pinned_threads(&mut list, &pids);
                                                            let _ = gui_tx_clone.send(GuiEvent::PinnedSnapshotSynced(pids));
                                                        }
                                                        spawn_archived_chat_sync_for_session(
                                                            &s,
                                                            &gui_tx_clone,
                                                            &ctx_clone,
                                                        );
                                                        let sync_snapshot = list.clone();
                                                        if session_matches_active(&s) {
                                                            let _ = gui_tx_clone
                                                                .send(GuiEvent::ThreadsUpdated(list));
                                                            ctx_clone.request_repaint();

                                                            // Automatically sync Cloud/Group messages upon login without spamming phone prompt (#73)
                                                            if let Some(wtx) = WORKER_TX.get() {
                                                                let _ = wtx.send(
                                                                    WorkerCmd::SyncPhoneMessages {
                                                                        threads: sync_snapshot,
                                                                        send_phone_prompt: false,
                                                                    },
                                                                );
                                                            }
                                                        }

                                                        let s_kw = s.clone();
                                                        let tx_kw = gui_tx_clone.clone();
                                                        let ctx_kw = ctx_clone.clone();
                                                        tokio::spawn(async move {
                                                            if let Ok(kws) = crate::chat::fetch_sticker_suggest_keywords(&s_kw).await {
                                                                if !kws.is_empty() {
                                                                    let _ = tx_kw.send(GuiEvent::StickerSuggestKeywordsLoaded(kws));
                                                                    ctx_kw.request_repaint();
                                                                }
                                                            }
                                                        });
                                                    }
                                                    Err(e) => {
                                                        let _ = gui_tx_clone.send(GuiEvent::LoginFailed(
                                                            format!("Xác nhận đăng nhập QR thất bại: {e}"),
                                                        ));
                                                        ctx_clone.request_repaint();
                                                    }
                                                }
                                            }
                                            Err(e) => {
                                                let _ = gui_tx_clone.send(GuiEvent::LoginFailed(
                                                    format!("Quét QR thất bại hoặc hết hạn: {e}"),
                                                ));
                                                ctx_clone.request_repaint();
                                            }
                                        }
                                    }
                                    Err(e) => {
                                        let err_str = e.to_string();
                                        if let Some(secs) = crate::qr::parse_rate_limit_wait_secs(&err_str) {
                                            set_qr_cooldown(secs);
                                        }
                                        let _ = gui_tx_clone
                                            .send(GuiEvent::LoginFailed(err_str));
                                        ctx_clone.request_repaint();
                                    }
                                }
                            });
                            current_qr_task = Some(handle);
                        }
                        ref cmd @ (WorkerCmd::RefreshThreads | WorkerCmd::RefreshThreadsManual) => {
                            let manual = matches!(cmd, WorkerCmd::RefreshThreadsManual);
                            let session_clone = session.clone();
                            let poll_clone = poll_state.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let mut s = session_clone.lock().await.clone();
                                if s.login.is_some() && session_matches_active(&s) {
                                    match s.session_status().await {
                                        crate::session::SessionStatus::Valid => {}
                                        crate::session::SessionStatus::Expired => {
                                            if QR_LOGIN_ACTIVE.load(std::sync::atomic::Ordering::SeqCst)
                                                || !session_matches_active(&s)
                                            {
                                                return;
                                            }
                                            // Keep `session.json`: the old credentials stay
                                            // readable until a new login replaces the file (#21).
                                            {
                                                let mut sl = session_clone.lock().await;
                                                if sl.login.is_none() {
                                                    return;
                                                }
                                                sl.mark_expired();
                                                let _ = sl.save_to_file("session.json");
                                                sl.logout();
                                            }
                                            if !QR_LOGIN_ACTIVE.swap(true, std::sync::atomic::Ordering::SeqCst) {
                                                let _ = gui_tx_clone.send(GuiEvent::SessionExpired(
                                                    "Phiên đăng nhập (zpw_sek) đã hết hạn trên máy chủ Zalo"
                                                        .into(),
                                                ));
                                                ctx_clone.request_repaint();
                                                if let Some(tx) = WORKER_TX.get() {
                                                    let _ = tx.send(WorkerCmd::RequestQr);
                                                }
                                            }
                                            return;
                                        }
                                        crate::session::SessionStatus::Unreachable => {
                                            if !session_matches_active(&s) {
                                                return;
                                            }
                                            // Offline: keep the session, say so, and let the
                                            // next poll retry.
                                            crate::logger::log_error(
                                                "gui::refresh_threads",
                                                "không kết nối được máy chủ Zalo",
                                            );
                                            let _ = gui_tx_clone.send(GuiEvent::SessionUnreachable(
                                                "Không kết nối được máy chủ Zalo".into(),
                                            ));
                                            ctx_clone.request_repaint();
                                            return;
                                        }
                                    }
                                    if !session_matches_active(&s) {
                                        return;
                                    }
                                    if let Some((uid, name)) = s.sync_profile_me().await {
                                        if !session_matches_active(&s) {
                                            return;
                                        }
                                        // `s` is a snapshot: copy every synced profile field
                                        // back, or the avatar and phone never reach the
                                        // saved session and the account stays unlabelled.
                                        let synced = s.login.clone().unwrap_or_default();
                                        {
                                            let mut sl = session_clone.lock().await;
                                            if let Some(ref mut li) = sl.login {
                                                li.uin = uid.clone();
                                                if !name.is_empty() {
                                                    li.display_name = name.clone();
                                                }
                                                if !synced.avatar.is_empty() {
                                                    li.avatar = synced.avatar.clone();
                                                }
                                                if !synced.phone.is_empty() {
                                                    li.phone = synced.phone.clone();
                                                }
                                            }
                                            let _ = sl.save_to_file("session.json");
                                        }
                                        // An empty name must not blank the one already shown.
                                        let name = if name.is_empty() {
                                            synced.display_name.clone()
                                        } else {
                                            name
                                        };
                                        let u_ava = s
                                            .login
                                            .as_ref()
                                            .map(|l| l.avatar.clone())
                                            .filter(|a| !a.is_empty());
                                        let _ = gui_tx_clone.send(GuiEvent::LoginSuccess {
                                            name,
                                            uin: uid,
                                            avatar: u_ava,
                                        });
                                    }
                                    if !session_matches_active(&s) {
                                        return;
                                    }
                                    let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(
                                        "⏳ Đang làm mới danh bạ & nhóm từ máy chủ Zalo (1/3)…".into(),
                                    ));
                                    ctx_clone.request_repaint();
                                    let refresh_uin = s
                                        .login
                                        .as_ref()
                                        .map(|l| l.uin.as_str())
                                        .unwrap_or_default()
                                        .to_string();
                                    let mut list = crate::chat::load_threads_cache_for(&refresh_uin);
                                    let mut errors = Vec::new();
                                    match crate::chat::get_friends(&s).await {
                                        Ok(friends) => {
                                            for ft in friends {
                                                if let Some(ex) = list.iter_mut().find(|t| t.id == ft.id) {
                                                    crate::chat::adopt_thread_name(
                                                        ex,
                                                        ft.name,
                                                        ft.presentation.contact_name,
                                                    );
                                                    if crate::chat::should_replace_avatar(
                                                        ex.avatar.as_deref(),
                                                        ft.avatar.as_deref(),
                                                    ) {
                                                        ex.avatar = ft.avatar;
                                                    }
                                                    ex.is_group = ex.is_group || ft.is_group;
                                                } else {
                                                    list.push(ft);
                                                }
                                            }
                                        }
                                        Err(e) => {
                                            crate::logger::log_error("gui::refresh_friends", &e.to_string());
                                            errors.push(format!("Danh bạ: {e}"));
                                        }
                                    }
                                    let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(
                                        "⏳ Đang tải danh sách nhóm Zalo (2/3)…".into(),
                                    ));
                                    ctx_clone.request_repaint();
                                    match crate::chat::get_groups(&s).await {
                                        Ok(groups) => {
                                            for gt in groups {
                                                if let Some(ex) = list.iter_mut().find(|t| t.id == gt.id) {
                                                    if !gt.name.is_empty() {
                                                        ex.name = gt.name;
                                                    }
                                                    if crate::chat::should_replace_avatar(
                                                        ex.avatar.as_deref(),
                                                        gt.avatar.as_deref(),
                                                    ) {
                                                        ex.avatar = gt.avatar;
                                                    }
                                                    ex.presentation.posting_restricted = gt.presentation.posting_restricted;
                                                    ex.is_group = true;
                                                } else {
                                                    list.push(gt);
                                                }
                                            }
                                        }
                                        Err(e) => {
                                            crate::logger::log_error("gui::refresh_groups", &e.to_string());
                                            errors.push(format!("Nhóm: {e}"));
                                        }
                                    }
                                    let uin = s.login.as_ref().map(|l| l.uin.as_str()).unwrap_or_default();
                                    let db_path = crate::store::db_path_for_account(uin);
                                    crate::store::load_history_into_threads(
                                        &db_path,
                                        &mut list,
                                        crate::store::MessageStore::PRELOAD_MSGS,
                                    );
                                    let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(
                                        format!("⏳ Đang làm mới tin nhắn cho {} hội thoại (3/3)…", list.len()),
                                    ));
                                    ctx_clone.request_repaint();
                                    let mut fresh_ps = crate::chat::PollState::default();
                                    if let Err(e) =
                                        crate::chat::poll_new_messages(&s, &mut fresh_ps, &mut list)
                                            .await
                                    {
                                        crate::logger::log_error("gui::refresh_poll", &e.to_string());
                                        errors.push(format!("Tin nhắn: {e}"));
                                    }
                                    {
                                        let mut ps = poll_clone.lock().await;
                                        *ps = fresh_ps;
                                    }
                                    sync_mute_snapshot_for_session(
                                        &s,
                                        &mut list,
                                        &gui_tx_clone,
                                    )
                                    .await;
                                    if let Ok(pinned_resp) = crate::chat::get_pinned(&s).await {
                                        let pids = crate::chat::parse_pinned_conversations(&pinned_resp);
                                        crate::chat::apply_pinned_threads(&mut list, &pids);
                                        let _ = gui_tx_clone.send(GuiEvent::PinnedSnapshotSynced(pids));
                                    }
                                    spawn_archived_chat_sync_for_session(&s, &gui_tx_clone, &ctx_clone);
                                    let total_msgs: usize =
                                        list.iter().map(|t| t.messages.len()).sum();
                                    let n_threads = list.len();
                                    if session_matches_active(&s) {
                                        let _ = gui_tx_clone.send(GuiEvent::ThreadsUpdated(list));
                                        let _ = gui_tx_clone.send(GuiEvent::RefreshFinished {
                                            threads: n_threads,
                                            messages: total_msgs,
                                            errors,
                                            manual,
                                        });
                                        ctx_clone.request_repaint();
                                    }
                                }
                            });
                        }
                        WorkerCmd::PollMessages { known_threads } => {
                            static IS_POLLING: std::sync::atomic::AtomicBool =
                                std::sync::atomic::AtomicBool::new(false);
                            if IS_POLLING.swap(true, std::sync::atomic::Ordering::SeqCst) {
                                continue;
                            }

                            let session_clone = session.clone();
                            let poll_clone = poll_state.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                let poll_epoch = crate::account_manager::account_epoch();
                                if s.login.is_some() && session_matches_active(&s) {
                                    let mut temp_threads: Vec<Thread> = known_threads
                                        .into_iter()
                                        .map(|(id, name, is_group)| Thread {
                                            presentation: Default::default(),
                                            unread: Default::default(),
                                            id,
                                            name,
                                            preview: String::new(),
                                            time: String::new(),
                                            avatar: None,
                                            is_group,
                                            messages: Vec::new(),
                                            vanish: None,
                                        })
                                        .collect();

                                    let mut poll_err: Option<anyhow::Error> = None;
                                    for _ in 0..3 {
                                        if !session_matches_active(&s)
                                            || crate::account_manager::account_epoch() != poll_epoch
                                        {
                                            break;
                                        }
                                        let poll_res = {
                                            let mut ps = poll_clone.lock().await;
                                            crate::chat::get_chat_from_polling(&s, &mut ps).await
                                        };
                                        match poll_res {
                                            Ok(lp_resp) => {
                                                crate::chat::merge_previews(
                                                    &mut temp_threads,
                                                    &lp_resp,
                                                );
                                                let data_node =
                                                    lp_resp.get("data").unwrap_or(&lp_resp);
                                                let sync_evs =
                                                    crate::chat::extract_mobile_sync_controls(
                                                        data_node,
                                                    );
                                                if !sync_evs.is_empty() {
                                                    let s_sync = s.clone();
                                                    let gui_tx_sync = gui_tx_clone.clone();
                                                    let ctx_sync = ctx_clone.clone();
                                                    tokio::spawn(async move {
                                                        handle_mobile_sync_controls(
                                                            sync_evs,
                                                            s_sync,
                                                            gui_tx_sync,
                                                            ctx_sync,
                                                            false,
                                                        )
                                                        .await;
                                                    });
                                                }
                                                let more = data_node
                                                    .get("more")
                                                    .and_then(serde_json::Value::as_i64)
                                                    .unwrap_or(0);
                                                let has_reset = data_node
                                                    .get("resetLastActionId")
                                                    .and_then(serde_json::Value::as_str)
                                                    .map(|r| r != "0" && !r.is_empty())
                                                    .unwrap_or(false);
                                                if more == 0 && !has_reset {
                                                    break;
                                                }
                                            }
                                            Err(e) => {
                                                poll_err = Some(e);
                                                break;
                                            }
                                        }
                                    }

                                    match poll_err {
                                        Some(e) => {
                                            if !session_matches_active(&s)
                                                || crate::account_manager::account_epoch() != poll_epoch
                                            {
                                                IS_POLLING.store(false, std::sync::atomic::Ordering::SeqCst);
                                                return;
                                            }
                                            if crate::session::SessionStatus::from_error(&e)
                                                == crate::session::SessionStatus::Expired
                                            {
                                                if QR_LOGIN_ACTIVE.load(std::sync::atomic::Ordering::SeqCst)
                                                    || !session_matches_active(&s)
                                                {
                                                    IS_POLLING.store(false, std::sync::atomic::Ordering::SeqCst);
                                                    return;
                                                }
                                                let should_request_qr = {
                                                    let mut sl = session_clone.lock().await;
                                                    if sl.login.is_none() {
                                                        false
                                                    } else {
                                                        sl.mark_expired();
                                                        let _ = sl.save_to_file("session.json");
                                                        sl.logout();
                                                        true
                                                    }
                                                };
                                                if should_request_qr
                                                    && !QR_LOGIN_ACTIVE.swap(true, std::sync::atomic::Ordering::SeqCst)
                                                {
                                                    let _ = gui_tx_clone.send(GuiEvent::SessionExpired(
                                                        "Phiên đăng nhập (zpw_sek) đã hết hạn".into(),
                                                    ));
                                                    ctx_clone.request_repaint();
                                                    if let Some(tx) = WORKER_TX.get() {
                                                        let _ = tx.send(WorkerCmd::RequestQr);
                                                    }
                                                }
                                            } else {
                                                // The session is untouched: report and retry on
                                                // the next poll instead of logging the user out.
                                                crate::logger::log_error(
                                                    "gui::poll_messages",
                                                    &e.to_string(),
                                                );
                                                let _ = gui_tx_clone.send(
                                                    GuiEvent::SessionUnreachable(e.to_string()),
                                                );
                                                ctx_clone.request_repaint();
                                            }
                                        }
                                        None => {
                                            if !session_matches_active(&s)
                                                || crate::account_manager::account_epoch() != poll_epoch
                                            {
                                                IS_POLLING.store(false, std::sync::atomic::Ordering::SeqCst);
                                                return;
                                            }
                                            temp_threads.retain(|t| !t.messages.is_empty());
                                            if !temp_threads.is_empty() {
                                                // Skip UI churn when nothing actually changed (#135:
                                                // every tick even with zero new messages).
                                                let fingerprint = |ts: &[Thread]| -> u64 {
                                                    use std::hash::{Hash, Hasher};
                                                    let mut h = std::collections::hash_map::DefaultHasher::new();
                                                    for th in ts {
                                                        th.id.hash(&mut h);
                                                        th.preview.hash(&mut h);
                                                        th.messages.len().hash(&mut h);
                                                        th.messages
                                                            .last()
                                                            .map(|m| m.id.clone())
                                                            .unwrap_or_default()
                                                            .hash(&mut h);
                                                        th.unread.last_seen_id.hash(&mut h);
                                                        th.unread.unread_ids.len().hash(&mut h);
                                                        th.unread.marked_unread.hash(&mut h);
                                                        for m in &th.messages {
                                                            if let Some(ref loc) = m.location {
                                                                m.id.hash(&mut h);
                                                                loc.lat.to_bits().hash(&mut h);
                                                                loc.lon.to_bits().hash(&mut h);
                                                                loc.label.hash(&mut h);
                                                                loc.address.hash(&mut h);
                                                                loc.map_url.hash(&mut h);
                                                                loc.is_live.hash(&mut h);
                                                            }
                                                        }
                                                    }
                                                    h.finish()
                                                };
                                                static LAST_SENT: std::sync::Mutex<(u64, u64)> =
                                                    std::sync::Mutex::new((0, 0));
                                                let fp = fingerprint(&temp_threads);
                                                let is_fresh = match LAST_SENT.lock() {
                                                    Ok(mut g) => {
                                                        if *g == (poll_epoch, fp) {
                                                            false
                                                        } else {
                                                            *g = (poll_epoch, fp);
                                                            true
                                                        }
                                                    }
                                                    Err(_) => true,
                                                };
                                                if is_fresh && session_matches_active(&s) {
                                                    // Deliver polled messages to UI immediately without blocking on profile HTTP
                                                    let _ = gui_tx_clone
                                                        .send(GuiEvent::LiveThreadsUpdated(temp_threads.clone()));
                                                    ctx_clone.request_repaint();
                                                }
                                                let needs_resolve = temp_threads.iter().any(|t| {
                                                    !t.presentation.contact_name
                                                        && (t.name.is_empty()
                                                            || crate::chat::is_placeholder_thread_name(&t.name, &t.id)
                                                            || crate::chat::is_generic_thread_name(&t.name))
                                                });
                                                if needs_resolve {
                                                    crate::chat::resolve_thread_names(
                                                        &s,
                                                        &mut temp_threads,
                                                    )
                                                    .await;
                                                    if session_matches_active(&s)
                                                        && crate::account_manager::account_epoch() == poll_epoch
                                                    {
                                                        let _ = gui_tx_clone
                                                            .send(GuiEvent::ThreadsUpdated(temp_threads.clone()));
                                                        ctx_clone.request_repaint();
                                                    }
                                                }
                                                let rules = crate::api_mcp::load_autoreply_rules();
                                                if rules.iter().any(|r| r.enabled) {
                                                    for t in &temp_threads {
                                                        for m in &t.messages {
                                                            if !m.is_outgoing {
                                                                if let Some(matched) = crate::api_mcp::match_autoreply_rule(&rules, &m.text, t.is_group) {
                                                                    let reply_text = matched.reply_text;
                                                                    let client_id = crate::chat::next_client_message_id();
                                                                    let res = if t.is_group {
                                                                        crate::chat::send_group_message_with_client_id(&s, &t.id, &reply_text, client_id).await
                                                                    } else {
                                                                        crate::chat::send_message_with_client_id(&s, &t.id, &reply_text, client_id).await
                                                                    };
                                                                    if let Ok(resp) = res {
                                                                        if resp_error_code(&resp).is_none() {
                                                                            let msg_id = extract_msg_id(&resp);
                                                                            let _ = gui_tx_clone.send(GuiEvent::MessageSent {
                                                                                client_message_id: client_id.to_string(),
                                                                                thread_id: t.id.clone(),
                                                                                text: reply_text,
                                                                                msg_id,
                                                                            });
                                                                        }
                                                                    }
                                                                }
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                IS_POLLING.store(false, std::sync::atomic::Ordering::SeqCst);
                            });
                        }
                        WorkerCmd::SyncHistory { threads } => {
                            use std::sync::atomic::Ordering;
                            if crate::history_sync::RUNNING.swap(true, Ordering::SeqCst) {
                                continue;
                            }
                            crate::history_sync::CANCEL.store(false, Ordering::Relaxed);
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                let uin = s
                                    .login
                                    .as_ref()
                                    .map(|l| l.uin.as_str())
                                    .unwrap_or_default()
                                    .to_string();
                                let total = threads.len();
                                let mut added = 0;
                                let mut errors = Vec::new();
                                let mut synced_threads = Vec::with_capacity(total);
                                for (i, (id, name, is_group)) in threads.into_iter().enumerate() {
                                    if crate::history_sync::CANCEL.load(Ordering::Relaxed) {
                                        break;
                                    }
                                    let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(format!(
                                        "Đang đồng bộ {}/{total} · {name}",
                                        i + 1
                                    )));
                                    ctx_clone.request_repaint();
                                    let mut t = Thread {
                                        id,
                                        name,
                                        preview: String::new(),
                                        time: String::new(),
                                        avatar: None,
                                        is_group,
                                        messages: Vec::new(),
                                        ..Default::default()
                                    };
                                    match crate::history_sync::sync_thread(&s, &mut t).await {
                                        Ok(n) => {
                                            added += n;
                                            if !t.messages.is_empty() {
                                                synced_threads.push(t);
                                            }
                                        }
                                        Err(e) => errors.push(format!("{}: {e}", t.name)),
                                    }
                                }
                                let db_path = crate::store::db_path_for_account(&uin);
                                let uin_cache = uin.clone();
                                if let Ok(updated_threads) = tokio::task::spawn_blocking(move || {
                                    let mut updated_threads = crate::chat::load_threads_cache_for(&uin_cache);
                                    crate::store::load_history_into_threads(
                                        &db_path,
                                        &mut updated_threads,
                                        crate::store::MessageStore::PRELOAD_MSGS,
                                    );
                                    fn group_digits(raw: &str) -> &str {
                                        let trimmed = raw.trim();
                                        if let Some(rest) = trimmed.strip_prefix("group_") {
                                            rest
                                        } else if (trimmed.starts_with('g')
                                            || trimmed.starts_with('G'))
                                            && trimmed.len() > 1
                                            && trimmed[1..].bytes().all(|b| b.is_ascii_digit())
                                        {
                                            &trimmed[1..]
                                        } else {
                                            trimmed
                                        }
                                    }
                                    let same_thread =
                                        |a: &crate::chat::Thread, b: &crate::chat::Thread| -> bool {
                                            if a.is_group != b.is_group {
                                                return false;
                                            }
                                            if a.is_group {
                                                let ka = group_digits(&a.id);
                                                let kb = group_digits(&b.id);
                                                !ka.is_empty() && ka == kb
                                            } else {
                                                a.id == b.id
                                            }
                                        };
                                    let mut reconciled: Vec<crate::chat::Thread> =
                                        Vec::with_capacity(
                                            updated_threads.len() + synced_threads.len(),
                                        );
                                    for t in updated_threads {
                                        if let Some(existing) =
                                            reconciled.iter_mut().find(|x| same_thread(x, &t))
                                        {
                                            let keep_incoming_id = existing.id.starts_with("group_")
                                                && !t.id.starts_with("group_");
                                            crate::chat::merge_thread_into(
                                                existing,
                                                t,
                                                keep_incoming_id,
                                            );
                                        } else {
                                            reconciled.push(t);
                                        }
                                    }
                                    for synced in synced_threads {
                                        if let Some(existing) =
                                            reconciled.iter_mut().find(|x| same_thread(x, &synced))
                                        {
                                            let adopt_synced_id = existing.id.starts_with("group_")
                                                && !synced.id.starts_with("group_");
                                            crate::chat::merge_thread_into(
                                                existing,
                                                synced,
                                                adopt_synced_id,
                                            );
                                        } else {
                                            reconciled.push(synced);
                                        }
                                    }
                                    let updated_threads = reconciled;
                                    crate::chat::save_threads_cache_for(&uin_cache, &updated_threads);
                                    updated_threads
                                })
                                .await
                                {
                                    if session_matches_active(&s) {
                                        let _ = gui_tx_clone.send(GuiEvent::ThreadsUpdated(updated_threads));
                                    }
                                }
                                if session_matches_active(&s) {
                                    let _ = gui_tx_clone.send(GuiEvent::SyncFinished {
                                        added,
                                        errors,
                                        cancelled: crate::history_sync::CANCEL.load(Ordering::Relaxed),
                                    });
                                    ctx_clone.request_repaint();
                                }
                                crate::history_sync::RUNNING.store(false, Ordering::SeqCst);
                            });
                        }
                        WorkerCmd::LoadGroupHistory {
                            group_id,
                            is_group,
                            have,
                            user_initiated,
                        } => {
                            let poll_epoch = crate::account_manager::account_epoch();
                            let admission_wipe_gen =
                                history_wipe_gen.load(std::sync::atomic::Ordering::SeqCst);
                            let inflight_key =
                                (poll_epoch, admission_wipe_gen, group_id.clone());
                            let initial_req = HistoryLoadRequest {
                                is_group,
                                have,
                                user_initiated,
                            };
                            let owner_id = history_load_seq
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            {
                                let mut map = history_load_inflight
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner());
                                if let Some(entry) = map.get_mut(&inflight_key) {
                                    if user_initiated {
                                        entry.followup_explicit = Some(initial_req);
                                    } else {
                                        entry.followup_refresh = Some(initial_req);
                                    }
                                    continue;
                                }
                                map.insert(
                                    inflight_key.clone(),
                                    HistoryLoadInflightEntry {
                                        owner_id,
                                        followup_explicit: None,
                                        followup_refresh: None,
                                    },
                                );
                            }
                            struct HistoryLoadInflightGuard {
                                map: std::sync::Arc<
                                    std::sync::Mutex<
                                        std::collections::HashMap<
                                            (u64, u64, String),
                                            HistoryLoadInflightEntry,
                                        >,
                                    >,
                                >,
                                key: (u64, u64, String),
                                owner_id: u64,
                            }
                            impl Drop for HistoryLoadInflightGuard {
                                fn drop(&mut self) {
                                    let mut map = self
                                        .map
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner());
                                    if map
                                        .get(&self.key)
                                        .is_some_and(|entry| entry.owner_id == self.owner_id)
                                    {
                                        map.remove(&self.key);
                                    }
                                }
                            }
                            let inflight_guard = HistoryLoadInflightGuard {
                                map: std::sync::Arc::clone(&history_load_inflight),
                                key: inflight_key.clone(),
                                owner_id,
                            };
                            let inflight_map_clone = std::sync::Arc::clone(&history_load_inflight);
                            let db_window_map_clone = std::sync::Arc::clone(&history_db_min_window);
                            let cloud_resume_map_clone =
                                std::sync::Arc::clone(&history_cloud_resume);
                            let pending_persist_map_clone =
                                std::sync::Arc::clone(&history_pending_persist);
                            let wipe_gen_clone = std::sync::Arc::clone(&history_wipe_gen);
                            let wipe_gate_clone = std::sync::Arc::clone(&history_wipe_gate);
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let _inflight_guard = inflight_guard;
                                let mut current_req = initial_req;
                                let mut delivered_count = current_req.have;
                                loop {
                                    let mut performed_open_refresh = false;
                                    let s = session_clone.lock().await.clone();
                                    let account_still_active = s.login.is_some()
                                        && session_matches_active(&s)
                                        && crate::account_manager::account_epoch() == poll_epoch
                                        && wipe_gen_clone.load(std::sync::atomic::Ordering::SeqCst)
                                            == admission_wipe_gen;
                                    if account_still_active {
                                        let is_send2me = s
                                            .login
                                            .as_ref()
                                            .map(|l| {
                                                !l.send2me_id.is_empty()
                                                    && l.send2me_id == group_id
                                            })
                                            .unwrap_or(false);
                                        let uin = s
                                            .login
                                            .as_ref()
                                            .map(|l| l.uin.clone())
                                            .unwrap_or_default();
                                        let db_path = crate::store::db_path_for_account(&uin);
                                        let min_window = db_window_map_clone
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner())
                                            .get(&inflight_key)
                                            .copied()
                                            .unwrap_or(0);
                                        let load_limit =
                                            crate::history_sync::compute_local_db_window(
                                                current_req.have,
                                                min_window,
                                            );
                                        let gid_db = group_id.clone();
                                        let db_path_read = db_path.clone();
                                        let req_is_group = current_req.is_group;
                                        let db_join = tokio::task::spawn_blocking(move || {
                                            let store =
                                                crate::store::MessageStore::open(&db_path_read)
                                                    .map_err(|e| e.to_string())?;
                                            store
                                                .hydrate_gui_thread_by_key(
                                                    &gid_db,
                                                    req_is_group && !is_send2me,
                                                    load_limit,
                                                )
                                                .map_err(|e| e.to_string())
                                        })
                                        .await;

                                        let mut join_failed = false;
                                        let (mut t, raw_db_rows, db_oldest, db_read_ok, local_db_err) =
                                            match db_join {
                                                Ok(Ok((thread, raw_rows, oldest))) => {
                                                    (thread, raw_rows, oldest, true, None)
                                                }
                                                Ok(Err(db_err)) => (
                                                    Thread {
                                                        id: group_id.clone(),
                                                        is_group: current_req.is_group
                                                            && !is_send2me,
                                                        ..Default::default()
                                                    },
                                                    0,
                                                    None,
                                                    false,
                                                    Some(db_err),
                                                ),
                                                Err(je) => {
                                                    join_failed = true;
                                                    let _wipe_lock = wipe_gate_clone
                                                        .lock()
                                                        .unwrap_or_else(|e| e.into_inner());
                                                    if session_matches_active(&s)
                                                        && crate::account_manager::account_epoch()
                                                            == poll_epoch
                                                        && wipe_gen_clone.load(
                                                            std::sync::atomic::Ordering::SeqCst,
                                                        ) == admission_wipe_gen
                                                    {
                                                        if current_req.user_initiated {
                                                            let _ = gui_tx_clone.send(
                                                                GuiEvent::HistoryStatusUpdate {
                                                                    text: format!(
                                                                        "⚠️ Không thể đọc lịch sử trên máy ({je}) — bấm lại để thử lại"
                                                                    ),
                                                                    account_uin: uin.clone(),
                                                                },
                                                            );
                                                        }
                                                        let _ = gui_tx_clone.send(
                                                            GuiEvent::HistoryLoadFinished {
                                                                thread_id: group_id.clone(),
                                                                account_uin: uin.clone(),
                                                                completed: false,
                                                            },
                                                        );
                                                        ctx_clone.request_repaint();
                                                    }
                                                    (
                                                        Thread::default(),
                                                        0,
                                                        None,
                                                        false,
                                                        Some(je.to_string()),
                                                    )
                                                }
                                            };

                                        if !join_failed {
                                            let pending_unsaved = pending_persist_map_clone
                                                .lock()
                                                .unwrap_or_else(|e| e.into_inner())
                                                .get(&inflight_key)
                                                .cloned();
                                            let has_pending_unsaved = pending_unsaved.is_some();
                                            if let Some(pending_t) = pending_unsaved {
                                                crate::chat::merge_thread_into(
                                                    &mut t, pending_t, false,
                                                );
                                            }
                                            let loaded_from_db = t.messages.len();
                                            let persisted_fp = |msgs: &[crate::chat::ChatMessage]| -> Vec<(String, String, String, String, String, i64, bool, String)> {
                                                msgs.iter()
                                                    .map(|m| {
                                                        let sm = crate::store::StoredMessage::from(m);
                                                        (
                                                            sm.msg_id,
                                                            sm.sender_id,
                                                            sm.sender_name,
                                                            sm.text,
                                                            sm.msg_type,
                                                            sm.ts,
                                                            sm.is_outgoing,
                                                            sm.raw_json,
                                                        )
                                                    })
                                                    .collect()
                                            };
                                            let before_remote_fp = persisted_fp(&t.messages);
                                            let mut api_error: Option<String> = None;
                                            let mut server_exhausted = false;
                                            let mut hit_page_cap_with_more = false;
                                            let mut ran_older_walk = false;
                                            let mut older_walk_changed = false;
                                            let mut pending_resume_checkpoint: Option<(String, bool)> =
                                                None;
                                            let is_cloud_backed =
                                                current_req.is_group || is_send2me;

                                            let cloud_open_refresh =
                                                is_cloud_backed && !current_req.user_initiated;
                                            if !is_cloud_backed
                                                && !current_req.user_initiated
                                                && db_read_ok
                                            {
                                                performed_open_refresh = true;
                                            }

                                            if loaded_from_db <= current_req.have
                                                || cloud_open_refresh
                                            {
                                                if !is_cloud_backed
                                                    && current_req.user_initiated
                                                    && loaded_from_db <= current_req.have
                                                {
                                                    let mut one_list = vec![t.clone()];
                                                    let mut any_ok = false;
                                                    let mut last_err: Option<String> = None;
                                                    match crate::chat::get_last_msgs(
                                                        &s,
                                                        std::slice::from_ref(&group_id),
                                                    )
                                                    .await
                                                    {
                                                        Ok(resp) => {
                                                            any_ok = true;
                                                            crate::chat::merge_previews(
                                                                &mut one_list,
                                                                &resp,
                                                            );
                                                        }
                                                        Err(e) => {
                                                            last_err = Some(e.to_string());
                                                        }
                                                    }
                                                    match crate::chat::get_last_msgs(&s, &[]).await
                                                    {
                                                        Ok(resp_all) => {
                                                            any_ok = true;
                                                            crate::chat::merge_previews(
                                                                &mut one_list,
                                                                &resp_all,
                                                            );
                                                        }
                                                        Err(e) => {
                                                            if last_err.is_none() {
                                                                last_err = Some(e.to_string());
                                                            }
                                                        }
                                                    }
                                                    if !any_ok {
                                                        api_error = last_err;
                                                    }
                                                    if let Some(updated) = one_list
                                                        .into_iter()
                                                        .find(|x| x.id == group_id)
                                                    {
                                                        t = updated;
                                                    }
                                                }
                                                if is_cloud_backed {
                                                    const MAX_CLOUD_PAGES: usize = 10;
                                                    let mut remaining_pages = MAX_CLOUD_PAGES;
                                                    let saved_resume = if wipe_gen_clone
                                                        .load(std::sync::atomic::Ordering::SeqCst)
                                                        == admission_wipe_gen
                                                    {
                                                        cloud_resume_map_clone
                                                            .lock()
                                                            .unwrap_or_else(|e| e.into_inner())
                                                            .get(&inflight_key)
                                                            .cloned()
                                                    } else {
                                                        None
                                                    };
                                                    let (mut cursor_id, mut is_old) =
                                                        if let Some((sc, sio)) = saved_resume {
                                                            (Some(sc), sio)
                                                        } else {
                                                            let cid = crate::history_sync::oldest_server_msg_id(
                                                                &t.messages,
                                                            )
                                                            .or_else(|| {
                                                                db_oldest.filter(|id| {
                                                                    crate::history_sync::is_server_msg_id(id)
                                                                })
                                                            });
                                                            (cid, false)
                                                        };
                                                    let had_local_cursor = cursor_id.is_some();
                                                    let mut can_walk_back = had_local_cursor
                                                        && loaded_from_db <= current_req.have;

                                                    if cursor_id.is_none() || cloud_open_refresh {
                                                        remaining_pages =
                                                            remaining_pages.saturating_sub(1);
                                                        match crate::chat::get_cloud_messages(
                                                            &s,
                                                            &group_id,
                                                            "9223372036854775808",
                                                            false,
                                                            50,
                                                        )
                                                        .await
                                                        {
                                                            Ok(cm_resp) => {
                                                                performed_open_refresh = true;
                                                                crate::chat::merge_group_history(
                                                                    &mut t, &cm_resp,
                                                                );
                                                                let (
                                                                    has_more,
                                                                    next_is_old,
                                                                    server_cursor,
                                                                ) = crate::chat::parse_cloud_page_meta(
                                                                    &cm_resp,
                                                                );
                                                                if !had_local_cursor {
                                                                    is_old = next_is_old;
                                                                    cursor_id =
                                                                        crate::history_sync::oldest_server_msg_id(
                                                                            &t.messages,
                                                                        )
                                                                        .or_else(|| {
                                                                            server_cursor.filter(|id| {
                                                                                crate::history_sync::is_server_msg_id(id)
                                                                            })
                                                                        });
                                                                    can_walk_back = has_more
                                                                        && cursor_id.is_some();
                                                                    if !has_more {
                                                                        server_exhausted = true;
                                                                    } else if cursor_id.is_none() {
                                                                        api_error = Some(
                                                                            "Con trỏ phân trang từ máy chủ không hợp lệ"
                                                                                .into(),
                                                                        );
                                                                    }
                                                                } else if !has_more
                                                                    && loaded_from_db == 0
                                                                {
                                                                    server_exhausted = true;
                                                                    can_walk_back = false;
                                                                } else if t.messages.len()
                                                                    > current_req.have
                                                                {
                                                                    can_walk_back = false;
                                                                }
                                                            }
                                                            Err(e)
                                                                if crate::chat::is_cloud_stop_retry(
                                                                    &e,
                                                                ) =>
                                                            {
                                                                performed_open_refresh = true;
                                                                if !had_local_cursor {
                                                                    server_exhausted = true;
                                                                }
                                                                can_walk_back = false;
                                                            }
                                                            Err(e) => {
                                                                api_error = Some(e.to_string());
                                                                can_walk_back = false;
                                                            }
                                                        }
                                                    }

                                                    if api_error.is_none()
                                                        && can_walk_back
                                                        && remaining_pages > 0
                                                    {
                                                        ran_older_walk = true;
                                                        let before_walk_fp =
                                                            persisted_fp(&t.messages);
                                                        let page_offset =
                                                            MAX_CLOUD_PAGES - remaining_pages;
                                                        let mut cursor = cursor_id.unwrap_or_else(
                                                            || "9223372036854775808".into(),
                                                        );
                                                        let mut walked_to_more = false;
                                                        for page in 1..=remaining_pages {
                                                            if !session_matches_active(&s)
                                                                || crate::account_manager::account_epoch()
                                                                    != poll_epoch
                                                                || wipe_gen_clone.load(
                                                                    std::sync::atomic::Ordering::SeqCst,
                                                                ) != admission_wipe_gen
                                                            {
                                                                walked_to_more = false;
                                                                break;
                                                            }
                                                            let prev_len = t.messages.len();
                                                            let cm_old =
                                                                match crate::chat::get_cloud_messages(
                                                                    &s,
                                                                    &group_id,
                                                                    &cursor,
                                                                    is_old,
                                                                    50,
                                                                )
                                                                .await
                                                                {
                                                                    Ok(resp) => resp,
                                                                    Err(e)
                                                                        if crate::chat::is_cloud_stop_retry(&e) =>
                                                                    {
                                                                        server_exhausted = true;
                                                                        walked_to_more = false;
                                                                        break;
                                                                    }
                                                                    Err(e) => {
                                                                        api_error =
                                                                            Some(e.to_string());
                                                                        walked_to_more = false;
                                                                        break;
                                                                    }
                                                                };
                                                            crate::chat::merge_group_history(
                                                                &mut t, &cm_old,
                                                            );
                                                            let new_len = t.messages.len();
                                                            {
                                                                let _wipe_lock = wipe_gate_clone
                                                                    .lock()
                                                                    .unwrap_or_else(|e| {
                                                                        e.into_inner()
                                                                    });
                                                                if session_matches_active(&s)
                                                                    && crate::account_manager::account_epoch()
                                                                        == poll_epoch
                                                                    && wipe_gen_clone.load(
                                                                        std::sync::atomic::Ordering::SeqCst,
                                                                    ) == admission_wipe_gen
                                                                {
                                                                    let display_page =
                                                                        page_offset + page;
                                                                    let _ = gui_tx_clone.send(
                                                                        GuiEvent::HistoryStatusUpdate {
                                                                            text: format!(
                                                                                "⏳ Đang đồng bộ lịch sử cũ (trang {display_page}/{MAX_CLOUD_PAGES} — {new_len} tin nhắn)…"
                                                                            ),
                                                                            account_uin: uin.clone(),
                                                                        },
                                                                    );
                                                                    ctx_clone.request_repaint();
                                                                }
                                                            }
                                                            let (
                                                                more_after,
                                                                next_is_old,
                                                                resp_cursor,
                                                            ) = crate::chat::parse_cloud_page_meta(
                                                                &cm_old,
                                                            );
                                                            let next_cursor = resp_cursor
                                                                .filter(|nc| {
                                                                    crate::history_sync::is_server_msg_id(nc)
                                                                        && nc != &cursor
                                                                })
                                                                .or_else(|| {
                                                                    crate::history_sync::oldest_server_msg_id(
                                                                        &t.messages,
                                                                    )
                                                                    .filter(|nc| nc != &cursor)
                                                                });
                                                            match crate::history_sync::next_cloud_page_action(
                                                                &cursor,
                                                                is_old,
                                                                prev_len,
                                                                new_len,
                                                                more_after,
                                                                next_is_old,
                                                                next_cursor,
                                                            ) {
                                                                crate::history_sync::CloudPageAction::SwitchToOldStorage => {
                                                                    is_old = true;
                                                                    walked_to_more = true;
                                                                }
                                                                crate::history_sync::CloudPageAction::Continue {
                                                                    next_cursor: nc,
                                                                    next_is_old: nio,
                                                                } => {
                                                                    cursor = nc;
                                                                    is_old = nio;
                                                                    walked_to_more = true;
                                                                }
                                                                crate::history_sync::CloudPageAction::Stalled => {
                                                                    api_error = Some(
                                                                        "Con trỏ phân trang từ máy chủ không tiến thêm"
                                                                            .into(),
                                                                    );
                                                                    walked_to_more = false;
                                                                    break;
                                                                }
                                                                crate::history_sync::CloudPageAction::Exhausted => {
                                                                    server_exhausted = true;
                                                                    walked_to_more = false;
                                                                    break;
                                                                }
                                                            }
                                                            tokio::time::sleep(
                                                                std::time::Duration::from_millis(
                                                                    150,
                                                                ),
                                                            )
                                                            .await;
                                                        }
                                                        older_walk_changed =
                                                            persisted_fp(&t.messages)
                                                                != before_walk_fp;
                                                        if walked_to_more {
                                                            hit_page_cap_with_more = true;
                                                            pending_resume_checkpoint =
                                                                Some((cursor, is_old));
                                                        }
                                                    }
                                                }
                                            }
                                            let mut metadata_resolved = false;
                                            if current_req.is_group
                                                && !is_send2me
                                                && (crate::chat::is_generic_thread_name(&t.name)
                                                    || t.avatar.as_deref().unwrap_or("").is_empty())
                                            {
                                                let before_name = t.name.clone();
                                                let before_avatar = t.avatar.clone();
                                                crate::chat::resolve_thread_names(
                                                    &s,
                                                    std::slice::from_mut(&mut t),
                                                )
                                                .await;
                                                metadata_resolved = t.name != before_name
                                                    || t.avatar != before_avatar;
                                            }
                                            let cnt = t.messages.len();
                                            let has_thread_payload =
                                                !t.messages.is_empty() || !t.name.is_empty();
                                            let remote_msgs_changed =
                                                persisted_fp(&t.messages) != before_remote_fp;
                                            let needs_persist = has_thread_payload
                                                && (remote_msgs_changed
                                                    || metadata_resolved
                                                    || has_pending_unsaved);
                                            if !db_read_ok && cnt <= current_req.have {
                                                api_error = api_error.or(local_db_err);
                                            }
                                            let mut persist_err: Option<String> = None;
                                            if needs_persist {
                                                let snapshot = t.clone();
                                                let db_path_write = db_path.clone();
                                                let wipe_gate_write =
                                                    std::sync::Arc::clone(&wipe_gate_clone);
                                                let wipe_gen_write =
                                                    std::sync::Arc::clone(&wipe_gen_clone);
                                                match tokio::task::spawn_blocking(move || {
                                                    let _wipe_lock = wipe_gate_write
                                                        .lock()
                                                        .unwrap_or_else(|e| e.into_inner());
                                                    if wipe_gen_write
                                                        .load(std::sync::atomic::Ordering::SeqCst)
                                                        != admission_wipe_gen
                                                    {
                                                        return Ok::<(), String>(());
                                                    }
                                                    let mut store =
                                                        crate::store::MessageStore::open(
                                                            &db_path_write,
                                                        )
                                                        .map_err(|e| e.to_string())?;
                                                    let mut snapshot = snapshot;
                                                    snapshot.id = store
                                                        .canonical_storage_thread_id(
                                                            &snapshot.id,
                                                            snapshot.is_group,
                                                        )
                                                        .map_err(|e| e.to_string())?;
                                                    crate::store::persist_received_messages(
                                                        &mut store,
                                                        std::slice::from_ref(&snapshot),
                                                    )
                                                    .map_err(|e| e.to_string())?;
                                                    Ok::<(), String>(())
                                                })
                                                .await
                                                {
                                                    Ok(Ok(())) => {}
                                                    Ok(Err(e)) => persist_err = Some(e),
                                                    Err(e) => persist_err = Some(e.to_string()),
                                                }
                                            }
                                            let _wipe_lock = wipe_gate_clone
                                                .lock()
                                                .unwrap_or_else(|e| e.into_inner());
                                            let wipe_still_unchanged = wipe_gen_clone
                                                .load(std::sync::atomic::Ordering::SeqCst)
                                                == admission_wipe_gen;
                                            if wipe_still_unchanged {
                                                if persist_err.is_some() {
                                                    let mut pending_map = pending_persist_map_clone
                                                        .lock()
                                                        .unwrap_or_else(|e| e.into_inner());
                                                    pending_map
                                                        .insert(inflight_key.clone(), t.clone());
                                                } else {
                                                    pending_persist_map_clone
                                                        .lock()
                                                        .unwrap_or_else(|e| e.into_inner())
                                                        .remove(&inflight_key);
                                                    {
                                                        let mut win_map = db_window_map_clone
                                                            .lock()
                                                            .unwrap_or_else(|e| e.into_inner());
                                                        if db_read_ok {
                                                            if let Some(next_win) =
                                                                crate::history_sync::next_escalated_db_window(
                                                                    load_limit,
                                                                    raw_db_rows,
                                                                    cnt,
                                                                    current_req.have,
                                                                )
                                                            {
                                                                win_map.insert(
                                                                    inflight_key.clone(),
                                                                    next_win,
                                                                );
                                                            } else {
                                                                win_map.remove(&inflight_key);
                                                            }
                                                        }
                                                    }
                                                    {
                                                        let mut resume_map = cloud_resume_map_clone
                                                            .lock()
                                                            .unwrap_or_else(|e| e.into_inner());
                                                        if let Some(cp) = pending_resume_checkpoint
                                                        {
                                                            resume_map
                                                                .insert(inflight_key.clone(), cp);
                                                        } else if server_exhausted
                                                            || (ran_older_walk
                                                                && older_walk_changed)
                                                        {
                                                            resume_map.remove(&inflight_key);
                                                        }
                                                    }
                                                }
                                                if session_matches_active(&s)
                                                    && crate::account_manager::account_epoch()
                                                        == poll_epoch
                                                {
                                                    if has_thread_payload {
                                                        delivered_count = delivered_count.max(cnt);
                                                        let _ = gui_tx_clone.send(
                                                            GuiEvent::HistoryThreadsLoaded {
                                                                threads: vec![t],
                                                                account_uin: uin.clone(),
                                                            },
                                                        );
                                                    }
                                                    let effective_raw_rows = if db_read_ok {
                                                        raw_db_rows
                                                    } else {
                                                        load_limit
                                                    };
                                                    let completed_ok = api_error.is_none()
                                                        && persist_err.is_none()
                                                        && db_read_ok
                                                        && !(hit_page_cap_with_more
                                                            && cnt <= current_req.have);
                                                    if let Some(err) = persist_err {
                                                        let _ = gui_tx_clone.send(
                                                            GuiEvent::HistoryStatusUpdate {
                                                                text: format!(
                                                                    "⚠️ Không thể lưu lịch sử vào máy ({err}) — bấm lại để thử lại"
                                                                ),
                                                                account_uin: uin.clone(),
                                                            },
                                                        );
                                                    } else if hit_page_cap_with_more
                                                        && cnt <= current_req.have
                                                        && api_error.is_none()
                                                    {
                                                        let _ = gui_tx_clone.send(
                                                            GuiEvent::HistoryStatusUpdate {
                                                                text: "⏳ Vẫn còn tin nhắn cũ hơn phía sau — bấm 'Tải thêm' để tiếp tục quét"
                                                                    .into(),
                                                                account_uin: uin.clone(),
                                                            },
                                                        );
                                                    } else {
                                                        match crate::history_sync::decide_history_load_outcome(
                                                            is_cloud_backed,
                                                            current_req.user_initiated,
                                                            current_req.have,
                                                            cnt,
                                                            effective_raw_rows,
                                                            load_limit,
                                                            server_exhausted,
                                                            api_error.is_some(),
                                                        ) {
                                                            crate::history_sync::HistoryLoadOutcome::LoadedMore {
                                                                added,
                                                            } => {
                                                                let _ = gui_tx_clone.send(
                                                                    GuiEvent::HistoryStatusUpdate {
                                                                        text: format!(
                                                                            "✅ Đã tải thêm {added} tin nhắn cũ ({cnt} tin trong hội thoại)"
                                                                        ),
                                                                        account_uin: uin.clone(),
                                                                    },
                                                                );
                                                            }
                                                            crate::history_sync::HistoryLoadOutcome::TransientError => {
                                                                if let Some(err) = api_error {
                                                                    let _ = gui_tx_clone.send(
                                                                        GuiEvent::HistoryStatusUpdate {
                                                                            text: format!(
                                                                                "⚠️ Không thể tải thêm tin nhắn cũ ({err}) — bấm lại để thử lại"
                                                                            ),
                                                                            account_uin: uin.clone(),
                                                                        },
                                                                    );
                                                                }
                                                            }
                                                            crate::history_sync::HistoryLoadOutcome::ReachedStart => {
                                                                let _ = gui_tx_clone.send(
                                                                    GuiEvent::HistoryReachedStart {
                                                                        thread_id: group_id.clone(),
                                                                        account_uin: uin.clone(),
                                                                    },
                                                                );
                                                            }
                                                            crate::history_sync::HistoryLoadOutcome::DirectChatLocalExhausted => {
                                                                let _ = gui_tx_clone.send(
                                                                    GuiEvent::HistoryStatusUpdate {
                                                                        text: "ℹ️ Đã hiển thị toàn bộ tin nhắn 1-1 đã lưu trên máy. Dùng 'Đồng bộ tin nhắn từ điện thoại' trong Cài đặt để lấy thêm tin cũ."
                                                                            .into(),
                                                                        account_uin: uin.clone(),
                                                                    },
                                                                );
                                                            }
                                                            crate::history_sync::HistoryLoadOutcome::Silent => {}
                                                        }
                                                    }
                                                    let _ = gui_tx_clone.send(
                                                        GuiEvent::HistoryLoadFinished {
                                                            thread_id: group_id.clone(),
                                                            account_uin: uin,
                                                            completed: completed_ok,
                                                        },
                                                    );
                                                    ctx_clone.request_repaint();
                                                }
                                            }
                                        }
                                    }
                                    // Atomic handoff: pop same-generation follow-up or remove entry under one lock.
                                    let next_req = {
                                        let mut map = inflight_map_clone
                                            .lock()
                                            .unwrap_or_else(|e| e.into_inner());
                                        let same_gen = crate::account_manager::account_epoch()
                                            == poll_epoch
                                            && wipe_gen_clone
                                                .load(std::sync::atomic::Ordering::SeqCst)
                                                == admission_wipe_gen;
                                        let followup = if same_gen {
                                            map.get_mut(&inflight_key)
                                                .filter(|e| e.owner_id == owner_id)
                                                .and_then(|entry| {
                                                    if performed_open_refresh {
                                                        entry.followup_refresh = None;
                                                    }
                                                    entry
                                                        .followup_explicit
                                                        .take()
                                                        .or_else(|| entry.followup_refresh.take())
                                                })
                                        } else {
                                            None
                                        };
                                        if followup.is_none()
                                            && map
                                                .get(&inflight_key)
                                                .is_some_and(|e| e.owner_id == owner_id)
                                        {
                                            map.remove(&inflight_key);
                                        }
                                        followup
                                    };
                                    match next_req {
                                        Some(mut req) => {
                                            req.have = req.have.max(delivered_count);
                                            current_req = req;
                                        }
                                        None => break,
                                    }
                                }
                            });
                        }
                        WorkerCmd::SendMessage {
                            to_id,
                            text,
                            is_group,
                        } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                let client_id = crate::chat::next_client_message_id();
                                if let Some(found_url) = crate::chat::extract_first_url(&text) {
                                    let meta = crate::chat::parse_link_metadata(&s, &found_url)
                                        .await
                                        .unwrap_or_else(|_| crate::chat::LinkMetadata {
                                            url: found_url.clone(),
                                            title: found_url.clone(),
                                            desc: String::new(),
                                            thumb: String::new(),
                                            src: "Liên kết".into(),
                                        });
                                    let _ =
                                        gui_tx_clone.send(GuiEvent::LinkPreviewReady(meta.clone()));
                                    match crate::chat::send_link_message_with_client_id(
                                        &s, &to_id, &text, &meta, is_group, client_id)
                                    .await
                                    {
                                        Ok(resp) => {
                                            let msg_id = extract_msg_id(&resp);
                                            let now = crate::ui::clock();
                                            let final_id = if msg_id.is_empty() {
                                                format!("out_{client_id}")
                                            } else {
                                                msg_id
                                            };
                                            let msg = ChatMessage {
                                                id: final_id,
                                                client_message_id: client_id.to_string(),
                                                sender: "Tôi".into(),
                                                text,
                                                time: now,
                                                is_outgoing: true,
                                                ts: (crate::login::unix_now() * 1000) as i64,
                                                delivery: crate::message_model::DeliveryState::ServerAccepted,
                                                link_url: Some(meta.url),
                                                link_title: if meta.title.is_empty() {
                                                    None
                                                } else {
                                                    Some(meta.title)
                                                },
                                                link_desc: if meta.desc.is_empty() {
                                                    None
                                                } else {
                                                    Some(meta.desc)
                                                },
                                                link_thumb: if meta.thumb.is_empty() {
                                                    None
                                                } else {
                                                    Some(meta.thumb)
                                                },
                                                link_src: if meta.src.is_empty() {
                                                    None
                                                } else {
                                                    Some(meta.src)
                                                },
                                                ..Default::default()
                                            };
                                            let _ = gui_tx_clone.send(GuiEvent::AttachmentSent {
                                                thread_id: to_id,
                                                msg,
                                            });
                                            ctx_clone.request_repaint();
                                            return;
                                        }
                                        Err(e) => {
                                            let err_s = e.to_string();
                                            crate::logger::log_error("gui::send_link", &err_s);
                                            let _ = gui_tx_clone.send(GuiEvent::SendFailed {
                                                thread_id: to_id,
                                                text,
                                                error: err_s,
                                            });
                                            ctx_clone.request_repaint();
                                            return;
                                        }
                                    }
                                }

                                let res = if is_group {
                                    crate::chat::send_group_message_with_client_id(&s, &to_id, &text, client_id).await
                                } else {
                                    crate::chat::send_message_with_client_id(&s, &to_id, &text, client_id).await
                                };
                                match res {
                                    Ok(resp) => {
                                        let msg_id = extract_msg_id(&resp);
                                        let _ = gui_tx_clone.send(GuiEvent::MessageSent {
                                            client_message_id: client_id.to_string(),
                                            thread_id: to_id,
                                            text,
                                            msg_id,
                                        });
                                        ctx_clone.request_repaint();
                                    }
                                    Err(e) => {
                                        let err_s = e.to_string();
                                        crate::logger::log_error("gui::send_message", &err_s);
                                        let _ = gui_tx_clone.send(GuiEvent::SendFailed {
                                            thread_id: to_id,
                                            text,
                                            error: err_s.clone(),
                                        });
                                        if crate::session::SessionStatus::from_error(&e)
                                            == crate::session::SessionStatus::Expired
                                        {
                                            if !QR_LOGIN_ACTIVE.load(std::sync::atomic::Ordering::SeqCst)
                                                && session_matches_active(&s)
                                            {
                                                let had_login = {
                                                    let mut sl = session_clone.lock().await;
                                                    if sl.login.is_none() {
                                                        false
                                                    } else {
                                                        sl.mark_expired();
                                                        let _ = sl.save_to_file("session.json");
                                                        sl.logout();
                                                        true
                                                    }
                                                };
                                                if had_login
                                                    && !QR_LOGIN_ACTIVE.swap(true, std::sync::atomic::Ordering::SeqCst)
                                                {
                                                    let _ = gui_tx_clone.send(GuiEvent::SessionExpired(
                                                        "Không thể gửi vì phiên zpw_sek đã hết hạn".into(),
                                                    ));
                                                    if let Some(tx) = WORKER_TX.get() {
                                                        let _ = tx.send(WorkerCmd::RequestQr);
                                                    }
                                                }
                                            }
                                        }
                                        ctx_clone.request_repaint();
                                    }
                                }
                            });
                        }
                        WorkerCmd::SendQuote {
                            to_id,
                            text,
                            quoted,
                            is_group,
                        } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                let client_id = crate::chat::next_client_message_id();
                                match crate::chat::send_quote_message_with_client_id(
                                    &s, &to_id, &text, &quoted, is_group, client_id)
                                .await
                                {
                                    Ok(resp) => {
                                        let _ = gui_tx_clone.send(GuiEvent::QuoteSent {
                                            client_message_id: client_id.to_string(),
                                            thread_id: to_id,
                                            text,
                                            msg_id: extract_msg_id(&resp),
                                            quoted,
                                        });
                                    }
                                    Err(e) => {
                                        let err_s = e.to_string();
                                        crate::logger::log_error("gui::send_quote", &err_s);
                                        let _ = gui_tx_clone.send(GuiEvent::SendFailed {
                                            thread_id: to_id,
                                            text,
                                            error: err_s,
                                        });
                                    }
                                }
                                ctx_clone.request_repaint();
                            });
                        }
                        WorkerCmd::Forward {
                            target_id,
                            target_is_group,
                            msg,
                            target_name,
                        } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                let client_id = crate::chat::next_client_message_id();
                                let res = crate::chat::forward_message_with_client_id(
                                    &s,
                                    &target_id,
                                    target_is_group,
                                    &msg, client_id)
                                .await;
                                match res {
                                    Ok(resp) if resp_error_code(&resp).is_none() => {
                                        let msg_id = extract_msg_id(&resp);
                                        if let Some(sid) = msg.sticker_id.filter(|v| *v > 0) {
                                            let _ = gui_tx_clone.send(GuiEvent::StickerSent {
                                                client_message_id: client_id.to_string(),
                                                thread_id: target_id.clone(),
                                                msg_id,
                                                sticker_id: sid,
                                                cate_id: msg.sticker_cate_id.unwrap_or(0),
                                                sticker_type: msg.sticker_type.unwrap_or(7),
                                            });
                                        } else if msg.link_url.is_some() {
                                            let clean_text = if let Some(stripped) = msg.text.strip_prefix("[Đã thu hồi] ") {
                                                stripped
                                            } else {
                                                &msg.text
                                            };
                                            let out_msg = ChatMessage {
                                                id: if msg_id.is_empty() { format!("out_{client_id}") } else { msg_id },
                                                client_message_id: client_id.to_string(),
                                                sender: "Tôi".into(),
                                                text: clean_text.to_string(),
                                                time: crate::ui::clock(),
                                                is_outgoing: true,
                                                ts: (crate::login::unix_now() * 1000) as i64,
                                                delivery: crate::message_model::DeliveryState::ServerAccepted,
                                                link_url: msg.link_url.clone(),
                                                link_thumb: msg.link_thumb.clone(),
                                                link_src: msg.link_src.clone(),
                                                ..Default::default()
                                            };
                                            let _ = gui_tx_clone.send(GuiEvent::AttachmentSent {
                                                thread_id: target_id.clone(),
                                                msg: out_msg,
                                            });
                                        } else {
                                            let clean_text = if let Some(stripped) = msg.text.strip_prefix("[Đã thu hồi] ") {
                                                stripped
                                            } else {
                                                &msg.text
                                            };
                                            let _ = gui_tx_clone.send(GuiEvent::MessageSent {
                                                client_message_id: client_id.to_string(),
                                                thread_id: target_id.clone(),
                                                text: clean_text.to_string(),
                                                msg_id,
                                            });
                                        }
                                        let _ = gui_tx_clone.send(GuiEvent::ForwardFinished {
                                            target_name: target_name.clone(),
                                            error: None,
                                        });
                                    }
                                    Ok(resp) => {
                                        let err_s = format!(
                                            "server error {}",
                                            resp_error_code(&resp).unwrap_or(0)
                                        );
                                        crate::logger::log_error("gui::forward", &err_s);
                                        let _ = gui_tx_clone.send(GuiEvent::ForwardFinished {
                                            target_name,
                                            error: Some(err_s),
                                        });
                                    }
                                    Err(e) => {
                                        let err_s = e.to_string();
                                        crate::logger::log_error("gui::forward", &err_s);
                                        let _ = gui_tx_clone.send(GuiEvent::ForwardFinished {
                                            target_name,
                                            error: Some(err_s),
                                        });
                                    }
                                }
                                ctx_clone.request_repaint();
                            });
                        }
                        WorkerCmd::React {
                            to_id,
                            is_group,
                            msg,
                            reaction,
                        } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                let res = crate::chat::send_reaction(
                                    &s, &to_id, is_group, &msg, &reaction,
                                )
                                .await;
                                match res {
                                    Ok(resp) if resp_error_code(&resp).is_none() => {
                                        let _ = gui_tx_clone.send(GuiEvent::Reacted {
                                            thread_id: to_id,
                                            msg_id: msg.id.clone(),
                                            ts: msg.ts,
                                            reaction,
                                        });
                                    }
                                    Ok(resp) => {
                                        let err_s = format!(
                                            "server error {}",
                                            resp_error_code(&resp).unwrap_or(0)
                                        );
                                        crate::logger::log_error("gui::react", &err_s);
                                        let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(format!(
                                            "Thả cảm xúc thất bại: {err_s}"
                                        )));
                                    }
                                    Err(e) => {
                                        crate::logger::log_error("gui::react", &e.to_string());
                                        let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(format!(
                                            "Thả cảm xúc thất bại: {e}"
                                        )));
                                    }
                                }
                                ctx_clone.request_repaint();
                            });
                        }
                        WorkerCmd::DeleteForMe {
                            to_id,
                            is_group,
                            msg,
                        } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                let is_restored = msg.is_restored();
                                let restored_without_server_id =
                                    is_restored && msg.action_message_id().is_err();
                                let local_only = if is_restored {
                                    restored_without_server_id
                                } else {
                                    msg.id.is_empty()
                                        || msg.id.starts_with("out_")
                                        || msg.id.starts_with("local_")
                                };
                                if restored_without_server_id && !session_matches_active(&s) {
                                    return;
                                }
                                let res: anyhow::Result<serde_json::Value> = if local_only {
                                    Ok(serde_json::json!({}))
                                } else {
                                    crate::chat::delete_message_for_me(&s, &to_id, is_group, &msg)
                                        .await
                                };
                                match res {
                                    Ok(resp) if resp_error_code(&resp).is_none() => {
                                        let uin = s.login.as_ref().map(|l| l.uin.as_str()).unwrap_or_default();
                                        let db_path = crate::store::db_path_for_account(uin);
                                        let (tid, mid, ts) =
                                            (to_id.clone(), msg.storage_message_id().to_owned(), msg.ts);
                                        let deleted = tokio::task::spawn_blocking(move || {
                                            anyhow::ensure!(
                                                !restored_without_server_id || !mid.trim().is_empty(),
                                                "Thiếu mã cục bộ của tin nhắn đã khôi phục"
                                            );
                                            let mut store = crate::store::MessageStore::open(&db_path)?;
                                            store.delete_message(&tid, &mid, ts)
                                        })
                                        .await;
                                        if session_matches_active(&s) {
                                            let event = if restored_without_server_id && !matches!(deleted, Ok(Ok(()))) {
                                                GuiEvent::StatusUpdate("Không thể xóa tin nhắn đã khôi phục khỏi dữ liệu cục bộ".into())
                                            } else {
                                                GuiEvent::MessageDeleted {
                                                    thread_id: to_id,
                                                    msg_id: if restored_without_server_id || msg.id.is_empty() {
                                                        msg.storage_message_id().to_owned()
                                                    } else {
                                                        msg.id
                                                    },
                                                    ts: msg.ts,
                                                }
                                            };
                                            let _ = gui_tx_clone.send(event);
                                        }
                                    }
                                    Ok(resp) => {
                                        let err_s = format!(
                                            "server error {}",
                                            resp_error_code(&resp).unwrap_or(0)
                                        );
                                        crate::logger::log_error("gui::delete", &err_s);
                                        let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(format!(
                                            "Xóa tin nhắn thất bại: {err_s}"
                                        )));
                                    }
                                    Err(e) => {
                                        crate::logger::log_error("gui::delete", &e.to_string());
                                        let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(format!(
                                            "Xóa tin nhắn thất bại: {e}"
                                        )));
                                    }
                                }
                                ctx_clone.request_repaint();
                            });
                        }
                        WorkerCmd::RecallMessage {
                            to_id,
                            is_group,
                            msg,
                        } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                let local_only = !msg.is_restored()
                                    && (msg.id.is_empty()
                                        || msg.id.starts_with("out_")
                                        || msg.id.starts_with("local_"));
                                if local_only {
                                    let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(
                                        "Không thể thu hồi: tin nhắn chưa có mã máy chủ, vui lòng thử lại sau vài giây"
                                            .into(),
                                    ));
                                    ctx_clone.request_repaint();
                                    return;
                                }
                                match crate::chat::recall_message(&s, &to_id, is_group, &msg).await
                                {
                                    Ok(resp) if resp_error_code(&resp).is_none() => {
                                        if msg.is_outgoing {
                                            let uin = s.login.as_ref().map(|l| l.uin.as_str()).unwrap_or_default();
                                            let db_path = crate::store::db_path_for_account(uin);
                                            let (tid, mid, ts) =
                                                (to_id.clone(), msg.storage_message_id().to_owned(), msg.ts);
                                            let _ = tokio::task::spawn_blocking(move || {
                                                if let Ok(mut store) = crate::store::MessageStore::open(&db_path) {
                                                    let _ = store.mark_outgoing_recalled(&tid, &mid, ts);
                                                }
                                            }).await;
                                        }
                                        if !session_matches_active(&s) {
                                            return;
                                        }
                                        let _ = gui_tx_clone.send(GuiEvent::MessageRecalled {
                                            thread_id: to_id,
                                            msg_id: if msg.id.is_empty() { msg.storage_message_id().to_owned() } else { msg.id },
                                            ts: msg.ts,
                                        });
                                    }
                                    Ok(resp) => {
                                        let err_s = format!(
                                            "server error {}",
                                            resp_error_code(&resp).unwrap_or(-1)
                                        );
                                        crate::logger::log_error("gui::recall", &err_s);
                                        let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(format!(
                                            "Thu hồi thất bại trên máy chủ: {err_s}"
                                        )));
                                    }
                                    Err(e) => {
                                        let err_s = e.to_string();
                                        crate::logger::log_error("gui::recall", &err_s);
                                        let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(format!(
                                            "Thu hồi thất bại trên máy chủ: {err_s}"
                                        )));
                                    }
                                }
                                ctx_clone.request_repaint();
                            });
                        }
                        WorkerCmd::EditMessageCommit {
                            to_id,
                            is_group,
                            old_msg,
                            new_text,
                        } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                let old_id = old_msg.id.clone();
                                let old_text = old_msg.text.clone();
                                // 1. Recall tin cũ (local-only thì bỏ qua gọi mạng).
                                let local_only = old_id.is_empty()
                                    || old_id.starts_with("out_")
                                    || old_id.starts_with("local_");
                                if !local_only {
                                    let _ =
                                        crate::chat::recall_message(&s, &to_id, is_group, &old_msg)
                                            .await;
                                }
                                let client_id = crate::chat::next_client_message_id();
                                let res = if is_group {
                                    crate::chat::send_group_message_with_client_id(
                                        &s, &to_id, &new_text, client_id,
                                    )
                                    .await
                                } else {
                                    crate::chat::send_message_with_client_id(
                                        &s, &to_id, &new_text, client_id,
                                    )
                                    .await
                                };
                                match res {
                                    Ok(resp) if resp_error_code(&resp).is_none() => {
                                        let msg_id = extract_msg_id(&resp);
                                        let final_id = if msg_id.is_empty() {
                                            format!("out_{client_id}")
                                        } else {
                                            msg_id
                                        };
                                        let _ = gui_tx_clone.send(GuiEvent::MessageEdited {
                                            thread_id: to_id,
                                            old_msg_id: old_id,
                                            old_text,
                                            new_text,
                                            new_msg_id: final_id,
                                            new_ts: (crate::login::unix_now() * 1000) as i64,
                                        });
                                    }
                                    Ok(resp) => {
                                        let err_s = format!(
                                            "server error {}",
                                            resp_error_code(&resp).unwrap_or(0)
                                        );
                                        crate::logger::log_error("gui::edit", &err_s);
                                        let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(format!(
                                            "Sửa tin nhắn thất bại: {err_s}"
                                        )));
                                    }
                                    Err(e) => {
                                        crate::logger::log_error("gui::edit", &e.to_string());
                                        let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(format!(
                                            "Sửa tin nhắn thất bại: {e}"
                                        )));
                                    }
                                }
                                ctx_clone.request_repaint();
                            });
                        }
                        WorkerCmd::SendSticker {
                            to_id,
                            sticker_id,
                            cate_id,
                            sticker_type,
                            is_group,
                        } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            if cate_id == AMI_FAT_CAT_CATE_ID {
                                if let Some((_lbl, png_bytes, gif_bytes)) =
                                    get_ami_fat_cat_gif(sticker_id)
                                {
                                    tokio::spawn(async move {
                                        let idx = sticker_id.saturating_sub(999000);
                                        let gif_path =
                                            crate::account_manager::ensure_media_cache_dir()
                                                .join(format!("ami_fat_cat_{idx:02}.gif"));
                                        if !gif_path.exists() {
                                            let _ = std::fs::write(&gif_path, gif_bytes);
                                        }
                                        let key = format!("stk_{cate_id}_{sticker_id}");
                                        if let Ok(dyn_img) = image::load_from_memory(png_bytes) {
                                            let rgba = dyn_img.to_rgba8();
                                            let size =
                                                [rgba.width() as usize, rgba.height() as usize];
                                            let pixels = rgba.as_flat_samples();
                                            let color_img =
                                                egui::ColorImage::from_rgba_unmultiplied(
                                                    size,
                                                    pixels.as_slice(),
                                                );
                                            let _ = gui_tx_clone
                                                .send(GuiEvent::StickerImageReady {
                                                    key,
                                                    image: color_img,
                                                });
                                        }
                                        let s = session_clone.lock().await.clone();
                                        let client_id = crate::chat::next_client_message_id();
                                        let ami_tag = format!("#ami_fat_cat_{idx:02}");
                                        match crate::chat::send_attachment(
                                            &s, &to_id, is_group, &gif_path, &ami_tag,
                                        )
                                        .await
                                        {
                                            Ok((_resp, cm)) => {
                                                let _ = gui_tx_clone.send(GuiEvent::StickerSent {
                                                    client_message_id: cm.client_message_id,
                                                    thread_id: to_id,
                                                    msg_id: cm.id,
                                                    sticker_id,
                                                    cate_id,
                                                    sticker_type,
                                                });
                                            }
                                            Err(e) => {
                                                let err_s = e.to_string();
                                                crate::logger::log_error(
                                                    "gui::send_ami_sticker",
                                                    &err_s,
                                                );
                                                let _ = gui_tx_clone.send(GuiEvent::StickerSent {
                                                    client_message_id: client_id.to_string(),
                                                    thread_id: to_id,
                                                    msg_id: format!("out_{client_id}"),
                                                    sticker_id,
                                                    cate_id,
                                                    sticker_type,
                                                });
                                            }
                                        }
                                        ctx_clone.request_repaint();
                                    });
                                    continue;
                                }
                            }
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                let client_id = crate::chat::next_client_message_id();
                                let res = crate::chat::send_sticker_with_client_id(
                                    &s,
                                    &to_id,
                                    sticker_id,
                                    cate_id,
                                    sticker_type,
                                    is_group, client_id)
                                .await;
                                match res {
                                    Ok(resp) => {
                                        let msg_id = resp
                                            .get("data")
                                            .and_then(|d| d.get("msgId"))
                                            .and_then(|v| match v {
                                                serde_json::Value::String(s) => Some(s.clone()),
                                                serde_json::Value::Number(n) => Some(n.to_string()),
                                                _ => None,
                                            })
                                            .unwrap_or_default();
                                        let _ = gui_tx_clone.send(GuiEvent::StickerSent {
                                            client_message_id: client_id.to_string(),
                                            thread_id: to_id,
                                            msg_id,
                                            sticker_id,
                                            cate_id,
                                            sticker_type,
                                        });
                                        ctx_clone.request_repaint();
                                    }
                                    Err(e) => {
                                        let err_s = e.to_string();
                                        crate::logger::log_error("gui::send_sticker", &err_s);
                                        let _ = gui_tx_clone.send(GuiEvent::SendFailed {
                                            thread_id: to_id,
                                            text: String::new(),
                                            error: err_s.clone(),
                                        });
                                        if crate::session::SessionStatus::from_error(&e)
                                            == crate::session::SessionStatus::Expired
                                        {
                                            if !QR_LOGIN_ACTIVE.load(std::sync::atomic::Ordering::SeqCst)
                                                && session_matches_active(&s)
                                            {
                                                let had_login = {
                                                    let mut sl = session_clone.lock().await;
                                                    if sl.login.is_none() {
                                                        false
                                                    } else {
                                                        sl.mark_expired();
                                                        let _ = sl.save_to_file("session.json");
                                                        sl.logout();
                                                        true
                                                    }
                                                };
                                                if had_login
                                                    && !QR_LOGIN_ACTIVE.swap(true, std::sync::atomic::Ordering::SeqCst)
                                                {
                                                    let _ = gui_tx_clone.send(GuiEvent::SessionExpired(
                                                        "Không thể gửi nhãn dán vì phiên zpw_sek đã hết hạn"
                                                            .into(),
                                                    ));
                                                    if let Some(tx) = WORKER_TX.get() {
                                                        let _ = tx.send(WorkerCmd::RequestQr);
                                                    }
                                                }
                                            }
                                        }
                                        ctx_clone.request_repaint();
                                    }
                                }
                            });
                        }
                        WorkerCmd::FetchZInstantCard {
                            msg_id,
                            url,
                            base_card,
                        } => {
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let fetched = if crate::chat::is_allowed_zinstant_url(&url) {
                                    fetch_and_parse_zinstant_card(&url, &base_card).await
                                } else {
                                    None
                                };
                                if let Some(card) = fetched {
                                    let uin = crate::account_manager::active_uin();
                                    let db_path = crate::store::db_path_for_account(&uin);
                                    let msg_id_db = msg_id.clone();
                                    let card_db = card.clone();
                                    let _ = tokio::task::spawn_blocking(move || {
                                        if let Ok(store) = crate::store::MessageStore::open(&db_path) {
                                            let _ = store.update_message_oa_card(&msg_id_db, &card_db);
                                        }
                                    })
                                    .await;
                                    let _ = gui_tx_clone.send(GuiEvent::ZInstantCardLoaded {
                                        msg_id,
                                        card,
                                    });
                                } else {
                                    let _ = gui_tx_clone.send(GuiEvent::StickerImageFailed {
                                        key: format!("zinst_{msg_id}"),
                                        permanent: false,
                                    });
                                }
                                ctx_clone.request_repaint();
                            });
                        }
                        WorkerCmd::FetchBackupImage { scope, key, media_id } => {
                            let tx = gui_tx.clone();
                            let ctx = egui_ctx.clone();
                            let admission = backup_image_sem.clone();
                            tokio::spawn(async move {
                                let result = if !scope.is_current() {
                                    Err(BackupImageError::Stale)
                                } else if let Ok(permit) = admission.acquire_owned().await {
                                    let task_scope = scope.clone();
                                    let max_dim = ctx.input(|i| i.max_texture_side)
                                        .min(target_decode_max_dim(&key) as usize) as u32;
                                    tokio::task::spawn_blocking(move || {
                                        if !task_scope.is_current() {
                                            return Err(BackupImageError::Stale);
                                        }
                                        let image = load_backup_image(&task_scope.account_id, &media_id, max_dim)?;
                                        Ok((image, permit))
                                    }).await.unwrap_or(Err(BackupImageError::Transient))
                                } else {
                                    Err(BackupImageError::Transient)
                                };
                                let _ = tx.send(GuiEvent::BackupImageFetched { scope, key, result });
                                ctx.request_repaint();
                            });
                        }
                        WorkerCmd::FetchStickerImage { key, url } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            let decode_sem = media_decode_sem.clone();
                            let fetch_sem = media_fetch_sem.clone();
                            if key.starts_with("stk_99901_") {
                                if let Some(sid) = key
                                    .strip_prefix("stk_99901_")
                                    .and_then(|s| s.parse::<u64>().ok())
                                {
                                    if let Some((_lbl, png_bytes, _gif)) = get_ami_fat_cat_gif(sid)
                                    {
                                        if let Ok(dyn_img) = image::load_from_memory(png_bytes) {
                                            let rgba = dyn_img.to_rgba8();
                                            let size =
                                                [rgba.width() as usize, rgba.height() as usize];
                                            let pixels = rgba.as_flat_samples();
                                            let color_img =
                                                egui::ColorImage::from_rgba_unmultiplied(
                                                    size,
                                                    pixels.as_slice(),
                                                );
                                            let _ = gui_tx.send(GuiEvent::StickerImageReady {
                                                key,
                                                image: color_img,
                                            });
                                            egui_ctx.request_repaint();
                                        }
                                        continue;
                                    }
                                }
                            }
                            tokio::spawn(async move {
                                let cache_dir = if key.starts_with("hd_") {
                                    crate::storage_manager::ensure_media_category_dir(
                                        &crate::account_manager::active_uin(),
                                        crate::storage_manager::MediaCategory::Photos,
                                    )
                                } else {
                                    crate::account_manager::ensure_media_cache_dir()
                                };
                                let cache_path = cache_dir.join(format!("{key}.png"));

                                let (bytes_opt, from_network, permanent_fail, decode_hint) =
                                    if let Ok(disk_bytes) = std::fs::read(&cache_path) {
                                        (Some(disk_bytes), false, false, url.clone())
                                    } else if !url.starts_with("http://")
                                        && !url.starts_with("https://")
                                    {
                                        let file_path = url.strip_prefix("local://").unwrap_or(&url);
                                        (std::fs::read(file_path).ok(), false, false, url.clone())
                                    } else {
                                        let Ok(_fetch_permit) = fetch_sem.acquire_owned().await else {
                                            return;
                                        };
                                        let client = { session_clone.lock().await.clone().http };
                                        let fetch_url = crate::store::jxl_to_jpg_url(&url);
                                        let photo_preview = key.starts_with("thumb_");
                                        let log_response = |status: reqwest::StatusCode| {
                                            if photo_preview {
                                                crate::logger::log_sync(&format!(
                                                    "image preview request failed: HTTP {}",
                                                    status.as_u16()
                                                ));
                                            }
                                        };
                                        let mut permanent = false;
                                        let mut hint = fetch_url.clone();
                                        let mut body = match client
                                            .get(&fetch_url)
                                            .timeout(std::time::Duration::from_secs(12))
                                            .header("Accept", "image/avif,image/webp,image/apng,image/*,*/*;q=0.8")
                                            .header("Referer", "https://chat.zalo.me/")
                                            .send()
                                            .await
                                        {
                                            Ok(resp) if resp.status().is_success() => {
                                                resp.bytes().await.ok()
                                            }
                                            Ok(resp) => {
                                                log_response(resp.status());
                                                if matches!(resp.status().as_u16(), 403 | 404 | 410) {
                                                    permanent = true;
                                                }
                                                None
                                            }
                                            Err(err) => {
                                                if photo_preview {
                                                    crate::logger::log_sync(if err.is_timeout() {
                                                        "image preview request timed out"
                                                    } else {
                                                        "image preview request failed before HTTP response"
                                                    });
                                                }
                                                None
                                            }
                                        };
                                        if body.is_none() && fetch_url != url {
                                            hint = url.clone();
                                            body = match client
                                                .get(&url)
                                                .timeout(std::time::Duration::from_secs(12))
                                                .header("Accept", "image/avif,image/webp,image/apng,image/*,*/*;q=0.8")
                                                .header("Referer", "https://chat.zalo.me/")
                                                .send()
                                                .await
                                            {
                                                Ok(resp) if resp.status().is_success() => {
                                                    permanent = false;
                                                    resp.bytes().await.ok()
                                                }
                                                Ok(resp) => {
                                                    log_response(resp.status());
                                                    if !matches!(resp.status().as_u16(), 403 | 404 | 410) {
                                                        permanent = false;
                                                    }
                                                    None
                                                }
                                                Err(_) => {
                                                    permanent = false;
                                                    None
                                                }
                                            };
                                        }
                                        (body.map(|b| b.to_vec()), true, permanent, hint)
                                    };
                                let Some(bytes) = bytes_opt else {
                                    let _ = gui_tx_clone.send(GuiEvent::StickerImageFailed {
                                        key,
                                        permanent: permanent_fail,
                                    });
                                    ctx_clone.request_repaint();
                                    return;
                                };

                                let Ok(_decode_permit) = decode_sem.acquire_owned().await else {
                                    return;
                                };
                                let _ = tokio::task::spawn_blocking(move || {
                                    let _permit_guard = _decode_permit;
                                    let is_svg = bytes.len() >= 5
                                        && (bytes.starts_with(b"<svg")
                                            || bytes.starts_with(b"<?xml")
                                            || bytes.windows(5).any(|w| w == b"<svg "));
                                    if is_svg {
                                        // SVG không decode được bằng image crate: fail vĩnh viễn,
                                        // không xoá cache, bubble hiển thị link fallback (#5508).
                                        let _ = gui_tx_clone.send(GuiEvent::StickerImageFailed {
                                            key,
                                            permanent: true,
                                        });
                                        ctx_clone.request_repaint();
                                        return;
                                    }
                                    let decoded = decode_image_with_fallback(&bytes, &decode_hint);
                                    let Some((mut dyn_img, transcoded_png)) = decoded else {
                                        if key.starts_with("thumb_") {
                                            crate::logger::log_sync("image preview decode failed");
                                        }
                                        if !from_network {
                                            // Corrupt cache entry: drop it so the next request refetches.
                                            let _ = std::fs::remove_file(&cache_path);
                                        }
                                        let _ = gui_tx_clone.send(GuiEvent::StickerImageFailed {
                                            key,
                                            permanent: false,
                                        });
                                        ctx_clone.request_repaint();
                                        return;
                                    };
                                    if from_network {
                                        let to_cache = transcoded_png.as_deref().unwrap_or(&bytes);
                                        let _ = std::fs::write(&cache_path, to_cache);
                                    }
                                    let max_dim = target_decode_max_dim(&key);
                                    if !key.starts_with("ava_")
                                        && (dyn_img.width() > max_dim || dyn_img.height() > max_dim)
                                    {
                                        dyn_img = dyn_img.thumbnail(max_dim, max_dim);
                                    }
                                    {
                                        let mut rgba = dyn_img.to_rgba8();
                                        // Apply smooth anti-aliased circular alpha mask for avatar textures (`ava_*`)
                                        if key.starts_with("ava_") {
                                            let side = rgba.width().min(rgba.height()).clamp(32, 160);
                                            let x0 = (rgba.width() - side) / 2;
                                            let y0 = (rgba.height() - side) / 2;
                                            let cropped = image::imageops::crop_imm(
                                                &rgba, x0, y0, side, side,
                                            )
                                            .to_image();
                                            rgba = if side > 128 {
                                                image::imageops::resize(
                                                    &cropped,
                                                    128,
                                                    128,
                                                    image::imageops::FilterType::Triangle,
                                                )
                                            } else {
                                                cropped
                                            };
                                            let w = rgba.width() as f32;
                                            let h = rgba.height() as f32;
                                            let cx = (w - 1.0) * 0.5;
                                            let cy = (h - 1.0) * 0.5;
                                            let r = w.min(h) * 0.5;
                                            for (x, y, px) in rgba.enumerate_pixels_mut() {
                                                let dx = x as f32 - cx;
                                                let dy = y as f32 - cy;
                                                let dist = (dx * dx + dy * dy).sqrt();
                                                if dist > r {
                                                    px[3] = 0;
                                                } else if dist > r - 1.4 {
                                                    let cov = ((r - dist) / 1.4).clamp(0.0, 1.0);
                                                    px[3] = (px[3] as f32 * cov) as u8;
                                                }
                                            }
                                        }
                                        let size =
                                            [rgba.width() as usize, rgba.height() as usize];
                                        let pixels = rgba.as_flat_samples();
                                        let color_img = egui::ColorImage::from_rgba_unmultiplied(
                                            size,
                                            pixels.as_slice(),
                                        );
                                        let _ = gui_tx_clone.send(GuiEvent::StickerImageReady {
                                            key,
                                            image: color_img,
                                        });
                                        ctx_clone.request_repaint();
                                    }
                                })
                                .await;
                            });
                        }
                        WorkerCmd::FetchMapPreview {
                            key,
                            lat,
                            lon,
                            zoom,
                            width,
                            height,
                        } => {
                            let client_opt = map_http_client.clone();
                            let sem = map_tile_sem.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let Some(client) = client_opt else {
                                    let _ = gui_tx_clone.send(GuiEvent::MapImageFailed {
                                        key,
                                        error: "Không thể khởi tạo kết nối bản đồ".to_string(),
                                    });
                                    ctx_clone.request_repaint();
                                    return;
                                };
                                let Ok(_permit) = sem.acquire_owned().await else {
                                    let _ = gui_tx_clone.send(GuiEvent::MapImageFailed {
                                        key,
                                        error: "Hàng đợi tải bản đồ đã đóng".to_string(),
                                    });
                                    ctx_clone.request_repaint();
                                    return;
                                };
                                let cache_dir =
                                    crate::storage_manager::cache_root().join("map_tiles");
                                match crate::location::fetch_and_stitch_map_preview(
                                    &client,
                                    crate::endpoints::OSM_TILE_BASE,
                                    crate::location::MapPreviewRequest {
                                        lat,
                                        lon,
                                        zoom,
                                        width,
                                        height,
                                    },
                                    Some(cache_dir.as_path()),
                                )
                                .await
                                {
                                    Ok(rgba) => {
                                        let size =
                                            [rgba.width() as usize, rgba.height() as usize];
                                        let pixels = rgba.as_flat_samples();
                                        let color_img = egui::ColorImage::from_rgba_unmultiplied(
                                            size,
                                            pixels.as_slice(),
                                        );
                                        let _ = gui_tx_clone.send(GuiEvent::MapImageReady {
                                            key,
                                            image: color_img,
                                        });
                                    }
                                    Err(err) => {
                                        let msg = match err {
                                            crate::media_resources::MediaError::Timeout => {
                                                "Hết thời gian tải bản đồ"
                                            }
                                            crate::media_resources::MediaError::Http(429) => {
                                                "Máy chủ bản đồ tạm giới hạn truy cập"
                                            }
                                            crate::media_resources::MediaError::Decoder => {
                                                "Dữ liệu ảnh bản đồ không hợp lệ"
                                            }
                                            _ => "Không thể tải bản đồ (ngoại tuyến)",
                                        };
                                        let _ = gui_tx_clone.send(GuiEvent::MapImageFailed {
                                            key,
                                            error: msg.to_string(),
                                        });
                                    }
                                }
                                ctx_clone.request_repaint();
                            });
                        }
                        WorkerCmd::FetchStickerStore => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                match crate::chat::fetch_sticker_store_packs(&s).await {
                                    Ok(packs) => {
                                        let _ = gui_tx_clone
                                            .send(GuiEvent::StickerStoreLoaded(packs));
                                    }
                                    Err(e) => {
                                        crate::logger::log_error(
                                            "gui::fetch_sticker_store",
                                            &e.to_string(),
                                        );
                                        let _ = gui_tx_clone
                                            .send(GuiEvent::StickerStoreLoaded(Vec::new()));
                                        let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(format!(
                                            "Không tải được kho nhãn dán: {e}"
                                        )));
                                    }
                                }
                                ctx_clone.request_repaint();
                            });
                        }
                        WorkerCmd::FetchStickerPack { cate_id, name } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                match crate::chat::fetch_sticker_pack_items(&s, cate_id, &name)
                                    .await
                                {
                                    Ok(items) => {
                                        let _ = gui_tx_clone.send(
                                            GuiEvent::StickerPackItemsLoaded {
                                                cate_id,
                                                name,
                                                items,
                                            },
                                        );
                                    }
                                    Err(e) => {
                                        crate::logger::log_error(
                                            "gui::fetch_sticker_pack",
                                            &e.to_string(),
                                        );
                                        let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(format!(
                                            "Không tải được bộ nhãn \"{name}\": {e}"
                                        )));
                                    }
                                }
                                ctx_clone.request_repaint();
                            });
                        }
                        WorkerCmd::SearchStickers { keyword } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                match crate::chat::search_stickers_by_keyword(&s, &keyword).await {
                                    Ok(items) => {
                                        let missing = preload_disk_sticker_thumbnails(
                                            &items,
                                            &gui_tx_clone,
                                            24,
                                        );
                                        let _ = gui_tx_clone.send(GuiEvent::StickerSearchResults {
                                            keyword,
                                            items,
                                        });
                                        ctx_clone.request_repaint();
                                        prefetch_missing_sticker_thumbnails(
                                            &s.http,
                                            missing,
                                            &gui_tx_clone,
                                            &ctx_clone,
                                        )
                                        .await;
                                    }
                                    Err(e) => {
                                        crate::logger::log_error(
                                            "gui::search_stickers",
                                            &e.to_string(),
                                        );
                                        let _ = gui_tx_clone.send(GuiEvent::StickerSearchResults {
                                            keyword,
                                            items: Vec::new(),
                                        });
                                        ctx_clone.request_repaint();
                                    }
                                }
                            });
                        }
                        WorkerCmd::SuggestComposerStickers { keyword } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                let items = crate::chat::search_stickers_by_keyword(&s, &keyword)
                                    .await
                                    .unwrap_or_default();
                                let missing =
                                    preload_disk_sticker_thumbnails(&items, &gui_tx_clone, 16);
                                let _ =
                                    gui_tx_clone.send(GuiEvent::ComposerStickerSuggestions {
                                        keyword,
                                        items,
                                    });
                                ctx_clone.request_repaint();
                                prefetch_missing_sticker_thumbnails(
                                    &s.http,
                                    missing,
                                    &gui_tx_clone,
                                    &ctx_clone,
                                )
                                .await;
                            });
                        }
                        WorkerCmd::ParseLinkPreview { url } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                if let Ok(meta) = crate::chat::parse_link_metadata(&s, &url).await {
                                    let _ = gui_tx_clone.send(GuiEvent::LinkPreviewReady(meta));
                                    ctx_clone.request_repaint();
                                }
                            });
                        }
                        WorkerCmd::TranslateMessage {
                            thread_id,
                            msg_id,
                            text,
                            target_lang,
                            source_lang,
                            generation,
                        } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                let target_norm = target_lang.trim();
                                let target_norm = if target_norm.is_empty() { "vi" } else { target_norm };
                                let manual_src = {
                                    let m = source_lang.trim();
                                    if m.is_empty() || m.eq_ignore_ascii_case("auto") {
                                        None
                                    } else {
                                        Some(m.to_ascii_lowercase())
                                    }
                                };
                                // Tách 2 nhánh để tránh Box::leak lifetime: manual dùng
                                // String sở hữu riêng, auto dùng &'static từ heuristic.
                                let send_result = if let Some(m) = manual_src {
                                    if m.eq_ignore_ascii_case(target_norm) {
                                        let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(
                                            "Tin nhắn đã đúng ngôn ngữ đích, không cần dịch".into(),
                                        ));
                                        ctx_clone.request_repaint();
                                        return;
                                    }
                                    crate::chat::translate_via_mymemory(&s.http, &text, &m, target_norm).await
                                } else {
                                    let Some(source) = crate::chat::translate_source_for_target(&text, target_norm)
                                    else {
                                        let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(
                                            "Tin nhắn đã đúng ngôn ngữ đích (hoặc quá ngắn), không cần dịch".into(),
                                        ));
                                        ctx_clone.request_repaint();
                                        return;
                                    };
                                    if source.eq_ignore_ascii_case(target_norm) {
                                        let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(
                                            "Tin nhắn đã đúng ngôn ngữ đích, không cần dịch".into(),
                                        ));
                                        ctx_clone.request_repaint();
                                        return;
                                    }
                                    crate::chat::translate_via_mymemory(&s.http, &text, source, target_norm).await
                                };
                                match send_result {
                                    Ok(translated) => {
                                        let _ = gui_tx_clone.send(GuiEvent::MessageTranslated {
                                            thread_id,
                                            msg_id,
                                            text: translated,
                                            generation,
                                        });
                                    }
                                    Err(e) => {
                                        let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(format!(
                                            "⚠️ Lỗi dịch: {e}"
                                        )));
                                    }
                                }
                                ctx_clone.request_repaint();
                            });
                        }
                        WorkerCmd::PickAttachments { mode } => {
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::task::spawn_blocking(move || {
                                let Some(paths) = super::attachments::pick_attachments(mode) else {
                                    return;
                                };
                                let batch = super::attachments::prepare_batch(paths);
                                let _ = gui_tx_clone.send(GuiEvent::AttachmentsPrepared(batch));
                                ctx_clone.request_repaint();
                            });
                        }
                        WorkerCmd::PrepareAttachments { paths } => {
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::task::spawn_blocking(move || {
                                let batch = super::attachments::prepare_batch(paths);
                                let _ = gui_tx_clone.send(GuiEvent::AttachmentsPrepared(batch));
                                ctx_clone.request_repaint();
                            });
                        }
                        WorkerCmd::SendAttachments {
                            to_id,
                            is_group,
                            paths,
                            caption,
                            original_hd,
                        } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let paths = super::attachments::album_send_order(paths);
                                let total = paths.len();
                                // Two or more still photos go out as one album; GIFs, videos
                                // and files are sent standalone (same split as Zalo Web).
                                let album_slots = super::attachments::plan_album_slots(&paths);
                                // Only photo sends carry a description; for a queue without
                                // photos the caption goes out as its own text message.
                                let caption_idx = paths.iter().position(|p| {
                                    super::attachments::is_image_path(p)
                                        || super::attachments::is_video_path(p)
                                });
                                let album_id = std::time::SystemTime::now()
                                    .duration_since(std::time::UNIX_EPOCH)
                                    .map(|d| d.as_millis())
                                    .unwrap_or(0)
                                    .to_string();
                                // Sequential on purpose: concurrent uploads reorder the
                                // resulting messages in the conversation.
                                for (idx, path) in paths.into_iter().enumerate() {
                                    let fname = path
                                        .file_name()
                                        .and_then(|n| n.to_str())
                                        .unwrap_or("tập tin")
                                        .to_string();
                                    let progress = if total > 1 {
                                        format!(" ({}/{total})", idx + 1)
                                    } else {
                                        String::new()
                                    };
                                    let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(format!(
                                        "⏳ Đang tải lên và gửi '{fname}'{progress}…"
                                    )));
                                    ctx_clone.request_repaint();

                                    let item_caption =
                                        if Some(idx) == caption_idx { caption.as_str() } else { "" };
                                    let s = session_clone.lock().await.clone();
                                    let layout = album_slots[idx].map(|(slot, of)| {
                                        crate::chat::MediaGroupLayout::new(album_id.clone(), slot, of)
                                    });
                                    match crate::chat::send_attachment_in_layout(
                                        &s,
                                        &to_id,
                                        is_group,
                                        &path,
                                        item_caption,
                                        original_hd,
                                        layout.as_ref(),
                                    )
                                    .await
                                    {
                                        Ok((_resp, cm)) => {
                                            let _ = gui_tx_clone.send(GuiEvent::AttachmentSent {
                                                thread_id: to_id.clone(),
                                                msg: cm,
                                            });
                                        }
                                        Err(e) => {
                                            let err_s = e.to_string();
                                            crate::logger::log_error("gui::send_attachment", &err_s);
                                            let _ = gui_tx_clone.send(GuiEvent::SendFailed {
                                                thread_id: to_id.clone(),
                                                text: item_caption.to_string(),
                                                error: format!("Lỗi gửi '{fname}': {err_s}"),
                                            });
                                        }
                                    }
                                    ctx_clone.request_repaint();
                                }
                                if caption_idx.is_none() && !caption.trim().is_empty() {
                                    let s = session_clone.lock().await.clone();
                                    let client_id = crate::chat::next_client_message_id();
                                    let res = if is_group {
                                        crate::chat::send_group_message_with_client_id(
                                            &s, &to_id, &caption, client_id,
                                        )
                                        .await
                                    } else {
                                        crate::chat::send_message_with_client_id(
                                            &s, &to_id, &caption, client_id,
                                        )
                                        .await
                                    };
                                    match res {
                                        Ok(resp) => {
                                            let _ = gui_tx_clone.send(GuiEvent::MessageSent {
                                                client_message_id: client_id.to_string(),
                                                thread_id: to_id,
                                                text: caption,
                                                msg_id: extract_msg_id(&resp),
                                            });
                                        }
                                        Err(e) => {
                                            let err_s = e.to_string();
                                            crate::logger::log_error("gui::send_caption", &err_s);
                                            let _ = gui_tx_clone.send(GuiEvent::SendFailed {
                                                thread_id: to_id,
                                                text: caption,
                                                error: err_s,
                                            });
                                        }
                                    }
                                    ctx_clone.request_repaint();
                                }
                            });
                        }
                        WorkerCmd::TriggerScreenshot => {
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::task::spawn_blocking(move || {
                                capture_screen_interactive(gui_tx_clone, ctx_clone);
                            });
                        }
                        WorkerCmd::SendVoice {
                            to_id,
                            is_group,
                            voice_path,
                            voice_dir,
                            mime,
                            duration_secs,
                        } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                // Dọn file + dir tạm đúng cả khi gửi xong lẫn khi lỗi:
                                // không để lại bản ghi âm riêng tư trong thư mục chia sẻ.
                                let cleanup = || {
                                    let _ = std::fs::remove_file(&voice_path);
                                    if let Some(d) = voice_dir.as_ref() {
                                        let _ = std::fs::remove_dir(d);
                                    }
                                };
                                let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(
                                    "⏳ Đang tải lên và gửi tin nhắn thoại…".into(),
                                ));
                                ctx_clone.request_repaint();
                                // send_voice_message tự đọc file voice + trả (resp, ChatMessage).
                                let s = session_clone.lock().await.clone();
                                let path_clone = voice_path.clone();
                                match crate::chat::send_voice_message(
                                    &s,
                                    &to_id,
                                    is_group,
                                    &path_clone,
                                    &mime,
                                    duration_secs,
                                )
                                .await
                                {
                                    Ok((_resp, cm)) => {
                                        let _ = gui_tx_clone.send(GuiEvent::AttachmentSent {
                                            thread_id: to_id,
                                            msg: cm,
                                        });
                                        cleanup();
                                    }
                                    Err(e) => {
                                        let err_s = e.to_string();
                                        crate::logger::log_error("gui::send_voice", &err_s);
                                        cleanup();
                                        let _ = gui_tx_clone.send(GuiEvent::SendFailed {
                                            thread_id: to_id,
                                            text: String::new(),
                                            error: format!("Lỗi gửi thoại: {err_s}"),
                                        });
                                    }
                                }
                                ctx_clone.request_repaint();
                            });
                        }
                        WorkerCmd::StartCall {
                            partner_id,
                            partner_name,
                            partner_avatar,
                            is_video,
                            is_group,
                        } => {
                            let kind_label = if is_video { "Gọi video" } else { "Gọi thoại" };
                            call_bridge.make_call(
                                &partner_id,
                                &partner_name,
                                partner_avatar.as_deref(),
                                is_video,
                                is_group,
                            );
                            let status_msg = format!(
                                "📞 Đang khởi tạo {kind_label} trực tiếp (Pure-Rust) tới {partner_name} ({partner_id})…"
                            );
                            let _ = gui_tx.send(GuiEvent::StatusUpdate(status_msg));
                            egui_ctx.request_repaint();
                        }
                        WorkerCmd::AnswerCall {
                            accept,
                            cam_start_off,
                        } => {
                            call_bridge.answer_call(accept, cam_start_off);
                            egui_ctx.request_repaint();
                        }
                        WorkerCmd::SetCallMediaState {
                            is_on_mic,
                            is_on_cam,
                        } => {
                            call_bridge.set_media_state(is_on_mic, is_on_cam);
                            egui_ctx.request_repaint();
                        }
                        WorkerCmd::InviteGroupCallMembers { user_ids } => {
                            call_bridge.invite_group_members(user_ids);
                            egui_ctx.request_repaint();
                        }
                        WorkerCmd::EndCall => {
                            call_bridge.end_call();
                            let _ = gui_tx.send(GuiEvent::CallStateChanged("free".into()));
                            let _ = gui_tx.send(GuiEvent::StatusUpdate(
                                "Đã kết thúc cuộc gọi".into(),
                            ));
                            egui_ctx.request_repaint();
                        }
                        WorkerCmd::CheckFriendStatus { user_id } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                if let Ok((status, is_oa)) =
                                    crate::chat::check_friendship_or_oa(&s, &user_id).await
                                {
                                    let online_opt = if is_oa {
                                        None
                                    } else {
                                        crate::chat::get_user_online_status(&s, &user_id).await.ok()
                                    };
                                    let _ = gui_tx_clone.send(GuiEvent::FriendStatusChecked {
                                        user_id,
                                        status,
                                        online: online_opt,
                                        is_oa,
                                    });
                                    ctx_clone.request_repaint();
                                }
                            });
                        }
                        WorkerCmd::AcceptFriend { user_id, user_name } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                match crate::chat::accept_friend_request(&s, &user_id).await {
                                    Ok(_) => {
                                        let _ = gui_tx_clone.send(GuiEvent::FriendStatusChecked {
                                            user_id,
                                            status: crate::chat::FriendshipStatus::Friend,
                                            online: None,
                                            is_oa: false,
                                        });
                                        let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(format!(
                                            "Đã đồng ý kết bạn với {user_name}!"
                                        )));
                                    }
                                    Err(e) => {
                                        let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(format!(
                                            "Không thể đồng ý kết bạn với {user_name}: {e}"
                                        )));
                                    }
                                }
                                ctx_clone.request_repaint();
                            });
                        }
                        WorkerCmd::RejectFriend { user_id, user_name } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                if crate::chat::reject_friend_request(&s, &user_id)
                                    .await
                                    .is_ok()
                                {
                                    let _ = gui_tx_clone.send(GuiEvent::FriendStatusChecked {
                                        user_id,
                                        status: crate::chat::FriendshipStatus::Stranger,
                                        online: None,
                                        is_oa: false,
                                    });
                                    let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(format!(
                                        "Đã từ chối lời mời kết bạn của {user_name}."
                                    )));
                                    ctx_clone.request_repaint();
                                }
                            });
                        }
                        WorkerCmd::UndoFriend { user_id, user_name } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                if crate::chat::undo_friend_request(&s, &user_id).await.is_ok() {
                                    let _ = gui_tx_clone.send(GuiEvent::FriendStatusChecked {
                                        user_id,
                                        status: crate::chat::FriendshipStatus::Stranger,
                                        online: None,
                                        is_oa: false,
                                    });
                                    let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(format!(
                                        "Đã hủy lời mời kết bạn tới {user_name}."
                                    )));
                                    ctx_clone.request_repaint();
                                }
                            });
                        }
                        WorkerCmd::AddFriend { user_id, user_name } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                // Check if there is an incoming request we can accept directly
                                if crate::chat::accept_friend_request(&s, &user_id).await.is_ok() {
                                    let _ = gui_tx_clone.send(GuiEvent::FriendStatusChecked {
                                        user_id,
                                        status: crate::chat::FriendshipStatus::Friend,
                                        online: None,
                                        is_oa: false,
                                    });
                                    let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(format!(
                                        "Đã đồng ý kết bạn với {user_name}! Bạn có thể gọi lại ngay."
                                    )));
                                    ctx_clone.request_repaint();
                                    return;
                                }
                                match crate::chat::send_friend_request(
                                    &s,
                                    &user_id,
                                    "Xin chào, kết bạn với mình nhé!",
                                )
                                .await
                                {
                                    Ok(_) => {
                                        let _ = gui_tx_clone.send(GuiEvent::FriendStatusChecked {
                                            user_id: user_id.clone(),
                                            status: crate::chat::FriendshipStatus::OutgoingPending,
                                            online: None,
                                            is_oa: false,
                                        });
                                        let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(format!(
                                            "Đã gửi lời mời kết bạn tới {user_name} ({user_id})."
                                        )));
                                    }
                                    Err(e) => {
                                        let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(format!(
                                            "Không thể gửi lời mời kết bạn tới {user_name}: {e}"
                                        )));
                                    }
                                }
                                ctx_clone.request_repaint();
                            });
                        }
                        WorkerCmd::LookupPhone { phone } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                match crate::chat::find_user_by_phone(&s, &phone).await {
                                    Ok(profile) => {
                                        let _ = gui_tx_clone
                                            .send(GuiEvent::PhoneLookupSuccess(profile));
                                    }
                                    Err(e) => {
                                        crate::logger::log_error(
                                            "gui::lookup_phone",
                                            &e.to_string(),
                                        );
                                        let _ = gui_tx_clone
                                            .send(GuiEvent::PhoneLookupFailed(e.to_string()));
                                    }
                                }
                                ctx_clone.request_repaint();
                            });
                        }
                        WorkerCmd::LoginPassword { phone, pass } => {
                            let session_clone = session.clone();
                            let poll_clone = poll_state.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            if let Some(task) = current_password_task.take() {
                                task.abort();
                            }
                            current_password_task = Some(tokio::spawn(async move {
                                let _ = gui_tx_clone.send(GuiEvent::StatusUpdate(
                                    "Đang xác thực tài khoản…".into(),
                                ));
                                ctx_clone.request_repaint();
                                let mut s = session_clone.lock().await;
                                match crate::login::login_by_password(&mut s, &phone, &pass, "VN")
                                    .await
                                {
                                    Ok(_) => {
                                        QR_LOGIN_ACTIVE.store(false, std::sync::atomic::Ordering::SeqCst);
                                        bump_poll_reset_epoch();
                                        if let Ok(info) = crate::login::get_login_info(&s).await {
                                            if let Some(cfg) = info.get("data") {
                                                crate::login::apply_login_config(&mut s, cfg);
                                                s.apply_server_info(cfg);
                                                // Labels the account when no profile name is known.
                                                if let Some(ref mut li) = s.login {
                                                    li.phone = crate::session::display_phone(&phone);
                                                }
                                                let _ = s.save_to_file("session.json");

                                                let uin = s
                                                    .login
                                                    .as_ref()
                                                    .map(|l| l.uin.clone())
                                                    .unwrap_or_default();
                                                crate::account_manager::set_active_uin(&uin);
                                                reset_archived_chat_version();
                                                crate::history_sync::reset_for_account_switch();
                                                if let Ok(mut kt) = KNOWN_THREADS.lock() {
                                                    kt.clear();
                                                }
                                                let _ = crate::account_manager::save_current_account_snapshot(&uin);
                                                let name = s
                                                    .login
                                                    .as_ref()
                                                    .map(|l| l.display_name.clone())
                                                    .unwrap_or_default();
                                                let u_ava = s
                                                    .login
                                                    .as_ref()
                                                    .map(|l| l.avatar.clone())
                                                    .filter(|a| !a.is_empty());
                                                let _ = gui_tx_clone.send(GuiEvent::LoginSuccess {
                                                    name,
                                                    uin: uin.clone(),
                                                    avatar: u_ava,
                                                });
                                                ctx_clone.request_repaint();

                                                let mut list: Vec<Thread> = Vec::new();
                                                if let Ok(friends) =
                                                    crate::chat::get_friends(&s).await
                                                {
                                                    for ft in friends {
                                                        if let Some(ex) =
                                                            list.iter_mut().find(|t| t.id == ft.id)
                                                        {
                                                            crate::chat::adopt_thread_name(
                                                                ex,
                                                                ft.name,
                                                                ft.presentation.contact_name,
                                                            );
                                                            if crate::chat::should_replace_avatar(
                                                                ex.avatar.as_deref(),
                                                                ft.avatar.as_deref(),
                                                            ) {
                                                                ex.avatar = ft.avatar;
                                                            }
                                                            ex.is_group =
                                                                ex.is_group || ft.is_group;
                                                        } else {
                                                            list.push(ft);
                                                        }
                                                    }
                                                }
                                                if let Ok(groups) =
                                                    crate::chat::get_groups(&s).await
                                                {
                                                    for gt in groups {
                                                        if let Some(ex) =
                                                            list.iter_mut().find(|t| t.id == gt.id)
                                                        {
                                                            if !gt.name.is_empty() {
                                                                ex.name = gt.name;
                                                            }
                                                            if crate::chat::should_replace_avatar(
                                                                ex.avatar.as_deref(),
                                                                gt.avatar.as_deref(),
                                                            ) {
                                                                ex.avatar = gt.avatar;
                                                            }
                                                            ex.presentation.posting_restricted = gt.presentation.posting_restricted;
                                                            ex.is_group = true;
                                                        } else {
                                                            list.push(gt);
                                                        }
                                                    }
                                                }
                                                let db_path = crate::store::db_path_for_account(&uin);
                                                crate::store::load_history_into_threads(
                                                    &db_path,
                                                    &mut list,
                                                    crate::store::MessageStore::PRELOAD_MSGS,
                                                );
                                                {
                                                    let mut ps = poll_clone.lock().await;
                                                    *ps = crate::chat::PollState::default();
                                                    let _ = crate::chat::poll_new_messages(
                                                        &s, &mut ps, &mut list,
                                                    )
                                                    .await;
                                                }
                                                sync_mute_snapshot_for_session(
                                                    &s,
                                                    &mut list,
                                                    &gui_tx_clone,
                                                )
                                                .await;
                                                spawn_archived_chat_sync_for_session(
                                                    &s,
                                                    &gui_tx_clone,
                                                    &ctx_clone,
                                                );
                                                let sync_snapshot = list.clone();
                                                if session_matches_active(&s) {
                                                    let _ = gui_tx_clone
                                                        .send(GuiEvent::ThreadsUpdated(list));
                                                    ctx_clone.request_repaint();

                                                    // Automatically sync Cloud/Group messages upon password login without spamming phone prompt (#73)
                                                    if let Some(wtx) = WORKER_TX.get() {
                                                        let _ = wtx.send(
                                                            WorkerCmd::SyncPhoneMessages {
                                                                threads: sync_snapshot,
                                                                send_phone_prompt: false,
                                                            },
                                                        );
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    Err(e) => {
                                        let _ = gui_tx_clone
                                            .send(GuiEvent::LoginFailed(e.to_string()));
                                        ctx_clone.request_repaint();
                                    }
                                }
                            }));
                        }
                        WorkerCmd::CheckForUpdates { silent } => {
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let res = fetch_github_latest_release().await;
                                let _ = gui_tx_clone.send(GuiEvent::UpdateCheckFinished {
                                    result: res,
                                    silent,
                                });
                                ctx_clone.request_repaint();
                            });
                        }
                        WorkerCmd::DownloadAndApplyUpdate {
                            download_url,
                            asset_name,
                            target_version,
                            expected_sha256,
                        } => {
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let _ = gui_tx_clone.send(GuiEvent::UpdateDownloadStatus {
                                    downloading: true,
                                    message: format!(
                                        "Đang tải bản cập nhật v{target_version}…"
                                    ),
                                });
                                ctx_clone.request_repaint();
                                match apply_github_release_update(
                                    &download_url,
                                    &asset_name,
                                    &target_version,
                                    expected_sha256.as_deref(),
                                    &gui_tx_clone,
                                    &ctx_clone,
                                )
                                .await
                                {
                                    Ok(restarting) => {
                                        if restarting {
                                            let _ = gui_tx_clone.send(
                                                GuiEvent::UpdateAppliedAndRestarting(target_version),
                                            );
                                        } else {
                                            let _ = gui_tx_clone.send(
                                                GuiEvent::UpdateDownloadStatus {
                                                    downloading: false,
                                                    message: format!(
                                                        "Đã tải và mở bộ cài đặt {asset_name} (v{target_version})"
                                                    ),
                                                },
                                            );
                                        }
                                    }
                                    Err(e) => {
                                        let _ = gui_tx_clone.send(GuiEvent::UpdateDownloadStatus {
                                            downloading: false,
                                            message: format!("Lỗi cập nhật: {e}"),
                                        });
                                    }
                                }
                                ctx_clone.request_repaint();
                            });
                        }
                        WorkerCmd::FetchSocialProfile { target_uid } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                let res = s
                                    .get_friend_social_profile(&target_uid)
                                    .await
                                    .map_err(|e| e.to_string());
                                let _ = gui_tx_clone.send(GuiEvent::SocialProfileLoaded(res));
                                ctx_clone.request_repaint();
                            });
                        }
                        WorkerCmd::FetchGroupMembers { group_id } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                if let Ok((info_map, _)) = crate::chat::fetch_group_profiles(&s, &[group_id.clone()]).await {
                                    if let Some(info) = info_map.get(&group_id) {
                                        let mut member_uids: Vec<String> = Vec::new();
                                        if let Some(arr) = info.get("memVerList").and_then(serde_json::Value::as_array) {
                                            for item in arr {
                                                if let Some(s_val) = item.as_str() {
                                                    let uid = s_val.split('_').next().unwrap_or("").trim();
                                                    if !uid.is_empty() && !member_uids.contains(&uid.to_string()) {
                                                        member_uids.push(uid.to_string());
                                                    }
                                                }
                                            }
                                        }
                                        let creator_id = crate::chat::pick_str(info, &["creatorId"]).unwrap_or_default();
                                        if !creator_id.is_empty() && !member_uids.contains(&creator_id) {
                                            member_uids.insert(0, creator_id.clone());
                                        }
                                        let mut admin_ids: Vec<String> = Vec::new();
                                        if let Some(admins) = info.get("adminIds").and_then(serde_json::Value::as_array) {
                                            for a in admins {
                                                if let Some(aid) = a.as_str() {
                                                    let aid_s = aid.to_string();
                                                    if !member_uids.contains(&aid_s) {
                                                        member_uids.push(aid_s.clone());
                                                    }
                                                    if !admin_ids.contains(&aid_s) {
                                                        admin_ids.push(aid_s);
                                                    }
                                                }
                                            }
                                        }
                                        let mut profiles = serde_json::Map::new();
                                        for chunk in member_uids.chunks(50) {
                                            if let Ok(mp) = crate::chat::get_mini_profiles(&s, chunk).await {
                                                for (k, v) in mp {
                                                    profiles.insert(k, v);
                                                }
                                            }
                                        }
                                        let mut members = Vec::new();
                                        for uid in &member_uids {
                                            let mut m_name = "Thành viên".to_string();
                                            let mut m_ava = None;
                                            if let Some(p) = profiles.get(uid) {
                                                if let Some(n) = crate::chat::pick_str(p, &["displayName", "zaloName", "name"]) {
                                                    if !n.is_empty() {
                                                        m_name = n;
                                                    }
                                                }
                                                if let Some(a) = crate::chat::pick_str(p, &["avatar", "avt"]) {
                                                    if !a.is_empty() && !a.ends_with("/default") {
                                                        m_ava = Some(a);
                                                    }
                                                }
                                            }
                                            let role = if uid == &creator_id {
                                                "creator".to_string()
                                            } else if admin_ids.contains(uid) {
                                                "admin".to_string()
                                            } else {
                                                "member".to_string()
                                            };
                                            members.push(crate::chat::SidebarMember {
                                                id: uid.clone(),
                                                name: m_name,
                                                avatar: m_ava,
                                                role,
                                            });
                                        }
                                        let _ = gui_tx_clone.send(GuiEvent::GroupMembersLoaded {
                                            group_id,
                                            members,
                                        });
                                        ctx_clone.request_repaint();
                                        return;
                                    }
                                }
                                let _ = gui_tx_clone.send(GuiEvent::GroupMembersLoaded {
                                    group_id,
                                    members: Vec::new(),
                                });
                                ctx_clone.request_repaint();
                            });
                        }
                        WorkerCmd::FetchMySocialAvatars { page, count } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                let res = s
                                    .get_my_social_avatar_list(page, count)
                                    .await
                                    .map_err(|e| e.to_string());
                                let _ = gui_tx_clone.send(GuiEvent::SocialAvatarsLoaded(res));
                                ctx_clone.request_repaint();
                            });
                        }
                        WorkerCmd::FetchTimelineFeed {
                            friend_uids,
                            shared_media_by_uid,
                        } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                let res = s
                                    .fetch_timeline_feed(&friend_uids, &shared_media_by_uid)
                                    .await
                                    .map_err(|e| e.to_string());
                                let _ = gui_tx_clone.send(GuiEvent::SocialTimelineLoaded(res));
                                ctx_clone.request_repaint();
                            });
                        }
                        WorkerCmd::SyncPhoneMessages {
                            mut threads,
                            send_phone_prompt,
                        } => {
                            use std::sync::atomic::Ordering;
                            if crate::history_sync::PHONE_SYNC_RUNNING.swap(true, Ordering::SeqCst)
                            {
                                let _ = gui_tx.send(GuiEvent::StatusUpdate(
                                    "⚠️ Tiến trình đồng bộ tin nhắn đang chạy ngầm, vui lòng chờ trong giây lát…".into(),
                                ));
                                egui_ctx.request_repaint();
                                continue;
                            }
                            crate::history_sync::PHONE_SYNC_CANCEL.store(false, Ordering::Relaxed);
                            let session_clone = session.clone();
                            let poll_clone = poll_state.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                let gui_tx_prog = gui_tx_clone.clone();
                                let ctx_prog = ctx_clone.clone();
                                let res = crate::history_sync::sync_phone_messages_with_report(
                                    &s,
                                    &poll_clone,
                                    &mut threads,
                                    send_phone_prompt,
                                    move |progress, status| {
                                        let _ = gui_tx_prog.send(GuiEvent::PhoneSyncProgress {
                                            progress,
                                            status,
                                        });
                                        ctx_prog.request_repaint();
                                    },
                                )
                                .await;
                                let cancelled = crate::history_sync::PHONE_SYNC_CANCEL
                                    .load(Ordering::Relaxed);
                                // Read while PHONE_SYNC_RUNNING is still set: a new run clears
                                // this global as soon as it starts.
                                let phone_error = crate::history_sync::last_phone_sync_error();
                                if session_matches_active(&s) {
                                    match res {
                                        Ok(report) => {
                                            let _ = gui_tx_clone.send(GuiEvent::PhoneSyncFinished {
                                                threads,
                                                added: report.added,
                                                active_threads: report.active_threads,
                                                cancelled,
                                                error: None,
                                                phone_error,
                                                warnings: report.warnings,
                                            });
                                        }
                                        Err(e) => {
                                            let _ = gui_tx_clone.send(GuiEvent::PhoneSyncFinished {
                                                threads,
                                                added: 0,
                                                active_threads: 0,
                                                cancelled,
                                                error: Some(e.to_string()),
                                                phone_error,
                                                warnings: Vec::new(),
                                            });
                                        }
                                    }
                                    ctx_clone.request_repaint();
                                }
                                crate::history_sync::PHONE_SYNC_RUNNING
                                    .store(false, Ordering::SeqCst);
                            });
                        }
                        WorkerCmd::SetProxy { proxy_url } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let res = {
                                    let mut s = session_clone.lock().await;
                                    let r = s
                                        .set_proxy(Some(&proxy_url))
                                        .map_err(|e| e.to_string());
                                    if r.is_ok() {
                                        let _ = s.save_to_file("session.json");
                                    }
                                    r
                                };
                                let _ = gui_tx_clone.send(GuiEvent::ProxyUpdated(res));
                                ctx_clone.request_repaint();
                            });
                        }
                        WorkerCmd::DownloadFile {
                            url,
                            file_name,
                            download_dir,
                            backup_scope,
                        } => {
                            if let Some(id) = url.strip_prefix("backup-media:").map(str::to_owned) {
                                let tx = gui_tx.clone();
                                let ctx = egui_ctx.clone();
                                tokio::task::spawn_blocking(move || {
                                    let dir = if download_dir.trim().is_empty() {
                                        std::path::Path::new("downloads")
                                    } else {
                                        std::path::Path::new(download_dir.trim())
                                    };
                                    let result = save_backup_media(&backup_scope, &id, &file_name, dir);
                                    let _ = tx.send(GuiEvent::FileDownloaded(result));
                                    ctx.request_repaint();
                                });
                                continue;
                            }
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let (client, uin) = {
                                    let s = session_clone.lock().await;
                                    (
                                        s.http.clone(),
                                        s.login.as_ref().map(|l| l.uin.clone()).unwrap_or_default(),
                                    )
                                };
                                let res = download_attachment_with_original_name(
                                    &client,
                                    &url,
                                    &file_name,
                                    &download_dir,
                                    &uin,
                                )
                                .await;
                                let _ = gui_tx_clone.send(GuiEvent::FileDownloaded(res));
                                ctx_clone.request_repaint();
                            });
                        }
                        WorkerCmd::SaveMedia { url, file_name, backup_scope } => {
                            if let Some(id) = url.strip_prefix("backup-media:").map(str::to_owned) {
                                let tx = gui_tx.clone();
                                let ctx = egui_ctx.clone();
                                tokio::task::spawn_blocking(move || {
                                    let dir = crate::account_manager::os_downloads_dir();
                                    let result = save_backup_media(&backup_scope, &id, &file_name, &dir);
                                    let _ = tx.send(GuiEvent::MediaSaved { url, result });
                                    ctx.request_repaint();
                                });
                                continue;
                            }
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let client = session_clone.lock().await.http.clone();
                                let result =
                                    save_media_to_downloads(&client, &url, &file_name).await;
                                let _ = gui_tx_clone.send(GuiEvent::MediaSaved { url, result });
                                ctx_clone.request_repaint();
                            });
                        }
                        WorkerCmd::FetchDocPreview {
                            msg_id,
                            url,
                            file_name,
                        } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                let client = { session_clone.lock().await.clone().http };
                                let res = download_preview_bytes(&client, &url).await;
                                match res {
                                    Ok(bytes) => {
                                        let ext = crate::chat::attachment_file_extension(&file_name);
                                        // Extract trên blocking thread (zip/pdf CPU-bound).
                                        let extracted = tokio::task::spawn_blocking(move || {
                                            crate::doc_preview::extract_text(&bytes, &ext)
                                        })
                                        .await
                                        .map_err(|e| format!("Lỗi tác vụ trích text: {e}"))
                                        .and_then(|r| r);
                                        match extracted {
                                            Ok(text) => {
                                                let _ = gui_tx_clone.send(
                                                    GuiEvent::DocPreviewReady { msg_id, text },
                                                );
                                            }
                                            Err(err) => {
                                                let _ = gui_tx_clone.send(
                                                    GuiEvent::DocPreviewFailed { msg_id, err },
                                                );
                                            }
                                        }
                                    }
                                    Err(err) => {
                                        let _ = gui_tx_clone
                                            .send(GuiEvent::DocPreviewFailed { msg_id, err });
                                    }
                                }
                                ctx_clone.request_repaint();
                            });
                        }
                        WorkerCmd::FetchVideoThumbnail { key, url } => {
                            let session_clone = session.clone();
                            let gui_tx_clone = gui_tx.clone();
                            let ctx_clone = egui_ctx.clone();
                            tokio::spawn(async move {
                                // No ffmpeg -> no thumbnail, no crash: the bubble
                                // keeps its fallback card below.
                                if !crate::media::is_ffmpeg_available() {
                                    let _ = gui_tx_clone.send(GuiEvent::StickerImageFailed {
                                        key,
                                        permanent: false,
                                    });
                                    ctx_clone.request_repaint();
                                    return;
                                }
                                let bytes = {
                                    let client = { session_clone.lock().await.clone().http };
                                    match client.get(&url).send().await {
                                        Ok(resp) if resp.status().is_success() => {
                                            resp.bytes().await.ok().map(|b| b.to_vec())
                                        }
                                        _ => None,
                                    }
                                };
                                let Some(bytes) = bytes else {
                                    let _ = gui_tx_clone.send(GuiEvent::StickerImageFailed {
                                        key,
                                        permanent: false,
                                    });
                                    ctx_clone.request_repaint();
                                    return;
                                };
                                let frame = tokio::task::spawn_blocking(move || {
                                    extract_first_video_frame(&bytes)
                                })
                                .await
                                .ok()
                                .flatten();
                                let Some(rgba) = frame else {
                                    let _ = gui_tx_clone.send(GuiEvent::StickerImageFailed {
                                        key,
                                        permanent: false,
                                    });
                                    ctx_clone.request_repaint();
                                    return;
                                };
                                let size = [rgba.width() as usize, rgba.height() as usize];
                                let pixels = rgba.as_flat_samples();
                                let color_img = egui::ColorImage::from_rgba_unmultiplied(
                                    size,
                                    pixels.as_slice(),
                                );
                                let _ = gui_tx_clone.send(GuiEvent::StickerImageReady {
                                    key,
                                    image: color_img,
                                });
                                ctx_clone.request_repaint();
                            });
                        }
                        WorkerCmd::SendTyping {
                            thread_id,
                            is_group,
                        } => {
                            let session_clone = session.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                let _ = crate::chat::send_typing_indicator(&s, &thread_id, is_group).await;
                            });
                        }
                        WorkerCmd::SendSeen {
                            thread_id,
                            is_group,
                            last_msg_id,
                        } => {
                            let session_clone = session.clone();
                            tokio::spawn(async move {
                                let s = session_clone.lock().await.clone();
                                let _ = crate::chat::send_seen_v2(&s, &thread_id, is_group, &last_msg_id).await;
                            });
                        }
                    }
                }
            });
        })
    {
        let _ = gui_tx_spawn_err.send(GuiEvent::StatusUpdate(format!(
            "Không thể khởi tạo luồng nền zalo-worker: {err}"
        )));
    }
}

const GITHUB_REPO: &str = "ctdoteam1110/ctdozlite";

pub(crate) async fn fetch_github_latest_release() -> Result<UpdateCheckResult, String> {
    let current_ver = env!("CARGO_PKG_VERSION").to_string();
    let client = reqwest::Client::builder()
        .user_agent(format!("ctdozlite/{current_ver}"))
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|e| format!("Khởi tạo HTTP client thất bại: {e}"))?;

    let latest_url = format!("https://api.github.com/repos/{GITHUB_REPO}/releases/latest");
    let mut rel_json: Option<serde_json::Value> = None;

    if let Ok(resp) = client
        .get(&latest_url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .await
    {
        if resp.status().is_success() {
            if let Ok(v) = resp.json::<serde_json::Value>().await {
                rel_json = Some(v);
            }
        }
    }

    if rel_json.is_none() {
        let list_url = format!("https://api.github.com/repos/{GITHUB_REPO}/releases?per_page=5");
        if let Ok(resp) = client
            .get(&list_url)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(arr) = resp.json::<serde_json::Value>().await {
                    if let Some(first) = arr
                        .as_array()
                        .and_then(|a| {
                            a.iter()
                                .find(|r| {
                                    !r.get("draft").and_then(|v| v.as_bool()).unwrap_or(false)
                                })
                                .or_else(|| a.first())
                        })
                        .cloned()
                    {
                        rel_json = Some(first);
                    }
                }
            }
        }
    }

    // Rate-limit resilient fallback: fetch static `latest.json` directly from GitHub Release CDN
    if rel_json.is_none() {
        let cdn_manifest_url =
            format!("https://github.com/{GITHUB_REPO}/releases/latest/download/latest.json");
        if let Ok(resp) = client.get(&cdn_manifest_url).send().await {
            if resp.status().is_success() {
                if let Ok(manifest) = resp.json::<serde_json::Value>().await {
                    rel_json = Some(manifest);
                }
            }
        }
    }

    let Some(rel) = rel_json else {
        return Err("Không truy cập được máy chủ GitHub Releases API".into());
    };

    let mut meta = crate::updater::parse_github_release_value(
        &rel,
        &current_ver,
        GITHUB_REPO,
        std::env::consts::OS,
        std::env::consts::ARCH,
    );

    if meta.expected_sha256.is_none() {
        if let (Some(ref s_url), Some(ref b_name)) = (&meta.sha256sums_url, &meta.asset_name) {
            if let Ok(resp) = client.get(s_url).send().await {
                if let Ok(txt) = resp.text().await {
                    meta.expected_sha256 = crate::updater::parse_sha256sums_for_asset(&txt, b_name);
                }
            }
        }
    }

    Ok(UpdateCheckResult {
        current_version: meta.current_version,
        latest_version: meta.latest_version,
        has_update: meta.has_update,
        release_title: meta.release_title,
        release_notes: meta.release_notes,
        html_url: meta.html_url,
        download_url: meta.download_url,
        asset_name: meta.asset_name,
        asset_size: meta.asset_size,
        expected_sha256: meta.expected_sha256,
        published_at: meta.published_at,
    })
}

/// Stream-download the release asset from GitHub Releases with real-time progress reporting,
/// verify binary integrity (PE/ELF magic + SHA-256 checksum when provided) via [`crate::updater`],
/// and atomically replace the running executable in-place with automatic rollback on failure.
async fn apply_github_release_update(
    download_url: &str,
    asset_name: &str,
    target_version: &str,
    expected_sha256: Option<&str>,
    gui_tx: &GuiTx,
    ctx: &egui::Context,
) -> Result<bool, String> {
    let client = reqwest::Client::builder()
        .user_agent(format!("ctdozlite/{target_version}"))
        .timeout(Duration::from_secs(240))
        .build()
        .map_err(|e| format!("Khởi tạo HTTP client thất bại: {e}"))?;

    let req = crate::updater::DownloadRequest {
        url: download_url,
        asset_name,
        expected_sha256,
        expected_size: None,
        limits: crate::updater::DownloadLimits::default(),
    };

    let bytes = crate::updater::download_release(&client, &req, |downloaded, total| {
        let _ = gui_tx.send(GuiEvent::UpdateDownloadProgress { downloaded, total });
        ctx.request_repaint();
    })
    .await?;

    let name_low = asset_name.to_lowercase();
    let is_portable_bin =
        (cfg!(target_os = "windows") && name_low.ends_with(".exe") && !name_low.contains("setup"))
            || (cfg!(target_os = "linux") && name_low.ends_with(".appimage"));

    if is_portable_bin {
        let exe_path = std::env::current_exe().map(|exe| {
            if cfg!(target_os = "linux") {
                crate::updater::portable_install_path(
                    exe,
                    std::env::var_os("APPIMAGE"),
                    std::env::var_os("APPDIR"),
                )
            } else {
                exe
            }
        });
        if let Ok(exe_path) = exe_path {
            #[cfg(target_os = "windows")]
            {
                // On Windows a running .exe cannot be overwritten directly, so rename current exe
                // to `.exe.old` and atomically place the new portable binary at `exe_path`.
                let new_path = exe_path.with_extension("exe.new");
                let old_path = exe_path.with_extension("exe.old");
                if std::fs::write(&new_path, &bytes).is_ok() {
                    let _ = std::fs::remove_file(&old_path);
                    if std::fs::rename(&exe_path, &old_path).is_ok() {
                        if std::fs::rename(&new_path, &exe_path).is_ok() {
                            let args: Vec<String> = std::env::args().skip(1).collect();
                            if std::process::Command::new(&exe_path)
                                .args(&args)
                                .spawn()
                                .is_ok()
                            {
                                return Ok(true);
                            }
                            let _ = std::fs::rename(&old_path, &exe_path);
                        } else {
                            let _ = std::fs::rename(&old_path, &exe_path);
                        }
                    }
                    let _ = std::fs::remove_file(&new_path);
                }
            }
            #[cfg(not(target_os = "windows"))]
            {
                let args: Vec<String> = std::env::args().skip(1).collect();
                if crate::updater::install_release(
                    &bytes,
                    &crate::updater::InstallTarget::Portable(exe_path),
                    |installed_path| {
                        std::process::Command::new(installed_path)
                            .args(&args)
                            .spawn()
                            .map(|_| ())
                            .map_err(|e| e.to_string())
                    },
                )
                .is_ok()
                {
                    return Ok(true);
                }
            }
        }
    }

    // Fallback / Installer mode: save to Downloads (or current directory) via transactional installer
    let dl_dir = std::env::var("USERPROFILE")
        .ok()
        .map(|p| std::path::PathBuf::from(p).join("Downloads"))
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .map(|h| std::path::PathBuf::from(h).join("Downloads"))
        })
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    let _ = std::fs::create_dir_all(&dl_dir);
    let dest_path = dl_dir.join(asset_name);

    crate::updater::install_release(
        &bytes,
        &crate::updater::InstallTarget::Installer(dest_path),
        |installer_path| {
            #[cfg(target_os = "windows")]
            {
                std::process::Command::new(installer_path)
                    .spawn()
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            }
            #[cfg(target_os = "macos")]
            {
                std::process::Command::new("open")
                    .arg(installer_path)
                    .spawn()
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            }
            #[cfg(not(any(target_os = "windows", target_os = "macos")))]
            {
                std::process::Command::new("xdg-open")
                    .arg(installer_path)
                    .spawn()
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            }
        },
    )?;
    Ok(false)
}

/// Stream an HTTP response body chunk-by-chunk directly into a newly created unique file on disk,
/// using a bounded channel so RAM stays O(1) regardless of file size.
/// Automatically removes the partial file if any network or disk I/O error occurs.
pub(crate) async fn stream_response_to_unique_file(
    resp: &mut reqwest::Response,
    target_dir: std::path::PathBuf,
    file_name: String,
) -> Result<(String, std::path::PathBuf), String> {
    let (file, final_name, dest_path) = tokio::task::spawn_blocking(move || {
        crate::storage_manager::create_unique_file_atomic(&target_dir, &file_name)
    })
    .await
    .map_err(|e| format!("Lỗi tác vụ tạo file: {e}"))??;

    let (tx, mut rx) = tokio::sync::mpsc::channel::<Option<Vec<u8>>>(4);
    let writer_path = dest_path.clone();
    let writer_task = tokio::task::spawn_blocking(move || -> Result<(), String> {
        use std::io::Write;

        let mut writer = std::io::BufWriter::with_capacity(64 * 1024, file);
        let mut completed = false;
        while let Some(msg) = rx.blocking_recv() {
            match msg {
                Some(chunk) => {
                    if let Err(e) = writer.write_all(&chunk) {
                        drop(writer);
                        let _ = std::fs::remove_file(&writer_path);
                        return Err(format!("Không thể ghi tập tin: {e}"));
                    }
                }
                None => {
                    completed = true;
                    break;
                }
            }
        }
        if !completed {
            drop(writer);
            let _ = std::fs::remove_file(&writer_path);
            return Err("Quá trình tải tập tin bị gián đoạn.".to_string());
        }
        if let Err(e) = writer.flush() {
            drop(writer);
            let _ = std::fs::remove_file(&writer_path);
            return Err(format!("Không thể ghi tập tin: {e}"));
        }
        Ok(())
    });

    let mut stream_err: Option<String> = None;
    loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                if tx.send(Some(chunk.to_vec())).await.is_err() {
                    break;
                }
            }
            Ok(None) => {
                let _ = tx.send(None).await;
                break;
            }
            Err(e) => {
                stream_err = Some(format!("Lỗi đọc dữ liệu tập tin: {e}"));
                break;
            }
        }
    }
    drop(tx);

    let writer_res = writer_task
        .await
        .map_err(|e| format!("Lỗi tác vụ lưu file: {e}"));
    if let Some(err) = stream_err {
        return Err(err);
    }
    writer_res??;
    Ok((final_name, dest_path))
}

/// Download a Zalo file attachment (`share.file` / `chat.file` / `/renewMedia`) and save it
/// inside `download_dir/<account_uin>` using the sender's original filename instead of
/// `renewMedia.doc` (#74), streaming directly to disk without buffering the whole file in RAM.
async fn download_attachment_with_original_name(
    client: &reqwest::Client,
    url: &str,
    file_name: &str,
    download_dir: &str,
    account_uin: &str,
) -> Result<(String, String), String> {
    let clean_name = crate::chat::resolve_attachment_file_name(Some(file_name), file_name, url);
    let mut resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Không thể tải tập tin: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Máy chủ trả về mã HTTP {}", resp.status()));
    }

    let _ = download_dir;
    let category = crate::storage_manager::MediaCategory::from_filename(&clean_name);
    let target_dir = crate::storage_manager::ensure_media_category_dir(account_uin, category);

    let (final_name, dest_path) =
        stream_response_to_unique_file(&mut resp, target_dir, clean_name).await?;
    Ok((final_name, dest_path.display().to_string()))
}

/// Download a photo or video and save it straight into the OS Downloads folder (no
/// per-account subfolder), streaming directly to disk so large videos do not spike RAM.
async fn save_media_to_downloads(
    client: &reqwest::Client,
    url: &str,
    hint: &str,
) -> Result<(String, String), String> {
    let mut resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Không thể tải tập tin: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Máy chủ trả về mã HTTP {}", resp.status()));
    }
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let name = media_file_name(hint, url, &content_type, crate::login::unix_now());
    let uin = crate::account_manager::active_uin();
    let category = crate::storage_manager::MediaCategory::from_filename(&name);
    let media_dir = crate::storage_manager::ensure_media_category_dir(&uin, category);
    let target_dir = crate::account_manager::os_downloads_dir();
    let (final_name, dest_path) =
        stream_response_to_unique_file(&mut resp, target_dir, name.clone()).await?;
    let copy_src = dest_path.clone();
    let _ = tokio::task::spawn_blocking(move || {
        let media_copy = media_dir.join(&name);
        if !media_copy.exists() {
            let _ = std::fs::copy(&copy_src, &media_copy);
        }
    })
    .await;
    Ok((final_name, dest_path.display().to_string()))
}

const MEDIA_EXTENSIONS: [&str; 12] = [
    "jpg", "jpeg", "png", "webp", "gif", "bmp", "heic", "mp4", "mov", "webm", "mkv", "m4v",
];

/// Pick a safe file name for saved media: the hint when it already carries a media extension,
/// else the URL's last path segment, else `zalo_<ts>`; the extension comes from the
/// `Content-Type` when neither source has one.
fn media_file_name(hint: &str, url: &str, content_type: &str, ts: i64) -> String {
    fn media_ext(name: &str) -> Option<&str> {
        let (stem, ext) = name.rsplit_once('.')?;
        (!stem.is_empty() && MEDIA_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
            .then_some(ext)
    }
    fn sanitize(name: &str) -> String {
        let cleaned: String = name
            .chars()
            .map(|c| match c {
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
                c if c.is_control() => '_',
                c => c,
            })
            .collect();
        cleaned.trim().trim_matches('.').to_string()
    }

    let hint = sanitize(hint);
    if media_ext(&hint).is_some() {
        return hint;
    }
    let path = url.split(['?', '#']).next().unwrap_or_default();
    let segment = sanitize(path.rsplit('/').next().unwrap_or_default());
    if media_ext(&segment).is_some() {
        return segment;
    }
    let mime = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let ext = match mime.as_str() {
        "image/png" => "png",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/bmp" => "bmp",
        "image/heic" => "heic",
        "video/quicktime" => "mov",
        "video/webm" => "webm",
        m if m.starts_with("video/") => "mp4",
        _ => "jpg",
    };
    format!("zalo_{ts}.{ext}")
}

/// Download attachment bytes for in-app preview, bounded at 10 MiB (no disk write).
async fn fetch_and_parse_zinstant_card(
    url: &str,
    base: &crate::chat::OaRichCard,
) -> Option<crate::chat::OaRichCard> {
    const MAX_ZINSTANT_HTML_BYTES: usize = 512 * 1024;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .ok()?;
    let mut resp = client
        .get(url)
        .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64)")
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    if resp
        .content_length()
        .is_some_and(|len| len > MAX_ZINSTANT_HTML_BYTES as u64)
    {
        return None;
    }
    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await.ok()? {
        if buf.len().saturating_add(chunk.len()) > MAX_ZINSTANT_HTML_BYTES {
            return None;
        }
        buf.extend_from_slice(&chunk);
    }
    let html = String::from_utf8_lossy(&buf);
    crate::chat::parse_zinstant_html(&html, base)
}

async fn download_preview_bytes(
    client: &reqwest::Client,
    url: &str,
) -> Result<Vec<u8>, String> {
    let mut resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Không thể tải tập tin: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Máy chủ trả về mã HTTP {}", resp.status()));
    }
    if resp
        .content_length()
        .is_some_and(|len| len > crate::doc_preview::MAX_PREVIEW_BYTES as u64)
    {
        return Err("File quá lớn để xem trước (>10MB), hãy tải về.".to_string());
    }
    let cap = resp
        .content_length()
        .map(|len| len.min(crate::doc_preview::MAX_PREVIEW_BYTES as u64) as usize)
        .unwrap_or(0);
    let mut buf = Vec::with_capacity(cap);
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("Lỗi đọc dữ liệu tập tin: {e}"))?
    {
        if buf.len().saturating_add(chunk.len()) > crate::doc_preview::MAX_PREVIEW_BYTES {
            return Err("File quá lớn để xem trước (>10MB), hãy tải về.".to_string());
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

/// Maximum pixel dimension for decoded GUI textures by key prefix.
pub(crate) fn target_decode_max_dim(key: &str) -> u32 {
    if key.starts_with("avt_") || key.starts_with("ava_") {
        128
    } else if key.starts_with("hd_") {
        2048
    } else {
        720
    }
}

/// Extract the first video frame via the system `ffmpeg` into a downscaled RGBA thumbnail.
/// Called on a blocking thread; returns `None` on any failure (no ffmpeg, bad bytes,
/// decode error) so the caller can keep the fallback card.
/// Decode an image in memory using `image::load_from_memory` (PNG/JPEG/GIF/WebP/BMP/ICO/TIFF/QOI/PNM),
/// then extension-hinted `load_from_memory_with_format` (e.g. TGA), falling back to `ffmpeg` pipe
/// transcoding (e.g. AVIF/HEIC/JXL) when available.
fn decode_image_with_fallback(
    bytes: &[u8],
    hint_url_or_path: &str,
) -> Option<(image::DynamicImage, Option<Vec<u8>>)> {
    if let Ok(img) = image::load_from_memory(bytes) {
        return Some((img, None));
    }
    let clean_hint = hint_url_or_path
        .split(['?', '#'])
        .next()
        .unwrap_or(hint_url_or_path);
    if let Some(ext) = std::path::Path::new(clean_hint)
        .extension()
        .and_then(|e| e.to_str())
    {
        if let Some(fmt) = image::ImageFormat::from_extension(ext) {
            if let Ok(img) = image::load_from_memory_with_format(bytes, fmt) {
                return Some((img, None));
            }
        }
    }
    if !crate::media::is_ffmpeg_available() {
        return None;
    }
    let png_bytes = transcode_pipe_to_png_with_ffmpeg(bytes, None)?;
    let img = image::load_from_memory(&png_bytes).ok()?;
    Some((img, Some(png_bytes)))
}

/// Transcode stdin media bytes to PNG via `ffmpeg` without flashing a console window on Windows.
fn transcode_pipe_to_png_with_ffmpeg(bytes: &[u8], vf: Option<&str>) -> Option<Vec<u8>> {
    let mut cmd = crate::media::ffmpeg_command();
    cmd.args(["-hide_banner", "-loglevel", "error", "-i", "pipe:0", "-vframes", "1"]);
    if let Some(filter) = vf {
        cmd.args(["-vf", filter]);
    }
    cmd.args(["-f", "image2pipe", "-vcodec", "png", "pipe:1"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let mut child = cmd.spawn().ok()?;
    use std::io::Write;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(bytes);
    }
    let out = child.wait_with_output().ok()?;
    if !out.status.success() || out.stdout.is_empty() {
        return None;
    }
    Some(out.stdout)
}

fn extract_first_video_frame(bytes: &[u8]) -> Option<image::RgbaImage> {
    // Lấy kích thước frame đã scale trực tiếp từ header PNG của ffmpeg
    // (image2pipe + png): không còn lệch 480x360 vs 320x240 (#4226).
    let png_bytes = transcode_pipe_to_png_with_ffmpeg(bytes, Some("scale=480:-1"))?;
    image::load_from_memory(&png_bytes).ok().map(|d| d.to_rgba8())
}


pub(crate) fn capture_screen_interactive(gui_tx: crate::gui::GuiTx, ctx: egui::Context) {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", "Start-Process ms-screenclip:"])
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .status();
        let _ = gui_tx.send(crate::gui::GuiEvent::StatusUpdate(
            "Đã mở công cụ chụp ảnh màn hình — sau khi chụp hãy nhấn Ctrl+V để dán".into(),
        ));
        ctx.request_repaint();
    }

    #[cfg(not(target_os = "windows"))]
    {
        let now = crate::login::unix_now();
        let temp_path = std::env::temp_dir().join(format!("ctdozlite_screenshot_{now}.png"));

        #[cfg(target_os = "macos")]
        let status = std::process::Command::new("/usr/sbin/screencapture")
            .args(["-i", "-x", temp_path.to_str().unwrap_or("")])
            .status();

        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let status = {
            let temp_str = temp_path.to_str().unwrap_or("");
            std::process::Command::new("flameshot")
                .args(["gui", "-r", "-p", temp_str])
                .status()
                .or_else(|_| {
                    std::process::Command::new("gnome-screenshot")
                        .args(["-a", "-f", temp_str])
                        .status()
                })
                .or_else(|_| {
                    std::process::Command::new("spectacle")
                        .args(["-b", "-r", "-o", temp_str])
                        .status()
                })
                .or_else(|_| {
                    std::process::Command::new("scrot")
                        .args(["-s", temp_str])
                        .status()
                })
        };

        if let Ok(st) = status {
            if st.success() && temp_path.exists() {
                if let Ok(meta) = std::fs::metadata(&temp_path) {
                    if meta.len() > 0 {
                        if let Ok(bytes) = std::fs::read(&temp_path) {
                            if let Ok(dyn_img) = image::load_from_memory(&bytes) {
                                if let Some((final_path, w, h, col_img)) =
                                    crate::gui::messages::finalize_clipboard_rgba_image(
                                        dyn_img.to_rgba8(),
                                    )
                                {
                                    let _ = std::fs::remove_file(&temp_path);
                                    let _ = gui_tx.send(crate::gui::GuiEvent::ScreenshotCaptured {
                                        path: final_path,
                                        width: w,
                                        height: h,
                                        image: col_img,
                                    });
                                    ctx.request_repaint();
                                    return;
                                }
                            }
                        }
                    }
                }
            }
        }
        let _ = std::fs::remove_file(&temp_path);
        let _ = gui_tx.send(crate::gui::GuiEvent::StatusUpdate(
            "Đã huỷ chụp màn hình".into(),
        ));
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod streaming_download_tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    fn unique_temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ctdozlite_stream_test_{}_{}_{}",
            tag,
            std::process::id(),
            crate::login::unix_now()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tokio::test]
    async fn stream_response_to_unique_file_writes_multi_chunk_and_deduplicates_name() {
        let payload: Vec<u8> = (0..(256 * 1024)).map(|i| (i % 251) as u8).collect();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server_payload = payload.clone();
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut req_buf = [0u8; 1024];
                let _ = tokio::io::AsyncReadExt::read(&mut sock, &mut req_buf).await;
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    server_payload.len()
                );
                sock.write_all(header.as_bytes()).await.unwrap();
                for part in server_payload.chunks(16 * 1024) {
                    sock.write_all(part).await.unwrap();
                }
                sock.shutdown().await.unwrap();
            }
        });

        let dir = unique_temp_dir("ok");
        let client = reqwest::Client::new();
        let url = format!("http://{addr}/file.bin");

        let mut resp1 = client.get(&url).send().await.unwrap();
        let (name1, path1) =
            stream_response_to_unique_file(&mut resp1, dir.clone(), "report.pdf".into())
                .await
                .unwrap();
        assert_eq!(name1, "report.pdf");
        assert_eq!(std::fs::read(&path1).unwrap(), payload);

        let mut resp2 = client.get(&url).send().await.unwrap();
        let (name2, path2) =
            stream_response_to_unique_file(&mut resp2, dir.clone(), "report.pdf".into())
                .await
                .unwrap();
        assert_eq!(name2, "report (1).pdf");
        assert_eq!(std::fs::read(&path2).unwrap(), payload);

        server.await.unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn stream_response_to_unique_file_removes_partial_file_on_truncated_stream() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut req_buf = [0u8; 1024];
            let _ = tokio::io::AsyncReadExt::read(&mut sock, &mut req_buf).await;
            let header = "HTTP/1.1 200 OK\r\nContent-Length: 500000\r\nConnection: close\r\n\r\n";
            sock.write_all(header.as_bytes()).await.unwrap();
            sock.write_all(&vec![b'A'; 4096]).await.unwrap();
            let _ = sock.shutdown().await;
        });

        let dir = unique_temp_dir("truncated");
        let client = reqwest::Client::new();
        let mut resp = client
            .get(format!("http://{addr}/broken.bin"))
            .send()
            .await
            .unwrap();
        let res = stream_response_to_unique_file(&mut resp, dir.clone(), "broken.bin".into()).await;
        assert!(res.is_err(), "truncated HTTP body must return error");

        let leftover: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert!(
            leftover.is_empty(),
            "partial download file must be cleaned up on stream error, found: {leftover:?}"
        );

        server.await.unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

fn load_backup_image(
    account: &str,
    media_id: &str,
    max_dim: u32,
) -> Result<egui::ColorImage, BackupImageError> {
    const MAX_FILE_BYTES: i64 = crate::backup::MAX_BACKUP_PREVIEW_BYTES as i64;
    if max_dim == 0 {
        return Err(BackupImageError::Transient);
    }
    let bytes: Vec<u8> = {
        let store = crate::store::MessageStore::open_for_backup_account(account)
            .map_err(|_| BackupImageError::Transient)?;
        store
            .conn
            .query_row(
                "SELECT CASE WHEN preview_data IS NOT NULL THEN
                     CASE WHEN length(preview_data)<=?2 THEN preview_data END
                 WHEN length(data)<=?2 THEN data END
                 FROM backup_media WHERE msg_id=?1",
                rusqlite::params![media_id, MAX_FILE_BYTES],
                |row| row.get::<_, Option<Vec<u8>>>(0),
            )
            .map_err(|error| match error {
                rusqlite::Error::QueryReturnedNoRows => BackupImageError::Permanent,
                _ => BackupImageError::Transient,
            })?
            .ok_or(BackupImageError::Permanent)?
    };
    let rgba = crate::backup::decode_backup_image(&bytes)
        .map_err(|_| BackupImageError::Permanent)?;
    let mut image = image::DynamicImage::ImageRgba8(rgba);
    if image.width() > max_dim || image.height() > max_dim {
        image = image.thumbnail(max_dim, max_dim);
    }
    let rgba = image.into_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Ok(egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}

fn save_backup_media(
    scope: &BackupMediaScope,
    msg_id: &str,
    file_name: &str,
    dir: &std::path::Path,
) -> Result<(String, String), String> {
    if !scope.is_current() {
        return Err("Tài khoản đã thay đổi".into());
    }
    let store = crate::store::MessageStore::open_for_backup_account(&scope.account_id)
        .map_err(|_| "Không thể mở dữ liệu cục bộ".to_string())?;
    let extension: String = store
        .conn
        .query_row(
            "SELECT extension FROM backup_media WHERE msg_id=?1",
            [msg_id],
            |r| r.get(0),
        )
        .map_err(|_| "Không tìm thấy tệp đã khôi phục".to_string())?;
    let mut name = crate::chat::resolve_attachment_file_name(Some(file_name), file_name, "");
    if std::path::Path::new(&name).extension().is_none()
        && extension.bytes().all(|b| b.is_ascii_alphanumeric())
        && extension.len() <= 8
    {
        name.push('.');
        name.push_str(&extension);
    }
    std::fs::create_dir_all(dir).map_err(|_| "Không thể tạo thư mục lưu tệp".to_string())?;
    for suffix in 0..10000u32 {
        let chosen = if suffix == 0 {
            name.clone()
        } else {
            let path = std::path::Path::new(&name);
            let stem = path.file_stem().and_then(|x| x.to_str()).unwrap_or("file");
            match path.extension().and_then(|x| x.to_str()) {
                Some(ext) => format!("{stem} ({suffix}).{ext}"),
                None => format!("{stem} ({suffix})"),
            }
        };
        let dest = dir.join(&chosen);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&dest)
        {
            Ok(mut file) => {
                if crate::backup::copy_backup_media(&store, msg_id, &mut file)
                    .and_then(|_| file.sync_all().map_err(Into::into))
                    .is_err()
                {
                    drop(file);
                    let _ = std::fs::remove_file(&dest);
                    return Err("Không thể lưu tệp đã khôi phục".to_string());
                }
                return Ok((chosen, dest.to_string_lossy().into_owned()));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err("Không thể tạo tệp đích".to_string()),
        }
    }
    Err("Không thể tìm tên tệp còn trống".to_string())
}
