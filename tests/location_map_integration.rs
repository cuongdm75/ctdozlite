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

mod location_unit_tests {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use image::{Rgba, RgbaImage};
    use serde_json::json;
    use zalo_rust::location::*;

    #[test]
    fn parse_standard_vietnamese_coordinate_text() {
        let loc = extract_location_from_text("Tọa độ (21.112139, 105.87002)")
            .expect("should parse standard Vietnamese coordinate text");
        assert!((loc.lat - 21.112139).abs() < 1e-9);
        assert!((loc.lon - 105.87002).abs() < 1e-9);
        assert_eq!(loc.label, None);
    }

    #[test]
    fn parse_diacritic_case_whitespace_and_signed_variants() {
        let a = extract_location_from_text("tọa độ( 21.112139 ,  105.87002 ).")
            .expect("lowercase with extra spaces");
        assert!((a.lat - 21.112139).abs() < 1e-9);
        assert!((a.lon - 105.87002).abs() < 1e-9);

        let b = extract_location_from_text("Toa do (-33.8688, +151.2093)")
            .expect("ASCII unaccented signed coords");
        assert!((b.lat - (-33.8688)).abs() < 1e-9);
        assert!((b.lon - 151.2093).abs() < 1e-9);

        let c = extract_location_from_text("TOẠ ĐỘ: (0.0, 0.0)").expect("uppercase with colon");
        assert_eq!(c.lat, 0.0);
        assert_eq!(c.lon, 0.0);
    }

    #[test]
    fn parse_labeled_location_preserves_place_name() {
        let multiline = extract_location_from_text("Hồ Hoàn Kiếm\nTọa độ (21.028511, 105.854165)")
            .expect("multiline labeled location");
        assert_eq!(multiline.label.as_deref(), Some("Hồ Hoàn Kiếm"));
        assert!((multiline.lat - 21.028511).abs() < 1e-9);
        assert!((multiline.lon - 105.854165).abs() < 1e-9);

        let inline = extract_location_from_text("Nhà riêng - Tọa độ (21.11, 105.87)")
            .expect("inline labeled location");
        assert_eq!(inline.label.as_deref(), Some("Nhà riêng"));
    }

    #[test]
    fn parse_geo_uri_and_map_urls() {
        let geo = extract_location_from_text("geo:21.028511,105.854165?z=16").expect("geo URI");
        assert!((geo.lat - 21.028511).abs() < 1e-9);
        assert!((geo.lon - 105.854165).abs() < 1e-9);

        let gmaps_q =
            extract_location_from_text("https://www.google.com/maps?q=21.112139,105.87002")
                .expect("google maps ?q=");
        assert!((gmaps_q.lat - 21.112139).abs() < 1e-9);
        assert!((gmaps_q.lon - 105.87002).abs() < 1e-9);

        let gmaps_at =
            extract_location_from_text("Xem tại https://www.google.com/maps/@21.0285,105.8542,16z")
                .expect("google maps /@");
        assert!((gmaps_at.lat - 21.0285).abs() < 1e-9);
        assert!((gmaps_at.lon - 105.8542).abs() < 1e-9);

        let osm = extract_location_from_text(
            "https://www.openstreetmap.org/?mlat=21.112139&mlon=105.87002#map=16/21.112139/105.87002",
        )
        .expect("osm url");
        assert!((osm.lat - 21.112139).abs() < 1e-9);
        assert!((osm.lon - 105.87002).abs() < 1e-9);
    }

    #[test]
    fn reject_non_location_text_and_invalid_coords() {
        assert!(extract_location_from_text("Tổng tiền (100, 200)").is_none());
        assert!(extract_location_from_text("Tọa độ (abc, def)").is_none());
        assert!(extract_location_from_text("Tọa độ (21.1)").is_none());
        assert!(extract_location_from_text("Tọa độ (91.0, 105.0)").is_none());
        assert!(extract_location_from_text("Tọa độ (21.0, 181.0)").is_none());
        assert!(extract_location_from_text("[Tin nhắn đã thu hồi]").is_none());
        assert!(!is_valid_coords(f64::NAN, 105.0));
        assert!(!is_valid_coords(21.0, f64::INFINITY));
        assert!(!is_valid_coords(-90.1, 0.0));
        assert!(!is_valid_coords(0.0, 180.1));
        assert!(is_valid_coords(-90.0, 180.0));
    }

    #[test]
    fn extract_location_from_wire_handles_nested_params_and_aliases() {
        let raw_content = json!({
            "title": "Hồ Gươm",
            "description": "Hoàn Kiếm, Hà Nội",
            "params": "{\"latitude\":\"21.028511\",\"longitude\":\"105.854165\",\"isLiveLocation\":true}"
        });
        let raw_msg = json!({"msgType": "chat.location.new"});
        let loc = extract_location_from_wire(Some(&raw_content), &raw_msg, "chat.location.new")
            .expect("should parse nested stringified params");
        assert!((loc.lat - 21.028511).abs() < 1e-9);
        assert!((loc.lon - 105.854165).abs() < 1e-9);
        assert_eq!(loc.label.as_deref(), Some("Hồ Gươm"));
        assert_eq!(loc.address.as_deref(), Some("Hoàn Kiếm, Hà Nội"));
        assert!(loc.is_live);
    }

    #[test]
    fn web_mercator_known_answer_vectors_and_boundary_clamping() {
        // Hanoi (21.112139, 105.87002) at zoom 15:
        // x = floor((105.87002 + 180) / 360 * 32768) = floor(26020.52) = 26020
        // y = floor((1 - ln(tan(lat) + sec(lat)) / pi) / 2 * 32768) = floor(14417.27) = 14417
        let hanoi = lat_lon_to_tile(21.112139, 105.87002, 15);
        assert_eq!(hanoi.z, 15);
        assert_eq!(hanoi.x, 26020);
        assert_eq!(hanoi.y, 14417);
        assert!((0.0..256.0).contains(&hanoi.pixel_x));
        assert!((0.0..256.0).contains(&hanoi.pixel_y));

        // Equator / Prime Meridian (0, 0) at zoom 1 -> tile (1, 1), pixel (0, 0)
        let eq = lat_lon_to_tile(0.0, 0.0, 1);
        assert_eq!((eq.x, eq.y), (1, 1));
        assert!(eq.pixel_x.abs() < 1e-3);
        assert!(eq.pixel_y.abs() < 1e-3);

        // Poles must clamp safely without NaN/Inf
        let north = lat_lon_to_tile(89.99, 0.0, 10);
        assert!(north.pixel_y.is_finite());
        assert_eq!(north.y, 0);
        let south = lat_lon_to_tile(-89.99, 0.0, 10);
        assert!(south.pixel_y.is_finite());
        assert_eq!(south.y, (1u32 << 10) - 1);

        // Antimeridian ±180° must wrap into [0, 2^z)
        let east = lat_lon_to_tile(0.0, 180.0, 5);
        assert!(east.x < (1u32 << 5));
        let west = lat_lon_to_tile(0.0, -180.0, 5);
        assert_eq!(west.x, 0);

        // Round-trip world_px <-> lat_lon
        let (wx, wy) = lat_lon_to_world_px(21.112139, 105.87002, 15);
        let (rt_lat, rt_lon) = world_px_to_lat_lon(wx, wy, 15);
        assert!((rt_lat - 21.112139).abs() < 1e-5);
        assert!((rt_lon - 105.87002).abs() < 1e-5);
    }

    #[test]
    fn stitch_tiles_centered_places_target_coordinate_at_canvas_center() {
        let lat = 21.112139;
        let lon = 105.87002;
        let zoom = 15;
        let grid = tile_grid_for_viewport(lat, lon, zoom, 300, 170);
        assert!(!grid.placements.is_empty());

        let target = lat_lon_to_tile(lat, lon, zoom);
        let marker_rgba = Rgba([220, 38, 38, 255]);
        let mut tiles = HashMap::new();
        for p in &grid.placements {
            let mut img = RgbaImage::from_pixel(TILE_SIZE, TILE_SIZE, Rgba([20, 120, 200, 255]));
            if p.x == target.x && p.y == target.y {
                // Paint a 3x3 block at the exact sub-tile pixel offset of (lat, lon).
                let px = (target.pixel_x.round() as u32).min(TILE_SIZE - 1);
                let py = (target.pixel_y.round() as u32).min(TILE_SIZE - 1);
                for dy in -1i32..=1 {
                    for dx in -1i32..=1 {
                        let nx = (px as i32 + dx).clamp(0, TILE_SIZE as i32 - 1) as u32;
                        let ny = (py as i32 + dy).clamp(0, TILE_SIZE as i32 - 1) as u32;
                        img.put_pixel(nx, ny, marker_rgba);
                    }
                }
            }
            tiles.insert((p.x, p.y), img);
        }

        let stitched = stitch_tiles_centered(&grid, &tiles);
        assert_eq!(stitched.dimensions(), (300, 170));
        assert_eq!(*stitched.get_pixel(150, 85), marker_rgba);
    }

    #[test]
    fn url_builders_and_cache_paths_are_safe_and_canonical() {
        assert_eq!(
            google_maps_url(21.112139, 105.87002),
            "https://www.google.com/maps?q=21.112139,105.870020"
        );
        assert_eq!(
            osm_web_url(21.112139, 105.87002, 16),
            "https://www.openstreetmap.org/?mlat=21.112139&mlon=105.870020#map=16/21.112139/105.870020"
        );
        assert_eq!(
            osm_tile_url("https://tile.openstreetmap.org/", 15, 26019, 14415),
            "https://tile.openstreetmap.org/15/26019/14415.png"
        );
        let p = tile_cache_path(Path::new("stickers_cache/map_tiles"), 15, 26019, 14415);
        assert_eq!(
            p,
            PathBuf::from("stickers_cache/map_tiles/map_z15_x26019_y14415.png")
        );
    }

    #[test]
    fn extract_location_from_wire_rejects_generic_xy_on_non_location_types() {
        for msg_type in [
            "chat.photo",
            "chat.sticker",
            "chat.recommended",
            "chat.text",
        ] {
            let content_xy = json!({"x": 10, "y": 20});
            let params_xy = json!({"params": "{\"x\": 10, \"y\": 20}"});
            let raw_msg = json!({"msgType": msg_type});
            assert!(
                extract_location_from_wire(Some(&content_xy), &raw_msg, msg_type).is_none(),
                "{msg_type} with content {{x, y}} must not be misclassified as location"
            );
            assert!(
                extract_location_from_wire(Some(&params_xy), &raw_msg, msg_type).is_none(),
                "{msg_type} with params {{x, y}} must not be misclassified as location"
            );
        }

        // Cross-object split (lat in params, lon in content) must not be mixed.
        let split_content = json!({
            "lon": 105.87002,
            "params": {"lat": 21.112139}
        });
        let raw_msg = json!({"msgType": "chat.location"});
        assert!(
            extract_location_from_wire(Some(&split_content), &raw_msg, "chat.location").is_none()
        );

        // Explicit chat.location with x/y in the same object is still accepted.
        let loc_xy = json!({"x": 105.87002, "y": 21.112139});
        let parsed = extract_location_from_wire(Some(&loc_xy), &raw_msg, "chat.location")
            .expect("chat.location with x/y should parse");
        assert!((parsed.lat - 21.112139).abs() < 1e-9);
        assert!((parsed.lon - 105.87002).abs() < 1e-9);
    }

    #[test]
    fn parse_vietnamese_coord_clause_is_linear_on_unclosed_parens() {
        let hostile = "tọa độ (".repeat(100_000);
        let started = std::time::Instant::now();
        let res = extract_location_from_text(&hostile);
        let elapsed = started.elapsed();
        assert!(res.is_none());
        assert!(
            elapsed < Duration::from_millis(500),
            "expected linear-time scan (<500ms), took {elapsed:?}"
        );
    }

    #[test]
    fn parse_geo_uri_is_linear_on_repeated_prefixes() {
        let hostile = "(geo:".repeat(50_000);
        let started = std::time::Instant::now();
        let res = extract_location_from_text(&hostile);
        let elapsed = started.elapsed();
        assert!(res.is_none());
        assert!(
            elapsed < Duration::from_millis(500),
            "expected linear-time geo: scan (<500ms), took {elapsed:?}"
        );
    }

    #[test]
    fn parse_map_url_rejects_spoofed_hosts() {
        assert!(
            extract_location_from_text("https://evil.example/google.com/maps?q=21.11,105.87")
                .is_none()
        );
        assert!(
            extract_location_from_text("https://maps.google.evil.com/?q=21.11,105.87").is_none()
        );
        assert!(extract_location_from_text(
            "https://evil.example/?redirect=https://openstreetmap.org/#map=16/21.11/105.87"
        )
        .is_none());
        assert!(
            extract_location_from_text("https://google.com@evil.example/maps?q=21.11,105.87")
                .is_none()
        );
        assert!(extract_location_from_text(
            "https://www.google.com:evil.example/maps?q=21.11,105.87"
        )
        .is_none());
        assert!(
            extract_location_from_text("https://www.google.com:99999/maps?q=21.11,105.87")
                .is_none()
        );
        // Legitimate maps.google.com and valid numeric port still parse.
        let ok = extract_location_from_text("https://maps.google.com/?q=21.11,105.87")
            .expect("maps.google.com should parse");
        assert!((ok.lat - 21.11).abs() < 1e-9);
        assert!((ok.lon - 105.87).abs() < 1e-9);

        let ok_port = extract_location_from_text("https://www.google.com:443/maps?q=21.11,105.87")
            .expect("www.google.com:443 should parse");
        assert!((ok_port.lat - 21.11).abs() < 1e-9);
        assert!((ok_port.lon - 105.87).abs() < 1e-9);
    }

    #[test]
    fn parse_nfd_vietnamese_and_multi_geo_uri() {
        let nfd = extract_location_from_text(
            "To\u{0323}a \u{0111}o\u{0302}\u{0323} (21.112139, 105.87002)",
        )
        .expect("NFD-decomposed Vietnamese coordinate text should parse");
        assert!((nfd.lat - 21.112139).abs() < 1e-9);
        assert!((nfd.lon - 105.87002).abs() < 1e-9);

        let multi_geo = extract_location_from_text("mygeo:foo geo:21.112139,105.87002")
            .expect("second valid geo: URI should parse");
        assert!((multi_geo.lat - 21.112139).abs() < 1e-9);
        assert!((multi_geo.lon - 105.87002).abs() < 1e-9);
    }
}

#[test]
fn wire_location_skips_invalid_href_and_uses_map_url_alias() {
    for bad_href in ["not a URL", "https://", "http://"] {
        let raw_content = serde_json::json!({
            "href": bad_href,
            "mapUrl": "https://www.google.com/maps?q=21.028511,105.854165",
            "title": "Hồ Gươm"
        });
        let raw_msg = serde_json::json!({ "msgType": "chat.location" });
        let loc = zalo_rust::location::extract_location_from_wire(
            Some(&raw_content),
            &raw_msg,
            "chat.location",
        )
        .expect("should recover coordinates from mapUrl when href is invalid");
        assert!((loc.lat - 21.028511).abs() < 1e-6);
        assert!((loc.lon - 105.854165).abs() < 1e-6);
        assert_eq!(loc.label.as_deref(), Some("Hồ Gươm"));
    }
}

#[tokio::test]
async fn partial_tile_failure_returns_error_so_preview_stays_retryable() {
    let png = make_synthetic_png([100, 180, 220, 255]);
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind local fixture server");
    let addr = listener.local_addr().expect("local addr");
    let counter = Arc::new(AtomicUsize::new(0));
    let counter_bg = counter.clone();
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let png = png.clone();
            let counter_bg = counter_bg.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf).await;
                let n = counter_bg.fetch_add(1, Ordering::SeqCst);
                let (status, content_type, body) = if n == 0 {
                    (
                        "500 Internal Server Error",
                        "text/plain",
                        b"upstream error".to_vec(),
                    )
                } else {
                    ("200 OK", "image/png", png)
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.write_all(&body).await;
            });
        }
    });

    let base_url = format!("http://{addr}");
    let client = build_map_http_client().expect("build map client");
    let err =
        fetch_and_stitch_map_preview(&client, &base_url, 21.112139, 105.87002, 15, 300, 170, None)
            .await
            .expect_err("partial tile failure must return Err so GUI stays retryable");
    assert!(matches!(err, MediaError::Http(500)));
    handle.abort();
}

#[test]
fn tui_location_body_preserves_surrounding_text_and_label_mismatch() {
    let prose_msg = ChatMessage {
        text: "Hẹn lúc 18h tại https://www.google.com/maps?q=10.776900,106.700900".to_string(),
        ..Default::default()
    };
    let rendered = zalo_rust::tui::format_tui_message_body(&prose_msg);
    assert!(
        rendered.contains("Hẹn lúc 18h tại"),
        "surrounding prose must stay visible: {rendered}"
    );
    assert!(
        rendered.contains("[Vị trí] Tọa độ (10.776900, 106.700900) [o: Mở bản đồ]"),
        "location badge must be appended: {rendered}"
    );

    let labeled_msg = ChatMessage {
        text: "Tọa độ (10.776900, 106.700900)".to_string(),
        location: Some(LocationData {
            lat: 10.7769,
            lon: 106.7009,
            label: Some("Nhà hàng A".to_string()),
            address: None,
            thumb_url: None,
            map_url: None,
            is_live: false,
        }),
        ..Default::default()
    };
    let rendered_labeled = zalo_rust::tui::format_tui_message_body(&labeled_msg);
    assert!(
        rendered_labeled.contains("Tọa độ (10.776900, 106.700900)"),
        "original text not present in labeled badge must remain visible: {rendered_labeled}"
    );
    assert!(
        rendered_labeled.contains("[Vị trí] Nhà hàng A (10.776900, 106.700900) [o: Mở bản đồ]"),
        "labeled badge must be included: {rendered_labeled}"
    );

    let placeholder_msg = ChatMessage {
        text: "[Vị trí]".to_string(),
        location: Some(LocationData {
            lat: 10.7769,
            lon: 106.7009,
            label: Some("Nhà hàng A".to_string()),
            address: None,
            thumb_url: None,
            map_url: None,
            is_live: false,
        }),
        ..Default::default()
    };
    let rendered_placeholder = zalo_rust::tui::format_tui_message_body(&placeholder_msg);
    assert_eq!(
        rendered_placeholder,
        "[Vị trí] Nhà hàng A (10.776900, 106.700900) [o: Mở bản đồ]"
    );
}

#[test]
fn resolved_location_ignores_vanished_and_deleted_placeholders() {
    let loc = Some(LocationData {
        lat: 21.112139,
        lon: 105.87002,
        label: Some("Văn phòng".to_string()),
        address: None,
        thumb_url: None,
        map_url: None,
        is_live: false,
    });
    for placeholder in [
        "[Tin nhắn đã thu hồi]",
        "[Tin nhắn đã bị xóa]",
        "[Tin nhắn đã tự xóa]",
    ] {
        let msg = ChatMessage {
            text: placeholder.to_string(),
            location: loc.clone(),
            ..Default::default()
        };
        assert!(
            msg.resolved_location().is_none(),
            "placeholder {placeholder} must not resolve to a location"
        );
    }
}
