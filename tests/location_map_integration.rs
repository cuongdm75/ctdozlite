//! Offline integration tests for location map tile fetching (cookie isolation `INV-2`,
//! OSM `User-Agent`, disk caching, error/oversize handling, stitching) and SQLite `:memory:`
//! persistence + legacy row hydration.

use std::io::Cursor;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use image::{ImageFormat, Rgba, RgbaImage};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use zalo_rust::chat::{ChatMessage, Thread};
use zalo_rust::location::{
    build_map_http_client, fetch_and_stitch_map_preview, fetch_map_tile_bounded, tile_cache_path,
    LocationData, MAP_TILE_MAX_BYTES, MAP_USER_AGENT, TILE_SIZE,
};
use zalo_rust::media_resources::MediaError;
use zalo_rust::message_model::MessageKind;
use zalo_rust::store::{persist_threads, MessageStore, StoredMessage};

fn make_synthetic_png(rgba: [u8; 4]) -> Vec<u8> {
    let img = RgbaImage::from_pixel(TILE_SIZE, TILE_SIZE, Rgba(rgba));
    let mut buf = Cursor::new(Vec::new());
    img.write_to(&mut buf, ImageFormat::Png)
        .expect("encode synthetic PNG tile");
    buf.into_inner()
}

async fn spawn_fixture_server(
    status: &'static str,
    body: Vec<u8>,
) -> (String, Arc<AtomicUsize>, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind local fixture server");
    let addr = listener.local_addr().expect("local addr");
    let hits = Arc::new(AtomicUsize::new(0));
    let headers_log = Arc::new(Mutex::new(Vec::<String>::new()));

    let hits_bg = hits.clone();
    let headers_bg = headers_log.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let body_clone = body.clone();
            let hits_req = hits_bg.clone();
            let headers_req = headers_bg.clone();
            tokio::spawn(async move {
                let mut req_buf = vec![0u8; 4096];
                let n = stream.read(&mut req_buf).await.unwrap_or(0);
                let req_str = String::from_utf8_lossy(&req_buf[..n]).to_string();
                hits_req.fetch_add(1, Ordering::SeqCst);
                if let Ok(mut guard) = headers_req.lock() {
                    guard.push(req_str);
                }
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body_clone.len()
                );
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.write_all(&body_clone).await;
                let _ = stream.shutdown().await;
            });
        }
    });

    (format!("http://{addr}"), hits, headers_log)
}

#[tokio::test]
async fn map_tile_fetch_sends_osm_user_agent_zero_cookies_and_caches_to_disk() {
    let png = make_synthetic_png([90, 160, 210, 255]);
    let (base_url, hits, headers_log) = spawn_fixture_server("200 OK", png.clone()).await;
    let client = build_map_http_client().expect("build cookieless map client");

    let unique_dir = std::env::current_dir()
        .expect("cwd")
        .join("target")
        .join(format!("test_map_cache_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&unique_dir);

    let first = fetch_map_tile_bounded(&client, &base_url, 15, 26019, 14415, Some(&unique_dir))
        .await
        .expect("first fetch should succeed");
    assert_eq!(first, png);
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    // Verify User-Agent and absence of Cookie header // (INV-2)
    {
        let recorded = headers_log.lock().expect("lock headers");
        assert_eq!(recorded.len(), 1);
        let lower = recorded[0].to_ascii_lowercase();
        assert!(
            recorded[0].contains(MAP_USER_AGENT),
            "expected OSM User-Agent header, got:\n{}",
            recorded[0]
        );
        assert!(
            !lower.contains("\ncookie:") && !lower.contains("\r\ncookie:"),
            "map tile request must never send Cookie header (INV-2): {}",
            recorded[0]
        );
    }

    // Verify integer-only cache file exists and second fetch hits disk without network
    let cached_path = tile_cache_path(&unique_dir, 15, 26019, 14415);
    assert!(cached_path.exists());
    let second = fetch_map_tile_bounded(&client, &base_url, 15, 26019, 14415, Some(&unique_dir))
        .await
        .expect("second fetch should come from cache");
    assert_eq!(second, png);
    assert_eq!(hits.load(Ordering::SeqCst), 1);

    let _ = std::fs::remove_dir_all(&unique_dir);
}

#[tokio::test]
async fn map_tile_fetch_handles_http_errors_oversize_and_corrupt_bodies() {
    let client = build_map_http_client().expect("build cookieless map client");

    // 404 Not Found
    let (url_404, _, _) = spawn_fixture_server("404 Not Found", b"missing".to_vec()).await;
    assert_eq!(
        fetch_map_tile_bounded(&client, &url_404, 15, 1, 2, None).await,
        Err(MediaError::NotFound)
    );

    // 429 Too Many Requests
    let (url_429, _, _) =
        spawn_fixture_server("429 Too Many Requests", b"slow down".to_vec()).await;
    assert_eq!(
        fetch_map_tile_bounded(&client, &url_429, 15, 1, 2, None).await,
        Err(MediaError::Http(429))
    );

    // 500 Internal Server Error
    let (url_500, _, _) = spawn_fixture_server("500 Internal Server Error", b"boom".to_vec()).await;
    assert_eq!(
        fetch_map_tile_bounded(&client, &url_500, 15, 1, 2, None).await,
        Err(MediaError::Http(500))
    );

    // Oversize (> 512 KiB)
    let oversize = vec![0x89u8; MAP_TILE_MAX_BYTES + 64];
    let (url_big, _, _) = spawn_fixture_server("200 OK", oversize).await;
    assert_eq!(
        fetch_map_tile_bounded(&client, &url_big, 15, 1, 2, None).await,
        Err(MediaError::TooLarge)
    );

    // Corrupt body (not a valid PNG)
    let (url_bad, _, _) = spawn_fixture_server("200 OK", b"<html>not a png</html>".to_vec()).await;
    assert_eq!(
        fetch_map_tile_bounded(&client, &url_bad, 15, 1, 2, None).await,
        Err(MediaError::Decoder)
    );
}

#[tokio::test]
async fn fetch_and_stitch_map_preview_produces_exact_viewport_dimensions() {
    let png = make_synthetic_png([120, 190, 140, 255]);
    let (base_url, _, _) = spawn_fixture_server("200 OK", png).await;
    let client = build_map_http_client().expect("build cookieless map client");

    let stitched =
        fetch_and_stitch_map_preview(&client, &base_url, 21.112139, 105.87002, 15, 300, 170, None)
            .await
            .expect("stitch preview from local fixture");

    assert_eq!(stitched.dimensions(), (300, 170));
    assert_eq!(*stitched.get_pixel(150, 85), Rgba([120, 190, 140, 255]));
}

#[test]
fn sqlite_roundtrip_preserves_structured_location_and_hydrates_legacy_text_rows() {
    let mut store = MessageStore::open(":memory:").expect("open in-memory SQLite store");

    let structured_loc = LocationData {
        lat: 21.028511,
        lon: 105.854165,
        label: Some("Hồ Hoàn Kiếm".to_string()),
        address: Some("Hoàn Kiếm, Hà Nội".to_string()),
        thumb_url: None,
        map_url: None,
        is_live: false,
    };
    let msg_structured = ChatMessage {
        kind: MessageKind::Location,
        id: "loc-structured-1".into(),
        sender: "Alice".into(),
        text: "Hồ Hoàn Kiếm\nTọa độ (21.028511, 105.854165)".into(),
        time: "09:15".into(),
        is_outgoing: false,
        ts: 1_700_000_001_000,
        location: Some(structured_loc.clone()),
        ..Default::default()
    };

    // Confirm StoredMessage emits msg_type = "chat.location"
    let stored = StoredMessage::from(&msg_structured);
    assert_eq!(stored.msg_type, "chat.location");
    assert!(stored.raw_json.contains("21.028511"));

    let thread = Thread {
        id: "thread-loc".into(),
        name: "Alice".into(),
        is_group: false,
        preview: msg_structured.text.clone(),
        time: "09:15".into(),
        messages: vec![msg_structured],
        ..Default::default()
    };
    persist_threads(&mut store, &[thread]).expect("persist structured location thread");

    // Also insert a legacy historical row with msg_type = "chat.text" and empty raw_json
    store
        .upsert_message(&StoredMessage {
            msg_id: "loc-legacy-2".into(),
            thread_id: "thread-loc".into(),
            sender_id: "Alice".into(),
            sender_name: "Alice".into(),
            text: "Tọa độ (21.112139, 105.87002)".into(),
            msg_type: "chat.text".into(),
            ts: 1_700_000_002_000,
            is_outgoing: false,
            raw_json: String::new(),
        })
        .expect("insert legacy plain-text coordinate row");

    let mut hydrated = Vec::new();
    store
        .hydrate_threads(&mut hydrated, 50)
        .expect("hydrate threads from SQLite");

    assert_eq!(hydrated.len(), 1);
    assert_eq!(hydrated[0].messages.len(), 2);

    let m1 = &hydrated[0].messages[0];
    assert_eq!(m1.id, "loc-structured-1");
    assert_eq!(m1.kind, MessageKind::Location);
    assert_eq!(m1.location, Some(structured_loc));

    let m2 = &hydrated[0].messages[1];
    assert_eq!(m2.id, "loc-legacy-2");
    assert_eq!(m2.kind, MessageKind::Location);
    let loc2 = m2
        .location
        .as_ref()
        .expect("legacy coordinate text row should hydrate location");
    assert!((loc2.lat - 21.112139).abs() < 1e-9);
    assert!((loc2.lon - 105.87002).abs() < 1e-9);
}

#[tokio::test]
async fn truncated_png_disk_cache_is_evicted_and_refetched() {
    let png = make_synthetic_png([40, 180, 120, 255]);
    let (base_url, hits, _) = spawn_fixture_server("200 OK", png).await;
    let client = build_map_http_client().expect("build cookieless map client");

    let unique_dir = std::env::current_dir()
        .expect("cwd")
        .join("target")
        .join(format!("test_map_truncated_cache_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&unique_dir);
    std::fs::create_dir_all(&unique_dir).expect("create cache dir");

    // Pre-seed the center tile for (21.112139, 105.87002, z=15) with an 18-byte
    // truncated PNG that has a valid 8-byte PNG signature.
    let truncated_png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR\x00\x00";
    let poisoned_path = tile_cache_path(&unique_dir, 15, 26020, 14417);
    std::fs::write(&poisoned_path, truncated_png).expect("write truncated png");

    let stitched = fetch_and_stitch_map_preview(
        &client,
        &base_url,
        21.112139,
        105.87002,
        15,
        300,
        170,
        Some(&unique_dir),
    )
    .await
    .expect("should evict truncated PNG, re-fetch from server, and succeed");

    assert_eq!(stitched.dimensions(), (300, 170));
    assert!(
        hits.load(Ordering::SeqCst) >= 1,
        "server must have been hit to replace corrupt cached tile"
    );
    let healed_bytes = std::fs::read(&poisoned_path).expect("read healed tile from disk");
    assert!(
        image::load_from_memory(&healed_bytes).is_ok(),
        "cached tile on disk must now be a valid decodable PNG"
    );

    let _ = std::fs::remove_dir_all(&unique_dir);
}

#[tokio::test]
async fn map_tile_redirect_never_sends_cookie_referer_or_origin() {
    let png = make_synthetic_png([200, 120, 60, 255]);
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind redirect fixture server");
    let addr = listener.local_addr().expect("local addr");
    let recorded_reqs = Arc::new(Mutex::new(Vec::<String>::new()));
    let recorded_bg = recorded_reqs.clone();

    tokio::spawn(async move {
        for _ in 0..2 {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let png_clone = png.clone();
            let reqs = recorded_bg.clone();
            tokio::spawn(async move {
                let mut req_buf = vec![0u8; 4096];
                let n = stream.read(&mut req_buf).await.unwrap_or(0);
                let req_str = String::from_utf8_lossy(&req_buf[..n]).to_string();
                let is_redirect_target = req_str.starts_with("GET /final/");
                if let Ok(mut guard) = reqs.lock() {
                    guard.push(req_str);
                }
                if !is_redirect_target {
                    let resp = concat!(
                        "HTTP/1.1 302 Found\r\n",
                        "Location: /final/15/1/2.png\r\n",
                        "Set-Cookie: zpw_sek=LEAKED_SECRET; Path=/\r\n",
                        "Content-Length: 0\r\n",
                        "Connection: close\r\n\r\n"
                    );
                    let _ = stream.write_all(resp.as_bytes()).await;
                } else {
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        png_clone.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(&png_clone).await;
                }
                let _ = stream.shutdown().await;
            });
        }
    });

    let client = build_map_http_client().expect("build cookieless map client");
    let base_url = format!("http://{addr}");
    let fetched = fetch_map_tile_bounded(&client, &base_url, 15, 1, 2, None)
        .await
        .expect("redirected tile fetch should succeed");
    assert!(image::load_from_memory(&fetched).is_ok());

    let reqs = recorded_reqs.lock().expect("lock recorded requests");
    assert_eq!(reqs.len(), 2, "expected initial + redirected request");
    let redirected = reqs
        .iter()
        .find(|r| r.starts_with("GET /final/"))
        .expect("redirected request must be recorded");
    let lower = redirected.to_ascii_lowercase();
    assert!(
        !lower.contains("\ncookie:") && !lower.contains("\r\ncookie:"),
        "redirected request must not send Cookie header (INV-2):\n{redirected}"
    );
    assert!(
        !lower.contains("\nreferer:") && !lower.contains("\r\nreferer:"),
        "redirected request must not send Referer header (INV-2):\n{redirected}"
    );
    assert!(
        !lower.contains("\norigin:") && !lower.contains("\r\norigin:"),
        "redirected request must not send Origin header (INV-2):\n{redirected}"
    );
}

#[test]
fn recalled_location_message_stays_recalled_after_sqlite_restart() {
    let mut store = MessageStore::open(":memory:").expect("open in-memory SQLite store");

    let loc_msg = ChatMessage {
        kind: MessageKind::Location,
        id: "loc-recall-1".into(),
        sender: "Alice".into(),
        text: "Hồ Gươm\nTọa độ (21.028511, 105.854165)".into(),
        time: "09:20".into(),
        is_outgoing: true,
        ts: 1_700_000_010_000,
        location: Some(LocationData {
            lat: 21.028511,
            lon: 105.854165,
            label: Some("Hồ Gươm".into()),
            address: Some("Hoàn Kiếm, Hà Nội".into()),
            thumb_url: None,
            map_url: None,
            is_live: false,
        }),
        ..Default::default()
    };
    let thread = Thread {
        id: "thread-recall".into(),
        name: "Alice".into(),
        is_group: false,
        preview: loc_msg.text.clone(),
        time: "09:20".into(),
        messages: vec![loc_msg],
        ..Default::default()
    };
    persist_threads(&mut store, &[thread]).expect("persist initial location message");

    // Recall the outgoing message: clear location and replace text with recalled marker.
    let recalled_msg = ChatMessage {
        kind: MessageKind::Text,
        id: "loc-recall-1".into(),
        sender: "Alice".into(),
        text: "[Tin nhắn đã thu hồi]".into(),
        time: "09:20".into(),
        is_outgoing: true,
        ts: 1_700_000_010_000,
        location: None,
        ..Default::default()
    };
    let recalled_thread = Thread {
        id: "thread-recall".into(),
        name: "Alice".into(),
        is_group: false,
        preview: recalled_msg.text.clone(),
        time: "09:20".into(),
        messages: vec![recalled_msg],
        ..Default::default()
    };
    persist_threads(&mut store, &[recalled_thread]).expect("persist recalled message");

    // Also test a stale row directly in SQLite that still carries location in raw_json.
    store
        .upsert_message(&StoredMessage {
            msg_id: "loc-recall-stale".into(),
            thread_id: "thread-recall".into(),
            sender_id: "Alice".into(),
            sender_name: "Alice".into(),
            text: "[Tin nhắn đã thu hồi]".into(),
            msg_type: "chat.location".into(),
            ts: 1_700_000_020_000,
            is_outgoing: false,
            raw_json: r#"{"location":{"lat":21.11,"lon":105.87}}"#.into(),
        })
        .expect("insert stale recalled row");

    let mut hydrated = Vec::new();
    store
        .hydrate_threads(&mut hydrated, 50)
        .expect("hydrate after restart");
    assert_eq!(hydrated.len(), 1);
    assert_eq!(hydrated[0].messages.len(), 2);

    for msg in &hydrated[0].messages {
        assert_eq!(msg.text, "[Tin nhắn đã thu hồi]");
        assert_ne!(msg.kind, MessageKind::Location);
        assert_eq!(msg.location, None);
        assert_eq!(msg.resolved_location(), None);
    }
}

#[test]
fn merge_message_metadata_enriches_existing_location_fields() {
    let mut existing = ChatMessage {
        kind: MessageKind::Location,
        id: "loc-merge-1".into(),
        text: "Tọa độ (21.028511, 105.854165)".into(),
        location: Some(LocationData {
            lat: 21.028511,
            lon: 105.854165,
            label: None,
            address: None,
            thumb_url: None,
            map_url: None,
            is_live: false,
        }),
        ..Default::default()
    };
    let incoming = ChatMessage {
        kind: MessageKind::Location,
        id: "loc-merge-1".into(),
        text: "Hồ Gươm\nTọa độ (21.028511, 105.854165)".into(),
        location: Some(LocationData {
            lat: 21.028511,
            lon: 105.854165,
            label: Some("Hồ Gươm".into()),
            address: Some("Hoàn Kiếm, Hà Nội".into()),
            thumb_url: Some("https://example.com/thumb.png".into()),
            map_url: Some("https://www.google.com/maps?q=21.028511,105.854165".into()),
            is_live: true,
        }),
        ..Default::default()
    };

    assert!(existing.merge_message_metadata(&incoming));
    let loc = existing.location.as_ref().expect("location must exist");
    assert_eq!(loc.label.as_deref(), Some("Hồ Gươm"));
    assert_eq!(loc.address.as_deref(), Some("Hoàn Kiếm, Hà Nội"));
    assert_eq!(
        loc.thumb_url.as_deref(),
        Some("https://example.com/thumb.png")
    );
    assert_eq!(
        loc.map_url.as_deref(),
        Some("https://www.google.com/maps?q=21.028511,105.854165")
    );
    assert!(loc.is_live);
}
