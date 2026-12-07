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
    let retry_info =
        media::retry_failed_call_audio_export_to_file(Some(701), &mut retry_file, &retry_path)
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
    let frame = fresh_tx.read_frame(160);
    assert_eq!(frame.len(), 160);
    assert!(frame.iter().all(|&s| (s - 0.25_f32).abs() < 1e-6));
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
        (true, 20)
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
        |_| panic!("stale call_id export must not invoke WAV writer"),
    )
    .expect_err("stale call_id must be rejected when 8302 owns media");
    assert!(!err.to_string().is_empty());

    assert_eq!(
        media::call_audio_recording_status_for_call(Some(8302)),
        (true, 20)
    );
}

#[test]
fn rx_export_partial_drain_preserves_live_overflow_when_retained_hits_max_capacity() {
    let g = MediaTestGuard::new("u12-partial-drain");

    media::set_active_media_call_owner(Some(9101), 110);
    media::start_call_audio_recording_for_call(9101, Some("u1".into()), false).unwrap();
    let five_min = vec![0.2_f32; media::MAX_FAILED_RX_EXPORT_TOTAL_SAMPLES];
    media::push_rx_audio_tap_samples_for_gen(110, &five_min);

    let err = media::export_call_audio_with_writer_for_test(
        Some(9101),
        Some("u1".into()),
        false,
        true,
        false,
        |_| {
            media::push_rx_audio_tap_samples_for_gen(110, &[0.4_f32; 16_000]);
            Err(std::io::Error::other("transient io error").into())
        },
    )
    .expect_err("simulated write failure must retain 5-min segment");
    assert!(!err.to_string().is_empty());

    let wav_5min = g.dir.join("five_min.wav");
    let mut f1 = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&wav_5min)
        .unwrap();
    let info1 = media::write_call_audio_recording_to_file_for_call_with_meta(
        Some(9101),
        Some("u1".into()),
        false,
        &mut f1,
        &wav_5min,
        true,
        true,
    )
    .expect("first stop must export retained 5-minute recording");
    assert_eq!(info1.duration_ms, 300_000);

    assert_eq!(
        media::call_audio_recording_status_for_call(Some(9101)),
        (false, 1_000)
    );

    let wav_1s = g.dir.join("overflow_1s.wav");
    let mut f2 = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&wav_1s)
        .unwrap();
    let info2 = media::write_call_audio_recording_to_file_for_call_with_meta(
        Some(9101),
        Some("u1".into()),
        false,
        &mut f2,
        &wav_1s,
        true,
        true,
    )
    .expect("second stop must export preserved 1-second overflow");
    assert_eq!(info2.duration_ms, 1_000);
}

#[test]
fn unscoped_stop_after_teardown_errors_when_only_failed_exports_remain() {
    let g = MediaTestGuard::new("m11-stop-after-teardown");

    media::set_active_media_call_owner(Some(9201), 120);
    media::start_call_audio_recording_for_call(9201, Some("u1".into()), false).unwrap();
    media::push_rx_audio_tap_samples_for_gen(120, &[0.3_f32; 320]);
    assert!(media::export_call_audio_with_writer_for_test(
        Some(9201),
        Some("u1".into()),
        false,
        true,
        true,
        |_| Err(std::io::Error::other("write fail").into()),
    )
    .is_err());

    media::reset_call_audio_buffers();

    let stop_path = g.dir.join("should_not_exist.wav");
    let err = media::stop_call_audio_recording_to_wav(&stop_path)
        .expect_err("unscoped stop without live recording must direct caller to retry");
    assert!(
        err.to_string().contains("retry"),
        "expected error mentioning retry, got: {err}"
    );
    assert!(!stop_path.exists());
    assert_eq!(media::failed_rx_export_summary().retained.len(), 1);
}

#[test]
fn fresh_unscoped_recording_does_not_leak_prior_failed_unscoped_export() {
    let g = MediaTestGuard::new("m12-unscoped-isolation");

    media::start_call_audio_recording();
    media::push_rx_audio_tap_samples(&[0.25_f32; 480]);
    assert!(
        media::export_call_audio_with_writer_for_test(None, None, false, true, true, |_| Err(
            std::io::Error::other("unscoped fail").into()
        ),)
        .is_err()
    );

    media::start_call_audio_recording();
    let fresh_stop = g.dir.join("fresh_empty.wav");
    let info = media::stop_call_audio_recording_to_wav(&fresh_stop)
        .expect("fresh unscoped recording should stop cleanly with 0ms");
    assert_eq!(info.duration_ms, 0);

    let retry_path = g.dir.join("retry_unscoped.wav");
    let mut retry_file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&retry_path)
        .unwrap();
    let retry_info =
        media::retry_failed_call_audio_export_to_file(None, &mut retry_file, &retry_path)
            .expect("old failed unscoped recording should still be recoverable via retry");
    assert_eq!(retry_info.duration_ms, 30);
}

#[test]
fn reused_call_id_isolates_retained_failed_export_by_generation_and_thread() {
    let g = MediaTestGuard::new("m13-reused-call-id");

    media::set_active_media_call_owner(Some(9501), 1);
    media::start_call_audio_recording_for_call(9501, Some("u1".into()), false).unwrap();
    media::push_rx_audio_tap_samples_for_gen(1, &[0.2_f32; 480]);
    assert!(media::export_call_audio_with_writer_for_test(
        Some(9501),
        Some("u1".into()),
        false,
        true,
        true,
        |_| Err(std::io::Error::other("u1 fail").into()),
    )
    .is_err());

    media::set_active_media_call_owner(Some(9501), 2);
    media::start_call_audio_recording_for_call(9501, Some("u2".into()), false).unwrap();
    media::push_rx_audio_tap_samples_for_gen(2, &[0.5_f32; 160]);
    assert_eq!(
        media::call_audio_recording_status_for_call(Some(9501)),
        (true, 10)
    );

    let u2_path = g.dir.join("u2_9501.wav");
    let mut u2_file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&u2_path)
        .unwrap();
    let u2_info = media::write_call_audio_recording_to_file_for_call_with_meta(
        Some(9501),
        Some("u2".into()),
        false,
        &mut u2_file,
        &u2_path,
        true,
        true,
    )
    .expect("call 9501 gen 2 should export only u2 audio");
    assert_eq!(u2_info.duration_ms, 10);

    let retry_path = g.dir.join("u1_retry.wav");
    let mut retry_file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&retry_path)
        .unwrap();
    let (retry_info, _) = media::retry_failed_call_audio_export_to_file_checked(
        Some(9501),
        &mut retry_file,
        &retry_path,
        |tid, _| tid == Some("u1"),
    )
    .expect("u1 failed export for reused call_id 9501 must remain intact for retry");
    assert_eq!(retry_info.duration_ms, 30);
}

fn build_raw_pcm_wav(
    channels: u16,
    sample_rate: u32,
    bits_per_sample: u16,
    declared_data_len: u32,
    payload: &[u8],
) -> Vec<u8> {
    let block_align = channels.saturating_mul(bits_per_sample / 8);
    let byte_rate = sample_rate.saturating_mul(u32::from(block_align));
    let riff_size = (4 + 24 + 8 + payload.len()) as u32;
    let mut out = Vec::with_capacity(44 + payload.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits_per_sample.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&declared_data_len.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

#[test]
fn wav_decoder_rejects_hostile_headers_truncations_and_excessive_chunks() {
    let hostile_ch_high = build_raw_pcm_wav(65535, 16_000, 16, 4, &[0; 4]);
    assert!(
        media::decode_wav_bytes_to_pcm_16k(&hostile_ch_high).is_err(),
        "WAV with 65535 channels must be rejected quickly without OOM"
    );

    let hostile_ch_zero = build_raw_pcm_wav(0, 16_000, 16, 4, &[0; 4]);
    assert!(
        media::decode_wav_bytes_to_pcm_16k(&hostile_ch_zero).is_err(),
        "WAV with 0 channels must be rejected"
    );

    let low_rate = build_raw_pcm_wav(1, 100, 16, 4, &[0; 4]);
    assert!(
        media::decode_wav_bytes_to_pcm_16k(&low_rate).is_err(),
        "WAV with sample_rate < 4000 must be rejected"
    );

    let high_rate = build_raw_pcm_wav(1, 999_999, 16, 4, &[0; 4]);
    assert!(
        media::decode_wav_bytes_to_pcm_16k(&high_rate).is_err(),
        "WAV with sample_rate > 384000 must be rejected"
    );

    let truncated_data = build_raw_pcm_wav(1, 16_000, 16, u32::MAX, &[0; 16]);
    assert!(
        media::decode_wav_bytes_to_pcm_16k(&truncated_data).is_err(),
        "WAV claiming u32::MAX data bytes over 16-byte payload must be rejected"
    );

    let mut many_chunks = Vec::new();
    many_chunks.extend_from_slice(b"RIFF");
    many_chunks.extend_from_slice(&0u32.to_le_bytes());
    many_chunks.extend_from_slice(b"WAVE");
    many_chunks.extend_from_slice(b"fmt ");
    many_chunks.extend_from_slice(&16u32.to_le_bytes());
    many_chunks.extend_from_slice(&1u16.to_le_bytes());
    many_chunks.extend_from_slice(&1u16.to_le_bytes());
    many_chunks.extend_from_slice(&16_000u32.to_le_bytes());
    many_chunks.extend_from_slice(&32_000u32.to_le_bytes());
    many_chunks.extend_from_slice(&2u16.to_le_bytes());
    many_chunks.extend_from_slice(&16u16.to_le_bytes());
    for _ in 0..1025 {
        many_chunks.extend_from_slice(b"JUNK");
        many_chunks.extend_from_slice(&0u32.to_le_bytes());
    }
    many_chunks.extend_from_slice(b"data");
    many_chunks.extend_from_slice(&4u32.to_le_bytes());
    many_chunks.extend_from_slice(&[0; 4]);
    let total_riff = (many_chunks.len() - 8) as u32;
    many_chunks[4..8].copy_from_slice(&total_riff.to_le_bytes());
    assert!(
        media::decode_wav_bytes_to_pcm_16k(&many_chunks).is_err(),
        "WAV with > 1024 chunks must be rejected"
    );
}

#[test]
fn build_ffmpeg_audio_decode_args_places_protocol_whitelist_before_input() {
    let args: Vec<String> =
        media::build_ffmpeg_audio_decode_args(std::path::Path::new("/tmp/sample.mp3"))
            .into_iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
    let pw_idx = args
        .iter()
        .position(|a| a == "-protocol_whitelist")
        .expect("-protocol_whitelist flag missing");
    let input_idx = args
        .iter()
        .position(|a| a == "-i")
        .expect("-i flag missing");
    assert_eq!(args.get(pw_idx + 1).map(String::as_str), Some("file"));
    assert!(
        pw_idx + 1 < input_idx,
        "-protocol_whitelist file must precede -i: {args:?}"
    );
    assert_eq!(
        args.get(input_idx + 1).map(String::as_str),
        Some("/tmp/sample.mp3")
    );
}

#[cfg(unix)]
#[test]
fn run_child_bounded_stdout_with_timeout_kills_slow_child() {
    let child = std::process::Command::new("sleep")
        .arg("60")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn sleep");
    let started = std::time::Instant::now();
    let res = media::run_child_bounded_stdout_with_timeout(
        child,
        1024,
        std::time::Duration::from_millis(150),
    );
    let elapsed = started.elapsed();
    assert!(res.is_err(), "timed-out child must return Err");
    assert!(
        elapsed < std::time::Duration::from_secs(3),
        "timeout must abort child quickly, elapsed={elapsed:?}"
    );
}
