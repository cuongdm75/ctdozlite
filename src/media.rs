//! Phase 2 VoIP media: Opus encode/decode + RTP over UDP.
//!
//! v1: captures mic, encodes Opus, sends RTP to `rtp_addr`; receives RTP,
//! decodes Opus, plays to speaker. Simple blocking loop with 20 ms frames.
//! No jitter buffer / resampling / echo cancellation yet.

use anyhow::{anyhow, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use opus::{Channels as OpusChannels, Decoder, Encoder};
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::UdpSocket;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Mutex, OnceLock,
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const SAMPLE_RATE: u32 = 16000;
const FRAME_SAMPLES: usize = 320; // 20 ms @ 16 kHz
const MAX_TX_INJECT_SAMPLES: usize = (SAMPLE_RATE as usize) * 600;
const MAX_RX_RECORD_SAMPLES: usize = (SAMPLE_RATE as usize) * 300;

static SELECTED_MIC_DEVICE: Mutex<String> = Mutex::new(String::new());
static SELECTED_CAMERA_DEVICE: Mutex<String> = Mutex::new(String::new());
static CACHED_DEVICES: Mutex<Option<(Vec<String>, Vec<String>)>> = Mutex::new(None);
static DEVICES_SCANNING: AtomicBool = AtomicBool::new(false);
static SHARED_CAM_H264: Mutex<(u64, Vec<u8>, Vec<u8>)> = Mutex::new((0, Vec::new(), Vec::new()));
static MIC_GAIN_PERCENT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(100);
static MIC_LEVEL_PERMILLE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static REMOTE_AUDIO_ACTIVE: AtomicBool = AtomicBool::new(false);
static VIRTUAL_AUDIO_ONLY: AtomicBool = AtomicBool::new(false);
static VIRTUAL_VIDEO_SOURCE: OnceLock<Mutex<Option<String>>> = OnceLock::new();
static TX_INJECT_TIMELINE: OnceLock<Mutex<TxInjectTimeline>> = OnceLock::new();
static RX_AUDIO_TAP: OnceLock<Mutex<RxAudioTap>> = OnceLock::new();
static RX_EXPORT_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static MEDIA_OWNER_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static MEDIA_CALL_GEN_SEQ: AtomicU64 = AtomicU64::new(1);

/// Maximum total samples retained across all calls in `failed_exports` (5 minutes @ 16 kHz mono).
pub const MAX_FAILED_RX_EXPORT_TOTAL_SAMPLES: usize = MAX_RX_RECORD_SAMPLES;

#[derive(Default)]
struct TxInjectTimeline {
    call_id: Option<i64>,
    generation: u64,
    base_offset: u64,
    samples: VecDeque<f32>,
    readers: HashMap<u64, (u64, Option<u64>)>,
    next_reader_id: u64,
}

impl TxInjectTimeline {
    fn compact(&mut self) {
        let Some(min_cursor) = self
            .readers
            .values()
            .filter(|(_, req_gen)| req_gen.is_none_or(|g| g == self.generation))
            .map(|(cursor, _)| *cursor)
            .min()
        else {
            return;
        };
        let drain_n = min_cursor
            .saturating_sub(self.base_offset)
            .min(self.samples.len() as u64) as usize;
        if drain_n > 0 {
            self.samples.drain(..drain_n);
            self.base_offset += drain_n as u64;
        }
    }
}

struct TxInjectReaderGuard {
    id: u64,
}

impl TxInjectReaderGuard {
    fn new() -> Self {
        Self::new_for_gen(None)
    }

    fn new_for_gen(required_gen: Option<u64>) -> Self {
        let mut id = 0_u64;
        if let Ok(mut tl) = tx_inject_timeline().lock() {
            tl.next_reader_id = tl.next_reader_id.saturating_add(1).max(1);
            id = tl.next_reader_id;
            let start_pos = if required_gen.is_some_and(|g| g != tl.generation) {
                0
            } else {
                tl.base_offset
            };
            tl.readers.insert(id, (start_pos, required_gen));
        }
        Self { id }
    }
}

impl Drop for TxInjectReaderGuard {
    fn drop(&mut self) {
        if let Ok(mut tl) = tx_inject_timeline().lock() {
            tl.readers.remove(&self.id);
            tl.compact();
        }
    }
}

/// Public handle representing an active outgoing audio consumer registered on the TX timeline.
/// Dropping the handle unregisters the reader and compacts consumed samples.
pub struct TxInjectReader(TxInjectReaderGuard);

impl TxInjectReader {
    /// Pull up to `count` injected 16 kHz mono PCM samples for this active media stream reader.
    pub fn read_frame(&mut self, count: usize) -> Vec<f32> {
        read_tx_inject_frame(self.0.id, count)
    }
}

/// Register a reader on the outgoing call audio timeline for driving/testing media consumption.
pub fn register_tx_inject_reader() -> TxInjectReader {
    TxInjectReader(TxInjectReaderGuard::new())
}

/// Register a generation-scoped reader on the outgoing call audio timeline so stale media loops
/// stop draining or blocking compaction after a call owner replacement.
pub fn register_tx_inject_reader_for_gen(generation: u64) -> TxInjectReader {
    TxInjectReader(TxInjectReaderGuard::new_for_gen(Some(generation)))
}

#[derive(Clone)]
struct FailedRxExport {
    segment_id: u64,
    call_id: Option<i64>,
    owner_gen: u64,
    recording_id: u64,
    samples: Vec<f32>,
    thread_id: Option<String>,
    is_group: bool,
    seq: u64,
}

/// Metadata describing a retained failed RX recording eligible for retry.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct RetainedFailedExportInfo {
    pub segment_id: u64,
    pub call_id: Option<i64>,
    pub thread_id: Option<String>,
    pub is_group: bool,
    pub duration_ms: u64,
}

/// Metadata describing a failed RX recording evicted due to the shared memory budget.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct EvictedFailedExportInfo {
    pub call_id: Option<i64>,
    pub thread_id: Option<String>,
    pub is_group: bool,
}

/// Snapshot of retained failed RX exports and eviction counters across calls.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct FailedRxExportSummary {
    pub retained: Vec<RetainedFailedExportInfo>,
    pub total_retained_ms: u64,
    pub evicted_count: u64,
    pub evicted: Vec<EvictedFailedExportInfo>,
}

/// Lookup status for a failed RX export requested by `call_id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FailedExportLookup {
    Found(RetainedFailedExportInfo),
    Evicted(EvictedFailedExportInfo),
    NotFound,
}

#[derive(Default)]
struct RxAudioTap {
    active: bool,
    call_id: Option<i64>,
    generation: u64,
    recording_id: u64,
    next_recording_id: u64,
    thread_id: Option<String>,
    is_group: bool,
    samples: Vec<f32>,
    failed_exports: Vec<FailedRxExport>,
    next_segment_id: u64,
    next_failed_seq: u64,
    evicted_failed_exports: u64,
    evicted_history: VecDeque<EvictedFailedExportInfo>,
    started_at: i64,
}

/// Metadata describing an exported WAV recording captured from a live VoIP call.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct RecordedAudioInfo {
    pub path: String,
    pub duration_ms: u64,
    pub sample_rate: u32,
    pub channels: u16,
    pub bytes: usize,
}

fn media_owner_lock() -> &'static Mutex<()> {
    MEDIA_OWNER_LOCK.get_or_init(|| Mutex::new(()))
}

fn tx_inject_timeline() -> &'static Mutex<TxInjectTimeline> {
    TX_INJECT_TIMELINE.get_or_init(|| {
        Mutex::new(TxInjectTimeline {
            samples: VecDeque::with_capacity(SAMPLE_RATE as usize * 10),
            ..TxInjectTimeline::default()
        })
    })
}

fn rx_audio_tap() -> &'static Mutex<RxAudioTap> {
    RX_AUDIO_TAP.get_or_init(|| Mutex::new(RxAudioTap::default()))
}

fn rx_export_lock() -> &'static Mutex<()> {
    RX_EXPORT_LOCK.get_or_init(|| Mutex::new(()))
}

fn virtual_video_slot() -> &'static Mutex<Option<String>> {
    VIRTUAL_VIDEO_SOURCE.get_or_init(|| Mutex::new(None))
}

/// Enable or disable headless virtual-audio-only mode (skips OS `cpal` audio device setup).
pub fn set_virtual_audio_only(enabled: bool) {
    VIRTUAL_AUDIO_ONLY.store(enabled, Ordering::Relaxed);
}

/// Whether virtual-audio-only mode is currently active.
pub fn is_virtual_audio_only() -> bool {
    VIRTUAL_AUDIO_ONLY.load(Ordering::Relaxed)
}

/// Configure or clear a virtual camera source file (image or video) for headless video calls.
pub fn set_virtual_video_source(path: Option<&str>) {
    if let Ok(mut g) = virtual_video_slot().lock() {
        *g = path
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
    }
}

/// Return the currently configured virtual camera file path, if any.
pub fn virtual_video_source() -> Option<String> {
    virtual_video_slot().lock().ok().and_then(|g| g.clone())
}

/// Reset live outgoing TTS audio and stop/clear any active incoming RX audio tap while preserving
/// previously failed exports in `failed_exports` for manual retry.
pub fn reset_call_audio_buffers() {
    let _owner_guard = media_owner_lock().lock().ok();
    let tl_guard = tx_inject_timeline().lock().ok();
    let tap_guard = rx_audio_tap().lock().ok();
    if let Some(mut tl) = tl_guard {
        tl.call_id = None;
        tl.generation = 0;
        tl.base_offset = 0;
        tl.samples.clear();
        for (cursor, _) in tl.readers.values_mut() {
            *cursor = 0;
        }
    }
    if let Some(mut tap) = tap_guard {
        tap.active = false;
        tap.call_id = None;
        tap.generation = 0;
        tap.recording_id = 0;
        tap.thread_id = None;
        tap.is_group = false;
        tap.samples.clear();
        tap.started_at = 0;
    }
}

/// Clear all retained failed RX exports and eviction counters (explicit test/reset helper).
pub fn clear_failed_rx_exports() {
    if let Ok(mut tap) = rx_audio_tap().lock() {
        tap.failed_exports.clear();
        tap.next_segment_id = 0;
        tap.next_recording_id = 0;
        tap.next_failed_seq = 0;
        tap.evicted_failed_exports = 0;
        tap.evicted_history.clear();
    }
}

fn next_segment_id(tap: &mut RxAudioTap) -> u64 {
    tap.next_segment_id = tap.next_segment_id.saturating_add(1).max(1);
    tap.next_segment_id
}

fn next_recording_id(tap: &mut RxAudioTap) -> u64 {
    tap.next_recording_id = tap.next_recording_id.saturating_add(1).max(1);
    tap.next_recording_id
}

fn failed_segment_matches_live_owner(
    e: &FailedRxExport,
    target_key: Option<i64>,
    tap_gen: u64,
    tap_recording_id: u64,
    meta_tid: Option<&str>,
    meta_grp: bool,
) -> bool {
    if e.call_id != target_key {
        return false;
    }
    match target_key {
        None => tap_recording_id != 0 && e.recording_id == tap_recording_id,
        Some(_) => {
            let gen_ok = e.owner_gen == 0 || tap_gen == 0 || e.owner_gen == tap_gen;
            let meta_ok = match (e.thread_id.as_deref(), meta_tid) {
                (Some(a), Some(b)) => a == b && e.is_group == meta_grp,
                (None, None) => e.is_group == meta_grp,
                _ => false,
            };
            let rec_ok =
                tap_recording_id == 0 || e.recording_id == 0 || e.recording_id == tap_recording_id;
            gen_ok && meta_ok && rec_ok
        }
    }
}

/// Reset live TX/RX audio buffers only when the locked owner still matches `(call_id, generation)`,
/// preventing an evicted prior call destructor from wiping a newer call's buffers.
/// Preserves failed RX recording exports for retry.
pub fn reset_call_audio_buffers_if_owner(call_id: i64, generation: u64) {
    let _owner_guard = media_owner_lock().lock().ok();
    let tl_guard = tx_inject_timeline().lock().ok();
    let tap_guard = rx_audio_tap().lock().ok();
    if let Some(mut tl) = tl_guard {
        if tl.call_id == Some(call_id) && tl.generation == generation {
            tl.call_id = None;
            tl.generation = 0;
            tl.base_offset = 0;
            tl.samples.clear();
            for (cursor, _) in tl.readers.values_mut() {
                *cursor = 0;
            }
        }
    }
    if let Some(mut tap) = tap_guard {
        if tap.call_id == Some(call_id) && tap.generation == generation {
            tap.active = false;
            tap.call_id = None;
            tap.generation = 0;
            tap.recording_id = 0;
            tap.thread_id = None;
            tap.is_group = false;
            tap.samples.clear();
            tap.started_at = 0;
        }
    }
}

fn enforce_failed_exports_budget(tap: &mut RxAudioTap, keep_segment_id: Option<u64>) {
    if let Some(keep_id) = keep_segment_id {
        if let Some(entry) = tap
            .failed_exports
            .iter_mut()
            .find(|e| e.segment_id == keep_id)
        {
            if entry.samples.len() > MAX_FAILED_RX_EXPORT_TOTAL_SAMPLES {
                let drop_n = entry.samples.len() - MAX_FAILED_RX_EXPORT_TOTAL_SAMPLES;
                entry.samples.drain(..drop_n);
            }
        }
    }
    loop {
        let total: usize = tap.failed_exports.iter().map(|e| e.samples.len()).sum();
        if total <= MAX_FAILED_RX_EXPORT_TOTAL_SAMPLES {
            break;
        }
        let victim_idx = tap
            .failed_exports
            .iter()
            .enumerate()
            .filter(|(_, e)| Some(e.segment_id) != keep_segment_id)
            .min_by_key(|(_, e)| (e.seq, e.segment_id))
            .map(|(idx, _)| idx);
        let Some(idx) = victim_idx else {
            break;
        };
        let removed = tap.failed_exports.remove(idx);
        tap.evicted_failed_exports = tap.evicted_failed_exports.saturating_add(1);
        if tap.evicted_history.len() >= 64 {
            tap.evicted_history.pop_front();
        }
        tap.evicted_history.push_back(EvictedFailedExportInfo {
            call_id: removed.call_id,
            thread_id: removed.thread_id,
            is_group: removed.is_group,
        });
    }
}

fn apply_active_media_call_owner(
    tl: &mut TxInjectTimeline,
    tap: &mut RxAudioTap,
    call_id: Option<i64>,
    generation: u64,
) {
    if (tl.call_id.is_some() && (tl.call_id != call_id || tl.generation != generation))
        || call_id.is_none()
    {
        tl.base_offset = 0;
        tl.samples.clear();
        for (cursor, _) in tl.readers.values_mut() {
            *cursor = 0;
        }
    }
    tl.call_id = call_id;
    tl.generation = generation;

    if (tap.call_id.is_some() && (tap.call_id != call_id || tap.generation != generation))
        || call_id.is_none()
    {
        tap.active = false;
        tap.recording_id = 0;
        tap.thread_id = None;
        tap.is_group = false;
        tap.samples.clear();
        tap.started_at = 0;
    }
    tap.call_id = call_id;
    tap.generation = generation;
}

/// Associate queued TX/RX call audio buffers with `(call_id, generation)`, clearing live buffers
/// atomically whenever switching from a different prior owner while keeping failed exports intact.
pub fn set_active_media_call_owner(call_id: Option<i64>, generation: u64) {
    let _owner_guard = media_owner_lock().lock().ok();
    let Ok(mut tl) = tx_inject_timeline().lock() else {
        return;
    };
    let Ok(mut tap) = rx_audio_tap().lock() else {
        return;
    };
    apply_active_media_call_owner(&mut tl, &mut tap, call_id, generation);
}

/// Associate queued TX/RX call audio buffers with `call_id`, clearing stale buffers whenever
/// switching from a different prior call.
pub fn set_active_media_call_id(call_id: Option<i64>) {
    let _owner_guard = media_owner_lock().lock().ok();
    let Ok(mut tl) = tx_inject_timeline().lock() else {
        return;
    };
    let Ok(mut tap) = rx_audio_tap().lock() else {
        return;
    };
    let cur_gen = match call_id {
        Some(cid) => {
            if tl.call_id == Some(cid) {
                tl.generation
            } else {
                MEDIA_CALL_GEN_SEQ.fetch_add(1, Ordering::Relaxed)
            }
        }
        None => 0,
    };
    apply_active_media_call_owner(&mut tl, &mut tap, call_id, cur_gen);
}

/// Rebind live TX/RX call audio ownership when a group extra leg is promoted to the primary leg,
/// preserving live samples, recording tap metadata, and any retained failed export segments.
pub fn rebind_active_media_call_id(old_call_id: i64, new_call_id: i64, generation: u64) {
    if old_call_id == new_call_id {
        return;
    }
    let _owner_guard = media_owner_lock().lock().ok();
    let Ok(mut tl) = tx_inject_timeline().lock() else {
        return;
    };
    let Ok(mut tap) = rx_audio_tap().lock() else {
        return;
    };
    if tl.call_id == Some(old_call_id) && tl.generation == generation {
        tl.call_id = Some(new_call_id);
    }
    if tap.call_id == Some(old_call_id) && tap.generation == generation {
        tap.call_id = Some(new_call_id);
        for entry in tap.failed_exports.iter_mut().filter(|e| {
            e.call_id == Some(old_call_id) && (e.owner_gen == 0 || e.owner_gen == generation)
        }) {
            entry.call_id = Some(new_call_id);
            if entry.owner_gen == 0 {
                entry.owner_gen = generation;
            }
        }
    }
}

/// Enqueue 16 kHz mono `f32` PCM samples to be mixed into outgoing call audio.
/// Returns the number of samples accepted (bounded to 10 minutes total).
pub fn enqueue_call_audio_pcm(samples: &[f32]) -> usize {
    let Ok(mut tl) = tx_inject_timeline().lock() else {
        return 0;
    };
    let avail = MAX_TX_INJECT_SAMPLES.saturating_sub(tl.samples.len());
    let take = samples.len().min(avail);
    for &s in &samples[..take] {
        tl.samples.push_back(s.clamp(-1.0, 1.0));
    }
    take
}

/// Enqueue 16 kHz mono `f32` PCM samples only if `expected_call_id` still owns the TX timeline
/// under the timeline lock.
///
/// # Errors
/// Returns an error if the timeline mutex is poisoned or the active call changed/ended.
pub fn enqueue_call_audio_pcm_for_call(expected_call_id: i64, samples: &[f32]) -> Result<usize> {
    let mut tl = tx_inject_timeline()
        .lock()
        .map_err(|_| anyhow!("TX audio timeline mutex poisoned"))?;
    if tl.call_id != Some(expected_call_id) {
        return Err(anyhow!(
            "Cuộc gọi #{expected_call_id} đã thay đổi hoặc kết thúc trước khi phát âm thanh"
        ));
    }
    let avail = MAX_TX_INJECT_SAMPLES.saturating_sub(tl.samples.len());
    let take = samples.len().min(avail);
    for &s in &samples[..take] {
        tl.samples.push_back(s.clamp(-1.0, 1.0));
    }
    Ok(take)
}

/// Clear any queued outgoing call audio samples.
pub fn clear_call_audio_queue() {
    if let Ok(mut tl) = tx_inject_timeline().lock() {
        tl.base_offset = 0;
        tl.samples.clear();
        for (cursor, _) in tl.readers.values_mut() {
            *cursor = 0;
        }
    }
}

/// Clear queued outgoing call audio samples only when `expected_call_id` owns the TX timeline.
///
/// # Errors
/// Returns an error if the timeline mutex is poisoned or `expected_call_id` is no longer active.
pub fn clear_call_audio_queue_for_call(expected_call_id: i64) -> Result<()> {
    let mut tl = tx_inject_timeline()
        .lock()
        .map_err(|_| anyhow!("TX audio timeline mutex poisoned"))?;
    if tl.call_id != Some(expected_call_id) {
        return Err(anyhow!(
            "Cuộc gọi #{expected_call_id} đã thay đổi hoặc kết thúc trước khi xóa hàng đợi âm thanh"
        ));
    }
    tl.base_offset = 0;
    tl.samples.clear();
    for (cursor, _) in tl.readers.values_mut() {
        *cursor = 0;
    }
    Ok(())
}

/// Return the remaining duration (in milliseconds) of queued outgoing call audio.
pub fn call_audio_queue_ms() -> u64 {
    let len = tx_inject_timeline()
        .lock()
        .map(|tl| tl.samples.len())
        .unwrap_or(0);
    (len as u64 * 1000) / u64::from(SAMPLE_RATE)
}

fn read_tx_inject_frame(reader_id: u64, count: usize) -> Vec<f32> {
    let Ok(mut tl) = tx_inject_timeline().lock() else {
        return Vec::new();
    };
    let Some(&(cursor, req_gen)) = tl.readers.get(&reader_id) else {
        let n = tl.samples.len().min(count);
        return tl.samples.drain(..n).collect();
    };
    if req_gen.is_some_and(|g| g != tl.generation) {
        return Vec::new();
    }
    let rel = cursor.saturating_sub(tl.base_offset) as usize;
    if rel >= tl.samples.len() {
        return Vec::new();
    }
    let avail = tl.samples.len() - rel;
    let take = avail.min(count);
    let mut out = Vec::with_capacity(take);
    for i in 0..take {
        out.push(tl.samples[rel + i]);
    }
    if let Some((pos, _)) = tl.readers.get_mut(&reader_id) {
        *pos += take as u64;
    }
    tl.compact();
    out
}

fn push_rx_audio_tap_for_gen(expected_gen: Option<u64>, pcm: &[f32]) {
    let Ok(mut tap) = rx_audio_tap().lock() else {
        return;
    };
    if !tap.active || expected_gen.is_some_and(|g| g != tap.generation) {
        return;
    }
    let cur_key = tap.call_id;
    let failed_len: usize = tap
        .failed_exports
        .iter()
        .filter(|e| {
            failed_segment_matches_live_owner(
                e,
                cur_key,
                tap.generation,
                tap.recording_id,
                tap.thread_id.as_deref(),
                tap.is_group,
            )
        })
        .map(|e| e.samples.len())
        .sum();
    let used = tap.samples.len().saturating_add(failed_len);
    let avail = MAX_RX_RECORD_SAMPLES.saturating_sub(used);
    if avail == 0 {
        return;
    }
    let take = pcm.len().min(avail);
    tap.samples.extend_from_slice(&pcm[..take]);
}

/// Append received remote 16 kHz mono `f32` PCM samples to the active RX audio recording tap.
pub fn push_rx_audio_tap_samples(pcm: &[f32]) {
    push_rx_audio_tap_for_gen(None, pcm);
}

/// Append received remote 16 kHz mono `f32` PCM samples only if `generation` still owns the RX tap.
pub fn push_rx_audio_tap_samples_for_gen(generation: u64, pcm: &[f32]) {
    push_rx_audio_tap_for_gen(Some(generation), pcm);
}

/// Start (or restart) recording incoming remote call audio into the bounded RX PCM tap.
pub fn start_call_audio_recording() {
    if let Ok(mut tap) = rx_audio_tap().lock() {
        let cur_key = tap.call_id;
        let cur_gen = tap.generation;
        tap.recording_id = next_recording_id(&mut tap);
        tap.active = true;
        tap.samples.clear();
        if cur_key.is_some() {
            tap.failed_exports.retain(|e| {
                !(e.call_id == cur_key
                    && (e.owner_gen == 0 || cur_gen == 0 || e.owner_gen == cur_gen))
            });
        }
        tap.started_at = crate::login::unix_now();
    }
}

/// Start recording incoming remote call audio only if `expected_call_id` currently owns the RX tap.
///
/// # Errors
/// Returns an error if the tap mutex is poisoned or the call owner changed before start acquired the lock.
pub fn start_call_audio_recording_for_call(
    expected_call_id: i64,
    thread_id: Option<String>,
    is_group: bool,
) -> Result<()> {
    let mut tap = rx_audio_tap()
        .lock()
        .map_err(|_| anyhow!("RX audio tap mutex poisoned"))?;
    if tap.call_id != Some(expected_call_id) {
        return Err(anyhow!(
            "Cuộc gọi #{expected_call_id} không còn sở hữu bộ ghi âm hiện tại"
        ));
    }
    tap.recording_id = next_recording_id(&mut tap);
    tap.active = true;
    tap.thread_id = thread_id;
    tap.is_group = is_group;
    tap.samples.clear();
    let cur_gen = tap.generation;
    let cur_tid = tap.thread_id.clone();
    let cur_grp = tap.is_group;
    tap.failed_exports.retain(|e| {
        !(e.call_id == Some(expected_call_id)
            && (e.owner_gen == 0 || cur_gen == 0 || e.owner_gen == cur_gen)
            && e.thread_id == cur_tid
            && e.is_group == cur_grp)
    });
    tap.started_at = crate::login::unix_now();
    Ok(())
}

/// Return `(is_recording, recorded_duration_ms)` for the currently active call owner.
pub fn call_audio_recording_status() -> (bool, u64) {
    let Ok(tap) = rx_audio_tap().lock() else {
        return (false, 0);
    };
    let failed_len: usize = tap
        .failed_exports
        .iter()
        .filter(|e| {
            failed_segment_matches_live_owner(
                e,
                tap.call_id,
                tap.generation,
                tap.recording_id,
                tap.thread_id.as_deref(),
                tap.is_group,
            )
        })
        .map(|e| e.samples.len())
        .sum();
    let total = failed_len.saturating_add(tap.samples.len());
    let ms = (total as u64 * 1000) / u64::from(SAMPLE_RATE);
    (tap.active, ms)
}

/// Return `(is_recording, recorded_duration_ms)` scoped strictly to `expected_call_id`.
pub fn call_audio_recording_status_for_call(expected_call_id: Option<i64>) -> (bool, u64) {
    let Some(cid) = expected_call_id else {
        return (false, 0);
    };
    let Ok(tap) = rx_audio_tap().lock() else {
        return (false, 0);
    };
    if tap.call_id != Some(cid) {
        return (false, 0);
    }
    let failed_len: usize = tap
        .failed_exports
        .iter()
        .filter(|e| {
            failed_segment_matches_live_owner(
                e,
                Some(cid),
                tap.generation,
                tap.recording_id,
                tap.thread_id.as_deref(),
                tap.is_group,
            )
        })
        .map(|e| e.samples.len())
        .sum();
    let ms =
        ((tap.samples.len().saturating_add(failed_len) as u64) * 1000) / u64::from(SAMPLE_RATE);
    (tap.active, ms)
}

/// Summarize retained failed RX exports and eviction history across calls.
pub fn failed_rx_export_summary() -> FailedRxExportSummary {
    let Ok(tap) = rx_audio_tap().lock() else {
        return FailedRxExportSummary::default();
    };
    let mut entries: Vec<_> = tap
        .failed_exports
        .iter()
        .map(|e| {
            (
                (e.seq, e.segment_id),
                RetainedFailedExportInfo {
                    segment_id: e.segment_id,
                    call_id: e.call_id,
                    thread_id: e.thread_id.clone(),
                    is_group: e.is_group,
                    duration_ms: (e.samples.len() as u64 * 1000) / u64::from(SAMPLE_RATE),
                },
            )
        })
        .collect();
    entries.sort_by_key(|b| std::cmp::Reverse(b.0));
    let total_samples: usize = tap.failed_exports.iter().map(|e| e.samples.len()).sum();
    FailedRxExportSummary {
        retained: entries.into_iter().map(|(_, info)| info).collect(),
        total_retained_ms: (total_samples as u64 * 1000) / u64::from(SAMPLE_RATE),
        evicted_count: tap.evicted_failed_exports,
        evicted: tap.evicted_history.iter().cloned().collect(),
    }
}

/// Inspect whether a failed RX export for `call_id` is currently retained, was evicted, or is absent.
pub fn lookup_failed_rx_export(call_id: Option<i64>) -> FailedExportLookup {
    let Ok(tap) = rx_audio_tap().lock() else {
        return FailedExportLookup::NotFound;
    };
    let matching: Vec<&FailedRxExport> = tap
        .failed_exports
        .iter()
        .filter(|e| e.call_id == call_id)
        .collect();
    if !matching.is_empty() {
        let latest = matching
            .iter()
            .max_by_key(|e| (e.seq, e.segment_id))
            .copied()
            .expect("matching non-empty");
        let samples_len = if call_id.is_some() {
            matching.iter().map(|e| e.samples.len()).sum()
        } else {
            latest.samples.len()
        };
        return FailedExportLookup::Found(RetainedFailedExportInfo {
            segment_id: latest.segment_id,
            call_id,
            thread_id: latest.thread_id.clone(),
            is_group: latest.is_group,
            duration_ms: (samples_len as u64 * 1000) / u64::from(SAMPLE_RATE),
        });
    }
    if let Some(ev) = tap
        .evicted_history
        .iter()
        .rev()
        .find(|e| e.call_id == call_id)
    {
        return FailedExportLookup::Evicted(ev.clone());
    }
    FailedExportLookup::NotFound
}

/// Encode 16 kHz mono `f32` PCM samples into a standard RIFF/WAVE 16-bit PCM byte buffer.
pub fn encode_pcm_16k_to_wav(samples: &[f32]) -> Vec<u8> {
    let data_bytes = (samples.len() * 2) as u32;
    let riff_size = 36_u32.saturating_add(data_bytes);
    let byte_rate = SAMPLE_RATE * 2;
    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&2_u16.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in samples {
        let clamped = s.clamp(-1.0, 1.0);
        let pcm_i16 = (clamped * 32767.0).round() as i16;
        out.extend_from_slice(&pcm_i16.to_le_bytes());
    }
    out
}

fn decode_wav_mono_frame(raw: &[u8], fmt: u16, bits: u16, ch: usize, frame_idx: usize) -> f32 {
    let mut sum = 0.0_f32;
    match (fmt, bits) {
        (1, 8) => {
            let step = ch;
            for c in 0..ch {
                let i = frame_idx * step + c;
                sum += (raw[i] as f32 - 128.0) / 128.0;
            }
        }
        (1, 16) => {
            let step = ch * 2;
            for c in 0..ch {
                let i = frame_idx * step + c * 2;
                let s = i16::from_le_bytes([raw[i], raw[i + 1]]);
                sum += s as f32 / 32768.0;
            }
        }
        (1, 24) => {
            let step = ch * 3;
            for c in 0..ch {
                let i = frame_idx * step + c * 3;
                let sign = if (raw[i + 2] & 0x80) != 0 { 0xFF } else { 0x00 };
                let s = i32::from_le_bytes([raw[i], raw[i + 1], raw[i + 2], sign]);
                sum += s as f32 / 8_388_608.0;
            }
        }
        (1, 32) => {
            let step = ch * 4;
            for c in 0..ch {
                let i = frame_idx * step + c * 4;
                let s = i32::from_le_bytes([raw[i], raw[i + 1], raw[i + 2], raw[i + 3]]);
                sum += s as f32 / 2_147_483_648.0;
            }
        }
        (3, 32) => {
            let step = ch * 4;
            for c in 0..ch {
                let i = frame_idx * step + c * 4;
                sum += f32::from_le_bytes([raw[i], raw[i + 1], raw[i + 2], raw[i + 3]]);
            }
        }
        _ => {}
    }
    (sum / ch as f32).clamp(-1.0, 1.0)
}

/// Decode a RIFF/WAVE stream (`fmt ` + bounded prefix of `data`) into 16 kHz mono `f32` PCM,
/// seeking past non-audio chunks and reading at most the source frames needed for the 10-minute cap.
///
/// # Errors
/// Returns an error if the stream is not a valid WAV file or uses an unsupported audio codec.
pub fn decode_wav_reader_to_pcm_16k<R: Read + Seek>(reader: &mut R) -> Result<Vec<f32>> {
    const MAX_WAV_CHANNELS: u16 = 32;
    const MIN_WAV_SAMPLE_RATE: u32 = 4_000;
    const MAX_WAV_SAMPLE_RATE: u32 = 384_000;
    const MAX_WAV_BLOCK_BYTES: usize = 256 * 1024;
    const INITIAL_WAV_OUT_CAP: usize = 64 * 1024;
    const MAX_WAV_CHUNKS: usize = 1024;
    const BLOCK_FRAMES: usize = 4096;

    let mut header = [0_u8; 12];
    reader
        .read_exact(&mut header)
        .map_err(|_| anyhow!("Dữ liệu không phải định dạng WAV hợp lệ"))?;
    if &header[0..4] != b"RIFF" || &header[8..12] != b"WAVE" {
        return Err(anyhow!("Dữ liệu không phải định dạng WAV hợp lệ"));
    }

    let stream_len = reader.seek(SeekFrom::End(0))?;
    reader.seek(SeekFrom::Start(12))?;

    let mut audio_format: Option<u16> = None;
    let mut channels: u16 = 0;
    let mut src_rate: u32 = 0;
    let mut bits_per_sample: u16 = 0;
    let mut data_chunk: Option<(u64, u64)> = None;
    let mut chunk_count: usize = 0;

    loop {
        let mut chdr = [0_u8; 8];
        match reader.read_exact(&mut chdr) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e.into()),
        }
        chunk_count += 1;
        if chunk_count > MAX_WAV_CHUNKS {
            return Err(anyhow!("Số lượng chunk WAV vượt giới hạn"));
        }
        let chunk_id = &chdr[0..4];
        let chunk_len = u64::from(u32::from_le_bytes([chdr[4], chdr[5], chdr[6], chdr[7]]));
        let pad = chunk_len % 2;
        let cur_pos = reader.stream_position()?;
        let chunk_end = cur_pos
            .checked_add(chunk_len)
            .ok_or_else(|| anyhow!("Dữ liệu không phải định dạng WAV hợp lệ"))?;
        if chunk_end > stream_len {
            return Err(anyhow!("Dữ liệu không phải định dạng WAV hợp lệ"));
        }
        let next_chunk_pos = chunk_end.saturating_add(pad).min(stream_len);

        if chunk_id == b"fmt " {
            if chunk_len < 16 {
                return Err(anyhow!("WAV fmt chunk quá ngắn"));
            }
            let read_len = (chunk_len as usize).min(64 * 1024);
            let mut fmt_buf = vec![0_u8; read_len];
            reader
                .read_exact(&mut fmt_buf)
                .map_err(|_| anyhow!("WAV fmt chunk quá ngắn"))?;
            let fmt_raw = u16::from_le_bytes([fmt_buf[0], fmt_buf[1]]);
            channels = u16::from_le_bytes([fmt_buf[2], fmt_buf[3]]);
            src_rate = u32::from_le_bytes([fmt_buf[4], fmt_buf[5], fmt_buf[6], fmt_buf[7]]);
            bits_per_sample = u16::from_le_bytes([fmt_buf[14], fmt_buf[15]]);
            let resolved_fmt = if fmt_raw == 0xFFFE && fmt_buf.len() >= 26 {
                u16::from_le_bytes([fmt_buf[24], fmt_buf[25]])
            } else {
                fmt_raw
            };
            audio_format = Some(resolved_fmt);
            if data_chunk.is_some() {
                break;
            }
            reader.seek(SeekFrom::Start(next_chunk_pos))?;
        } else if chunk_id == b"data" {
            data_chunk = Some((cur_pos, chunk_len));
            if audio_format.is_some() {
                break;
            }
            reader.seek(SeekFrom::Start(next_chunk_pos))?;
        } else {
            reader.seek(SeekFrom::Start(next_chunk_pos))?;
        }
    }

    let fmt = audio_format.ok_or_else(|| anyhow!("Thiếu chunk fmt trong tệp WAV"))?;
    let (data_offset, data_len) =
        data_chunk.ok_or_else(|| anyhow!("Thiếu chunk data trong tệp WAV"))?;
    if channels == 0 || channels > MAX_WAV_CHANNELS {
        return Err(anyhow!("Thông số kênh WAV không hợp lệ ({channels})"));
    }
    if !(MIN_WAV_SAMPLE_RATE..=MAX_WAV_SAMPLE_RATE).contains(&src_rate) {
        return Err(anyhow!("Tần số mẫu WAV không hợp lệ ({src_rate})"));
    }

    let bytes_per_sample: usize = match (fmt, bits_per_sample) {
        (1, 8) => 1,
        (1, 16) => 2,
        (1, 24) => 3,
        (1, 32) | (3, 32) => 4,
        _ => {
            return Err(anyhow!(
                "Định dạng WAV không hỗ trợ (format={fmt}, bits={bits_per_sample})"
            ));
        }
    };

    let ch = channels as usize;
    let frame_bytes = ch
        .checked_mul(bytes_per_sample)
        .ok_or_else(|| anyhow!("Thông số kênh WAV không hợp lệ"))?;
    let declared_frames = data_len / (frame_bytes as u64);
    if declared_frames == 0 {
        return Ok(Vec::new());
    }

    let data_end = data_offset
        .checked_add(data_len)
        .ok_or_else(|| anyhow!("Dữ liệu không phải định dạng WAV hợp lệ"))?;
    if data_end > stream_len {
        return Err(anyhow!("Dữ liệu không phải định dạng WAV hợp lệ"));
    }

    let needed_src_frames = if src_rate == SAMPLE_RATE {
        declared_frames.min(MAX_TX_INJECT_SAMPLES as u64) as usize
    } else {
        let cap_frames =
            (((MAX_TX_INJECT_SAMPLES as u128) * u128::from(src_rate)) / u128::from(SAMPLE_RATE))
                .saturating_add(2);
        declared_frames.min(cap_frames as u64) as usize
    };
    let _read_cap_bytes = needed_src_frames
        .checked_mul(frame_bytes)
        .ok_or_else(|| anyhow!("Kích thước bộ đệm WAV vượt giới hạn"))?;

    reader.seek(SeekFrom::Start(data_offset))?;

    let block_frames = BLOCK_FRAMES.min((MAX_WAV_BLOCK_BYTES / frame_bytes).max(1));
    if src_rate == SAMPLE_RATE {
        let target_len = needed_src_frames.min(MAX_TX_INJECT_SAMPLES);
        let mut raw_block = vec![0_u8; block_frames.min(target_len).max(1) * frame_bytes];
        let mut out = Vec::with_capacity(target_len.min(INITIAL_WAV_OUT_CAP));
        let mut remaining = target_len;
        while remaining > 0 {
            let batch = remaining.min(block_frames);
            let byte_len = batch * frame_bytes;
            reader
                .read_exact(&mut raw_block[..byte_len])
                .map_err(|_| anyhow!("Dữ liệu không phải định dạng WAV hợp lệ"))?;
            for f in 0..batch {
                out.push(decode_wav_mono_frame(
                    &raw_block[..byte_len],
                    fmt,
                    bits_per_sample,
                    ch,
                    f,
                ));
            }
            remaining -= batch;
        }
        return Ok(out);
    }

    struct StreamingWavMono<'a, R: Read> {
        reader: &'a mut R,
        fmt: u16,
        bits_per_sample: u16,
        ch: usize,
        frame_bytes: usize,
        block_frames: usize,
        total_frames: usize,
        next_read_frame: usize,
        raw_buf: Vec<u8>,
        block_start: usize,
        block: Vec<f32>,
        prev_sample: Option<(usize, f32)>,
    }

    impl<'a, R: Read> StreamingWavMono<'a, R> {
        fn load_next_block(&mut self) -> Result<()> {
            if let Some(&last_val) = self.block.last() {
                self.prev_sample = Some((self.block_start + self.block.len() - 1, last_val));
            }
            let remaining = self.total_frames.saturating_sub(self.next_read_frame);
            let batch = remaining.min(self.block_frames);
            if batch == 0 {
                return Err(anyhow!("Dữ liệu không phải định dạng WAV hợp lệ"));
            }
            let byte_len = batch * self.frame_bytes;
            self.reader
                .read_exact(&mut self.raw_buf[..byte_len])
                .map_err(|_| anyhow!("Dữ liệu không phải định dạng WAV hợp lệ"))?;
            self.block_start = self.next_read_frame;
            self.next_read_frame += batch;
            self.block.clear();
            for f in 0..batch {
                self.block.push(decode_wav_mono_frame(
                    &self.raw_buf[..byte_len],
                    self.fmt,
                    self.bits_per_sample,
                    self.ch,
                    f,
                ));
            }
            Ok(())
        }

        fn sample_at(&mut self, idx: usize) -> Result<f32> {
            if let Some((p_idx, p_val)) = self.prev_sample {
                if idx == p_idx {
                    return Ok(p_val);
                }
            }
            while idx >= self.block_start + self.block.len() {
                self.load_next_block()?;
            }
            let offset = idx
                .checked_sub(self.block_start)
                .ok_or_else(|| anyhow!("Dữ liệu không phải định dạng WAV hợp lệ"))?;
            Ok(self.block[offset])
        }
    }

    let avail_frames = needed_src_frames;
    let target_len = (((avail_frames as u128) * u128::from(SAMPLE_RATE)) / u128::from(src_rate))
        .min(MAX_TX_INJECT_SAMPLES as u128) as usize;
    let mut resampled = Vec::with_capacity(target_len.min(INITIAL_WAV_OUT_CAP));
    let ratio = src_rate as f64 / f64::from(SAMPLE_RATE);
    let mut stream = StreamingWavMono {
        reader,
        fmt,
        bits_per_sample,
        ch,
        frame_bytes,
        block_frames,
        total_frames: avail_frames,
        next_read_frame: 0,
        raw_buf: vec![0_u8; block_frames.min(avail_frames).max(1) * frame_bytes],
        block_start: 0,
        block: Vec::with_capacity(block_frames.min(avail_frames)),
        prev_sample: None,
    };
    for out_idx in 0..target_len {
        let src_pos = out_idx as f64 * ratio;
        let idx0 = (src_pos.floor() as usize).min(avail_frames - 1);
        let idx1 = (idx0 + 1).min(avail_frames - 1);
        let frac = (src_pos - idx0 as f64) as f32;
        let s0 = stream.sample_at(idx0)?;
        let s1 = if idx1 == idx0 {
            s0
        } else {
            stream.sample_at(idx1)?
        };
        resampled.push((s0 * (1.0 - frac) + s1 * frac).clamp(-1.0, 1.0));
    }
    Ok(resampled)
}

/// Decode RIFF/WAVE bytes (PCM 8/16/24/32-bit or IEEE float32, any channel count/rate) into 16 kHz mono `f32` PCM,
/// enforcing the 10-minute cap before allocating output buffers.
///
/// # Errors
/// Returns an error if the buffer is not a valid WAV file or uses an unsupported audio codec.
pub fn decode_wav_bytes_to_pcm_16k(bytes: &[u8]) -> Result<Vec<f32>> {
    if bytes.len() < 44 {
        return Err(anyhow!("Dữ liệu không phải định dạng WAV hợp lệ"));
    }
    let mut cursor = std::io::Cursor::new(bytes);
    decode_wav_reader_to_pcm_16k(&mut cursor)
}

/// Wall-clock timeout enforced on `ffmpeg` subprocess audio decoding.
pub const FFMPEG_DECODE_TIMEOUT_SECS: u64 = 30;

/// Construct `ffmpeg` arguments for decoding an audio file to 16 kHz mono float PCM,
/// restricting inputs with `-protocol_whitelist file` prior to `-i`.
pub fn build_ffmpeg_audio_decode_args(path: &std::path::Path) -> Vec<std::ffi::OsString> {
    vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-protocol_whitelist".into(),
        "file".into(),
        "-t".into(),
        "600".into(),
        "-i".into(),
        path.as_os_str().to_os_string(),
        "-f".into(),
        "f32le".into(),
        "-ac".into(),
        "1".into(),
        "-ar".into(),
        "16000".into(),
        "pipe:1".into(),
    ]
}

/// Run `child` capturing bounded `stdout` (up to `max_stdout_bytes`) and `stderr` (up to 64 KiB)
/// under a strict wall-clock `timeout`, killing and reaping the child if capped or timed out.
///
/// # Errors
/// Returns an error if polling `try_wait` fails or the process exceeds `timeout`.
pub fn run_child_bounded_stdout_with_timeout(
    mut child: std::process::Child,
    max_stdout_bytes: usize,
    timeout: Duration,
) -> Result<(Vec<u8>, String, bool, std::process::ExitStatus)> {
    let capped_flag = Arc::new(AtomicBool::new(false));
    let stderr_handle = child.stderr.take().map(|mut err| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let mut tmp = [0_u8; 2048];
            while buf.len() < 64 * 1024 {
                match err.read(&mut tmp) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let take = n.min(64 * 1024 - buf.len());
                        buf.extend_from_slice(&tmp[..take]);
                    }
                }
            }
            String::from_utf8_lossy(&buf).into_owned()
        })
    });
    let stdout_capped = Arc::clone(&capped_flag);
    let stdout_handle = child.stdout.take().map(|mut out_stream| {
        thread::spawn(move || {
            let mut raw = Vec::new();
            let mut tmp = [0_u8; 8192];
            loop {
                match out_stream.read(&mut tmp) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let rem = max_stdout_bytes.saturating_sub(raw.len());
                        let take = n.min(rem);
                        raw.extend_from_slice(&tmp[..take]);
                        if raw.len() >= max_stdout_bytes && n > rem {
                            stdout_capped.store(true, Ordering::Release);
                            break;
                        }
                    }
                }
            }
            raw
        })
    });

    let start = std::time::Instant::now();
    let mut kill_for_cap_sent = false;
    let status = loop {
        if !kill_for_cap_sent && capped_flag.load(Ordering::Acquire) {
            kill_for_cap_sent = true;
            let _ = child.kill();
        }
        if let Some(st) = child.try_wait()? {
            break st;
        }
        if start.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            if let Some(h) = stdout_handle {
                let _ = h.join();
            }
            if let Some(h) = stderr_handle {
                let _ = h.join();
            }
            return Err(anyhow!(
                "ffmpeg giải mã âm thanh quá thời gian ({}s)",
                timeout.as_secs()
            ));
        }
        thread::sleep(Duration::from_millis(10));
    };

    let raw = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let err_str = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let capped = capped_flag.load(Ordering::Acquire);
    Ok((raw, err_str, capped, status))
}

/// Decode an audio file (pure-Rust WAV or any codec supported by `ffmpeg`) into 16 kHz mono `f32` PCM,
/// enforcing the 10-minute PCM cap for both streaming WAV and `ffmpeg` decoding.
///
/// # Errors
/// Returns an error if the file cannot be read, is not WAV and `ffmpeg` is missing, or decoding fails.
pub fn decode_audio_file_to_pcm_16k(path: &std::path::Path) -> Result<Vec<f32>> {
    let mut f = std::fs::File::open(path)?;
    let mut header = [0_u8; 12];
    let n = f.read(&mut header)?;
    if n == 12 && &header[0..4] == b"RIFF" && &header[8..12] == b"WAVE" {
        f.seek(SeekFrom::Start(0))?;
        let mut reader = std::io::BufReader::new(f);
        return decode_wav_reader_to_pcm_16k(&mut reader);
    }
    drop(f);
    if !is_ffmpeg_available() {
        return Err(anyhow!(
            "Tệp không phải WAV và không tìm thấy ffmpeg trong PATH để giải mã"
        ));
    }
    let mut cmd = ffmpeg_command();
    cmd.args(build_ffmpeg_audio_decode_args(path))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let child = cmd.spawn()?;
    let max_bytes = MAX_TX_INJECT_SAMPLES * 4;
    let (raw, err_str, capped, status) = run_child_bounded_stdout_with_timeout(
        child,
        max_bytes,
        Duration::from_secs(FFMPEG_DECODE_TIMEOUT_SECS),
    )?;
    if !capped && !status.success() {
        return Err(anyhow!(
            "ffmpeg giải mã âm thanh thất bại: {}",
            err_str.trim()
        ));
    }
    let aligned = raw.len().min(max_bytes);
    let mut samples = Vec::with_capacity(aligned / 4);
    for idx in (0..aligned.saturating_sub(3)).step_by(4) {
        let val = f32::from_le_bytes([raw[idx], raw[idx + 1], raw[idx + 2], raw[idx + 3]]);
        samples.push(val.clamp(-1.0, 1.0));
    }
    Ok(samples)
}

/// Decode an audio file and enqueue it into the active call's outgoing audio queue.
/// Returns the enqueued audio duration in milliseconds.
///
/// # Errors
/// Returns an error if decoding the audio file fails or yields zero samples.
pub fn enqueue_call_audio_file(path: &std::path::Path) -> Result<u64> {
    let samples = decode_audio_file_to_pcm_16k(path)?;
    if samples.is_empty() {
        return Err(anyhow!("Tệp âm thanh không chứa mẫu dữ liệu nào"));
    }
    let accepted = enqueue_call_audio_pcm(&samples);
    Ok((accepted as u64 * 1000) / u64::from(SAMPLE_RATE))
}

/// Decode an audio file and enqueue it only if `expected_call_id` still owns the TX timeline.
///
/// # Errors
/// Returns an error if decoding fails, yields zero samples, or `expected_call_id` changed/ended.
pub fn enqueue_call_audio_file_for_call(
    expected_call_id: i64,
    path: &std::path::Path,
) -> Result<u64> {
    let samples = decode_audio_file_to_pcm_16k(path)?;
    if samples.is_empty() {
        return Err(anyhow!("Tệp âm thanh không chứa mẫu dữ liệu nào"));
    }
    let accepted = enqueue_call_audio_pcm_for_call(expected_call_id, &samples)?;
    Ok((accepted as u64 * 1000) / u64::from(SAMPLE_RATE))
}

fn export_call_audio_with<F>(
    expected_call_id: Option<i64>,
    recording_meta: Option<(Option<String>, bool)>,
    clear: bool,
    stop_recording: bool,
    write_wav: F,
) -> Result<RecordedAudioInfo>
where
    F: FnOnce(&[u8]) -> Result<String>,
{
    let _export_guard = rx_export_lock()
        .lock()
        .map_err(|_| anyhow!("RX export mutex poisoned"))?;

    let (
        target_key,
        initial_gen,
        initial_recording_id,
        meta_tid,
        meta_grp,
        consumed_segment_ids,
        live_drained,
        samples,
    ) = {
        let mut tap = rx_audio_tap()
            .lock()
            .map_err(|_| anyhow!("RX audio tap mutex poisoned"))?;
        let was_active = tap.active;
        if let Some(exp_cid) = expected_call_id {
            if tap.call_id != Some(exp_cid) {
                return Err(anyhow!(
                    "Cuộc gọi #{exp_cid} không còn sở hữu bộ ghi âm hiện tại"
                ));
            }
        }
        if expected_call_id.is_none()
            && tap.call_id.is_none()
            && tap.samples.is_empty()
            && !was_active
            && tap.recording_id == 0
            && !tap.failed_exports.is_empty()
        {
            return Err(anyhow!(
                "Không có bản ghi trực tiếp đang hoạt động; đang có bản ghi lỗi được giữ lại — hãy dùng action='retry' để xuất lại"
            ));
        }
        let target_key = match expected_call_id {
            Some(cid) => Some(cid),
            None => tap.call_id,
        };
        if stop_recording {
            tap.active = false;
        }
        let initial_gen = tap.generation;
        let initial_recording_id = tap.recording_id;
        let is_live_owner = tap.call_id == target_key;
        let (meta_tid, meta_grp) = match recording_meta {
            Some((Some(tid), grp)) => (Some(tid), grp),
            _ => (tap.thread_id.clone(), tap.is_group),
        };

        let mut matching_segments: Vec<(u64, u64, Vec<f32>)> = tap
            .failed_exports
            .iter()
            .filter(|e| {
                failed_segment_matches_live_owner(
                    e,
                    target_key,
                    initial_gen,
                    initial_recording_id,
                    meta_tid.as_deref(),
                    meta_grp,
                )
            })
            .map(|e| (e.seq, e.segment_id, e.samples.clone()))
            .collect();
        matching_segments.sort_by_key(|(seq, seg_id, _)| (*seq, *seg_id));

        let mut retained_buf = Vec::new();
        let mut consumed_ids = Vec::with_capacity(matching_segments.len());
        for (_, seg_id, seg_samples) in matching_segments {
            consumed_ids.push(seg_id);
            retained_buf.extend(seg_samples);
        }

        if clear || stop_recording {
            let mut combined = retained_buf;
            let avail = MAX_RX_RECORD_SAMPLES.saturating_sub(combined.len());
            let live_drained = if is_live_owner && !tap.samples.is_empty() && avail > 0 {
                let take = tap.samples.len().min(avail);
                if take == tap.samples.len() {
                    std::mem::take(&mut tap.samples)
                } else {
                    tap.samples.drain(..take).collect()
                }
            } else {
                Vec::new()
            };
            if !live_drained.is_empty() {
                combined.extend_from_slice(&live_drained);
            }
            (
                target_key,
                initial_gen,
                initial_recording_id,
                meta_tid,
                meta_grp,
                consumed_ids,
                live_drained,
                combined,
            )
        } else {
            if is_live_owner {
                let avail = MAX_RX_RECORD_SAMPLES.saturating_sub(retained_buf.len());
                if avail > 0 && !tap.samples.is_empty() {
                    let take = tap.samples.len().min(avail);
                    retained_buf.extend_from_slice(&tap.samples[..take]);
                }
            }
            (
                target_key,
                initial_gen,
                initial_recording_id,
                meta_tid,
                meta_grp,
                Vec::new(),
                Vec::new(),
                retained_buf,
            )
        }
    };

    let wav = encode_pcm_16k_to_wav(&samples);
    let saved_path = match write_wav(&wav) {
        Ok(path) => path,
        Err(err) => {
            if (clear || stop_recording) && !live_drained.is_empty() {
                if let Ok(mut tap) = rx_audio_tap().lock() {
                    let retain_call_id = if initial_gen > 0
                        && tap.generation == initial_gen
                        && tap.call_id.is_some()
                    {
                        tap.call_id
                    } else {
                        target_key
                    };
                    let seg_id = next_segment_id(&mut tap);
                    tap.next_failed_seq = tap.next_failed_seq.saturating_add(1).max(1);
                    let next_seq = tap.next_failed_seq;
                    let mut bounded = live_drained;
                    if bounded.len() > MAX_FAILED_RX_EXPORT_TOTAL_SAMPLES {
                        let drop_n = bounded.len() - MAX_FAILED_RX_EXPORT_TOTAL_SAMPLES;
                        bounded.drain(..drop_n);
                    }
                    tap.failed_exports.push(FailedRxExport {
                        segment_id: seg_id,
                        call_id: retain_call_id,
                        owner_gen: initial_gen,
                        recording_id: initial_recording_id,
                        samples: bounded,
                        thread_id: meta_tid,
                        is_group: meta_grp,
                        seq: next_seq,
                    });
                    enforce_failed_exports_budget(&mut tap, Some(seg_id));
                }
            }
            return Err(err);
        }
    };

    if clear || stop_recording {
        if let Ok(mut tap) = rx_audio_tap().lock() {
            if !consumed_segment_ids.is_empty() {
                tap.failed_exports
                    .retain(|e| !consumed_segment_ids.contains(&e.segment_id));
            }
            if stop_recording
                && tap.recording_id == initial_recording_id
                && !tap.active
                && tap.samples.is_empty()
            {
                tap.recording_id = 0;
            }
        }
    }

    let duration_ms = (samples.len() as u64 * 1000) / u64::from(SAMPLE_RATE);
    Ok(RecordedAudioInfo {
        path: saved_path,
        duration_ms,
        sample_rate: SAMPLE_RATE,
        channels: 1,
        bytes: wav.len(),
    })
}

/// Snapshot the current incoming call audio tap as a 16 kHz mono WAV file at `output_path`.
/// When `clear` is `true`, commits cleared samples only after the file write succeeds while leaving
/// concurrent incoming samples captured during the write intact.
///
/// # Errors
/// Returns an error if creating parent directories or writing the WAV file fails.
pub fn snapshot_call_audio_to_wav(
    output_path: &std::path::Path,
    clear: bool,
) -> Result<RecordedAudioInfo> {
    export_call_audio_with(None, None, clear, false, |wav| {
        if let Some(parent) = output_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        crate::data_dir::write_private_atomic(output_path, wav)?;
        Ok(output_path.display().to_string())
    })
}

/// Stop recording incoming call audio and write all captured PCM samples to a WAV file,
/// preserving failed exports keyed by call ID for retry across teardown.
///
/// # Errors
/// Returns an error if creating parent directories or writing the WAV file fails.
pub fn stop_call_audio_recording_to_wav(
    output_path: &std::path::Path,
) -> Result<RecordedAudioInfo> {
    export_call_audio_with(None, None, true, true, |wav| {
        if let Some(parent) = output_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        crate::data_dir::write_private_atomic(output_path, wav)?;
        Ok(output_path.display().to_string())
    })
}

/// Write a snapshot or final stop recording directly into an exclusively opened destination file,
/// keeping captured samples buffered until the disk write succeeds.
///
/// # Errors
/// Returns an error if writing or flushing `file` fails.
pub fn write_call_audio_recording_to_file(
    file: &mut std::fs::File,
    output_path: &std::path::Path,
    clear: bool,
    stop_recording: bool,
) -> Result<RecordedAudioInfo> {
    write_call_audio_recording_to_file_for_call(None, file, output_path, clear, stop_recording)
}

/// Call-scoped variant of [`write_call_audio_recording_to_file`], preserving failed exports per
/// `expected_call_id` across call teardown.
///
/// # Errors
/// Returns an error if the call owner changed before export or if writing or flushing `file` fails.
pub fn write_call_audio_recording_to_file_for_call(
    expected_call_id: Option<i64>,
    file: &mut std::fs::File,
    output_path: &std::path::Path,
    clear: bool,
    stop_recording: bool,
) -> Result<RecordedAudioInfo> {
    write_call_audio_recording_to_file_for_call_with_meta(
        expected_call_id,
        None,
        false,
        file,
        output_path,
        clear,
        stop_recording,
    )
}

/// Call-scoped export helper that records thread authorization metadata alongside any failed
/// export retained for later `retry_failed_call_audio_export_to_file`.
///
/// # Errors
/// Returns an error if the call owner changed before export or if writing or flushing `file` fails.
pub fn write_call_audio_recording_to_file_for_call_with_meta(
    expected_call_id: Option<i64>,
    thread_id: Option<String>,
    is_group: bool,
    file: &mut std::fs::File,
    output_path: &std::path::Path,
    clear: bool,
    stop_recording: bool,
) -> Result<RecordedAudioInfo> {
    export_call_audio_with(
        expected_call_id,
        Some((thread_id, is_group)),
        clear,
        stop_recording,
        |wav| {
            file.write_all(wav)?;
            file.flush()?;
            Ok(output_path.display().to_string())
        },
    )
}

/// Deterministic export wrapper allowing integration tests to inject custom WAV writers
/// (e.g. to trigger `rebind_active_media_call_id` mid-write).
///
/// # Errors
/// Propagates any live-owner mismatch or custom writer failure.
pub fn export_call_audio_with_writer_for_test<F>(
    expected_call_id: Option<i64>,
    thread_id: Option<String>,
    is_group: bool,
    clear: bool,
    stop_recording: bool,
    write_wav: F,
) -> Result<RecordedAudioInfo>
where
    F: FnOnce(&[u8]) -> Result<String>,
{
    export_call_audio_with(
        expected_call_id,
        Some((thread_id, is_group)),
        clear,
        stop_recording,
        write_wav,
    )
}

/// Retry writing a retained failed RX recording export to `file` while atomically validating
/// `is_allowed(thread_id, is_group)` under the RX tap lock before reading any audio samples.
///
/// # Errors
/// Returns an error if no authorized export is found (or if a matching export was evicted),
/// if authorization is denied, or if writing `file` fails.
pub fn retry_failed_call_audio_export_to_file_checked<F>(
    expected_call_id: Option<i64>,
    file: &mut std::fs::File,
    output_path: &std::path::Path,
    mut is_allowed: F,
) -> Result<(RecordedAudioInfo, Option<i64>)>
where
    F: FnMut(Option<&str>, bool) -> bool,
{
    let _export_guard = rx_export_lock()
        .lock()
        .map_err(|_| anyhow!("RX export mutex poisoned"))?;

    let (samples, consumed_segment_ids, exported_call_id) = {
        let tap = rx_audio_tap()
            .lock()
            .map_err(|_| anyhow!("RX audio tap mutex poisoned"))?;
        if let Some(cid) = expected_call_id {
            let matching_all: Vec<&FailedRxExport> = tap
                .failed_exports
                .iter()
                .filter(|e| e.call_id == Some(cid))
                .collect();
            if matching_all.is_empty() {
                if let Some(ev) = tap
                    .evicted_history
                    .iter()
                    .rev()
                    .find(|e| e.call_id == Some(cid))
                {
                    if !is_allowed(ev.thread_id.as_deref(), ev.is_group) {
                        return Err(anyhow!(
                            "Không có quyền xuất lại bản ghi của cuộc gọi ở hội thoại ngoài phạm vi được phép"
                        ));
                    }
                    return Err(anyhow!(
                        "Bản ghi lỗi của cuộc gọi đã bị giải phóng do vượt giới hạn bộ nhớ đệm"
                    ));
                }
                return Err(anyhow!("Không tìm thấy bản ghi âm lỗi nào cho call_id={cid}"));
            }
            let mut by_recency = matching_all.clone();
            by_recency.sort_by_key(|e| std::cmp::Reverse((e.seq, e.segment_id)));
            let Some(chosen) = by_recency
                .into_iter()
                .find(|e| is_allowed(e.thread_id.as_deref(), e.is_group))
            else {
                return Err(anyhow!(
                    "Không có quyền xuất lại bản ghi của cuộc gọi ở hội thoại ngoài phạm vi được phép"
                ));
            };
            let mut matching: Vec<&FailedRxExport> = matching_all
                .into_iter()
                .filter(|e| {
                    e.owner_gen == chosen.owner_gen
                        && e.thread_id == chosen.thread_id
                        && e.is_group == chosen.is_group
                })
                .collect();
            matching.sort_by_key(|e| (e.seq, e.segment_id));
            let mut buf = Vec::new();
            let mut ids = Vec::with_capacity(matching.len());
            for seg in matching {
                ids.push(seg.segment_id);
                buf.extend_from_slice(&seg.samples);
            }
            (buf, ids, Some(cid))
        } else {
            let mut by_recency: Vec<&FailedRxExport> = tap.failed_exports.iter().collect();
            by_recency.sort_by_key(|e| std::cmp::Reverse((e.seq, e.segment_id)));
            let Some(chosen) = by_recency
                .into_iter()
                .find(|e| is_allowed(e.thread_id.as_deref(), e.is_group))
            else {
                if tap
                    .evicted_history
                    .iter()
                    .rev()
                    .any(|e| is_allowed(e.thread_id.as_deref(), e.is_group))
                {
                    return Err(anyhow!(
                        "Bản ghi lỗi của cuộc gọi đã bị giải phóng do vượt giới hạn bộ nhớ đệm"
                    ));
                }
                return Err(anyhow!("Không tìm thấy bản ghi âm lỗi nào cần thử lại"));
            };
            if let Some(cid) = chosen.call_id {
                let mut same_call: Vec<&FailedRxExport> = tap
                    .failed_exports
                    .iter()
                    .filter(|e| {
                        e.call_id == Some(cid)
                            && e.owner_gen == chosen.owner_gen
                            && e.thread_id == chosen.thread_id
                            && e.is_group == chosen.is_group
                    })
                    .collect();
                same_call.sort_by_key(|e| (e.seq, e.segment_id));
                let mut buf = Vec::new();
                let mut ids = Vec::with_capacity(same_call.len());
                for seg in same_call {
                    ids.push(seg.segment_id);
                    buf.extend_from_slice(&seg.samples);
                }
                (buf, ids, Some(cid))
            } else if chosen.recording_id != 0 {
                let mut same_rec: Vec<&FailedRxExport> = tap
                    .failed_exports
                    .iter()
                    .filter(|e| e.call_id.is_none() && e.recording_id == chosen.recording_id)
                    .collect();
                same_rec.sort_by_key(|e| (e.seq, e.segment_id));
                let mut buf = Vec::new();
                let mut ids = Vec::with_capacity(same_rec.len());
                for seg in same_rec {
                    ids.push(seg.segment_id);
                    buf.extend_from_slice(&seg.samples);
                }
                (buf, ids, None)
            } else {
                (chosen.samples.clone(), vec![chosen.segment_id], None)
            }
        }
    };

    let wav = encode_pcm_16k_to_wav(&samples);
    file.write_all(&wav)?;
    file.flush()?;

    if let Ok(mut tap) = rx_audio_tap().lock() {
        tap.failed_exports
            .retain(|e| !consumed_segment_ids.contains(&e.segment_id));
    }

    let duration_ms = (samples.len() as u64 * 1000) / u64::from(SAMPLE_RATE);
    Ok((
        RecordedAudioInfo {
            path: output_path.display().to_string(),
            duration_ms,
            sample_rate: SAMPLE_RATE,
            channels: 1,
            bytes: wav.len(),
        },
        exported_call_id,
    ))
}

/// Retry writing a previously failed RX recording export to `file` without touching any active
/// call's live RX tap buffer.
///
/// # Errors
/// Returns an error if the failed export was evicted/missing or if writing `file` fails.
pub fn retry_failed_call_audio_export_to_file(
    expected_call_id: Option<i64>,
    file: &mut std::fs::File,
    output_path: &std::path::Path,
) -> Result<RecordedAudioInfo> {
    let (info, _) =
        retry_failed_call_audio_export_to_file_checked(expected_call_id, file, output_path, |_, _| {
            true
        })?;
    Ok(info)
}

/// Set real-time microphone input gain (`0..=200` percent, `100` = unity gain).
pub fn set_mic_gain_percent(pct: u32) {
    MIC_GAIN_PERCENT.store(pct.min(200), Ordering::Relaxed);
}

/// Get current microphone input gain (`0..=200` percent).
pub fn mic_gain_percent() -> u32 {
    MIC_GAIN_PERCENT.load(Ordering::Relaxed)
}

/// Get instantaneous microphone peak level (`0..=1000` permille) for the live Call UI meter.
pub fn mic_level_permille() -> u32 {
    MIC_LEVEL_PERMILLE.load(Ordering::Relaxed)
}
/// Đặt mức mic tức thời từ peak tuyến tính (`0.0..=1.0`) — dùng cho meter khi thu voice.
pub fn set_mic_level_from_peak(peak: f32) {
    MIC_LEVEL_PERMILLE.store((peak.clamp(0.0, 1.0) * 1000.0) as u32, Ordering::Relaxed);
}


/// Whether remote peer audio is currently above the speaking threshold.
pub fn is_remote_speaking() -> bool {
    REMOTE_AUDIO_ACTIVE.load(Ordering::Relaxed)
}

/// Filter out infrared/Windows Hello depth cameras and virtual audio monitor loopbacks.
pub fn is_ignored_virtual_or_ir_device(name: &str) -> bool {
    let low = name.trim().to_lowercase();
    low.contains("ir camera")
        || low.contains("infrared")
        || low.contains("windows hello")
        || low.contains("depth camera")
        || low.starts_with("monitor of ")
}
pub fn set_selected_mic_device(name: &str) {
    if let Ok(mut g) = SELECTED_MIC_DEVICE.lock() {
        *g = name.trim().to_string();
    }
}

pub fn set_selected_camera_device(name: &str) {
    if let Ok(mut g) = SELECTED_CAMERA_DEVICE.lock() {
        *g = name.trim().to_string();
    }
}

pub fn selected_mic_device() -> String {
    SELECTED_MIC_DEVICE
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default()
}

pub fn selected_camera_device() -> String {
    SELECTED_CAMERA_DEVICE
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default()
}

static VERIFIED_FFMPEG_EXE: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);

#[cfg(target_os = "windows")]
const FFMPEG_BIN_NAME: &str = "ffmpeg.exe";
#[cfg(not(target_os = "windows"))]
const FFMPEG_BIN_NAME: &str = "ffmpeg";

fn is_usable_ffmpeg_file(path: &std::path::Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if (meta.permissions().mode() & 0o111) == 0 {
            return false;
        }
    }
    true
}

fn scan_winget_gyan_ffmpeg(local_app_data: &std::path::Path) -> Option<std::path::PathBuf> {
    let pkgs = local_app_data.join("Microsoft").join("WinGet").join("Packages");
    let entries = std::fs::read_dir(&pkgs).ok()?;
    for entry in entries.take(64).flatten() {
        let name = entry.file_name();
        let name_lossy = name.to_string_lossy();
        if !name_lossy.to_ascii_lowercase().starts_with("gyan.ffmpeg") {
            continue;
        }
        let pkg_dir = entry.path();
        let direct = pkg_dir.join("bin").join("ffmpeg.exe");
        if is_usable_ffmpeg_file(&direct) {
            return Some(direct);
        }
        if let Ok(sub_entries) = std::fs::read_dir(&pkg_dir) {
            for sub in sub_entries.take(16).flatten() {
                let candidate = sub.path().join("bin").join("ffmpeg.exe");
                if is_usable_ffmpeg_file(&candidate) {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

fn resolve_ffmpeg_exe_with(
    env_overrides: &[Option<std::ffi::OsString>],
    exe_dir: Option<&std::path::Path>,
    path_env: Option<&std::ffi::OsStr>,
    win_userprofile: Option<&std::path::Path>,
    win_localappdata: Option<&std::path::Path>,
    win_programdata: Option<&std::path::Path>,
    win_programfiles: Option<&std::path::Path>,
    win_programfiles_x86: Option<&std::path::Path>,
    include_system_fallbacks: bool,
) -> Option<std::path::PathBuf> {
    for raw_opt in env_overrides {
        if let Some(raw) = raw_opt {
            let trimmed = raw.to_string_lossy().trim().trim_matches('"').to_string();
            if !trimmed.is_empty() {
                let p = std::path::PathBuf::from(trimmed);
                if is_usable_ffmpeg_file(&p) {
                    return Some(p);
                }
            }
        }
    }

    if let Some(dir) = exe_dir {
        for cand in [dir.join(FFMPEG_BIN_NAME), dir.join("bin").join(FFMPEG_BIN_NAME)] {
            if is_usable_ffmpeg_file(&cand) {
                return Some(cand);
            }
        }
    }

    if let Some(pv) = path_env {
        for dir in std::env::split_paths(pv) {
            if dir.as_os_str().is_empty() {
                continue;
            }
            let cand = dir.join(FFMPEG_BIN_NAME);
            if is_usable_ffmpeg_file(&cand) {
                return Some(cand);
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(up) = win_userprofile {
            for cand in [
                up.join("scoop").join("apps").join("ffmpeg").join("current").join("bin").join("ffmpeg.exe"),
                up.join("scoop").join("shims").join("ffmpeg.exe"),
            ] {
                if is_usable_ffmpeg_file(&cand) {
                    return Some(cand);
                }
            }
        }
        if let Some(la) = win_localappdata {
            let link = la.join("Microsoft").join("WinGet").join("Links").join("ffmpeg.exe");
            if is_usable_ffmpeg_file(&link) {
                return Some(link);
            }
            if let Some(found) = scan_winget_gyan_ffmpeg(la) {
                return Some(found);
            }
        }
        if let Some(pd) = win_programdata {
            let choco = pd.join("chocolatey").join("bin").join("ffmpeg.exe");
            if is_usable_ffmpeg_file(&choco) {
                return Some(choco);
            }
        }
        if let Some(pf) = win_programfiles {
            let cand = pf.join("ffmpeg").join("bin").join("ffmpeg.exe");
            if is_usable_ffmpeg_file(&cand) {
                return Some(cand);
            }
        }
        if let Some(pf86) = win_programfiles_x86 {
            let cand = pf86.join("ffmpeg").join("bin").join("ffmpeg.exe");
            if is_usable_ffmpeg_file(&cand) {
                return Some(cand);
            }
        }
        if include_system_fallbacks {
            let root_cand = std::path::Path::new(r"C:\ffmpeg\bin\ffmpeg.exe");
            if is_usable_ffmpeg_file(root_cand) {
                return Some(root_cand.to_path_buf());
            }
        }
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = (
            win_userprofile,
            win_localappdata,
            win_programdata,
            win_programfiles,
            win_programfiles_x86,
        );
        if include_system_fallbacks {
            for cand in [
                "/opt/homebrew/bin/ffmpeg",
                "/usr/local/bin/ffmpeg",
                "/usr/bin/ffmpeg",
            ] {
                let p = std::path::Path::new(cand);
                if is_usable_ffmpeg_file(p) {
                    return Some(p.to_path_buf());
                }
            }
        }
    }

    None
}

/// Resolve the `ffmpeg` executable path from env overrides, sibling binaries, `PATH`, and OS fallbacks.
pub fn resolve_ffmpeg_exe() -> Option<std::path::PathBuf> {
    let env_overrides = [
        std::env::var_os("FFMPEG_PATH"),
        std::env::var_os("CTDOZLITE_FFMPEG"),
    ];
    let current_exe = std::env::current_exe().ok();
    let exe_dir = current_exe.as_deref().and_then(|p| p.parent());
    let path_env = std::env::var_os("PATH");
    let win_userprofile = std::env::var_os("USERPROFILE").map(std::path::PathBuf::from);
    let win_localappdata = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from);
    let win_programdata = std::env::var_os("ProgramData").map(std::path::PathBuf::from);
    let win_programfiles = std::env::var_os("ProgramFiles").map(std::path::PathBuf::from);
    let win_programfiles_x86 = std::env::var_os("ProgramFiles(x86)").map(std::path::PathBuf::from);
    resolve_ffmpeg_exe_with(
        &env_overrides,
        exe_dir,
        path_env.as_deref(),
        win_userprofile.as_deref(),
        win_localappdata.as_deref(),
        win_programdata.as_deref(),
        win_programfiles.as_deref(),
        win_programfiles_x86.as_deref(),
        true,
    )
}

/// Build a `Command` targeting the resolved `ffmpeg` binary (suppressing console flash on Windows).
pub fn ffmpeg_command() -> std::process::Command {
    let cmd = match resolve_ffmpeg_exe() {
        Some(path) => std::process::Command::new(path),
        None => std::process::Command::new("ffmpeg"),
    };
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let mut cmd = cmd;
        cmd.creation_flags(0x0800_0000);
        cmd
    }
    #[cfg(not(target_os = "windows"))]
    cmd
}

/// Check whether `ffmpeg` is available and passes `-version` (caches only verified path, never poisons missing).
pub fn is_ffmpeg_available() -> bool {
    let Some(exe) = resolve_ffmpeg_exe() else {
        return false;
    };
    if let Ok(g) = VERIFIED_FFMPEG_EXE.lock() {
        if g.as_ref() == Some(&exe) {
            return true;
        }
    }
    let mut cmd = std::process::Command::new(&exe);
    cmd.arg("-version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let ok = cmd.status().map(|s| s.success()).unwrap_or(false);
    if ok {
        if let Ok(mut g) = VERIFIED_FFMPEG_EXE.lock() {
            *g = Some(exe);
        }
    }
    ok
}
fn probe_media_devices_sync() -> (Vec<String>, Vec<String>) {
    let mut mics = Vec::new();
    let host = cpal::default_host();
    if let Ok(devs) = host.input_devices() {
        for d in devs {
            if let Ok(name) = d.name() {
                let trimmed = name.trim().to_string();
                if !trimmed.is_empty()
                    && !is_ignored_virtual_or_ir_device(&trimmed)
                    && !mics.contains(&trimmed)
                {
                    mics.push(trimmed);
                }
            }
        }
    }
    let cams = enumerate_ffmpeg_cameras();
    (mics, cams)
}
/// Return cached `(mic_devices, camera_devices)` or enumerate once (with `refresh=true` to rescan).
pub fn list_media_devices(refresh: bool) -> (Vec<String>, Vec<String>) {
    if !refresh {
        if let Ok(g) = CACHED_DEVICES.lock() {
            if let Some(ref cached) = *g {
                return cached.clone();
            }
        }
    }
    let pair = probe_media_devices_sync();
    if let Ok(mut g) = CACHED_DEVICES.lock() {
        *g = Some(pair.clone());
    }
    pair
}

/// Return cached `(mics, cams, is_scanning)` immediately without blocking the UI thread.
/// Spawns a background scan on cold cache or when `refresh` is true.
pub fn list_media_devices_nonblocking(refresh: bool) -> (Vec<String>, Vec<String>, bool) {
    let cached = CACHED_DEVICES
        .lock()
        .ok()
        .and_then(|g| g.clone());
    if !refresh {
        if let Some(pair) = cached {
            return (pair.0, pair.1, DEVICES_SCANNING.load(Ordering::Acquire));
        }
    }
    let (mics, cams) = cached.unwrap_or_default();
    if DEVICES_SCANNING
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
    {
        let spawned = std::thread::Builder::new()
            .name("media-device-scan".into())
            .spawn(|| {
                struct ScanResetGuard;
                impl Drop for ScanResetGuard {
                    fn drop(&mut self) {
                        DEVICES_SCANNING.store(false, Ordering::SeqCst);
                    }
                }
                let _guard = ScanResetGuard;
                let pair = probe_media_devices_sync();
                if let Ok(mut g) = CACHED_DEVICES.lock() {
                    *g = Some(pair);
                }
            });
        if spawned.is_err() {
            DEVICES_SCANNING.store(false, Ordering::SeqCst);
        }
    }
    (mics, cams, DEVICES_SCANNING.load(Ordering::Acquire))
}

fn enumerate_ffmpeg_cameras() -> Vec<String> {
    #[cfg(target_os = "windows")]
    {
        let mut cmd = ffmpeg_command();
        cmd.args([
            "-hide_banner",
            "-list_devices",
            "true",
            "-f",
            "dshow",
            "-i",
            "dummy",
        ]);
        if let Ok(out) = cmd.output() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let mut cams = Vec::new();
            for line in stderr.lines() {
                if line.contains("Alternative name") {
                    continue;
                }
                if line.contains("(video)") && line.contains('"') {
                    let parts: Vec<&str> = line.split('"').collect();
                    if parts.len() >= 2 {
                        let name = parts[1].trim().to_string();
                        if !name.is_empty()
                            && !is_ignored_virtual_or_ir_device(&name)
                            && !cams.contains(&name)
                        {
                            cams.push(name);
                        }
                    }
                }
            }
            if cams.is_empty() {
                for line in stderr.lines() {
                    if line.contains("Alternative name") {
                        continue;
                    }
                    if line.contains("(none)") && line.contains('"') {
                        let parts: Vec<&str> = line.split('"').collect();
                        if parts.len() >= 2 {
                            let name = parts[1].trim().to_string();
                            if !name.is_empty()
                                && !is_ignored_virtual_or_ir_device(&name)
                                && !cams.contains(&name)
                            {
                                cams.push(name);
                            }
                        }
                    }
                }
            }
            return cams;
        }
    }
    #[cfg(target_os = "macos")]
    {
        let mut cmd = ffmpeg_command();
        cmd.args([
            "-hide_banner",
            "-f",
            "avfoundation",
            "-list_devices",
            "true",
            "-i",
            "",
        ]);
        if let Ok(out) = cmd.output() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            let mut cams = Vec::new();
            let mut in_video_section = false;
            for line in stderr.lines() {
                if line.contains("AVFoundation video devices:") {
                    in_video_section = true;
                    continue;
                }
                if line.contains("AVFoundation audio devices:") {
                    break;
                }
                if in_video_section {
                    if let Some((_, right)) = line.rsplit_once(']') {
                        let name = right.trim().to_string();
                        if !name.is_empty() && !cams.contains(&name) {
                            cams.push(name);
                        }
                    }
                }
            }
            if !cams.is_empty() {
                return cams;
            }
        }
        return vec!["0".to_string()];
    }
    #[cfg(target_os = "linux")]
    {
        let mut cams = Vec::new();
        for idx in 0..8 {
            let dev = format!("/dev/video{idx}");
            if std::path::Path::new(&dev).exists() {
                cams.push(dev);
            }
        }
        return cams;
    }
    #[allow(unreachable_code)]
    Vec::new()
}

pub struct MediaHandle {
    stop: Arc<AtomicBool>,
    mic_muted: Arc<AtomicBool>,
    cam_enabled: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}
impl MediaHandle {
    pub fn start(rtp_addr: String, local_port: u16) -> Result<Self> {
        Self::start_with_sockets(
            rtp_addr,
            String::new(),
            0,
            0,
            true,
            0,
            None,
            None,
            local_port,
            false,
            None,
            None,
            0,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start_with_sockets(
        rtp_addr: String,
        rtcp_addr: String,
        from_uid_u32: u32,
        partner_uid_u32: u32,
        is_caller: bool,
        relay_token: u32,
        udp_rtp_sock: Option<Arc<tokio::net::UdpSocket>>,
        udp_rtcp_sock: Option<Arc<tokio::net::UdpSocket>>,
        local_port: u16,
        is_video: bool,
        gui_tx: Option<crate::gui::GuiTx>,
        egui_ctx: Option<eframe::egui::Context>,
        audio_gen: u64,
    ) -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let mic_muted = Arc::new(AtomicBool::new(false));
        let cam_enabled = Arc::new(AtomicBool::new(is_video));
        let mut threads = Vec::new();
        let slot_idx = if udp_rtp_sock.is_some() {
            local_port
        } else {
            0
        };
        let fallback_sock = if udp_rtp_sock.is_none() {
            let s = UdpSocket::bind(format!("0.0.0.0:{local_port}"))?;
            let _ = s.set_read_timeout(Some(Duration::from_millis(10)));
            Some(Arc::new(s))
        } else {
            None
        };

        let stop_t = stop.clone();
        let mute_t = mic_muted.clone();
        let cam_t = cam_enabled.clone();
        let t = thread::spawn(move || {
            run_media_loop(
                stop_t,
                mute_t,
                cam_t,
                udp_rtp_sock,
                udp_rtcp_sock,
                fallback_sock,
                rtp_addr,
                rtcp_addr,
                from_uid_u32,
                partner_uid_u32,
                is_caller,
                relay_token,
                slot_idx,
                is_video,
                gui_tx,
                egui_ctx,
                audio_gen,
            );
        });
        threads.push(t);

        Ok(Self {
            stop,
            mic_muted,
            cam_enabled,
            threads,
        })
    }

    pub fn set_mic_muted(&self, muted: bool) {
        self.mic_muted.store(muted, Ordering::Relaxed);
    }

    pub fn set_cam_enabled(&self, enabled: bool) {
        self.cam_enabled.store(enabled, Ordering::Relaxed);
    }
}

impl Drop for MediaHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

/// Unwrap a Zalo UDP relay packet (`0x00893524..0x008936D1` in `ZaloCall.exe`) into its inner RTP slice.
pub fn unwrap_zalo_relay_rtp(pkt: &[u8]) -> Option<&[u8]> {
    if pkt.len() < 12 {
        return None;
    }
    let inner = match pkt[0] {
        // 1-byte relay media header (`0x04` = incoming audio RTP, `0x07` = P2P RTP, `0x0E` = incoming video RTP)
        0x04 | 0x07 | 0x0E => pkt.get(1..)?,
        // 5-byte relay media header (`0x03` / `0x05` / `0x0D` / `0x0F` + `token: u32 LE`)
        0x03 | 0x05 | 0x0D | 0x0F => pkt.get(5..)?,
        // 9-byte `0x7F` relay media header (`0x7F, 0x00, role, call_id: u32 LE, cmd: u16 LE`)
        0x7F if pkt.len() > 9 => {
            let cmd = u16::from_le_bytes([pkt[7], pkt[8]]);
            if (6..=10).contains(&cmd) {
                pkt.get(9..)?
            } else {
                return None;
            }
        }
        // 25-byte `0x02` relay media header (`cmd == 0x0032` at `0x008937C8`)
        0x02 if pkt.len() > 25 && u16::from_le_bytes([pkt[18], pkt[19]]) == 0x0032 => {
            pkt.get(25..)?
        }
        // Standard raw RTP v2 (`V=2` in top 2 bits)
        b if (b & 0xC0) == 0x80 => pkt,
        _ => return None,
    };
    if inner.len() >= 12 && (inner[0] & 0xC0) == 0x80 {
        Some(inner)
    } else {
        None
    }
}

/// Inbox for datagrams received on the RTCP socket. The ZRTP keepalive task in `call.rs` is the
/// permanent reader of that socket; it forwards everything that is not a ZRTP init reply here so
/// `run_media_loop` never competes with it for datagrams. Single active call assumed.
static RTCP_INBOX: Mutex<VecDeque<Vec<u8>>> = Mutex::new(VecDeque::new());
const RTCP_INBOX_MAX: usize = 512;

/// Queue a raw (still relay-framed) datagram read from the RTCP socket. Bounded; oldest is dropped.
pub fn push_rtcp_inbox(pkt: &[u8]) {
    if let Ok(mut q) = RTCP_INBOX.lock() {
        if q.len() >= RTCP_INBOX_MAX {
            q.pop_front();
        }
        q.push_back(pkt.to_vec());
    }
}

fn drain_rtcp_inbox() -> Vec<Vec<u8>> {
    RTCP_INBOX
        .lock()
        .map(|mut q| q.drain(..).collect())
        .unwrap_or_default()
}

fn clear_rtcp_inbox() {
    if let Ok(mut q) = RTCP_INBOX.lock() {
        q.clear();
    }
}

/// Cross-leg audio conference bridge for multi-member group calls (up to 4 slots).
/// Decoded PCM from slot `s` is pushed into every other slot's queue and mixed into
/// each slot's outbound Opus stream so all group call participants hear one another.
static PEER_AUDIO_BRIDGE: [Mutex<VecDeque<f32>>; 4] = [
    Mutex::new(VecDeque::new()),
    Mutex::new(VecDeque::new()),
    Mutex::new(VecDeque::new()),
    Mutex::new(VecDeque::new()),
];
const PEER_BRIDGE_MAX_SAMPLES: usize = FRAME_SAMPLES * 8;

fn push_peer_bridge_audio(from_slot: u16, pcm: &[f32]) {
    let idx = from_slot as usize;
    if idx >= PEER_AUDIO_BRIDGE.len() {
        return;
    }
    for (other, q_mtx) in PEER_AUDIO_BRIDGE.iter().enumerate() {
        if other == idx {
            continue;
        }
        if let Ok(mut q) = q_mtx.lock() {
            let q_len = q.len();
            if q_len + pcm.len() > PEER_BRIDGE_MAX_SAMPLES {
                let drop_n = ((q_len + pcm.len()) - PEER_BRIDGE_MAX_SAMPLES).min(q_len);
                q.drain(..drop_n);
            }
            q.extend(pcm.iter().copied());
        }
    }
}

fn mix_peer_bridge_audio(for_slot: u16, frame: &mut [f32]) {
    let idx = for_slot as usize;
    if idx >= PEER_AUDIO_BRIDGE.len() {
        return;
    }
    if let Ok(mut q) = PEER_AUDIO_BRIDGE[idx].lock() {
        if q.len() >= frame.len() {
            for s in frame.iter_mut() {
                if let Some(p) = q.pop_front() {
                    *s = (*s + p).clamp(-1.0, 1.0);
                }
            }
        }
    }
}

/// True if a raw relay-framed datagram is RTCP (PT 200..=207) containing a PLI or FIR.

const VIDEO_PT: u8 = 97;

/// Zalo video wire format, observed in two live calls (`voip.log` 2026-10-30, peer -> us), NOT RFC 6184:
/// * Whole access unit as Annex-B (`00 00 00 01 <NAL>...`) in one RTP packet, marker = 1.
/// * Larger access units: `0x1C, flags, <chunk of the Annex-B AU>` with flags `0x80` = first, `0x40` = last,
///   `0x00` = middle (low 5 bits 0); marker only on the last fragment. The AU is split **evenly** into
///   `ceil(len / ~1200)` parts (captured: 2x1083, 3x1062 in one call, 853/853/851 in another; the largest
///   unfragmented payload was 1212 bytes).
/// * Payload type: `PT 98` was seen only on the fragments of the first keyframe (SPS/PPS/SEI/IDR); fragmented
///   P frames used `PT 97`. So "PT 98 = keyframe" is an inference from two samples; receive ignores the PT.
const VIDEO_PT_FRAG: u8 = 98;
const ZALO_FRAG_INDICATOR: u8 = 0x1C;
/// Max RTP payload per packet (2-byte fragment header included). Peer packets reached 1212; 1200 is the
/// threshold that reproduces its split sizes. Whether the relay/peer accepts it from us is unverified.
const RTP_MAX_PAYLOAD: usize = 1200;
const ZALO_FRAG_BUF_MAX: usize = 1 << 20;
const VIDEO_IDR_INTERVAL_FRAMES: u32 = 15;

/// Valid libx264-encoded H.264 Constrained Baseline (320x240, 15 fps) SPS/PPS/IDR/P-slice NAL units
const H264_SPS: &[u8] = &[
    0x67, 0x42, 0xC0, 0x1E, 0xDA, 0x05, 0x07, 0xEC, 0x04, 0x40, 0x00, 0x00, 0x03, 0x00, 0x40, 0x00,
    0x00, 0x07, 0x83, 0xC5, 0x8B, 0xA8,
];
const H264_PPS: &[u8] = &[0x68, 0xCE, 0x0F, 0x2C, 0x80];
const H264_IDR: &[u8] = &[
    0x65, 0x88, 0x84, 0x5C, 0x46, 0x28, 0x00, 0x08, 0x6C, 0xC7, 0x00, 0x02, 0x51, 0xC0, 0x19, 0x39,
    0x39, 0x39, 0x39, 0x39, 0x39, 0x39, 0x39, 0x39, 0x39, 0x39, 0x39, 0x39, 0x39, 0x39, 0x39, 0x39,
    0x39, 0x3A, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE,
    0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA,
    0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB,
    0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE,
    0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA,
    0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB,
    0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE,
    0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA,
    0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB,
    0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE,
    0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA,
    0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB,
    0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE,
    0xBA, 0xEB, 0xAE, 0xBC,
];
const H264_IDR_ALT: &[u8] = &[
    0x65, 0x88, 0x82, 0x1F, 0x11, 0x8A, 0x00, 0x02, 0x22, 0xF1, 0xC0, 0x00, 0xB4, 0x70, 0x01, 0x93,
    0x93, 0x93, 0x93, 0x93, 0x93, 0x93, 0x93, 0x93, 0x93, 0x93, 0x93, 0x93, 0x93, 0x93, 0x93, 0x93,
    0x93, 0x93, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA,
    0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB,
    0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE,
    0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA,
    0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB,
    0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE,
    0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA,
    0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB,
    0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE,
    0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA,
    0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB,
    0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE,
    0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA, 0xEB, 0xAE, 0xBA,
    0xEB, 0xAE, 0xBA, 0xEB, 0xC0,
];
const H264_PSLICES: [&[u8]; 14] = [
    &[0x41, 0x9A, 0x21, 0x70, 0x09, 0x6C],
    &[0x41, 0x9A, 0x41, 0x70, 0x09, 0x6C],
    &[0x41, 0x9A, 0x61, 0x70, 0x09, 0x6C],
    &[0x41, 0x9A, 0x81, 0x70, 0x09, 0x6C],
    &[0x41, 0x9A, 0xA1, 0x70, 0x09, 0x6C],
    &[0x41, 0x9A, 0xC1, 0x70, 0x09, 0x6C],
    &[0x41, 0x9A, 0xE1, 0x70, 0x09, 0x6C],
    &[0x41, 0x9B, 0x01, 0x70, 0x09, 0x6C],
    &[0x41, 0x9B, 0x21, 0x70, 0x09, 0x6C],
    &[0x41, 0x9B, 0x41, 0x70, 0x09, 0x6C],
    &[0x41, 0x9B, 0x61, 0x70, 0x09, 0x6C],
    &[0x41, 0x9B, 0x81, 0x70, 0x09, 0x6C],
    &[0x41, 0x9B, 0xA1, 0x70, 0x09, 0x6C],
    &[0x41, 0x9B, 0xC1, 0x70, 0x09, 0x6C],
];

/// Build a 12-byte-header RTP v2 packet.
fn build_rtp_packet(pt: u8, marker: bool, seq: u16, ts: u32, ssrc: u32, payload: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(12 + payload.len());
    p.push(0x80);
    p.push(if marker { 0x80 | pt } else { pt });
    p.extend_from_slice(&seq.to_be_bytes());
    p.extend_from_slice(&ts.to_be_bytes());
    p.extend_from_slice(&ssrc.to_be_bytes());
    p.extend_from_slice(payload);
    p
}

/// Build an RTP v2 audio packet with RFC 5285 one-byte header extensions (`0xBEDE`, 3 words = 12 bytes)
/// matching `ZaloCall.exe` group audio packets (`0x20` audio level + `0xD6` 64-bit NTP timestamp).
fn build_group_audio_rtp_packet(
    pt: u8,
    seq: u16,
    ts: u32,
    ssrc: u32,
    ntp: (u32, u32),
    payload: &[u8],
) -> Vec<u8> {
    let mut p = Vec::with_capacity(28 + payload.len());
    p.push(0x90); // V=2, P=0, X=1, CC=0
    p.push(pt);
    p.extend_from_slice(&seq.to_be_bytes());
    p.extend_from_slice(&ts.to_be_bytes());
    p.extend_from_slice(&ssrc.to_be_bytes());
    p.extend_from_slice(&[0xBE, 0xDE, 0x00, 0x03]);
    p.extend_from_slice(&[0x20, 0x4A]); // ID=2 (audio level), len=1
    p.push(0xD6); // ID=13 (Zalo NTP timestamp), len=7 (24-bitntp_sec + 32-bitntp_frac)
    let (ntp_sec, ntp_frac) = ntp;
    let sec_be = ntp_sec.to_be_bytes();
    p.extend_from_slice(&[sec_be[1], sec_be[2], sec_be[3]]);
    p.extend_from_slice(&ntp_frac.to_be_bytes());
    p.extend_from_slice(&[0x00, 0x00]); // 2 padding bytes -> 12 bytes (3 words)
    p.extend_from_slice(payload);
    p
}

/// Build an RTP v2 video packet with RFC 5285 one-byte header extensions (`0xBEDE`, 5 words = 20 bytes)
/// required by Zalo's Group Call SFU (`RtpHeaderExtensionMap` at `0x00A77943..0x00A77ED1` in `ZaloCall.exe`):
/// - Extension ID 3 (`abs-send-time`, len=3): `0x32, t2, t1, t0`
/// - Extension ID 5 (`transport-wide-cc-02`, len=2): `0x51, twcc_hi, twcc_lo`
/// - Extension ID 12 (`Zalo simulcast layer info`, len=3): `0xC2, layer_byte, pic_hi, pic_lo`
/// - Extension ID 13 (`Zalo 56-bit NTP timestamp`, len=7): `0xD6, sec24_be[0..3], frac32_be[0..4], 0x00`
fn build_group_video_rtp_packet(
    pt: u8,
    marker: bool,
    seq: u16,
    ts: u32,
    ssrc: u32,
    pic_id: u16,
    layer_byte: u8,
    ntp: (u32, u32),
    payload: &[u8],
) -> Vec<u8> {
    let mut p = Vec::with_capacity(36 + payload.len());
    p.push(0x90); // V=2, P=0, X=1 (header extension present), CC=0
    p.push(if marker { 0x80 | pt } else { pt });
    p.extend_from_slice(&seq.to_be_bytes());
    p.extend_from_slice(&ts.to_be_bytes());
    p.extend_from_slice(&ssrc.to_be_bytes());
    // RFC 5285 1-byte header extension profile 0xBEDE, length = 5 (20 bytes)
    p.extend_from_slice(&[0xBE, 0xDE, 0x00, 0x05]);
    let abs_send_24 = ((ts / 3) & 0x00FF_FFFF).to_be_bytes();
    p.extend_from_slice(&[0x32, abs_send_24[1], abs_send_24[2], abs_send_24[3]]);
    let twcc = seq.wrapping_add(1).to_be_bytes();
    p.extend_from_slice(&[0x51, twcc[0], twcc[1]]);
    let pic = pic_id.to_be_bytes();
    p.extend_from_slice(&[0xC2, layer_byte, pic[0], pic[1]]);
    p.push(0xD6);
    let (ntp_sec, ntp_frac) = ntp;
    let sec_be = ntp_sec.to_be_bytes();
    p.extend_from_slice(&[sec_be[1], sec_be[2], sec_be[3]]);
    p.extend_from_slice(&ntp_frac.to_be_bytes());
    p.push(0x00); // 1 padding byte -> 20 bytes (5 words)
    p.extend_from_slice(payload);
    p
}

/// Concatenate NAL units (no start code) into one Annex-B access unit.
fn annexb_au(nals: &[&[u8]]) -> Vec<u8> {
    let mut v = Vec::new();
    for n in nals {
        v.extend_from_slice(&[0, 0, 0, 1]);
        v.extend_from_slice(n);
    }
    v
}

fn is_annexb(p: &[u8]) -> bool {
    p.starts_with(&[0, 0, 0, 1]) || p.starts_with(&[0, 0, 1])
}

fn is_zalo_frag(p: &[u8]) -> bool {
    p.len() >= 2 && (p[0] & 0x1F) == 28 && (p[1] & 0x1F) == 0
}

/// True if the Annex-B access unit contains a NAL unit whose type is in `types`.
fn au_has_nal_type(au: &[u8], types: &[u8]) -> bool {
    let mut i = 0usize;
    while i + 3 < au.len() {
        if au[i] == 0 && au[i + 1] == 0 && au[i + 2] == 1 {
            if types.contains(&(au[i + 3] & 0x1F)) {
                return true;
            }
            i += 3;
        } else {
            i += 1;
        }
    }
    false
}

/// True if the Annex-B access unit contains an IDR slice (NAL type 5).
fn au_has_idr(au: &[u8]) -> bool {
    au_has_nal_type(au, &[5])
}

/// True if the access unit can start decoding: it carries an IDR slice (5) or an SPS (7).
fn au_is_sync_point(au: &[u8]) -> bool {
    au_has_nal_type(au, &[5, 7])
}

/// Split one Annex-B access unit into Zalo video payloads: `(pt, payload)` per RTP packet.
/// Fits in one packet -> `(pt, au)`. Otherwise it is split evenly into `ceil(len / (max_payload - 2))` fragments;
/// keyframes (`au_has_idr`) always use `PT 98` (`0x62`) and delta frames use `PT 97` (`0x61`), matching
/// `RTPSender::SendOutgoingData` (`0x727948`) and `RTPReceiverVideo::ParseRtpPacket` (`0x7185c0`) in `libzrtc.so`.
fn packetize_zalo_au(au: &[u8], max_payload: usize) -> Vec<(u8, Vec<u8>)> {
    if au.is_empty() {
        return Vec::new();
    }
    let pt = if au_has_idr(au) {
        VIDEO_PT_FRAG
    } else {
        VIDEO_PT
    };
    if au.len() <= max_payload || max_payload < 3 {
        return vec![(pt, au.to_vec())];
    }
    let parts = au.len().div_ceil(max_payload - 2);
    let chunk = au.len().div_ceil(parts);
    let n = au.len().div_ceil(chunk); // actual number of fragments produced by `chunks(chunk)`
    au.chunks(chunk)
        .enumerate()
        .map(|(i, c)| {
            let mut flags = 0u8;
            if i == 0 {
                flags |= 0x80;
            }
            if i + 1 == n {
                flags |= 0x40;
            }
            let mut v = Vec::with_capacity(2 + c.len());
            v.push(ZALO_FRAG_INDICATOR);
            v.push(flags);
            v.extend_from_slice(c);
            (pt, v)
        })
        .collect()
}

/// Feed one video RTP payload to the decoder channel. Dispatch is by content (unambiguous: RFC 6184
/// never starts with byte `0x00` and never uses FU type 0): Annex-B access unit, Zalo fragment, else RFC 6184.
fn depacketize_h264(
    payload: &[u8],
    frag_buf: &mut Vec<u8>,
    h264_tx: &std::sync::mpsc::SyncSender<Vec<u8>>,
) {
    if payload.is_empty() {
        return;
    }
    if is_annexb(payload) {
        frag_buf.clear();
        let _ = h264_tx.try_send(payload.to_vec());
        return;
    }
    if is_zalo_frag(payload) {
        let flags = payload[1];
        let body = &payload[2..];
        if flags & 0x80 != 0 {
            frag_buf.clear();
            frag_buf.extend_from_slice(body);
        } else if !frag_buf.is_empty() {
            frag_buf.extend_from_slice(body);
        } else {
            return; // first fragment lost: drop the rest of this access unit
        }
        if frag_buf.len() > ZALO_FRAG_BUF_MAX {
            frag_buf.clear();
            return;
        }
        if flags & 0x40 != 0 {
            let done = std::mem::take(frag_buf);
            if !done.is_empty() {
                let _ = h264_tx.try_send(done);
            }
        }
        return;
    }
    depacketize_rfc6184_h264(payload, frag_buf, h264_tx);
}

/// RFC 6184 packetization of one NAL unit (header byte included, no start code).
/// No longer used on the wire (the peer sends/expects the Zalo format above); kept to test the RFC 6184 receive path.
/// Returns one single-NAL payload when it fits in `max_payload`, otherwise FU-A fragments.

/// Middle 32 bits of the NTP timestamp of the first Sender Report in a (compound) RTCP packet (the `LSR`
/// value a receiver echoes back in its report block), or `None` if there is no SR.
fn sr_middle_ntp(rtcp: &[u8]) -> Option<u32> {
    let mut i = 0usize;
    while i + 4 <= rtcp.len() {
        if (rtcp[i] & 0xC0) != 0x80 {
            return None;
        }
        let words = u16::from_be_bytes([rtcp[i + 2], rtcp[i + 3]]) as usize;
        if rtcp[i + 1] == 200 {
            let b = rtcp.get(i + 10..i + 14)?;
            return Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
        }
        i += (words + 1) * 4;
    }
    None
}

/// Reception statistics of one incoming RTP stream (RFC 3550 A.1, jitter not computed).
#[derive(Default)]
struct RxStats {
    started: bool,
    base_seq: u16,
    max_seq: u16,
    cycles: u32,
    received: u32,
    expected_prior: u32,
    received_prior: u32,
}

impl RxStats {
    /// Count one received packet; returns true if it skipped ahead (at least one packet missing before it).
    fn update(&mut self, seq: u16) -> bool {
        let mut gap = false;
        if !self.started {
            self.started = true;
            self.base_seq = seq;
            self.max_seq = seq;
        } else {
            let d = seq.wrapping_sub(self.max_seq);
            if d != 0 && d < 0x8000 {
                gap = d > 1;
                if seq < self.max_seq {
                    self.cycles = self.cycles.wrapping_add(1 << 16);
                }
                self.max_seq = seq;
            }
        }
        self.received = self.received.wrapping_add(1);
        gap
    }

    /// 24-byte RTCP report block about `ssrc` (None until the first packet arrived). Advances the interval.
    fn block(&mut self, ssrc: u32, lsr: u32, dlsr: u32) -> Option<[u8; 24]> {
        if !self.started {
            return None;
        }
        let ext_max = self.cycles | self.max_seq as u32;
        let expected = ext_max.wrapping_sub(self.base_seq as u32).wrapping_add(1);
        let lost_total = expected.saturating_sub(self.received).min(0x7F_FFFF);
        let exp_int = expected.wrapping_sub(self.expected_prior);
        let rcv_int = self.received.wrapping_sub(self.received_prior);
        self.expected_prior = expected;
        self.received_prior = self.received;
        let lost_int = exp_int.saturating_sub(rcv_int);
        let fraction = if exp_int == 0 {
            0
        } else {
            ((lost_int as u64 * 256) / exp_int as u64).min(255) as u8
        };
        let mut b = [0u8; 24];
        b[0..4].copy_from_slice(&ssrc.to_be_bytes());
        b[4] = fraction;
        b[5..8].copy_from_slice(&lost_total.to_be_bytes()[1..]);
        b[8..12].copy_from_slice(&ext_max.to_be_bytes());
        // b[12..16] interarrival jitter: not computed (0)
        b[16..20].copy_from_slice(&lsr.to_be_bytes());
        b[20..24].copy_from_slice(&dlsr.to_be_bytes());
        Some(b)
    }
}

/// NTP timestamp (seconds since 1900, 2^-32 s fraction) for "now".
fn ntp_now() -> (u32, u32) {
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = d.as_secs().wrapping_add(2_208_988_800) as u32;
    let frac = ((d.subsec_nanos() as u64) << 32) / 1_000_000_000;
    (secs, frac as u32)
}

/// RTCP Sender Report (PT 200) with an optional report block. Layout as captured from the peer
/// (`len=52` = 28 + one 24-byte block).
fn build_sender_report(
    ssrc: u32,
    ntp: (u32, u32),
    rtp_ts: u32,
    packets: u32,
    octets: u32,
    block: Option<[u8; 24]>,
) -> Vec<u8> {
    let rc = block.is_some() as u8;
    let words = 6 + 6 * rc as u16; // length field = total 32-bit words - 1
    let mut p = Vec::with_capacity(28 + 24);
    p.push(0x80 | rc);
    p.push(200);
    p.extend_from_slice(&words.to_be_bytes());
    p.extend_from_slice(&ssrc.to_be_bytes());
    p.extend_from_slice(&ntp.0.to_be_bytes());
    p.extend_from_slice(&ntp.1.to_be_bytes());
    p.extend_from_slice(&rtp_ts.to_be_bytes());
    p.extend_from_slice(&packets.to_be_bytes());
    p.extend_from_slice(&octets.to_be_bytes());
    if let Some(b) = block {
        p.extend_from_slice(&b);
    }
    p
}

/// Empty SDES chunk (12 bytes, as sent by the peer): one source, no items.
fn build_sdes_empty(ssrc: u32) -> Vec<u8> {
    let mut p = vec![0x81, 202, 0, 2];
    p.extend_from_slice(&ssrc.to_be_bytes());
    p.extend_from_slice(&[0, 0, 0, 0]);
    p
}

/// RTCP Picture Loss Indication (PSFB, fmt 1, 12 bytes): ask `media_ssrc` for a keyframe.
fn build_pli(sender_ssrc: u32, media_ssrc: u32) -> Vec<u8> {
    let mut p = vec![0x81, 206, 0, 2];
    p.extend_from_slice(&sender_ssrc.to_be_bytes());
    p.extend_from_slice(&media_ssrc.to_be_bytes());
    p
}
/// RTCP REMB (Payload-Specific Feedback fmt=15, PT=206, 24 bytes): advertise receiver max bitrate (`bitrate_bps`)
/// for `media_ssrc` (`RTCPSender::BuildREMB @ 0x706fb4` in `libzrtc.so`).
fn build_remb(sender_ssrc: u32, media_ssrc: u32, bitrate_bps: u32) -> Vec<u8> {
    let mut exp: u8 = 0;
    let mut mantissa: u32 = bitrate_bps;
    while mantissa > 0x3FFFF && exp < 63 {
        mantissa >>= 1;
        exp += 1;
    }
    let mut p = Vec::with_capacity(24);
    p.extend_from_slice(&[0x8F, 206, 0, 5]);
    p.extend_from_slice(&sender_ssrc.to_be_bytes());
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(b"REMB");
    p.push(1); // num_ssrc = 1
    p.push((exp << 2) | ((mantissa >> 16) as u8 & 0x03));
    p.extend_from_slice(&(mantissa as u16).to_be_bytes());
    p.extend_from_slice(&media_ssrc.to_be_bytes());
    p
}

/// Build `ZRTPPacket::initZRTPPacketIncallNegotiateInfo` (`0x4ad5a0` / `0x48c9e0` in `libzrtc.so`):
/// `cmd = 0x0020`, `sub_cmd = 0x14`, payload = `[seq: u32 BE, count=2: u8, H264DecCapacityInfo(720p,30fps), NegoNetworkInfo(1)]`.
fn build_zrtp_incall_negotiate_packet(call_id: u32, relay_token: u32, nego_seq: u32) -> Vec<u8> {
    let mut body = Vec::with_capacity(11);
    body.extend_from_slice(&nego_seq.to_be_bytes());
    body.push(2);
    body.extend_from_slice(&[0x0B, 0x02, 0xD0, 0x1E]);
    body.extend_from_slice(&[0x29, 0x01]);

    let mut pkt = Vec::with_capacity(25 + body.len());
    pkt.push(0x01); // magic
    pkt.push(0x01); // version
    pkt.extend_from_slice(&nego_seq.to_le_bytes()); // seq
    pkt.extend_from_slice(&0u32.to_le_bytes()); // sub_seq
    pkt.extend_from_slice(&call_id.to_le_bytes()); // [0x10] callId
    pkt.extend_from_slice(&relay_token.to_le_bytes()); // [0x14] token
    pkt.extend_from_slice(&0x0020u16.to_le_bytes()); // [0x18] cmd = 0x0020
    pkt.push(0x14); // [0x1A] sub_cmd = 0x14 (IncallNegotiateInfo)
    pkt.extend_from_slice(&(body.len() as u32).to_le_bytes());
    pkt.extend_from_slice(&body);
    pkt
}

/// Choose the active capture camera device, falling back to the first non-failed enumerated camera
/// when `selected` is empty or refers to a disconnected device.
pub fn resolve_capture_camera_device(
    selected: &str,
    cams: &[String],
    failed: &[String],
) -> Option<String> {
    let sel = selected.trim();
    if !sel.is_empty()
        && !failed.iter().any(|f| f == sel)
        && (cams.is_empty() || cams.iter().any(|c| c == sel))
    {
        return Some(sel.to_string());
    }
    cams.iter().find(|c| !failed.iter().any(|f| f == *c)).cloned()
}

fn spawn_ffmpeg_stderr_logger(tag: &'static str, stderr: Option<std::process::ChildStderr>) {
    let Some(mut err) = stderr else {
        return;
    };
    thread::spawn(move || {
        use std::io::Read;
        let mut buf = [0u8; 512];
        let mut chunks = 0u32;
        while let Ok(n) = err.read(&mut buf) {
            if n == 0 {
                break;
            }
            chunks += 1;
            if chunks <= 20 {
                let text = String::from_utf8_lossy(&buf[..n]).trim().to_string();
                if !text.is_empty() {
                    crate::voip_log::line(tag, format!("ffmpeg: {text}"));
                }
            }
        }
    });
}

/// Spawn a background webcam capture thread via `ffmpeg -f dshow` (on Windows) that encodes live 320x240 15fps
/// Constrained Baseline H.264 access units for RTP transmission AND decodes a local PIP preview for the call window.
fn spawn_camera_capture_thread(
    stop: Arc<AtomicBool>,
    cam_enabled: Arc<AtomicBool>,
    want_keyframe: Arc<AtomicBool>,
    cam_au_tx: std::sync::mpsc::SyncSender<Vec<u8>>,
    gui_tx: Option<crate::gui::GuiTx>,
    egui_ctx: Option<eframe::egui::Context>,
) {
    thread::spawn(move || {
        use std::io::Read;
        use std::process::Stdio;

        let mut current_dev = String::new();
        let mut child_opt: Option<std::process::Child> = None;
        let mut failed_devs: Vec<String> = Vec::new();
        let mut read_buf = [0u8; 8192];
        let mut stream_acc: Vec<u8> = Vec::with_capacity(65536);
        let mut warned_missing = false;
        let mut refreshed_empty_cams = false;

        // Optional local preview decoder (`ffmpeg` H.264 -> 240x180 RGBA)
        let (prev_tx, prev_rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(15);
        if let (Some(gtx), Some(ctx)) = (gui_tx.clone(), egui_ctx.clone()) {
            let stop_p = stop.clone();
            thread::spawn(move || {
                run_local_preview_decoder(stop_p, prev_rx, gtx, ctx);
            });
        }

        while !stop.load(Ordering::Relaxed) {
            if !cam_enabled.load(Ordering::Relaxed) {
                if let Some(mut c) = child_opt.take() {
                    let _ = c.kill();
                    let _ = c.wait();
                }
                thread::sleep(Duration::from_millis(80));
                continue;
            }

            if !is_ffmpeg_available() {
                if !warned_missing {
                    warned_missing = true;
                    crate::voip_log::line(
                        "VCAM",
                        "ffmpeg not found in PATH or standard install dirs; camera capture unavailable",
                    );
                    if let Some(ref gtx) = gui_tx {
                        let _ = gtx.send(crate::gui::GuiEvent::StatusUpdate(
                            "⚠️ Không tìm thấy ffmpeg trong PATH để bật Camera (cài bằng: winget install Gyan.FFmpeg)".into(),
                        ));
                    }
                    if let Some(ref ctx) = egui_ctx {
                        ctx.request_repaint();
                    }
                }
                thread::sleep(Duration::from_millis(500));
                continue;
            }

            let (desired, virtual_fail_msg) = {
                if let Some(vpath) = virtual_video_source() {
                    let candidate = format!("virtual:{vpath}");
                    if std::path::Path::new(&vpath).is_file() && !failed_devs.contains(&candidate) {
                        (candidate, None)
                    } else {
                        (
                            String::new(),
                            Some(format!(
                                "⚠️ Nguồn camera ảo không khả dụng hoặc ffmpeg gặp lỗi: {vpath}"
                            )),
                        )
                    }
                } else {
                    let sel = selected_camera_device();
                    let (_, mut cams) = list_media_devices(false);
                    if cams.is_empty() && !refreshed_empty_cams {
                        refreshed_empty_cams = true;
                        cams = list_media_devices(true).1;
                    }
                    (
                        resolve_capture_camera_device(&sel, &cams, &failed_devs)
                            .unwrap_or_default(),
                        None,
                    )
                }
            };
            if desired.is_empty() {
                if let Some(mut c) = child_opt.take() {
                    let _ = c.kill();
                    let _ = c.wait();
                }
                current_dev.clear();
                stream_acc.clear();
                if !warned_missing {
                    warned_missing = true;
                    let warn_text = virtual_fail_msg.unwrap_or_else(|| {
                        "⚠️ Không tìm thấy thiết bị Camera khả dụng trên máy".to_string()
                    });
                    crate::voip_log::line("VCAM", format!("camera unavailable: {warn_text}"));
                    if let Some(ref gtx) = gui_tx {
                        let _ = gtx.send(crate::gui::GuiEvent::StatusUpdate(warn_text));
                    }
                    if let Some(ref ctx) = egui_ctx {
                        ctx.request_repaint();
                    }
                }
                thread::sleep(Duration::from_millis(250));
                continue;
            }

            if child_opt.is_none() || current_dev != desired {
                if let Some(mut c) = child_opt.take() {
                    let _ = c.kill();
                    let _ = c.wait();
                }
                current_dev = desired.clone();
                stream_acc.clear();

                let mut cmd = ffmpeg_command();
                cmd.args(["-hide_banner", "-loglevel", "error"]);
                if let Some(vpath) = current_dev.strip_prefix("virtual:") {
                    let ext = std::path::Path::new(vpath)
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "bmp") {
                        cmd.args([
                            "-protocol_whitelist",
                            "file",
                            "-re",
                            "-loop",
                            "1",
                            "-framerate",
                            "15",
                            "-i",
                            vpath,
                        ]);
                    } else {
                        cmd.args([
                            "-protocol_whitelist",
                            "file",
                            "-re",
                            "-stream_loop",
                            "-1",
                            "-i",
                            vpath,
                        ]);
                    }
                } else {
                    #[cfg(target_os = "windows")]
                    cmd.args([
                        "-f",
                        "dshow",
                        "-rtbufsize",
                        "32M",
                        "-i",
                        &format!("video={current_dev}"),
                    ]);
                    #[cfg(target_os = "macos")]
                    cmd.args([
                        "-f",
                        "avfoundation",
                        "-framerate",
                        "30",
                        "-i",
                        &format!("{current_dev}:none"),
                    ]);
                    #[cfg(target_os = "linux")]
                    cmd.args(["-f", "v4l2", "-i", &current_dev]);
                }
                cmd.args([
                    "-vf",
                    "fps=15,scale=320:240:force_original_aspect_ratio=decrease,pad=320:240:(ow-iw)/2:(oh-ih)/2,format=yuv420p",
                    "-c:v",
                    "libx264",
                    "-preset",
                    "ultrafast",
                    "-tune",
                    "zerolatency",
                    "-profile:v",
                    "baseline",
                    "-level",
                    "3.0",
                    "-b:v",
                    "260k",
                    "-maxrate",
                    "320k",
                    "-bufsize",
                    "640k",
                    "-x264-params",
                    "keyint=10:min-keyint=1:bframes=0:ref=1:cabac=0:sliced-threads=0:scenecut=0:aud=1:repeat-headers=1",
                    "-f",
                    "h264",
                    "pipe:1",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());

                match cmd.spawn() {
                    Ok(mut c) => {
                        warned_missing = false;
                        spawn_ffmpeg_stderr_logger("VCAM", c.stderr.take());
                        crate::voip_log::line(
                            "VCAM",
                            format!("started webcam capture: {current_dev}"),
                        );
                        let _ = want_keyframe.swap(false, Ordering::Relaxed);
                        child_opt = Some(c);
                    }
                    Err(e) => {
                        crate::voip_log::line(
                            "VCAM",
                            format!("webcam spawn failed ({current_dev}): {e}"),
                        );
                        if !current_dev.is_empty() && !failed_devs.contains(&current_dev) {
                            failed_devs.push(current_dev.clone());
                        }
                        thread::sleep(Duration::from_millis(500));
                        continue;
                    }
                }
            }

            let Some(child) = &mut child_opt else {
                continue;
            };
            let Some(stdout) = &mut child.stdout else {
                child_opt = None;
                continue;
            };
            match stdout.read(&mut read_buf) {
                Ok(0) | Err(_) => {
                    let _ = child.kill();
                    let status = child.wait().ok();
                    child_opt = None;
                    if stream_acc.is_empty()
                        && !current_dev.is_empty()
                        && !failed_devs.contains(&current_dev)
                    {
                        crate::voip_log::line(
                            "VCAM",
                            format!(
                                "webcam device produced 0 bytes (exit={status:?}), marking failed: {current_dev}"
                            ),
                        );
                        failed_devs.push(current_dev.clone());
                    } else if !stop.load(Ordering::Relaxed) && cam_enabled.load(Ordering::Relaxed) {
                        crate::voip_log::line(
                            "VCAM",
                            format!("webcam ffmpeg stream closed unexpectedly (dev={current_dev}, exit={status:?})"),
                        );
                    }
                    thread::sleep(Duration::from_millis(250));
                }
                Ok(n) => {
                    stream_acc.extend_from_slice(&read_buf[..n]);
                    while let Some(pos) = find_aud_delimiter(&stream_acc, 6) {
                        let chunk = stream_acc[..pos].to_vec();
                        stream_acc.drain(..pos);
                        let clean = strip_leading_aud(&chunk);
                        if !clean.is_empty() {
                            if let Ok(mut sh) = SHARED_CAM_H264.lock() {
                                sh.0 = sh.0.wrapping_add(1);
                                if au_has_idr(&clean) {
                                    sh.2 = clean.clone();
                                }
                                sh.1 = clean.clone();
                            }
                            let _ = prev_tx.try_send(clean.clone());
                            let _ = cam_au_tx.try_send(clean);
                        }
                    }
                    if stream_acc.len() > 262_144 {
                        stream_acc.clear();
                    }
                }
            }
        }
        if let Some(mut c) = child_opt.take() {
            let _ = c.kill();
        }
    });
}

fn find_aud_delimiter(buf: &[u8], start_from: usize) -> Option<usize> {
    if buf.len() < start_from + 6 {
        return None;
    }
    for i in start_from..=buf.len() - 6 {
        if buf[i] == 0
            && buf[i + 1] == 0
            && buf[i + 2] == 0
            && buf[i + 3] == 1
            && (buf[i + 4] & 0x1F) == 9
        {
            return Some(i);
        }
    }
    None
}

fn strip_leading_aud(au: &[u8]) -> Vec<u8> {
    if au.len() >= 6 && au[0..4] == [0, 0, 0, 1] && (au[4] & 0x1F) == 9 {
        normalize_annexb_au_4byte(&au[6..])
    } else {
        normalize_annexb_au_4byte(au)
    }
}

/// Normalize an H.264 Annex-B Access Unit so that:
/// 1) Both 3-byte (`00 00 01`) and 4-byte (`00 00 00 01`) start codes are parsed.
/// 2) AUD (`nal_type == 9`) and SEI (`nal_type == 6`) NAL units are stripped.
/// 3) Every remaining NAL unit (`SPS=7`, `PPS=8`, `IDR=5`, `Slice=1`) is prefixed with a 4-byte `00 00 00 01` start code.
fn normalize_annexb_au_4byte(au: &[u8]) -> Vec<u8> {
    let mut nal_ranges: Vec<(usize, usize)> = Vec::new();
    let mut i = 0usize;
    let mut cur_start: Option<usize> = None;
    while i + 3 <= au.len() {
        let sc_len = if i + 4 <= au.len() && au[i..i + 4] == [0, 0, 0, 1] {
            4
        } else if au[i..i + 3] == [0, 0, 1] {
            3
        } else {
            0
        };
        if sc_len > 0 {
            if let Some(s) = cur_start {
                if i > s {
                    nal_ranges.push((s, i));
                }
            }
            cur_start = Some(i + sc_len);
            i += sc_len;
        } else {
            i += 1;
        }
    }
    if let Some(s) = cur_start {
        if au.len() > s {
            nal_ranges.push((s, au.len()));
        }
    }
    if nal_ranges.is_empty() {
        return au.to_vec();
    }
    let mut out = Vec::with_capacity(au.len() + nal_ranges.len() * 2);
    for (s, e) in nal_ranges {
        let nal = &au[s..e];
        if nal.is_empty() {
            continue;
        }
        let nal_type = nal[0] & 0x1F;
        if nal_type == 6 || nal_type == 9 {
            continue;
        }
        out.extend_from_slice(&[0x00, 0x00, 0x00, 0x01]);
        out.extend_from_slice(nal);
    }
    out
}

static GROUP_SRTP_KEY: Mutex<Option<(String, bool)>> = Mutex::new(None);

/// Set or clear the active Zavi SFU group call SRTP key (`AES_CM_128_NULL_AUTH` + `srtpNoSeq`).
pub fn set_group_srtp_key(key: Option<String>, no_seq: bool) {
    if let Ok(mut g) = GROUP_SRTP_KEY.lock() {
        *g = key.filter(|s| s.len() >= 30).map(|s| (s, no_seq));
    }
}

/// RFC 3711 AES-128-ICM SRTP context (`AES_CM_128_NULL_AUTH`) with Zalo's `srtpNoSeq` mode
/// (reverse-engineered from `ZaloCall.exe` `0x9474af` & `0x94764a`).
#[derive(Clone, Debug)]
pub struct SrtpContext {
    session_key: [u8; 16],
    session_salt: [u8; 14],
    no_seq: bool,
}

impl SrtpContext {
    /// Derive `session_key` (label `0x00`) and `session_salt` (label `0x02`) from a 30-byte ASCII `srtpKey`
    /// (`master_key = raw[0..16]`, `master_salt = raw[16..30]`).
    pub fn from_ascii_key(key_str: &str, no_seq: bool) -> Option<Self> {
        use aes::cipher::{generic_array::GenericArray, BlockEncrypt, KeyInit};
        let raw = key_str.as_bytes();
        if raw.len() < 30 {
            return None;
        }
        let master_key = GenericArray::from_slice(&raw[0..16]);
        let master_salt = &raw[16..30];
        let cipher = aes::Aes128::new(master_key);

        let mut iv0 = [0u8; 16];
        iv0[0..14].copy_from_slice(master_salt);
        iv0[7] ^= 0x00;
        let mut blk0 = GenericArray::clone_from_slice(&iv0);
        cipher.encrypt_block(&mut blk0);
        let mut session_key = [0u8; 16];
        session_key.copy_from_slice(blk0.as_slice());

        let mut iv2 = [0u8; 16];
        iv2[0..14].copy_from_slice(master_salt);
        iv2[7] ^= 0x02;
        let mut blk2 = GenericArray::clone_from_slice(&iv2);
        cipher.encrypt_block(&mut blk2);
        let mut session_salt = [0u8; 14];
        session_salt.copy_from_slice(&blk2.as_slice()[0..14]);

        Some(Self {
            session_key,
            session_salt,
            no_seq,
        })
    }

    /// Return the byte offset where the RTP payload begins (after 12-byte header, CSRCs, and RFC 5285 extension).
    pub fn rtp_payload_offset(rtp: &[u8]) -> Option<usize> {
        if rtp.len() < 12 || (rtp[0] & 0xC0) != 0x80 {
            return None;
        }
        let cc = (rtp[0] & 0x0F) as usize;
        let has_ext = (rtp[0] & 0x10) != 0;
        let mut offset = 12 + cc * 4;
        if has_ext {
            if rtp.len() < offset + 4 {
                return None;
            }
            let ext_words = u16::from_be_bytes([rtp[offset + 2], rtp[offset + 3]]) as usize;
            offset += 4 + ext_words * 4;
        }
        if offset <= rtp.len() {
            Some(offset)
        } else {
            None
        }
    }

    /// XOR the RTP payload in-place with the RFC 3711 AES-128-ICM keystream.
    pub fn crypt_rtp_packet(&self, rtp: &mut [u8]) {
        use aes::cipher::{generic_array::GenericArray, BlockEncrypt, KeyInit};
        let Some(offset) = Self::rtp_payload_offset(rtp) else {
            return;
        };
        if offset >= rtp.len() {
            return;
        }
        let mut base_iv = [0u8; 16];
        base_iv[0..14].copy_from_slice(&self.session_salt);
        base_iv[4] ^= rtp[8];
        base_iv[5] ^= rtp[9];
        base_iv[6] ^= rtp[10];
        base_iv[7] ^= rtp[11];
        if !self.no_seq {
            base_iv[12] ^= rtp[2];
            base_iv[13] ^= rtp[3];
        }
        let cipher = aes::Aes128::new(GenericArray::from_slice(&self.session_key));
        let payload = &mut rtp[offset..];
        for (blk_idx, chunk) in payload.chunks_mut(16).enumerate() {
            let mut iv = base_iv;
            let ctr = (blk_idx as u16).to_be_bytes();
            iv[14] = ctr[0];
            iv[15] = ctr[1];
            let mut ks = GenericArray::clone_from_slice(&iv);
            cipher.encrypt_block(&mut ks);
            for (b, k) in chunk.iter_mut().zip(ks.as_slice().iter()) {
                *b ^= *k;
            }
        }
    }

    /// Decrypt the payload of an incoming RTP packet (leaving already-plaintext Annex-B packets untouched).
    pub fn decrypt_rtp_payload(&self, rtp: &[u8]) -> Option<Vec<u8>> {
        let raw_payload = extract_rtp_opus_payload(rtp)?;
        // If a peer sent unencrypted Annex-B video (`00 00 00 01` or `1c 80 00 00 00 01`), keep as-is
        if (raw_payload.len() >= 4 && raw_payload[0..4] == [0x00, 0x00, 0x00, 0x01])
            || (raw_payload.len() >= 6 && raw_payload[0..6] == [0x1C, 0x80, 0x00, 0x00, 0x00, 0x01])
        {
            return Some(raw_payload.to_vec());
        }
        let offset = Self::rtp_payload_offset(rtp)?;
        let mut copy = rtp[..offset + raw_payload.len()].to_vec();
        self.crypt_rtp_packet(&mut copy);
        Some(copy[offset..].to_vec())
    }
}

pub(crate) type VideoFrameTx = crate::gui::GuiTx;

fn emit_sticker_image_ready(
    gui_tx: &VideoFrameTx,
    egui_ctx: &eframe::egui::Context,
    key: String,
    image: eframe::egui::ColorImage,
) {
    let _ = gui_tx.send(crate::gui::GuiEvent::StickerImageReady { key, image });
    egui_ctx.request_repaint();
}

fn emit_sticker_image_failed(gui_tx: &Option<VideoFrameTx>, key: String) {
    if let Some(tx) = gui_tx {
        let _ = tx.send(crate::gui::GuiEvent::StickerImageFailed {
            key,
            permanent: false,
        });
    }
}

fn run_local_preview_decoder(
    stop: Arc<AtomicBool>,
    rx: std::sync::mpsc::Receiver<Vec<u8>>,
    gui_tx: VideoFrameTx,
    egui_ctx: eframe::egui::Context,
) {
    use std::io::{Read, Write};
    use std::process::Stdio;

    const PREV_W: usize = 240;
    const PREV_H: usize = 180;
    const PREV_BYTES: usize = PREV_W * PREV_H * 4;

    let first_au = loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(au) => break au,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
        }
    };

    let mut cmd = ffmpeg_command();
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-flags",
        "low_delay",
        "-probesize",
        "32",
        "-analyzeduration",
        "0",
        "-f",
        "h264",
        "-i",
        "pipe:0",
        "-vf",
        "scale=240:180:force_original_aspect_ratio=decrease,pad=240:180:(ow-iw)/2:(oh-ih)/2",
        "-fps_mode",
        "passthrough",
        "-pix_fmt",
        "rgba",
        "-f",
        "rawvideo",
        "pipe:1",
    ])
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            crate::voip_log::line("LPDEC", format!("ffmpeg spawn failed: {e}"));
            return;
        }
    };
    crate::voip_log::line("LPDEC", "ffmpeg local preview decoder started");
    spawn_ffmpeg_stderr_logger("LPDEC", child.stderr.take());
    let Some(mut stdin) = child.stdin.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return;
    };
    let Some(mut stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return;
    };
    let stop_w = stop.clone();
    thread::spawn(move || {
        if stdin.write_all(H264_AUD).is_err() || stdin.write_all(&first_au).is_err() {
            crate::voip_log::line("LPDEC", "ffmpeg stdin failed on first AU");
            return;
        }
        let _ = stdin.flush();
        while !stop_w.load(Ordering::Relaxed) {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(au) => {
                    if stdin.write_all(H264_AUD).is_err() || stdin.write_all(&au).is_err() {
                        crate::voip_log::line("LPDEC", "ffmpeg stdin closed while feeding AU");
                        break;
                    }
                    let _ = stdin.flush();
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    });

    let mut frame = vec![0u8; PREV_BYTES];
    while !stop.load(Ordering::Relaxed) {
        if stdout.read_exact(&mut frame).is_ok() {
            let (cw, ch, cropped) = trim_black_borders(&frame, PREV_W, PREV_H);
            let img = eframe::egui::ColorImage::from_rgba_unmultiplied([cw, ch], &cropped);
            emit_sticker_image_ready(&gui_tx, &egui_ctx, "call_local_video".to_string(), img);
        } else {
            if !stop.load(Ordering::Relaxed) {
                crate::voip_log::line("LPDEC", "ffmpeg local preview stdout closed early");
            }
            break;
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Result counters of every UDP send. They used to be dropped silently (`let _ = try_send_to`) while the
/// RTP sequence number still advanced. The peer's RTCP reported ~78% loss of our audio and video, in
/// bursts that hit both streams at once; whether any of that is a failed local send is **unknown** until
/// the `TXST` log line of the next call shows these counters.
#[derive(Default)]
struct TxStats {
    ok: u32,
    /// tokio answered `WouldBlock` (not necessarily a full OS buffer): the datagram was NOT sent.
    would_block: u32,
    short: u32,
    err: u32,
    last_err: Option<String>,
}

/// Send one datagram and record the outcome.
fn send_dgram(
    sock: &tokio::net::UdpSocket,
    data: &[u8],
    target: std::net::SocketAddr,
    st: &mut TxStats,
) {
    match sock.try_send_to(data, target) {
        Ok(n) if n == data.len() => st.ok += 1,
        Ok(_) => st.short += 1,
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => st.would_block += 1,
        Err(e) => {
            st.err += 1;
            st.last_err = Some(e.to_string());
        }
    }
}

/// True if a (compound) RTCP packet contains a PLI (PSFB fmt 1) or FIR (PSFB fmt 4).

/// Extract the Opus payload slice from a standard RFC 3550 RTP v2 packet (handling CSRC & header extensions).
fn extract_rtp_opus_payload(rtp: &[u8]) -> Option<&[u8]> {
    if rtp.len() < 12 || (rtp[0] & 0xC0) != 0x80 {
        return None;
    }
    let cc = (rtp[0] & 0x0F) as usize;
    let has_ext = (rtp[0] & 0x10) != 0;
    let has_pad = (rtp[0] & 0x20) != 0;
    let mut offset = 12 + cc * 4;
    if has_ext {
        if rtp.len() < offset + 4 {
            return None;
        }
        let ext_words = u16::from_be_bytes([rtp[offset + 2], rtp[offset + 3]]) as usize;
        offset += 4 + ext_words * 4;
    }
    let mut end = rtp.len();
    if has_pad && end > offset {
        let pad_len = rtp[end - 1] as usize;
        if pad_len > 0 && pad_len <= end - offset {
            end -= pad_len;
        }
    }
    if offset < end {
        Some(&rtp[offset..end])
    } else {
        None
    }
}

/// Choose the outbound H.264 access unit for one 66ms video TX tick.
/// Returns `None` whenever `cam_enabled` is false so disabled cameras do not emit placeholder video.
fn select_outbound_video_au(
    cam_enabled: bool,
    latest_cam_au: Option<Vec<u8>>,
    has_live_cam_idr: bool,
    force_kf: bool,
    vid_gop_pos: &mut usize,
    vid_idr_parity: &mut u8,
) -> Option<Vec<u8>> {
    if !cam_enabled {
        return None;
    }
    if let Some(au) = latest_cam_au {
        return Some(au);
    }
    if has_live_cam_idr {
        return None;
    }
    let idr_nal = if (*vid_idr_parity & 1) == 0 {
        H264_IDR
    } else {
        H264_IDR_ALT
    };
    let p_nal = H264_PSLICES[(*vid_gop_pos).min(H264_PSLICES.len() - 1)];
    if force_kf {
        *vid_idr_parity = vid_idr_parity.wrapping_add(1);
        *vid_gop_pos = 0;
        Some(annexb_au(&[H264_SPS, H264_PPS, idr_nal]))
    } else {
        *vid_gop_pos += 1;
        Some(annexb_au(&[p_nal]))
    }
}

#[allow(clippy::too_many_arguments)]
fn run_media_loop(
    stop: Arc<AtomicBool>,
    mic_muted: Arc<AtomicBool>,
    cam_enabled: Arc<AtomicBool>,
    udp_rtp_sock: Option<Arc<tokio::net::UdpSocket>>,
    udp_rtcp_sock: Option<Arc<tokio::net::UdpSocket>>,
    fallback_sock: Option<Arc<UdpSocket>>,
    rtp_addr: String,
    rtcp_addr: String,
    from_uid_u32: u32,
    partner_uid_u32: u32,
    is_caller: bool,
    relay_token: u32,
    slot_idx: u16,
    is_video: bool,
    gui_tx: Option<crate::gui::GuiTx>,
    egui_ctx: Option<eframe::egui::Context>,
    audio_gen: u64,
) {
    let audio_gen_opt = (audio_gen != 0).then_some(audio_gen);
    let (h264_tx, h264_rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(120);
    let (cam_au_tx, cam_au_rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(4);
    let video_synced = Arc::new(AtomicBool::new(false));
    let want_keyframe = Arc::new(AtomicBool::new(false));
    let mut decoder_active = false;
    let tex_key = if slot_idx == 0 {
        "call_remote_video".to_string()
    } else {
        format!("call_remote_video_{slot_idx}")
    };
    if let (Some(tx), Some(ctx)) = (gui_tx.clone(), egui_ctx.clone()) {
        let stop_v = stop.clone();
        let synced_v = video_synced.clone();
        decoder_active = true;
        thread::spawn(move || {
            run_h264_ffmpeg_decoder(stop_v, h264_rx, tx, ctx, synced_v, tex_key);
        });
    }
    let gui_tx_extra = gui_tx.clone();
    let egui_ctx_extra = egui_ctx.clone();
    if slot_idx == 0 {
        spawn_camera_capture_thread(
            stop.clone(),
            cam_enabled.clone(),
            want_keyframe.clone(),
            cam_au_tx,
            gui_tx,
            egui_ctx,
        );
    }
    let mut fu_a_buf: Vec<u8> = Vec::with_capacity(65536);
    let input_buf: Arc<Mutex<Vec<f32>>> =
        Arc::new(Mutex::new(Vec::with_capacity(FRAME_SAMPLES * 8)));
    let output_buf: Arc<Mutex<Vec<f32>>> =
        Arc::new(Mutex::new(Vec::with_capacity(FRAME_SAMPLES * 8)));

    let mut _input_stream: Option<cpal::Stream> = None;
    let mut _output_stream: Option<cpal::Stream> = None;

    if is_virtual_audio_only() {
        crate::voip_log::line("CALL", "media running in virtual-audio-only headless mode");
    } else {
        let host = cpal::default_host();
        let preferred_mic = selected_mic_device();
        let input_dev = host
            .input_devices()
            .ok()
            .and_then(|mut ds| {
                if preferred_mic.is_empty() {
                    None
                } else {
                    ds.find(|d| d.name().map(|n| n.trim() == preferred_mic).unwrap_or(false))
                }
            })
            .or_else(|| host.default_input_device());

        if let Some(input_dev) = input_dev {
            match input_dev.default_input_config() {
                Ok(in_cfg) => {
                    let in_rate = in_cfg.sample_rate().0.max(8000);
                    let in_channels = (in_cfg.channels() as usize).max(1);
                    let ib = input_buf.clone();
                    match input_dev.build_input_stream(
                        &in_cfg.into(),
                        move |data: &[f32], _| {
                            if let Ok(mut b) = ib.lock() {
                                let total_frames = data.len() / in_channels;
                                let step = (in_rate as f32 / SAMPLE_RATE as f32).max(1.0);
                                let out_frames = (total_frames as f32 / step) as usize;
                                for i in 0..out_frames {
                                    let src_idx = ((i as f32 * step) as usize)
                                        .min(total_frames.saturating_sub(1));
                                    let mut sum = 0.0_f32;
                                    for ch in 0..in_channels {
                                        sum += data[src_idx * in_channels + ch];
                                    }
                                    b.push(sum / in_channels as f32);
                                }
                                if b.len() > FRAME_SAMPLES * 25 {
                                    let drop_n = b.len() - FRAME_SAMPLES * 25;
                                    b.drain(0..drop_n);
                                }
                            }
                        },
                        |e| crate::voip_log::line("CALL", format!("input stream err: {e}")),
                        None,
                    ) {
                        Ok(s) => {
                            if let Err(e) = s.play() {
                                crate::voip_log::line("CALL", format!("play input err: {e}"));
                            } else {
                                _input_stream = Some(s);
                            }
                        }
                        Err(e) => {
                            crate::voip_log::line(
                                "CALL",
                                format!("build input err (headless fallback): {e}"),
                            );
                        }
                    }
                }
                Err(e) => {
                    crate::voip_log::line(
                        "CALL",
                        format!("input config err (headless fallback): {e}"),
                    );
                }
            }
        } else {
            crate::voip_log::line(
                "CALL",
                "no input audio device found; running TX without OS mic",
            );
        }

        if let Some(output_dev) = host.default_output_device() {
            match output_dev.default_output_config() {
                Ok(out_cfg) => {
                    let out_rate = out_cfg.sample_rate().0.max(8000);
                    let out_channels = (out_cfg.channels() as usize).max(1);
                    let ob2 = output_buf.clone();
                    match output_dev.build_output_stream(
                        &out_cfg.into(),
                        move |data: &mut [f32], _| {
                            if let Ok(mut b) = ob2.lock() {
                                let out_frames = data.len() / out_channels;
                                let step = SAMPLE_RATE as f32 / out_rate as f32;
                                let mut consumed = 0usize;
                                for i in 0..out_frames {
                                    let src_idx = (i as f32 * step) as usize;
                                    let sample = if src_idx < b.len() {
                                        consumed = consumed.max(src_idx + 1);
                                        b[src_idx]
                                    } else {
                                        0.0
                                    };
                                    for ch in 0..out_channels {
                                        data[i * out_channels + ch] = sample;
                                    }
                                }
                                if consumed > 0 {
                                    let drain_n = consumed.min(b.len());
                                    b.drain(0..drain_n);
                                }
                            } else {
                                for s in data.iter_mut() {
                                    *s = 0.0;
                                }
                            }
                        },
                        |e| crate::voip_log::line("CALL", format!("output stream err: {e}")),
                        None,
                    ) {
                        Ok(s) => {
                            if let Err(e) = s.play() {
                                crate::voip_log::line("CALL", format!("play output err: {e}"));
                            } else {
                                _output_stream = Some(s);
                            }
                        }
                        Err(e) => {
                            crate::voip_log::line(
                                "CALL",
                                format!("build output err (headless fallback): {e}"),
                            );
                        }
                    }
                }
                Err(e) => {
                    crate::voip_log::line(
                        "CALL",
                        format!("output config err (headless fallback): {e}"),
                    );
                }
            }
        } else {
            crate::voip_log::line(
                "CALL",
                "no output audio device found; running RX without OS speaker",
            );
        }
    }
    let has_output_stream = _output_stream.is_some();

    let mut encoder = match Encoder::new(SAMPLE_RATE, OpusChannels::Mono, opus::Application::Voip) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("media: encoder err {e}");
            return;
        }
    };
    let mut decoder = match Decoder::new(SAMPLE_RATE, OpusChannels::Mono) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("media: decoder err {e}");
            return;
        }
    };

    let mut seq: u16 = 0;
    let mut ts: u32 = 0;
    let ssrc = if from_uid_u32 != 0 {
        from_uid_u32
    } else {
        0x5A41_4C4F
    };
    let rtp_sock_addr = rtp_addr.parse::<std::net::SocketAddr>().ok();
    let rtcp_sock_addr = rtcp_addr.parse::<std::net::SocketAddr>().ok();
    let mut last_rtcp = std::time::Instant::now() - Duration::from_secs(2);
    let mut last_rtp_tx = std::time::Instant::now();
    let mut last_video_tx = std::time::Instant::now();
    let mut vid_seq: u16 = 0;
    let mut vid_ts: u32 = 0;
    let mut vid_frame_no: u32 = 0;
    let mut vid_gop_pos: usize = 0;
    let mut vid_idr_parity: u8 = 0;
    clear_rtcp_inbox();
    // Reception stats for the peer's audio/video streams (they share one SSRC but have separate seq spaces),
    // and the last Sender Report seen (for LSR/DLSR in our report blocks).
    let mut rx_audio = RxStats::default();
    let mut rx_video = RxStats::default();
    let mut peer_ssrc: u32 = 0;
    let mut last_peer_sr: Option<(u32, std::time::Instant)> = None;
    let mut vid_pkts_tx: u32 = 0;
    let mut vid_octets_tx: u32 = 0;
    let mut wl = crate::voip_log::WireLog::new();
    // Send outcome counters + longest main-loop stall, reported as `TXST` every 5 s.
    let mut txs = TxStats::default();
    let mut last_txst = std::time::Instant::now();
    let mut last_iter = std::time::Instant::now();
    let mut max_loop_gap = Duration::ZERO;
    // Peer video that cannot be decoded yet (no SPS/IDR seen) or has a hole -> we ask for a keyframe (PLI).
    // `video_synced` is set by the decoder feeder when the first SPS/IDR access unit arrives.
    let mut pli_gap = false;
    let mut pli_sent: u32 = 0;
    let mut last_pli = std::time::Instant::now() - Duration::from_secs(10);
    crate::voip_log::line(
        "CALL",
        format!(
            "media start rtp={rtp_addr} rtcp={rtcp_addr} video={is_video} caller={is_caller} relay_token={} tx_video_pt={VIDEO_PT} tx_frag_pt={VIDEO_PT_FRAG} video_format=annexb-au tx_audio_pt=112 max_payload={RTP_MAX_PAYLOAD}",
            relay_token != 0
        ),
    );
    let vid_ssrc = ssrc;
    let srtp_ctx: Option<SrtpContext> = GROUP_SRTP_KEY
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .and_then(|(k, no_seq)| SrtpContext::from_ascii_key(&k, no_seq));
    let mut recent_vid_seqs: std::collections::VecDeque<(u32, u16)> =
        std::collections::VecDeque::with_capacity(64);
    let mut nego_seq: u32 = 1;
    let mut last_cam_idr: Option<Vec<u8>> = None;
    let mut last_shared_cam_seq: u64 = 0;
    let mut primary_video_ssrc: u32 = 0;
    let mut last_primary_vid_rx: Option<std::time::Instant> = None;
    let mut extra_vid_streams: Vec<(
        u32,
        String,
        Vec<u8>,
        std::sync::mpsc::SyncSender<Vec<u8>>,
        Option<std::time::Instant>,
    )> = Vec::new();
    let mut room_partners: Vec<u32> = Vec::new();
    let mut tx_layer_byte: u8 = 0x00;
    if partner_uid_u32 != 0 && partner_uid_u32 != from_uid_u32 {
        room_partners.push(partner_uid_u32);
    }
    let tx_inject_reader = TxInjectReaderGuard::new_for_gen(audio_gen_opt);

    while !stop.load(Ordering::Relaxed) {
        let mut frame: Vec<f32> = {
            let mut b = input_buf.lock().unwrap();
            if b.len() >= FRAME_SAMPLES {
                b.drain(0..FRAME_SAMPLES).collect()
            } else {
                Vec::new()
            }
        };
        if frame.is_empty() && last_rtp_tx.elapsed() >= Duration::from_millis(20) {
            frame = vec![0.0_f32; FRAME_SAMPLES];
        }
        if frame.len() == FRAME_SAMPLES {
            last_rtp_tx = std::time::Instant::now();
            let gain = (MIC_GAIN_PERCENT.load(Ordering::Relaxed) as f32 / 100.0).clamp(0.0, 2.0);
            let mut peak = 0.0_f32;
            let muted = mic_muted.load(Ordering::Relaxed);
            if muted || gain <= 0.001 {
                frame.fill(0.0);
            } else {
                for s in &mut frame {
                    *s = (*s * gain).clamp(-1.0, 1.0);
                    peak = peak.max(s.abs());
                }
            }
            let injected = read_tx_inject_frame(tx_inject_reader.id, FRAME_SAMPLES);
            if !muted && !injected.is_empty() {
                for (dst, src) in frame.iter_mut().zip(injected) {
                    *dst = (*dst + src).clamp(-1.0, 1.0);
                    peak = peak.max(dst.abs());
                }
            }
            MIC_LEVEL_PERMILLE.store((peak * 1000.0).clamp(0.0, 1000.0) as u32, Ordering::Relaxed);
            mix_peer_bridge_audio(slot_idx, &mut frame);
            let mut out = vec![0u8; 4000];
            match encoder.encode_float(&frame, &mut out) {
                Ok(n) => {
                    let is_group_sfu = rtp_addr.ends_with(":3000") || rtcp_addr.ends_with(":3500");
                    let mut rtp_pkt = if is_group_sfu {
                        build_group_audio_rtp_packet(112, seq, ts, ssrc, ntp_now(), &out[..n])
                    } else {
                        let mut p = Vec::with_capacity(12 + n);
                        p.push(0x80); // V=2, P=0, X=0, CC=0
                        p.push(112); // payload type 112 (opus/16000/1)
                        p.extend_from_slice(&seq.to_be_bytes());
                        p.extend_from_slice(&ts.to_be_bytes());
                        p.extend_from_slice(&ssrc.to_be_bytes());
                        p.extend_from_slice(&out[..n]);
                        p
                    };
                    if is_group_sfu {
                        if let Some(ref srtp) = srtp_ctx {
                            srtp.crypt_rtp_packet(&mut rtp_pkt);
                        }
                    }

                    if let (Some(tsock), Some(target)) = (&udp_rtp_sock, rtp_sock_addr) {
                        if relay_token != 0 {
                            let type_byte: u8 = 0x03; // `ZRTPPacket::initZRTPPacketAudio` (`isRtcp=false`)
                            let mut wire = Vec::with_capacity(5 + rtp_pkt.len());
                            wire.push(type_byte);
                            wire.extend_from_slice(&relay_token.to_le_bytes());
                            wire.extend_from_slice(&rtp_pkt);
                            send_dgram(tsock, &wire, target, &mut txs);
                            wl.rtp(">", type_byte, wire.len(), &rtp_addr, &rtp_pkt);
                        } else {
                            send_dgram(tsock, &rtp_pkt, target, &mut txs);
                            wl.rtp(">", rtp_pkt[0], rtp_pkt.len(), &rtp_addr, &rtp_pkt);
                        }
                    } else if let Some(fsock) = &fallback_sock {
                        let _ = fsock.send_to(&rtp_pkt, &rtp_addr);
                    }
                    seq = seq.wrapping_add(1);
                    ts = ts.wrapping_add(FRAME_SAMPLES as u32);
                }
                Err(e) => eprintln!("media: encode err {e}"),
            }
        }

        // One Annex-B access unit per frame: `PT 97` when it fits `RTP_MAX_PAYLOAD`, else `PT 98` fragments
        // (see `packetize_zalo_au`); marker bit only on the last packet of the frame.
        // A PLI/FIR from the peer (RTCP inbox, or RTP socket if the relay mixes them) forces an immediate SPS+PPS+IDR.
        if (is_video || cam_enabled.load(Ordering::Relaxed))
            && last_video_tx.elapsed() >= Duration::from_millis(66)
        {
            last_video_tx = std::time::Instant::now();
            let cam_on = cam_enabled.load(Ordering::Relaxed);
            let force_kf = vid_frame_no == 0
                || vid_gop_pos >= H264_PSLICES.len()
                || vid_frame_no % VIDEO_IDR_INTERVAL_FRAMES == 0
                || want_keyframe.swap(false, Ordering::Relaxed);

            // Drain latest live webcam access unit if available (or read shared webcam stream for extra legs)
            let mut latest_cam_au: Option<Vec<u8>> = None;
            while let Ok(au) = cam_au_rx.try_recv() {
                if cam_on {
                    if au_has_idr(&au) {
                        last_cam_idr = Some(au.clone());
                    }
                    latest_cam_au = Some(au);
                }
            }
            if !cam_on {
                last_cam_idr = None;
            } else if latest_cam_au.is_none() && slot_idx > 0 {
                if let Ok(sh) = SHARED_CAM_H264.lock() {
                    if !sh.2.is_empty() {
                        last_cam_idr = Some(sh.2.clone());
                    }
                    if sh.0 != last_shared_cam_seq && !sh.1.is_empty() {
                        last_shared_cam_seq = sh.0;
                        latest_cam_au = Some(sh.1.clone());
                    }
                }
            }
            let au_opt = select_outbound_video_au(
                cam_on,
                latest_cam_au,
                last_cam_idr.is_some(),
                force_kf,
                &mut vid_gop_pos,
                &mut vid_idr_parity,
            );

            if let Some(au_bytes) = au_opt {
                let is_group_sfu = rtp_addr.ends_with(":3000") || rtcp_addr.ends_with(":3500");
                let payloads = packetize_zalo_au(&au_bytes, RTP_MAX_PAYLOAD);
                let last = payloads.len().saturating_sub(1);
                let pic_id = (vid_frame_no as u16).wrapping_add(1);
                let cur_ntp = ntp_now();
                for (i, (vpt, payload)) in payloads.iter().enumerate() {
                    let mut vpkt = if is_group_sfu {
                        build_group_video_rtp_packet(
                            *vpt,
                            i == last,
                            vid_seq,
                            vid_ts,
                            vid_ssrc,
                            pic_id,
                            tx_layer_byte,
                            cur_ntp,
                            payload,
                        )
                    } else {
                        build_rtp_packet(*vpt, i == last, vid_seq, vid_ts, vid_ssrc, payload)
                    };
                    if is_group_sfu {
                        if let Some(ref srtp) = srtp_ctx {
                            srtp.crypt_rtp_packet(&mut vpkt);
                        }
                    }
                    vid_seq = vid_seq.wrapping_add(1);
                    vid_pkts_tx = vid_pkts_tx.wrapping_add(1);
                    vid_octets_tx = vid_octets_tx.wrapping_add(payload.len() as u32);
                    if let (Some(tsock), Some(target)) = (&udp_rtp_sock, rtp_sock_addr) {
                        if relay_token != 0 {
                            let type_byte: u8 = 0x0D; // `ZRTPPacket::initZRTPPacketVideo` (`isRtcp=false`)
                            let mut wire = Vec::with_capacity(5 + vpkt.len());
                            wire.push(type_byte);
                            wire.extend_from_slice(&relay_token.to_le_bytes());
                            wire.extend_from_slice(&vpkt);
                            send_dgram(tsock, &wire, target, &mut txs);
                            wl.rtp(">", type_byte, wire.len(), &rtp_addr, &vpkt);
                        } else {
                            send_dgram(tsock, &vpkt, target, &mut txs);
                            wl.rtp(">", vpkt[0], vpkt.len(), &rtp_addr, &vpkt);
                        }
                    }
                }
                vid_frame_no = vid_frame_no.wrapping_add(1);
                vid_ts = vid_ts.wrapping_add(6000); // 90000 Hz / 15 fps
            }
        }
        if last_rtcp.elapsed() >= Duration::from_secs(2) {
            last_rtcp = std::time::Instant::now();
            if let (Some(ref rtcp_s), Some(target)) = (&udp_rtcp_sock, rtcp_sock_addr) {
                // LSR/DLSR of the peer's last SR (RFC 3550 6.4.1); DLSR is in 1/65536 s.
                let (lsr, dlsr) = match last_peer_sr {
                    Some((m, at)) => (m, (at.elapsed().as_secs_f64() * 65536.0) as u32),
                    None => (0, 0),
                };
                let mut pkts: Vec<(u8, Vec<u8>)> = Vec::new();
                // Audio: RR (`0x05` = `initZRTPPacketAudio` with `isRtcp=true`) from our audio SSRC.
                let mut rr = vec![0x80u8, 201, 0, 1];
                rr.extend_from_slice(&ssrc.to_be_bytes());
                if let Some(b) = rx_audio.block(peer_ssrc, lsr, dlsr) {
                    rr[0] = 0x81;
                    rr[2..4].copy_from_slice(&7u16.to_be_bytes());
                    rr.extend_from_slice(&b);
                }
                pkts.push((0x05, rr));
                // Video: SR + SDES + REMB (`0x0F` = `initZRTPPacketVideo` with `isRtcp=true`) from our video SSRC.
                if is_video || cam_enabled.load(Ordering::Relaxed) {
                    let sr = build_sender_report(
                        vid_ssrc,
                        ntp_now(),
                        vid_ts,
                        vid_pkts_tx,
                        vid_octets_tx,
                        rx_video.block(peer_ssrc, lsr, dlsr),
                    );
                    let mut c = sr;
                    c.extend_from_slice(&build_sdes_empty(vid_ssrc));
                    if peer_ssrc != 0 {
                        c.extend_from_slice(&build_remb(vid_ssrc, peer_ssrc, 1_500_000));
                    }
                    pkts.push((0x0F, c));
                }
                // Also send ZRTP IncallNegotiateInfo (`H264DecCapacityInfo(720, 30)`) on RTP socket
                if (is_video || cam_enabled.load(Ordering::Relaxed)) && relay_token != 0 {
                    if let (Some(tsock), Some(rtarget)) = (&udp_rtp_sock, rtp_sock_addr) {
                        let nego_pkt = build_zrtp_incall_negotiate_packet(
                            partner_uid_u32,
                            relay_token,
                            nego_seq,
                        );
                        nego_seq = nego_seq.wrapping_add(1);
                        send_dgram(tsock, &nego_pkt, rtarget, &mut txs);
                        if rtp_addr.ends_with(":3000") || rtcp_addr.ends_with(":3500") {
                            let lay_pkt = crate::call::build_zrtp_group_video_layers_packet(
                                from_uid_u32,
                                relay_token,
                                nego_seq,
                            );
                            nego_seq = nego_seq.wrapping_add(1);
                            send_dgram(tsock, &lay_pkt, rtarget, &mut txs);
                            if !room_partners.is_empty() {
                                let sub_pkt = crate::call::build_zrtp_group_subscribe_video_packet(
                                    from_uid_u32,
                                    relay_token,
                                    nego_seq,
                                    &room_partners,
                                );
                                nego_seq = nego_seq.wrapping_add(1);
                                send_dgram(tsock, &sub_pkt, rtarget, &mut txs);
                            }
                        }
                    }
                }
                let rtcp_sender = udp_rtp_sock.as_ref().unwrap_or(rtcp_s);
                for (rtcp_type, rtcp_pkt) in pkts {
                    if relay_token != 0 {
                        let mut wire = Vec::with_capacity(5 + rtcp_pkt.len());
                        wire.push(rtcp_type);
                        wire.extend_from_slice(&relay_token.to_le_bytes());
                        wire.extend_from_slice(&rtcp_pkt);
                        send_dgram(rtcp_sender, &wire, target, &mut txs);
                        if let Some(rtarget) = rtp_sock_addr {
                            if rtarget != target {
                                send_dgram(rtcp_sender, &wire, rtarget, &mut txs);
                            }
                        }
                        wl.rtcp(
                            ">",
                            crate::voip_log::Via::RtcpSock,
                            rtcp_type,
                            wire.len(),
                            &rtcp_addr,
                            &rtcp_pkt,
                        );
                    } else {
                        send_dgram(rtcp_sender, &rtcp_pkt, target, &mut txs);
                        wl.rtcp(
                            ">",
                            crate::voip_log::Via::RtcpSock,
                            rtcp_pkt[0],
                            rtcp_pkt.len(),
                            &rtcp_addr,
                            &rtcp_pkt,
                        );
                    }
                }
            }
        }

        let mut incoming_dgrams: Vec<(crate::voip_log::Via, String, Vec<u8>)> = drain_rtcp_inbox()
            .into_iter()
            .map(|w| (crate::voip_log::Via::RtcpSock, rtcp_addr.clone(), w))
            .collect();
        let mut buf = [0u8; 4000];
        for _ in 0..64 {
            let recv_info = if let Some(tsock) = &udp_rtp_sock {
                tsock.try_recv_from(&mut buf).ok()
            } else if let Some(fsock) = &fallback_sock {
                fsock.recv_from(&mut buf).ok()
            } else {
                None
            };
            let Some((n, peer)) = recv_info else {
                break;
            };
            incoming_dgrams.push((
                crate::voip_log::Via::RtpSock,
                peer.to_string(),
                buf[..n].to_vec(),
            ));
        }
        for (via, peer_s, raw_pkt) in incoming_dgrams {
            let n = raw_pkt.len();
            // Parse `CMD_ZAVI_ROOM_UPDATED` (`0x02 0x7E ... cmd=0x0032` at `0x0092B922` in `ZaloCall.exe`)
            if n >= 29
                && matches!(raw_pkt[0], 0x01 | 0x02)
                && matches!(raw_pkt[1], 0x00 | 0x7E)
                && u16::from_le_bytes([raw_pkt[18], raw_pkt[19]]) == 0x0032
            {
                let res_code =
                    i32::from_le_bytes([raw_pkt[21], raw_pkt[22], raw_pkt[23], raw_pkt[24]]);
                if res_code == 0 {
                    let mut idx = 25usize;
                    let mut added = false;
                    while idx + 4 <= n {
                        let p_uid = u32::from_le_bytes([
                            raw_pkt[idx],
                            raw_pkt[idx + 1],
                            raw_pkt[idx + 2],
                            raw_pkt[idx + 3],
                        ]);
                        idx += 4;
                        if p_uid != 0 && p_uid != from_uid_u32 && !room_partners.contains(&p_uid) {
                            room_partners.push(p_uid);
                            added = true;
                        }
                    }
                    crate::call::trace_line(
                        "ZRTP",
                        format!("CMD_ZAVI_ROOM_UPDATED partners={room_partners:?}"),
                    );
                    if (added || !room_partners.is_empty()) && relay_token != 0 {
                        if let (Some(tsock), Some(rtarget)) = (&udp_rtp_sock, rtp_sock_addr) {
                            let sub_pkt = crate::call::build_zrtp_group_subscribe_video_packet(
                                from_uid_u32,
                                relay_token,
                                nego_seq,
                                &room_partners,
                            );
                            nego_seq = nego_seq.wrapping_add(1);
                            send_dgram(tsock, &sub_pkt, rtarget, &mut txs);
                        }
                        want_keyframe.store(true, Ordering::Relaxed);
                    }
                }
                continue;
            }
            // Parse group SFU `cmd = 0x0020` control packets (`0x00924325` in `ZaloCall.exe`):
            // - `sub_cmd = 0x0C` (spatial layers announcement from a partner or our own echo)
            // - `sub_cmd = 0x0D` (video subscription request from a partner or our own echo)
            if n >= 21
                && matches!(raw_pkt[0], 0x01 | 0x02)
                && raw_pkt[1] == 0x01
                && u16::from_le_bytes([raw_pkt[18], raw_pkt[19]]) == 0x0020
            {
                let sub_cmd_20 = raw_pkt[20];
                let sender_uid =
                    u32::from_le_bytes([raw_pkt[10], raw_pkt[11], raw_pkt[12], raw_pkt[13]]);
                if sender_uid != 0
                    && sender_uid != from_uid_u32
                    && !room_partners.contains(&sender_uid)
                {
                    room_partners.push(sender_uid);
                }
                if sub_cmd_20 == 0x0C
                    && sender_uid != 0
                    && sender_uid != from_uid_u32
                    && relay_token != 0
                {
                    // Partner just announced video spatial layers: immediately subscribe to their video!
                    if let (Some(tsock), Some(rtarget)) = (&udp_rtp_sock, rtp_sock_addr) {
                        let sub_pkt = crate::call::build_zrtp_group_subscribe_video_packet(
                            from_uid_u32,
                            relay_token,
                            nego_seq,
                            &room_partners,
                        );
                        nego_seq = nego_seq.wrapping_add(1);
                        send_dgram(tsock, &sub_pkt, rtarget, &mut txs);
                    }
                } else if sub_cmd_20 == 0x0D && sender_uid != from_uid_u32 {
                    // Parse requested quality_id for our UID (`0x009246DD` in `ZaloCall.exe`):
                    // payload @ 21: `[u16_len][count: u8]([uid: u32 LE][quality_id: u8])*`
                    if n >= 24 {
                        let cnt = raw_pkt[23] as usize;
                        let mut off = 24usize;
                        for _ in 0..cnt {
                            if off + 5 <= n {
                                let req_uid = u32::from_le_bytes([
                                    raw_pkt[off],
                                    raw_pkt[off + 1],
                                    raw_pkt[off + 2],
                                    raw_pkt[off + 3],
                                ]);
                                let req_q = raw_pkt[off + 4];
                                off += 5;
                                if (req_uid == from_uid_u32 || cnt == 1) && req_q != 0xFF {
                                    tx_layer_byte = (req_q << 4) | (req_q & 0x0F);
                                }
                            }
                        }
                    }
                    // A partner subscribed to our video stream: force an immediate IDR keyframe!
                    want_keyframe.store(true, Ordering::Relaxed);
                }
                continue;
            }
            if unwrap_zalo_relay_rtp(&raw_pkt).is_none() {
                wl.unknown(via, n, &peer_s, &raw_pkt);
            }
            if let Some(inner_rtp) = unwrap_zalo_relay_rtp(&raw_pkt) {
                // RTCP (RFC 5761 range 200..=207): react to PLI / FIR by forcing a keyframe.
                if matches!(inner_rtp.get(1), Some(b) if (200..=207).contains(b)) {
                    if let Some(m) = sr_middle_ntp(inner_rtp) {
                        last_peer_sr = Some((m, std::time::Instant::now()));
                    }
                    if wl.rtcp("<", via, raw_pkt[0], n, &peer_s, inner_rtp) {
                        want_keyframe.store(true, Ordering::Relaxed);
                        crate::call::trace_line(
                            "RTCP<",
                            format!("from={peer_s} PLI/FIR -> force IDR"),
                        );
                    }
                    continue;
                }
                let pt = inner_rtp.get(1).map(|b| b & 0x7F).unwrap_or(0);
                wl.rtp("<", raw_pkt[0], n, &peer_s, inner_rtp);
                let parsed_h = crate::voip_log::parse_rtp(inner_rtp);
                if matches!(pt, 96 | 97 | VIDEO_PT_FRAG | 121 | 122) || raw_pkt[0] == 0x0E {
                    if let Some(ref h) = parsed_h {
                        let key = (h.ssrc, h.seq);
                        if recent_vid_seqs.contains(&key) {
                            continue;
                        }
                        if recent_vid_seqs.len() >= 64 {
                            recent_vid_seqs.pop_front();
                        }
                        recent_vid_seqs.push_back(key);
                    }
                }
                if let Some(ref h) = parsed_h {
                    if pt == 112 {
                        rx_audio.update(h.seq);
                        peer_ssrc = h.ssrc;
                    } else if matches!(pt, 96 | 97 | VIDEO_PT_FRAG | 121 | 122) {
                        if rx_video.update(h.seq) {
                            pli_gap = true; // hole in the peer's video: ask for a keyframe
                        }
                        peer_ssrc = h.ssrc;
                    }
                }
                static LOGGED_RX: std::sync::atomic::AtomicUsize =
                    std::sync::atomic::AtomicUsize::new(0);
                let cnt = LOGGED_RX.fetch_add(1, Ordering::Relaxed);
                if cnt < 16 || cnt % 100 == 0 {
                    crate::call::trace_line(
                        "RTP<",
                        format!("from={peer_s} len={n} outer=0x{:02x} pt={pt}", raw_pkt[0]),
                    );
                }
                let is_group_sfu = rtp_addr.ends_with(":3000") || rtcp_addr.ends_with(":3500");
                if pt == 112 {
                    let dec_payload: Option<Vec<u8>> = if is_group_sfu {
                        if let Some(ref srtp) = srtp_ctx {
                            srtp.decrypt_rtp_payload(inner_rtp)
                        } else {
                            extract_rtp_opus_payload(inner_rtp).map(|s| s.to_vec())
                        }
                    } else {
                        extract_rtp_opus_payload(inner_rtp).map(|s| s.to_vec())
                    };
                    if let Some(payload) = dec_payload.as_deref() {
                        let mut pcm = vec![0f32; FRAME_SAMPLES];
                        if decoder.decode_float(payload, &mut pcm, false).is_ok() {
                            let r_peak = pcm.iter().fold(0.0_f32, |m, v| m.max(v.abs()));
                            REMOTE_AUDIO_ACTIVE.store(r_peak > 0.025, Ordering::Relaxed);
                            push_rx_audio_tap_for_gen(audio_gen_opt, &pcm);
                            push_peer_bridge_audio(slot_idx, &pcm);
                            if has_output_stream {
                                if let Ok(mut b) = output_buf.lock() {
                                    b.extend_from_slice(&pcm);
                                    if b.len() > FRAME_SAMPLES * 25 {
                                        let drop_n = b.len() - FRAME_SAMPLES * 25;
                                        b.drain(0..drop_n);
                                    }
                                }
                            }
                        }
                    }
                } else if matches!(pt, 96 | 97 | VIDEO_PT_FRAG | 121 | 122) || raw_pkt[0] == 0x0E {
                    let pkt_ssrc = parsed_h.as_ref().map(|h| h.ssrc).unwrap_or(0);
                    let dec_vid_payload: Option<Vec<u8>> = if is_group_sfu {
                        if let Some(ref srtp) = srtp_ctx {
                            srtp.decrypt_rtp_payload(inner_rtp)
                        } else {
                            extract_rtp_opus_payload(inner_rtp).map(|s| s.to_vec())
                        }
                    } else {
                        extract_rtp_opus_payload(inner_rtp).map(|s| s.to_vec())
                    };
                    if primary_video_ssrc == 0 || pkt_ssrc == 0 || pkt_ssrc == primary_video_ssrc {
                        if pkt_ssrc != 0 {
                            primary_video_ssrc = pkt_ssrc;
                        }
                        last_primary_vid_rx = Some(std::time::Instant::now());
                        if let Some(payload) = dec_vid_payload.as_deref() {
                            depacketize_h264(payload, &mut fu_a_buf, &h264_tx);
                        }
                    } else if slot_idx == 0 {
                        let stream_pos = extra_vid_streams
                            .iter()
                            .position(|(ssrc, _, _, _, _)| *ssrc == pkt_ssrc);
                        let idx = if let Some(pos) = stream_pos {
                            Some(pos)
                        } else if extra_vid_streams.len() < 5 {
                            if let (Some(tx), Some(ctx)) =
                                (gui_tx_extra.clone(), egui_ctx_extra.clone())
                            {
                                let stream_num = extra_vid_streams.len() + 1;
                                let tex_key = format!("call_remote_video_{stream_num}");
                                let tex_key_cl = tex_key.clone();
                                let (tx_n, rx_n) = std::sync::mpsc::sync_channel::<Vec<u8>>(64);
                                let stop_vn = stop.clone();
                                let synced_vn = Arc::new(AtomicBool::new(false));
                                thread::spawn(move || {
                                    run_h264_ffmpeg_decoder(
                                        stop_vn, rx_n, tx, ctx, synced_vn, tex_key_cl,
                                    );
                                });
                                extra_vid_streams.push((
                                    pkt_ssrc,
                                    tex_key,
                                    Vec::with_capacity(65536),
                                    tx_n,
                                    None,
                                ));
                                Some(extra_vid_streams.len() - 1)
                            } else {
                                None
                            }
                        } else {
                            None
                        };
                        if let Some(i) = idx {
                            if let Some(payload) = dec_vid_payload.as_deref() {
                                let (_, _, ref mut fbuf, ref tx_n, ref mut last_rx) =
                                    extra_vid_streams[i];
                                *last_rx = Some(std::time::Instant::now());
                                depacketize_h264(payload, fbuf, tx_n);
                            }
                        }
                    }
                }
            }
        }
        // Clear frozen remote video texture if a peer stops sending video RTP for > 1.8s (camera turned off)
        if let Some(t) = last_primary_vid_rx {
            if t.elapsed() >= Duration::from_millis(1800) {
                last_primary_vid_rx = None;
                let pri_key = if slot_idx == 0 {
                    "call_remote_video".to_string()
                } else {
                    format!("call_remote_video_{slot_idx}")
                };
                emit_sticker_image_failed(&gui_tx_extra, pri_key);
            }
        }
        for (_, tex_key, _, _, last_rx) in &mut extra_vid_streams {
            if let Some(t) = *last_rx {
                if t.elapsed() >= Duration::from_millis(1800) {
                    *last_rx = None;
                    emit_sticker_image_failed(&gui_tx_extra, tex_key.clone());
                }
            }
        }
        wl.tick();
        // Live log (call at 18:28 UTC): the peer sent only P frames, no SPS/IDR ever arrived, ffmpeg printed
        // "non-existing PPS 0 referenced" for all of them and decoded 0 frames; we never sent a PLI back.
        if (is_video || cam_enabled.load(Ordering::Relaxed))
            && decoder_active
            && (rx_video.started || rx_audio.started)
            && peer_ssrc != 0
            && (!video_synced.load(Ordering::Relaxed) || pli_gap)
            && last_pli.elapsed() >= Duration::from_millis(500)
        {
            last_pli = std::time::Instant::now();
            pli_gap = false;
            if let (Some(ref rtcp_s), Some(target)) = (&udp_rtcp_sock, rtcp_sock_addr) {
                let rtcp_sender = udp_rtp_sock.as_ref().unwrap_or(rtcp_s);
                // Compound packet: empty RR first (RFC 3550 6.1), then the PLI.
                let mut pkt = vec![0x80u8, 201, 0, 1];
                pkt.extend_from_slice(&ssrc.to_be_bytes());
                pkt.extend_from_slice(&build_pli(ssrc, peer_ssrc));
                if relay_token != 0 {
                    let rtcp_type: u8 = 0x0F; // `ZRTPPacket::initZRTPPacketVideo` (`isRtcp=true`)
                    let mut wire = Vec::with_capacity(5 + pkt.len());
                    wire.push(rtcp_type);
                    wire.extend_from_slice(&relay_token.to_le_bytes());
                    wire.extend_from_slice(&pkt);
                    send_dgram(rtcp_sender, &wire, target, &mut txs);
                    if let Some(rtarget) = rtp_sock_addr {
                        if rtarget != target {
                            send_dgram(rtcp_sender, &wire, rtarget, &mut txs);
                        }
                    }
                    wl.rtcp(
                        ">",
                        crate::voip_log::Via::RtcpSock,
                        rtcp_type,
                        wire.len(),
                        &rtcp_addr,
                        &pkt,
                    );
                } else {
                    send_dgram(rtcp_sender, &pkt, target, &mut txs);
                    wl.rtcp(
                        ">",
                        crate::voip_log::Via::RtcpSock,
                        pkt[0],
                        pkt.len(),
                        &rtcp_addr,
                        &pkt,
                    );
                }
                pli_sent += 1;
            }
        }
        let gap = last_iter.elapsed();
        last_iter = std::time::Instant::now();
        if gap > max_loop_gap {
            max_loop_gap = gap;
        }
        if last_txst.elapsed() >= Duration::from_secs(5) {
            last_txst = std::time::Instant::now();
            crate::voip_log::line(
                "TXST",
                format!(
                    "sent_ok={} would_block={} short={} err={} last_err={} max_loop_gap_ms={} pli_sent={} video_synced={}",
                    txs.ok,
                    txs.would_block,
                    txs.short,
                    txs.err,
                    txs.last_err.as_deref().unwrap_or("-"),
                    max_loop_gap.as_millis(),
                    pli_sent,
                    video_synced.load(Ordering::Relaxed)
                ),
            );
            max_loop_gap = Duration::ZERO;
        }
        thread::sleep(Duration::from_millis(5));
    }
    crate::voip_log::line("CALL", "media stop");

    drop(_input_stream);
    drop(_output_stream);
}

/// Reassemble RFC 6184 H.264 RTP payloads (Single NAL 1..23, STAP-A 24, FU-A 28) into Annex-B (`00 00 00 01`) byte stream.
fn depacketize_rfc6184_h264(
    payload: &[u8],
    fu_a_buf: &mut Vec<u8>,
    h264_tx: &std::sync::mpsc::SyncSender<Vec<u8>>,
) {
    if payload.is_empty() {
        return;
    }
    let nal_type = payload[0] & 0x1F;
    match nal_type {
        1..=23 => {
            let mut annexb = Vec::with_capacity(4 + payload.len());
            annexb.extend_from_slice(&[0x00, 0x00, 0x00, 0x01]);
            annexb.extend_from_slice(payload);
            let _ = h264_tx.try_send(annexb);
        }
        24 => {
            // STAP-A: multiple NAL units prefixed by u16 BE length
            let mut idx = 1usize;
            let mut annexb = Vec::new();
            while idx + 2 <= payload.len() {
                let sz = u16::from_be_bytes([payload[idx], payload[idx + 1]]) as usize;
                idx += 2;
                if sz > 0 && idx + sz <= payload.len() {
                    annexb.extend_from_slice(&[0x00, 0x00, 0x00, 0x01]);
                    annexb.extend_from_slice(&payload[idx..idx + sz]);
                    idx += sz;
                } else {
                    break;
                }
            }
            if !annexb.is_empty() {
                let _ = h264_tx.try_send(annexb);
            }
        }
        28 if payload.len() >= 2 => {
            let fu_ind = payload[0];
            let fu_hdr = payload[1];
            let start_bit = (fu_hdr & 0x80) != 0;
            let end_bit = (fu_hdr & 0x40) != 0;
            let orig_nal_hdr = (fu_ind & 0xE0) | (fu_hdr & 0x1F);
            if start_bit {
                fu_a_buf.clear();
                fu_a_buf.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, orig_nal_hdr]);
                fu_a_buf.extend_from_slice(&payload[2..]);
            } else if !fu_a_buf.is_empty() {
                fu_a_buf.extend_from_slice(&payload[2..]);
                if end_bit {
                    let completed = std::mem::take(fu_a_buf);
                    let _ = h264_tx.try_send(completed);
                }
            }
        }
        _ => {}
    }
}

/// Access Unit Delimiter NAL (`primary_pic_type=7`), written before every access unit sent to ffmpeg.
const H264_AUD: &[u8] = &[0, 0, 0, 1, 0x09, 0xf0];

/// Spawn a headless `ffmpeg` pipe to decode incoming H.264 Annex-B NAL units into `480×360` RGBA frames.
/// Trim black letterbox/pillarbox borders added by `ffmpeg pad` so the returned RGBA buffer
/// has the exact aspect ratio of the active video content with zero black bars.
fn trim_black_borders(rgba: &[u8], w: usize, h: usize) -> (usize, usize, Vec<u8>) {
    if rgba.len() < w * h * 4 || w < 16 || h < 16 {
        return (w, h, rgba.to_vec());
    }
    let is_non_black = |x: usize, y: usize| -> bool {
        let idx = (y * w + x) * 4;
        rgba[idx] > 4 || rgba[idx + 1] > 4 || rgba[idx + 2] > 4
    };
    let mid_y = h / 2;
    let y1 = h / 4;
    let y2 = (h * 3) / 4;
    let mut left = 0usize;
    while left < w / 2
        && !is_non_black(left, mid_y)
        && !is_non_black(left, y1)
        && !is_non_black(left, y2)
    {
        left += 1;
    }
    let mut right = w;
    while right > w / 2
        && !is_non_black(right - 1, mid_y)
        && !is_non_black(right - 1, y1)
        && !is_non_black(right - 1, y2)
    {
        right -= 1;
    }
    let mid_x = w / 2;
    let x1 = w / 4;
    let x2 = (w * 3) / 4;
    let mut top = 0usize;
    while top < h / 2
        && !is_non_black(mid_x, top)
        && !is_non_black(x1, top)
        && !is_non_black(x2, top)
    {
        top += 1;
    }
    let mut bottom = h;
    while bottom > h / 2
        && !is_non_black(mid_x, bottom - 1)
        && !is_non_black(x1, bottom - 1)
        && !is_non_black(x2, bottom - 1)
    {
        bottom -= 1;
    }
    let sym_x = left.min(w.saturating_sub(right));
    let sym_y = top.min(h.saturating_sub(bottom));
    if sym_x < 4 && sym_y < 4 {
        return (w, h, rgba.to_vec());
    }
    let cw = w.saturating_sub(sym_x * 2).max(16);
    let ch = h.saturating_sub(sym_y * 2).max(16);
    let mut out = Vec::with_capacity(cw * ch * 4);
    for y in sym_y..(sym_y + ch) {
        let row_start = (y * w + sym_x) * 4;
        let row_end = row_start + cw * 4;
        out.extend_from_slice(&rgba[row_start..row_end]);
    }
    (cw, ch, out)
}

fn run_h264_ffmpeg_decoder(
    stop: Arc<AtomicBool>,
    h264_rx: std::sync::mpsc::Receiver<Vec<u8>>,
    gui_tx: VideoFrameTx,
    egui_ctx: eframe::egui::Context,
    synced: Arc<AtomicBool>,
    tex_key: String,
) {
    use std::io::{Read, Write};
    use std::process::{Child, Stdio};
    use std::sync::atomic::AtomicU64;

    const VID_W: usize = 640;
    const VID_H: usize = 480;
    const FRAME_BYTES: usize = VID_W * VID_H * 4;

    fn spawn_ffmpeg_h264_child() -> Option<Child> {
        let mut cmd = ffmpeg_command();
        cmd.args([
            "-hide_banner",
            "-loglevel",
            "warning",
            "-flags",
            "low_delay",
            "-probesize",
            "32",
            "-analyzeduration",
            "0",
            "-f",
            "h264",
            "-i",
            "pipe:0",
            "-vf",
            "scale=640:480:force_original_aspect_ratio=decrease:flags=lanczos,pad=640:480:(ow-iw)/2:(oh-ih)/2:black",
            "-fps_mode",
            "passthrough",
            "-pix_fmt",
            "rgba",
            "-f",
            "rawvideo",
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

        match cmd.spawn() {
            Ok(c) => Some(c),
            Err(e) => {
                crate::voip_log::line("VDEC", format!("ffmpeg spawn failed: {e}"));
                None
            }
        }
    }

    let decoded_counter = Arc::new(AtomicU64::new(0));
    while !stop.load(Ordering::Relaxed) {
        synced.store(false, Ordering::Relaxed);
        let Some(mut child) = spawn_ffmpeg_h264_child() else {
            return;
        };
        crate::voip_log::line("VDEC", "ffmpeg decoder started");
        let Some(mut stdin) = child.stdin.take() else {
            let _ = child.kill();
            return;
        };
        let Some(mut stdout) = child.stdout.take() else {
            let _ = child.kill();
            return;
        };
        if let Some(mut stderr) = child.stderr.take() {
            thread::spawn(move || {
                let mut buf = [0u8; 512];
                let mut lines = 0u32;
                while let Ok(n) = stderr.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    lines += 1;
                    if lines <= 20 {
                        crate::voip_log::line(
                            "VDEC",
                            format!("ffmpeg: {}", String::from_utf8_lossy(&buf[..n]).trim()),
                        );
                    }
                }
            });
        }

        let stop_reader = stop.clone();
        let gui_tx_r = gui_tx.clone();
        let egui_ctx_r = egui_ctx.clone();
        let tex_key_r = tex_key.clone();
        let dec_cnt_r = decoded_counter.clone();
        let reader_handle = thread::spawn(move || {
            let mut raw_frame = vec![0u8; FRAME_BYTES];
            while !stop_reader.load(Ordering::Relaxed) {
                if stdout.read_exact(&mut raw_frame).is_ok() {
                    let total_dec = dec_cnt_r.fetch_add(1, Ordering::Relaxed) + 1;
                    if total_dec == 1 || total_dec % 100 == 0 {
                        crate::voip_log::line("VDEC", format!("decoded frame #{total_dec}"));
                    }
                    let (cw, ch, cropped) = trim_black_borders(&raw_frame, VID_W, VID_H);
                    let color_img =
                        eframe::egui::ColorImage::from_rgba_unmultiplied([cw, ch], &cropped);
                    emit_sticker_image_ready(
                        &gui_tx_r,
                        &egui_ctx_r,
                        tex_key_r.clone(),
                        color_img,
                    );
                } else {
                    break;
                }
            }
        });

        let mut fed = 0u64;
        let mut dropped = 0u64;
        let mut last_seen_dec = decoded_counter.load(Ordering::Relaxed);
        let mut fed_without_decode = 0u64;
        let mut restart_decoder = false;

        while !stop.load(Ordering::Relaxed) {
            match h264_rx.recv_timeout(Duration::from_millis(100)) {
                Ok(nal) => {
                    if !synced.load(Ordering::Relaxed) {
                        if au_is_sync_point(&nal) {
                            synced.store(true, Ordering::Relaxed);
                            last_seen_dec = decoded_counter.load(Ordering::Relaxed);
                            fed_without_decode = 0;
                            crate::voip_log::line(
                                "VDEC",
                                format!(
                                    "first SPS/IDR access unit after {dropped} undecodable ones ({} bytes)",
                                    nal.len()
                                ),
                            );
                        } else {
                            dropped += 1;
                            if dropped == 1 || dropped % 100 == 0 {
                                crate::voip_log::line(
                                    "VDEC",
                                    format!(
                                        "waiting for SPS/IDR, dropped {dropped} P access units"
                                    ),
                                );
                            }
                            continue;
                        }
                    }

                    let cur_dec = decoded_counter.load(Ordering::Relaxed);
                    if cur_dec > last_seen_dec {
                        last_seen_dec = cur_dec;
                        fed_without_decode = 0;
                    } else {
                        fed_without_decode += 1;
                        if fed_without_decode >= 22 {
                            crate::voip_log::line(
                                "VDEC",
                                format!("decoder stalled ({fed_without_decode} AUs with 0 output frames), requesting PLI & restarting ffmpeg"),
                            );
                            synced.store(false, Ordering::Relaxed);
                            restart_decoder = true;
                            break;
                        }
                    }

                    let norm_nal = normalize_annexb_au_4byte(&nal);
                    // Write the normalized access unit followed by an AUD delimiter so ffmpeg's
                    // H.264 parser knows the access unit is complete and emits the frame immediately.
                    if stdin.write_all(&norm_nal).is_err() || stdin.write_all(H264_AUD).is_err() {
                        crate::voip_log::line(
                            "VDEC",
                            format!("ffmpeg stdin closed after {fed} access units"),
                        );
                        restart_decoder = true;
                        break;
                    }
                    let _ = stdin.flush();
                    fed += 1;
                    if fed == 1 || fed % 100 == 0 {
                        crate::voip_log::line("VDEC", format!("fed {fed} access units to ffmpeg"));
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    restart_decoder = false;
                    break;
                }
            }
        }

        drop(stdin);
        let _ = child.kill();
        let _ = child.wait();
        let _ = reader_handle.join();
        if !restart_decoder || stop.load(Ordering::Relaxed) {
            break;
        }
    }
    crate::voip_log::line(
        "VDEC",
        format!(
            "decoder stop, {} frames decoded",
            decoded_counter.load(Ordering::Relaxed)
        ),
    );
}

/// Play a pleasant, zero-latency Zalo-style two-tone notification chime (`E5` -> `B5`) via a warm background thread.
pub fn play_notification_chime() {
    static CHIME_TX: std::sync::OnceLock<std::sync::mpsc::SyncSender<()>> =
        std::sync::OnceLock::new();
    let tx = CHIME_TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::sync_channel::<()>(1);
        thread::spawn(move || {
            let host = cpal::default_host();
            while rx.recv().is_ok() {
                let Some(out_dev) = host.default_output_device() else {
                    continue;
                };
                let Ok(cfg) = out_dev.default_output_config() else {
                    continue;
                };
                let sr = cfg.sample_rate().0 as f32;
                let ch = cfg.channels() as usize;
                let stream_cfg: cpal::StreamConfig = cfg.into();
                let sample_idx = Arc::new(std::sync::atomic::AtomicUsize::new(0));
                let idx_cl = sample_idx.clone();
                let total_samples = (sr * 0.21) as usize;
                let split_sample = (sr * 0.075) as usize;

                if let Ok(stream) = out_dev.build_output_stream(
                    &stream_cfg,
                    move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                        for frame in data.chunks_mut(ch) {
                            let i = idx_cl.fetch_add(1, Ordering::Relaxed);
                            let val = if i < total_samples {
                                let t = i as f32 / sr;
                                let (freq, local_t, dur) = if i < split_sample {
                                    (659.25_f32, t, 0.075_f32)
                                } else {
                                    (987.77_f32, (i - split_sample) as f32 / sr, 0.135_f32)
                                };
                                let env = ((local_t / 0.005).min(1.0))
                                    * (1.0 - (local_t / dur).clamp(0.0, 1.0)).powi(2);
                                let fundamental = (2.0 * std::f32::consts::PI * freq * t).sin();
                                let harmonic =
                                    (2.0 * std::f32::consts::PI * (freq * 2.0) * t).sin() * 0.25;
                                (fundamental + harmonic) * 0.20 * env
                            } else {
                                0.0
                            };
                            for s in frame.iter_mut() {
                                *s = val;
                            }
                        }
                    },
                    |_| {},
                    None,
                ) {
                    if stream.play().is_ok() {
                        thread::sleep(Duration::from_millis(220));
                    }
                }
            }
        });
        tx
    });
    let _ = tx.try_send(());
}
