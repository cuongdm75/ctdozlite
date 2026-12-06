//! Regression tests for pure-Rust media WAV codecs, TX audio injection queue, and RX recording.

use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use zalo_rust::media;

static MEDIA_LOCK: Mutex<()> = Mutex::new(());
static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct MediaTestGuard<'a> {
    _lock: MutexGuard<'a, ()>,
    dir: PathBuf,
}

impl<'a> MediaTestGuard<'a> {
    fn new(tag: &str) -> Self {
        let lock = MEDIA_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        media::reset_call_audio_buffers();
        media::clear_failed_rx_exports();
        let n = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "ctdozlite_media_reg_{tag}_{}_{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self { _lock: lock, dir }
    }
}

impl Drop for MediaTestGuard<'_> {
    fn drop(&mut self) {
        media::reset_call_audio_buffers();
        media::clear_failed_rx_exports();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn build_test_wav_with_junk(
    format: u16,
    channels: u16,
    sample_rate: u32,
    bits: u16,
    junk_len: usize,
    data: &[u8],
) -> Vec<u8> {
    let block_align = channels * (bits / 8);
    let byte_rate = sample_rate * u32::from(block_align);
    let data_len = data.len() as u32;
    let data_pad = data.len() & 1;
    let junk_pad = junk_len & 1;
    let junk_block = if junk_len > 0 {
        8 + (junk_len + junk_pad) as u32
    } else {
        0
    };
    let riff_len = 4 + 24 + junk_block + 8 + data_len + data_pad as u32;
    let mut out = Vec::with_capacity(12 + 24 + junk_block as usize + 8 + data.len() + data_pad);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_len.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&format.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits.to_le_bytes());
    if junk_len > 0 {
        out.extend_from_slice(b"JUNK");
        out.extend_from_slice(&(junk_len as u32).to_le_bytes());
        out.resize(out.len() + junk_len + junk_pad, 0);
    }
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out.extend_from_slice(data);
    if data_pad == 1 {
        out.push(0);
    }
    out
}

#[test]
fn wav_encode_decode_roundtrip_16k_mono() {
    let src: Vec<f32> = (0..320)
        .map(|i| ((i as f32 / 320.0) * std::f32::consts::TAU).sin() * 0.6)
        .collect();
    let wav_16k = media::encode_pcm_16k_to_wav(&src);
    let dec_16k = media::decode_wav_bytes_to_pcm_16k(&wav_16k).expect("decode 16k mono wav");
    assert_eq!(dec_16k.len(), src.len());
    for (a, b) in src.iter().zip(dec_16k.iter()) {
        assert!((a - b).abs() < 0.002, "sample drift too large: {a} vs {b}");
    }
}

#[test]
fn wav_decode_downmixes_48k_stereo_to_16k_mono() {
    let mut stereo_48k_bytes = Vec::with_capacity(480 * 4);
    for _ in 0..480 {
        let l: i16 = 16_384;
        let r: i16 = 0;
        stereo_48k_bytes.extend_from_slice(&l.to_le_bytes());
        stereo_48k_bytes.extend_from_slice(&r.to_le_bytes());
    }
    let wav_48k = build_test_wav_with_junk(1, 2, 48_000, 16, 0, &stereo_48k_bytes);
    let dec_48k = media::decode_wav_bytes_to_pcm_16k(&wav_48k).expect("decode 48k stereo wav");
    assert_eq!(dec_48k.len(), 160);
    assert!(dec_48k.iter().all(|&s| (s - 0.25).abs() < 0.01));
}

#[test]
fn decode_wav_handles_ieee_float32_when_valid() {
    let mut float_bytes = Vec::with_capacity(160 * 4);
    for _ in 0..160 {
        float_bytes.extend_from_slice(&(-0.35_f32).to_le_bytes());
    }
    let wav_f32 = build_test_wav_with_junk(3, 1, 16_000, 32, 0, &float_bytes);
    let dec_f32 = media::decode_wav_bytes_to_pcm_16k(&wav_f32).expect("decode float32 wav");
    assert_eq!(dec_f32.len(), 160);
    assert!(dec_f32.iter().all(|&s| (s + 0.35).abs() < 0.001));
}

#[test]
fn decode_wav_rejects_corrupt_header_when_invalid() {
    assert!(media::decode_wav_bytes_to_pcm_16k(b"not a wav").is_err());
}

#[test]
fn decode_wav_succeeds_when_junk_chunk_has_odd_length() {
    let mut pcm_bytes = Vec::with_capacity(160 * 2);
    for _ in 0..160 {
        pcm_bytes.extend_from_slice(&8192_i16.to_le_bytes());
    }
    let wav = build_test_wav_with_junk(1, 1, 16_000, 16, 65, &pcm_bytes);
    let decoded = media::decode_wav_bytes_to_pcm_16k(&wav).expect("decode wav after odd JUNK");
    assert_eq!(decoded.len(), 160);
    assert!(decoded.iter().all(|&s| (s - 0.25).abs() < 0.01));
}

#[test]
fn decode_wav_rejects_truncated_data_chunk_when_header_exceeds_eof() {
    let pcm_bytes = vec![0_u8; 3200];
    let full = build_test_wav_with_junk(1, 1, 16_000, 16, 0, &pcm_bytes);
    let truncated = &full[..full.len() - 100];
    assert!(media::decode_wav_bytes_to_pcm_16k(truncated).is_err());
}

#[test]
fn decode_wav_resamples_48khz_streaming_when_input_is_48khz() {
    let total_48k = 48_000usize;
    let mut pcm_bytes = Vec::with_capacity(total_48k * 2);
    for i in 0..total_48k {
        let v = ((i as f32 * 440.0 / 48_000.0) * std::f32::consts::TAU).sin() * 0.5;
        let sample = (v * 32_767.0).round() as i16;
        pcm_bytes.extend_from_slice(&sample.to_le_bytes());
    }
    let wav = build_test_wav_with_junk(1, 1, 48_000, 16, 0, &pcm_bytes);
    let decoded = media::decode_wav_bytes_to_pcm_16k(&wav).expect("decode 48kHz multi-block wav");
    assert!(
        (15_990..=16_005).contains(&decoded.len()),
        "unexpected resampled sample count: {}",
        decoded.len()
    );
    let rms = (decoded.iter().map(|s| s * s).sum::<f32>() / decoded.len() as f32).sqrt();
    assert!(
        (rms - 0.3535).abs() < 0.03,
        "unexpected resampled RMS amplitude: {rms}"
    );
}

#[test]
fn decode_wav_stops_reading_after_max_duration_when_stream_exceeds_cap() {
    struct CountingReader<R> {
        inner: R,
        bytes_read: u64,
    }

    impl<R: Read> Read for CountingReader<R> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.inner.read(buf)?;
            self.bytes_read += n as u64;
            Ok(n)
        }
    }

    impl<R: Seek> Seek for CountingReader<R> {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            self.inner.seek(pos)
        }
    }

    let samples_610s = 16_000 * 610;
    let mut pcm_bytes = Vec::with_capacity(samples_610s * 2);
    for i in 0..samples_610s {
        let sample: i16 = if i % 2 == 0 { 1000 } else { -1000 };
        pcm_bytes.extend_from_slice(&sample.to_le_bytes());
    }
    let wav = build_test_wav_with_junk(1, 1, 16_000, 16, 64, &pcm_bytes);
    let total_len = wav.len() as u64;
    let mut reader = CountingReader {
        inner: Cursor::new(wav),
        bytes_read: 0,
    };
    let decoded = media::decode_wav_reader_to_pcm_16k(&mut reader).expect("stream decode wav");
    assert_eq!(decoded.len(), 16_000 * 600);
    assert!(
        reader.bytes_read < total_len - 100_000,
        "expected trailing 10s unread (bytes_read={} total_len={total_len})",
        reader.bytes_read
    );
}

#[test]
fn tx_inject_reader_drains_and_compacts_queued_audio() {
    let _g = MediaTestGuard::new("tx-reader");

    media::clear_call_audio_queue();
    assert_eq!(media::call_audio_queue_ms(), 0);

    let mut reader = media::register_tx_inject_reader();
    assert_eq!(media::enqueue_call_audio_pcm(&[0.1_f32; 320]), 320);
    assert_eq!(media::call_audio_queue_ms(), 20);

    let chunk = reader.read_frame(160);
    assert_eq!(chunk.len(), 160);
    assert!(chunk.iter().all(|&s| (s - 0.1).abs() < 1e-6));
    drop(reader);
    assert_eq!(media::call_audio_queue_ms(), 10);

    media::clear_call_audio_queue();
    assert_eq!(media::call_audio_queue_ms(), 0);
}

#[test]
fn rx_audio_tap_snapshots_and_stops_into_valid_wav() {
    let g = MediaTestGuard::new("rx-tap");
    let snap_path = g.dir.join("snap.wav");
    let stop_path = g.dir.join("stop.wav");

    media::start_call_audio_recording();
    media::push_rx_audio_tap_samples(&[0.2_f32; 320]);
    assert_eq!(media::call_audio_recording_status(), (true, 20));

    let snap_info = media::snapshot_call_audio_to_wav(&snap_path, false).expect("snapshot wav");
    assert_eq!(snap_info.duration_ms, 20);
    assert!(snap_path.is_file());
    assert!(std::fs::read(&snap_path).unwrap().starts_with(b"RIFF"));

    let stop_info = media::stop_call_audio_recording_to_wav(&stop_path).expect("stop wav");
    assert_eq!(stop_info.duration_ms, 20);
    assert!(!media::call_audio_recording_status().0);
    let decoded = media::decode_wav_bytes_to_pcm_16k(&std::fs::read(&stop_path).unwrap()).unwrap();
    assert_eq!(decoded.len(), 320);
}

#[test]
fn enqueue_call_audio_pcm_for_call_rejects_wrong_owner_and_accepts_current_owner() {
    let _g = MediaTestGuard::new("tx-owner");
    media::set_active_media_call_owner(Some(501), 1);

    let err = media::enqueue_call_audio_pcm_for_call(999, &[0.2_f32; 160]).unwrap_err();
    assert!(err.to_string().contains("999"));
    assert_eq!(media::call_audio_queue_ms(), 0);

    let ok_samples = media::enqueue_call_audio_pcm_for_call(501, &[0.2_f32; 320]).unwrap();
    assert_eq!(ok_samples, 320);
    assert_eq!(media::call_audio_queue_ms(), 20);
}

#[test]
fn reset_call_audio_buffers_if_owner_ignores_stale_generation() {
    let _g = MediaTestGuard::new("gen-fence");
    media::set_active_media_call_owner(Some(601), 1);
    assert_eq!(
        media::enqueue_call_audio_pcm_for_call(601, &[0.3_f32; 160]).unwrap(),
        160
    );

    media::set_active_media_call_owner(Some(601), 2);
    assert_eq!(
        media::enqueue_call_audio_pcm_for_call(601, &[0.4_f32; 320]).unwrap(),
        320
    );

    media::reset_call_audio_buffers_if_owner(601, 1);
    assert_eq!(media::call_audio_queue_ms(), 20);

    media::reset_call_audio_buffers_if_owner(601, 2);
    assert_eq!(media::call_audio_queue_ms(), 0);
}

#[test]
fn rx_failed_export_survives_call_teardown_and_succeeds_on_retry() {
    let g = MediaTestGuard::new("rx-retry");
    let ro_stub = g.dir.join("ro_stub.wav");
    std::fs::write(&ro_stub, b"").unwrap();
    let mut ro_file = std::fs::File::open(&ro_stub).unwrap();

    media::set_active_media_call_owner(Some(701), 10);
    media::start_call_audio_recording();
    media::push_rx_audio_tap_samples(&[0.25_f32; 480]);

    let fail = media::write_call_audio_recording_to_file_for_call(
        Some(701),
        &mut ro_file,
        &ro_stub,
        true,
        true,
    );
    assert!(fail.is_err());

    media::reset_call_audio_buffers_if_owner(701, 10);
    media::set_active_media_call_owner(Some(702), 11);
    media::start_call_audio_recording();
    media::push_rx_audio_tap_samples(&[0.1_f32; 160]);

    let retry_path = g.dir.join("retry_701.wav");
    let mut retry_file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&retry_path)
        .unwrap();
    let retry_info = media::retry_failed_call_audio_export_to_file(
        Some(701),
        &mut retry_file,
        &retry_path,
    )
    .expect("retry export for torn-down call 701");
    assert_eq!(retry_info.duration_ms, 30);

    let decoded_701 =
        media::decode_wav_bytes_to_pcm_16k(&std::fs::read(&retry_path).unwrap()).unwrap();
    assert_eq!(decoded_701.len(), 480);

    let call_702_path = g.dir.join("call_702.wav");
    let mut call_702_file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&call_702_path)
        .unwrap();
    let call_702_info = media::write_call_audio_recording_to_file_for_call(
        Some(702),
        &mut call_702_file,
        &call_702_path,
        true,
        true,
    )
    .expect("call 702 live buffer remained isolated");
    assert_eq!(call_702_info.duration_ms, 10);
}

#[test]
fn rebind_active_media_call_id_migrates_recording_and_tx_owner_when_leg_swaps() {
    let _g = MediaTestGuard::new("rebind-owner");
    media::set_active_media_call_owner(Some(7001), 91);
    media::start_call_audio_recording_for_call(7001, Some("group_77".into()), true).unwrap();
    assert_eq!(
        media::enqueue_call_audio_pcm_for_call(7001, &[0.2_f32; 320]).unwrap(),
        320
    );
    media::push_rx_audio_tap_samples_for_gen(91, &[0.3_f32; 320]);

    media::rebind_active_media_call_id(7001, 7002, 91);

    assert_eq!(
        media::call_audio_recording_status_for_call(Some(7001)),
        (false, 0)
    );
    assert_eq!(
        media::call_audio_recording_status_for_call(Some(7002)),
        (true, 20)
    );
    assert!(media::enqueue_call_audio_pcm_for_call(7001, &[0.1_f32; 160]).is_err());
    assert_eq!(
        media::enqueue_call_audio_pcm_for_call(7002, &[0.1_f32; 160]).unwrap(),
        160
    );
    assert_eq!(media::call_audio_queue_ms(), 30);
}

#[test]
fn stale_audio_generation_drops_tx_and_rx_access_when_new_call_rebinds() {
    let _g = MediaTestGuard::new("stale-gen");
    media::set_active_media_call_owner(Some(7101), 101);
    let mut stale_tx = media::register_tx_inject_reader_for_gen(101);
    media::start_call_audio_recording_for_call(7101, Some("u1".into()), false).unwrap();
    assert_eq!(
        media::enqueue_call_audio_pcm_for_call(7101, &[0.5_f32; 160]).unwrap(),
        160
    );

    media::set_active_media_call_owner(Some(7102), 102);
    media::start_call_audio_recording_for_call(7102, Some("u2".into()), false).unwrap();
    assert_eq!(
        media::enqueue_call_audio_pcm_for_call(7102, &[0.25_f32; 160]).unwrap(),
        160
    );

    media::push_rx_audio_tap_samples_for_gen(101, &[0.9_f32; 320]);
    assert_eq!(
        media::call_audio_recording_status_for_call(Some(7102)),
        (true, 0)
    );

    assert!(stale_tx.read_frame(160).is_empty());
    assert_eq!(media::call_audio_queue_ms(), 10);

    let mut fresh_tx = media::register_tx_inject_reader_for_gen(102);
    assert_eq!(fresh_tx.read_frame(160).len(), 160);
    assert_eq!(media::call_audio_queue_ms(), 0);
    drop(stale_tx);
}

#[test]
fn failed_rx_exports_evict_oldest_fifo_when_global_budget_exceeded() {
    let g = MediaTestGuard::new("fifo-evict");
    let ro_stub = g.dir.join("ro_evict.wav");
    std::fs::write(&ro_stub, b"").unwrap();
    let chunk = vec![0.15_f32; 2_000_000];

    for (cid, gen, tid) in [
        (7201i64, 201u64, "u1"),
        (7202i64, 202u64, "u2"),
        (7203i64, 203u64, "u3"),
    ] {
        media::set_active_media_call_owner(Some(cid), gen);
        media::start_call_audio_recording_for_call(cid, Some(tid.into()), false).unwrap();
        media::push_rx_audio_tap_samples_for_gen(gen, &chunk);
        let mut ro_file = std::fs::File::open(&ro_stub).unwrap();
        assert!(
            media::write_call_audio_recording_to_file_for_call_with_meta(
                Some(cid),
                Some(tid.into()),
                false,
                &mut ro_file,
                &ro_stub,
                true,
                true,
            )
            .is_err()
        );
    }

    assert!(matches!(
        media::lookup_failed_rx_export(Some(7201)),
        media::FailedExportLookup::Evicted(_)
    ));
    assert!(matches!(
        media::lookup_failed_rx_export(Some(7202)),
        media::FailedExportLookup::Found(_)
    ));
    assert!(matches!(
        media::lookup_failed_rx_export(Some(7203)),
        media::FailedExportLookup::Found(_)
    ));
    assert_eq!(media::failed_rx_export_summary().evicted_count, 1);
}

#[test]
fn call_audio_recording_status_for_call_returns_zero_when_call_id_mismatches() {
    let _g = MediaTestGuard::new("status-mismatch");
    media::set_active_media_call_owner(Some(7301), 120);
    media::start_call_audio_recording_for_call(7301, Some("u1".into()), false).unwrap();
    media::push_rx_audio_tap_samples_for_gen(120, &[0.2_f32; 320]);

    assert_eq!(
        media::call_audio_recording_status_for_call(Some(7301)),
        (true, 20)
    );
    assert_eq!(
        media::call_audio_recording_status_for_call(Some(9999)),
        (false, 0)
    );
    assert_eq!(
        media::call_audio_recording_status_for_call(None),
        (false, 0)
    );
}

#[test]
fn start_call_audio_recording_for_call_errors_when_owner_mismatches() {
    let _g = MediaTestGuard::new("start-mismatch");
    media::set_active_media_call_owner(Some(7401), 130);
    assert!(media::start_call_audio_recording_for_call(7499, Some("u2".into()), false).is_err());

    media::set_active_media_call_owner(None, 0);
    assert!(media::start_call_audio_recording_for_call(7499, Some("u2".into()), false).is_err());
}

#[test]
fn rebind_mid_export_commits_only_consumed_segment() {
    let _g = MediaTestGuard::new("rebind-mid-export");

    media::set_active_media_call_owner(Some(8102), 80);
    media::start_call_audio_recording_for_call(8102, Some("u2".into()), false).unwrap();
    media::push_rx_audio_tap_samples_for_gen(80, &[0.15f32; 480]);
    assert!(media::export_call_audio_with_writer_for_test(
        Some(8102),
        Some("u2".into()),
        false,
        true,
        true,
        |_| Err(std::io::Error::other("disk full a").into()),
    )
    .is_err());

    media::set_active_media_call_owner(Some(8101), 81);
    media::start_call_audio_recording_for_call(8101, Some("u1".into()), false).unwrap();
    media::push_rx_audio_tap_samples_for_gen(81, &[0.25f32; 480]);
    assert!(media::export_call_audio_with_writer_for_test(
        Some(8101),
        Some("u1".into()),
        false,
        true,
        false,
        |_| Err(std::io::Error::other("disk full b").into()),
    )
    .is_err());

    media::push_rx_audio_tap_samples_for_gen(81, &[0.35f32; 160]);
    let summary_before = media::failed_rx_export_summary();
    let seg_a = summary_before
        .retained
        .iter()
        .find(|e| e.call_id == Some(8102))
        .expect("segment A under 8102")
        .segment_id;
    let seg_b = summary_before
        .retained
        .iter()
        .find(|e| e.call_id == Some(8101))
        .expect("segment B under 8101")
        .segment_id;
    assert_ne!(seg_a, seg_b);

    let info = media::export_call_audio_with_writer_for_test(
        Some(8101),
        Some("u1".into()),
        false,
        true,
        false,
        |wav| {
            assert!(wav.starts_with(b"RIFF"));
            media::rebind_active_media_call_id(8101, 8102, 81);
            media::push_rx_audio_tap_samples_for_gen(81, &[0.45f32; 320]);
            Ok("rebound.wav".into())
        },
    )
    .expect("export should succeed across mid-write rebind");
    assert_eq!(info.duration_ms, 40);

    let summary_after = media::failed_rx_export_summary();
    assert_eq!(summary_after.retained.len(), 1);
    assert_eq!(summary_after.retained[0].segment_id, seg_a);
    assert_eq!(summary_after.retained[0].call_id, Some(8102));
    assert_eq!(summary_after.retained[0].duration_ms, 30);
    assert_eq!(
        media::call_audio_recording_status_for_call(Some(8102)),
        (true, 50)
    );
}

#[test]
fn successful_large_export_does_not_evict_retained_failed_exports() {
    let _g = MediaTestGuard::new("large-ok-no-evict");

    media::set_active_media_call_owner(Some(8201), 91);
    media::start_call_audio_recording_for_call(8201, Some("u1".into()), false).unwrap();
    media::push_rx_audio_tap_samples_for_gen(91, &[0.2f32; 480]);
    assert!(media::export_call_audio_with_writer_for_test(
        Some(8201),
        Some("u1".into()),
        false,
        true,
        true,
        |_| Err(std::io::Error::other("disk full").into()),
    )
    .is_err());

    media::set_active_media_call_owner(Some(8202), 92);
    media::start_call_audio_recording_for_call(8202, Some("u2".into()), false).unwrap();
    let full_budget_live = vec![0.1f32; media::MAX_FAILED_RX_EXPORT_TOTAL_SAMPLES];
    media::push_rx_audio_tap_samples_for_gen(92, &full_budget_live);

    let info = media::export_call_audio_with_writer_for_test(
        Some(8202),
        Some("u2".into()),
        false,
        true,
        true,
        |wav| {
            assert!(wav.starts_with(b"RIFF"));
            Ok("large_ok.wav".into())
        },
    )
    .expect("full-budget live export should succeed");
    assert!(info.duration_ms >= 299_000);

    let summary = media::failed_rx_export_summary();
    assert_eq!(summary.evicted_count, 0);
    assert_eq!(summary.retained.len(), 1);
    assert_eq!(summary.retained[0].call_id, Some(8201));
    assert_eq!(summary.retained[0].duration_ms, 30);
}

#[test]
fn stale_call_scoped_stop_rejects_without_stopping_current_owner() {
    let _g = MediaTestGuard::new("stale-stop-preserves-owner");

    media::set_active_media_call_owner(Some(8301), 101);
    media::start_call_audio_recording_for_call(8301, Some("u1".into()), false).unwrap();
    media::push_rx_audio_tap_samples_for_gen(101, &[0.1f32; 160]);

    media::set_active_media_call_owner(Some(8302), 102);
    media::start_call_audio_recording_for_call(8302, Some("u2".into()), false).unwrap();
    media::push_rx_audio_tap_samples_for_gen(102, &[0.3f32; 320]);

    let err = media::export_call_audio_with_writer_for_test(
        Some(8301),
        Some("u1".into()),
        false,
        true,
        true,
        |_| Ok("should-not-write".into()),
    )
    .expect_err("stale call_id must be rejected when 8302 owns media");
    assert!(!err.to_string().is_empty());

    assert_eq!(
        media::call_audio_recording_status_for_call(Some(8302)),
        (true, 20)
    );
}

