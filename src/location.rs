//! Location message parsing, Web Mercator Slippy Map projection, tile stitching,
//! and cookieless OpenStreetMap tile fetching/caching.
//!
//! All external map tile requests use a dedicated cookieless `reqwest::Client`
//! (`INV-2`) so Zalo session cookies (`zpw_sek`, `zpw_enk`) are never transmitted
//! outside Zalo endpoints.

use std::collections::HashMap;
use std::f64::consts::PI;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use image::{imageops, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::endpoints::{GOOGLE_MAPS_BASE, OSM_VIEW_BASE};
use crate::media_resources::{read_bounded_response, MediaError};

/// Maximum Web Mercator latitude in degrees before projection diverges to infinity.
pub const MAX_MERCATOR_LAT: f64 = 85.051_128_78;

/// Standard Slippy Map raster tile edge length in pixels.
pub const TILE_SIZE: u32 = 256;

/// Minimum supported Slippy Map zoom level.
pub const MIN_ZOOM: u8 = 0;

/// Maximum supported Slippy Map zoom level.
pub const MAX_ZOOM: u8 = 19;

/// Maximum allowed HTTP response size for a single raster map tile (512 KiB).
pub const MAP_TILE_MAX_BYTES: usize = 512 * 1024;

/// HTTP connect/request timeout in seconds for external map tile requests.
pub const MAP_HTTP_TIMEOUT_SECS: u64 = 10;

/// OSM Tile Usage Policy compliant `User-Agent` header value.
pub const MAP_USER_AGENT: &str = concat!(
    "ctdozlite/",
    env!("CARGO_PKG_VERSION"),
    " (+https://github.com/ctdoteam1110/ctdozlite)"
);

/// Structured geographic location attached to or extracted from a chat message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocationData {
    /// WGS-84 latitude in degrees (`-90.0..=90.0`).
    pub lat: f64,
    /// WGS-84 longitude in degrees (`-180.0..=180.0`).
    pub lon: f64,
    /// Optional human-readable place name or title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Optional street address or description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// Optional thumbnail URL supplied by the wire payload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb_url: Option<String>,
    /// Optional external map URL supplied by the wire payload or message text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map_url: Option<String>,
    /// Whether the wire payload indicates a live-location share.
    #[serde(default)]
    pub is_live: bool,
}

impl LocationData {
    /// Create a minimal `LocationData` after validating coordinates.
    pub fn new(lat: f64, lon: f64) -> Option<Self> {
        if !is_valid_coords(lat, lon) {
            return None;
        }
        Some(Self {
            lat,
            lon,
            label: None,
            address: None,
            thumb_url: None,
            map_url: None,
            is_live: false,
        })
    }

    /// Format a compact single-line summary suitable for previews, quotes, and TUI.
    pub fn summary_text(&self) -> String {
        let coords = format_coords(self.lat, self.lon);
        match self
            .label
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(label) => format!("{label} ({coords})"),
            None => format!("Tọa độ ({coords})"),
        }
    }
}

/// Slippy Map tile index and sub-tile pixel offset for a projected `(lat, lon)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TileCoord {
    /// Zoom level (`0..=19`).
    pub z: u8,
    /// Horizontal tile index (`0..2^z`).
    pub x: u32,
    /// Vertical tile index (`0..2^z`).
    pub y: u32,
    /// Sub-tile X pixel offset within `[0.0, 256.0)`.
    pub pixel_x: f64,
    /// Sub-tile Y pixel offset within `[0.0, 256.0)`.
    pub pixel_y: f64,
}

/// Placement of a single raster tile inside a stitched viewport canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TilePlacement {
    /// Tile X index (wrapped into `0..2^z`).
    pub x: u32,
    /// Tile Y index (clamped into `0..2^z`).
    pub y: u32,
    /// Destination X offset on the output canvas (may be negative when cropped).
    pub dst_x: i64,
    /// Destination Y offset on the output canvas (may be negative when cropped).
    pub dst_y: i64,
}

/// Minimal overlapping tile grid required to render a centered viewport canvas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TileGrid {
    /// Clamped zoom level (`0..=19`).
    pub zoom: u8,
    /// Requested output canvas width in pixels.
    pub width: u32,
    /// Requested output canvas height in pixels.
    pub height: u32,
    /// Ordered list of tiles and their destination offsets on the output canvas.
    pub placements: Vec<TilePlacement>,
}

/// Validate WGS-84 latitude and longitude bounds and finiteness.
pub fn is_valid_coords(lat: f64, lon: f64) -> bool {
    lat.is_finite()
        && lon.is_finite()
        && (-90.0..=90.0).contains(&lat)
        && (-180.0..=180.0).contains(&lon)
}

/// Format coordinates cleanly with 6 decimal places (trimming redundant trailing zeros if desired).
pub fn format_coords(lat: f64, lon: f64) -> String {
    format!("{lat:.6}, {lon:.6}")
}

/// Build a deterministic cache key for a stitched map preview image.
///
/// Coordinates are quantized to `1e-5` degrees (~1.1 m) so identical locations
/// reuse textures while preserving accurate pin centering.
pub fn map_preview_cache_key(lat: f64, lon: f64, zoom: u8, width: u32, height: u32) -> String {
    let lat_q = (lat * 100_000.0).round() as i64;
    let lon_q = (lon * 100_000.0).round() as i64;
    let z = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
    format!("map_z{z}_{lat_q}_{lon_q}_{width}x{height}")
}

/// Build a Google Maps external URL for `(lat, lon)`.
pub fn google_maps_url(lat: f64, lon: f64) -> String {
    format!("{GOOGLE_MAPS_BASE}?q={lat:.6},{lon:.6}")
}

/// Build an OpenStreetMap web viewer URL centered with a marker at `(lat, lon)`.
pub fn osm_web_url(lat: f64, lon: f64, zoom: u8) -> String {
    let z = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
    format!("{OSM_VIEW_BASE}/?mlat={lat:.6}&mlon={lon:.6}#map={z}/{lat:.6}/{lon:.6}")
}

/// Build a Slippy Map tile URL for a given base URL and `(zoom, x, y)`.
pub fn osm_tile_url(base: &str, zoom: u8, x: u32, y: u32) -> String {
    let trimmed = base.trim_end_matches('/');
    let z = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
    format!("{trimmed}/{z}/{x}/{y}.png")
}

/// Project `(lat, lon)` into continuous Web Mercator world pixel coordinates at `zoom`.
pub fn lat_lon_to_world_px(lat: f64, lon: f64, zoom: u8) -> (f64, f64) {
    let z = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
    let n = (1u64 << z) as f64;
    let clamped_lat = lat.clamp(-MAX_MERCATOR_LAT, MAX_MERCATOR_LAT);
    let lat_rad = clamped_lat.to_radians();
    // Normalize longitude into [-180, 180) so +180 maps cleanly onto tile n-1 or wrapped 0.
    let norm_lon = if (lon - 180.0).abs() < 1e-12 {
        180.0 - 1e-9
    } else {
        ((lon + 180.0).rem_euclid(360.0)) - 180.0
    };
    let x_tile = (norm_lon + 180.0) / 360.0 * n;
    let y_tile = (1.0 - (lat_rad.tan() + 1.0 / lat_rad.cos()).ln() / PI) / 2.0 * n;
    let world_size = n * TILE_SIZE as f64;
    let wx = (x_tile * TILE_SIZE as f64).clamp(0.0, world_size - 1e-6);
    let wy = (y_tile * TILE_SIZE as f64).clamp(0.0, world_size - 1e-6);
    (wx, wy)
}

/// Convert continuous Web Mercator world pixel coordinates back into `(lat, lon)`.
pub fn world_px_to_lat_lon(world_x: f64, world_y: f64, zoom: u8) -> (f64, f64) {
    let z = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
    let n = (1u64 << z) as f64;
    let world_size = n * TILE_SIZE as f64;
    let wrapped_x = world_x.rem_euclid(world_size);
    let clamped_y = world_y.clamp(0.0, world_size);
    let lon = (wrapped_x / world_size) * 360.0 - 180.0;
    let y_norm = clamped_y / world_size;
    let lat_rad = (PI * (1.0 - 2.0 * y_norm)).sinh().atan();
    let lat = lat_rad
        .to_degrees()
        .clamp(-MAX_MERCATOR_LAT, MAX_MERCATOR_LAT);
    (lat, lon)
}

/// Project `(lat, lon)` to Slippy Map tile coordinates and sub-tile pixel offsets.
///
/// Latitude is clamped to `[-85.05112878, 85.05112878]` to avoid Web Mercator
/// pole singularities, and longitude `±180°` wraps cleanly into `[0, 2^z)`.
pub fn lat_lon_to_tile(lat: f64, lon: f64, zoom: u8) -> TileCoord {
    let z = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
    let n = (1u64 << z) as i64;
    let (wx, wy) = lat_lon_to_world_px(lat, lon, z);
    let tile_xf = (wx / TILE_SIZE as f64).floor();
    let tile_yf = (wy / TILE_SIZE as f64).floor();
    let x = (tile_xf as i64).rem_euclid(n) as u32;
    let y = (tile_yf as i64).clamp(0, n - 1) as u32;
    let pixel_x = (wx - tile_xf * TILE_SIZE as f64).clamp(0.0, TILE_SIZE as f64 - 1e-6);
    let pixel_y = (wy - tile_yf * TILE_SIZE as f64).clamp(0.0, TILE_SIZE as f64 - 1e-6);
    TileCoord {
        z,
        x,
        y,
        pixel_x,
        pixel_y,
    }
}

/// Compute the minimal set of overlapping tiles required to fill a `width × height`
/// viewport centered precisely on `(lat, lon)` at `zoom`.
pub fn tile_grid_for_viewport(lat: f64, lon: f64, zoom: u8, width: u32, height: u32) -> TileGrid {
    let z = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
    let w = width.clamp(1, 2048);
    let h = height.clamp(1, 2048);
    let n = (1u64 << z) as i64;
    let (center_wx, center_wy) = lat_lon_to_world_px(lat, lon, z);

    let top_left_wx = center_wx - (w as f64) * 0.5;
    let top_left_wy = center_wy - (h as f64) * 0.5;
    let bottom_right_wx = top_left_wx + w as f64;
    let bottom_right_wy = top_left_wy + h as f64;

    let min_tx = (top_left_wx / TILE_SIZE as f64).floor() as i64;
    let max_tx = ((bottom_right_wx - 1e-6) / TILE_SIZE as f64).floor() as i64;
    let min_ty = (top_left_wy / TILE_SIZE as f64).floor() as i64;
    let max_ty = ((bottom_right_wy - 1e-6) / TILE_SIZE as f64).floor() as i64;

    let mut placements = Vec::new();
    for ty in min_ty..=max_ty {
        if ty < 0 || ty >= n {
            continue;
        }
        let dst_y = (ty as f64 * TILE_SIZE as f64 - top_left_wy).round() as i64;
        for tx in min_tx..=max_tx {
            let wrapped_x = tx.rem_euclid(n) as u32;
            let dst_x = (tx as f64 * TILE_SIZE as f64 - top_left_wx).round() as i64;
            placements.push(TilePlacement {
                x: wrapped_x,
                y: ty as u32,
                dst_x,
                dst_y,
            });
        }
    }

    TileGrid {
        zoom: z,
        width: w,
        height: h,
        placements,
    }
}

/// Stitch decoded RGBA tiles onto a `grid.width × grid.height` canvas centered on
/// the requested `(lat, lon)`.
///
/// Missing tiles (e.g., beyond polar bounds) remain filled with a neutral map
/// backdrop color so partial edges still render cleanly.
pub fn stitch_tiles_centered(grid: &TileGrid, tiles: &HashMap<(u32, u32), RgbaImage>) -> RgbaImage {
    let mut canvas = RgbaImage::from_pixel(grid.width, grid.height, Rgba([226, 232, 240, 255]));
    for placement in &grid.placements {
        if let Some(tile) = tiles.get(&(placement.x, placement.y)) {
            imageops::overlay(&mut canvas, tile, placement.dst_x, placement.dst_y);
        }
    }
    canvas
}

/// Monotonic counter used to generate unique per-write temporary filenames
/// when persisting map tiles to the disk cache.
static MAP_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Build a dedicated cookieless `reqwest::Client` for external map tile fetches.
///
/// # Invariants
/// - `INV-2`: `cookie_store(false)` and `referer(false)` ensure no Zalo cookies
///   or `Referer` headers are ever attached, stored, or forwarded on redirects.
/// - Explicit timeout (`MAP_HTTP_TIMEOUT_SECS`) prevents hung worker tasks.
/// - Sets an OSM-compliant `User-Agent` (`MAP_USER_AGENT`).
///
/// # Errors
/// Returns `reqwest::Error` if TLS or client initialization fails.
pub fn build_map_http_client() -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .cookie_store(false)
        .referer(false)
        .timeout(Duration::from_secs(MAP_HTTP_TIMEOUT_SECS))
        .connect_timeout(Duration::from_secs(MAP_HTTP_TIMEOUT_SECS))
        .user_agent(MAP_USER_AGENT)
        .build()
}

/// Compute a safe, integer-only disk cache path for tile `(zoom, x, y)`.
///
/// Because every path component is formatted from unsigned integers, path
/// traversal via untrusted input is impossible.
pub fn tile_cache_path(cache_dir: &Path, zoom: u8, x: u32, y: u32) -> PathBuf {
    let z = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
    cache_dir.join(format!("map_z{z}_x{x}_y{y}.png"))
}

/// Fetch a single map tile PNG with bounded response size and optional disk caching.
///
/// # Errors
/// Returns [`MediaError`] on network failure, timeout, non-2xx HTTP status
/// (`NotFound`, `Http(code)`), response exceeding `MAP_TILE_MAX_BYTES` (`TooLarge`),
/// or invalid/corrupt image bytes (`Decoder`).
pub async fn fetch_map_tile_bounded(
    client: &reqwest::Client,
    base_url: &str,
    zoom: u8,
    x: u32,
    y: u32,
    cache_dir: Option<&Path>,
) -> Result<Vec<u8>, MediaError> {
    let z = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
    let cache_path = cache_dir.map(|dir| tile_cache_path(dir, z, x, y));

    if let Some(ref path) = cache_path {
        let path_clone = path.clone();
        let cached = tokio::task::spawn_blocking(move || {
            let bytes = std::fs::read(&path_clone).ok()?;
            if bytes.len() <= MAP_TILE_MAX_BYTES && image::load_from_memory(&bytes).is_ok() {
                Some(bytes)
            } else {
                let _ = std::fs::remove_file(&path_clone);
                None
            }
        })
        .await
        .ok()
        .flatten();
        if let Some(bytes) = cached {
            return Ok(bytes);
        }
    }

    let url = osm_tile_url(base_url, z, x, y);
    let response = client
        .get(&url)
        .timeout(Duration::from_secs(MAP_HTTP_TIMEOUT_SECS))
        .send()
        .await
        .map_err(|err| {
            if err.is_timeout() {
                MediaError::Timeout
            } else {
                MediaError::Offline
            }
        })?;

    let bytes = read_bounded_response(response, MAP_TILE_MAX_BYTES).await?;

    // Validate image decoding on the blocking pool before caching.
    let bytes_for_check = bytes.clone();
    let valid =
        tokio::task::spawn_blocking(move || image::load_from_memory(&bytes_for_check).is_ok())
            .await
            .unwrap_or(false);
    if !valid {
        return Err(MediaError::Decoder);
    }

    if let Some(path) = cache_path {
        let bytes_to_write = bytes.clone();
        let seq = MAP_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let _ = tokio::task::spawn_blocking(move || {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let tmp_path = path.with_file_name(format!("map_z{z}_x{x}_y{y}.{pid}.{seq}.tmp"));
            if std::fs::write(&tmp_path, &bytes_to_write).is_ok() {
                if std::fs::rename(&tmp_path, &path).is_err() {
                    let _ = std::fs::remove_file(&tmp_path);
                }
            } else {
                let _ = std::fs::remove_file(&tmp_path);
            }
        })
        .await;
    }

    Ok(bytes)
}

/// Fetch all minimal overlapping tiles for `(lat, lon, zoom)` and stitch them
/// into a `width × height` RGBA image centered precisely on `(lat, lon)`.
///
/// # Errors
/// Returns [`MediaError`] if coordinates are invalid, no tiles could be fetched,
/// or PNG decoding fails.
#[allow(clippy::too_many_arguments)]
pub async fn fetch_and_stitch_map_preview(
    client: &reqwest::Client,
    base_url: &str,
    lat: f64,
    lon: f64,
    zoom: u8,
    width: u32,
    height: u32,
    cache_dir: Option<&Path>,
) -> Result<RgbaImage, MediaError> {
    if !is_valid_coords(lat, lon) {
        return Err(MediaError::Decoder);
    }
    let grid = tile_grid_for_viewport(lat, lon, zoom, width, height);
    let mut unique_coords: Vec<(u32, u32)> = grid.placements.iter().map(|p| (p.x, p.y)).collect();
    unique_coords.sort_unstable();
    unique_coords.dedup();

    let mut raw_tiles: HashMap<(u32, u32), Vec<u8>> = HashMap::new();
    let mut last_err: Option<MediaError> = None;

    for (tx, ty) in unique_coords {
        match fetch_map_tile_bounded(client, base_url, grid.zoom, tx, ty, cache_dir).await {
            Ok(bytes) => {
                raw_tiles.insert((tx, ty), bytes);
            }
            Err(err) => {
                last_err = Some(err);
            }
        }
    }

    if raw_tiles.is_empty() {
        return Err(last_err.unwrap_or(MediaError::Offline));
    }

    let stitched = tokio::task::spawn_blocking(move || -> Result<RgbaImage, MediaError> {
        let mut decoded = HashMap::with_capacity(raw_tiles.len());
        for ((tx, ty), bytes) in raw_tiles {
            let dyn_img = image::load_from_memory(&bytes).map_err(|_| MediaError::Decoder)?;
            decoded.insert((tx, ty), dyn_img.to_rgba8());
        }
        Ok(stitch_tiles_centered(&grid, &decoded))
    })
    .await
    .map_err(|_| MediaError::Decoder)??;

    Ok(stitched)
}

/// Check whether a wire `msg_type` string represents a location message.
pub fn is_location_msg_type(msg_type: &str) -> bool {
    matches!(
        msg_type.trim().to_ascii_lowercase().as_str(),
        "chat.location" | "chat.location.new" | "location" | "24"
    )
}

/// Extract structured location metadata from a Zalo wire message payload.
///
/// Inspects `raw_content` (including JSON-stringified content and nested `params`)
/// and `raw_msg` for common coordinate and place-metadata aliases, validating
/// coordinates strictly before returning.
pub fn extract_location_from_wire(
    raw_content: Option<&Value>,
    raw_msg: &Value,
    msg_type: &str,
) -> Option<LocationData> {
    let parsed_content_owned: Option<Value> = match raw_content {
        Some(Value::String(s)) if s.trim().starts_with('{') => {
            serde_json::from_str::<Value>(s.trim()).ok()
        }
        _ => None,
    };
    let content_obj = match raw_content {
        Some(Value::Object(_)) => raw_content,
        _ => parsed_content_owned.as_ref().filter(|v| v.is_object()),
    };

    let mut parsed_params_owned: Option<Value> = None;
    let params_obj = content_obj
        .and_then(|obj| obj.get("params"))
        .or_else(|| raw_msg.get("params"))
        .and_then(|p| match p {
            Value::Object(_) => Some(p),
            Value::String(s) if s.trim().starts_with('{') => {
                parsed_params_owned = serde_json::from_str::<Value>(s.trim()).ok();
                parsed_params_owned.as_ref().filter(|v| v.is_object())
            }
            _ => None,
        });

    let is_loc_type = is_location_msg_type(msg_type);
    let mut candidates: Vec<&Value> = Vec::with_capacity(3);
    if let Some(p) = params_obj {
        candidates.push(p);
    }
    if let Some(c) = content_obj {
        candidates.push(c);
    }
    if is_loc_type {
        candidates.push(raw_msg);
    }

    // Generic 1-letter ("x"/"y") and short ("long") aliases are only safe on
    // explicit location message types; non-location payloads (photo/sticker/etc.)
    // often carry layout or crop coordinates under "x"/"y".
    let lat_keys: &[&str] = if is_loc_type {
        &["lat", "latitude", "y"]
    } else {
        &["lat", "latitude"]
    };
    let lon_keys: &[&str] = if is_loc_type {
        &["lon", "lng", "longitude", "long", "x"]
    } else {
        &["lon", "lng", "longitude"]
    };

    // Require both latitude and longitude to come from the same JSON object.
    let coords = candidates.iter().find_map(|obj| {
        let lat = pick_f64(obj, lat_keys)?;
        let lon = pick_f64(obj, lon_keys)?;
        if is_valid_coords(lat, lon) {
            Some((lat, lon))
        } else {
            None
        }
    });

    let mut label = candidates
        .iter()
        .find_map(|obj| pick_non_empty_str(obj, &["name", "title", "placeName", "locationName"]));
    let address = candidates
        .iter()
        .find_map(|obj| pick_non_empty_str(obj, &["address", "description", "desc"]));
    let thumb_url = candidates
        .iter()
        .find_map(|obj| pick_http_url(obj, &["thumb", "thumbUrl", "thumbnail"]));
    let map_url = candidates
        .iter()
        .find_map(|obj| pick_http_url(obj, &["href", "url", "mapUrl"]));
    let is_live = candidates
        .iter()
        .any(|obj| pick_bool(obj, &["isLiveLocation", "is_live", "liveLocation"]));

    if let Some((lat, lon)) = coords {
        // Avoid duplicating a raw "Tọa độ (...)" string as a place label.
        if label
            .as_deref()
            .is_some_and(|l| extract_location_from_text(l).is_some_and(|loc| loc.label.is_none()))
        {
            label = None;
        }
        return Some(LocationData {
            lat,
            lon,
            label,
            address,
            thumb_url,
            map_url,
            is_live,
        });
    }

    // Fallback: inspect text fields inside a location payload when explicit numeric keys are absent.
    if is_loc_type {
        for text_candidate in [label.as_deref(), address.as_deref(), map_url.as_deref()]
            .into_iter()
            .flatten()
        {
            if let Some(mut loc) = extract_location_from_text(text_candidate) {
                if loc.label.is_none() {
                    loc.label = label.clone().filter(|l| l.trim() != text_candidate.trim());
                }
                if loc.address.is_none() {
                    loc.address = address
                        .clone()
                        .filter(|a| a.trim() != text_candidate.trim());
                }
                if loc.thumb_url.is_none() {
                    loc.thumb_url = thumb_url.clone();
                }
                if loc.map_url.is_none() {
                    loc.map_url = map_url.clone();
                }
                loc.is_live = loc.is_live || is_live;
                return Some(loc);
            }
        }
    }

    None
}

/// Conservatively extract geographic coordinates from plain message text or map URLs.
///
/// Supported formats:
/// - Vietnamese coordinate messages: `"Tọa độ (21.112139, 105.87002)"` (including
///   case/diacritic/whitespace/signed variants and optional preceding label text).
/// - `geo:lat,lon` URIs.
/// - Google Maps coordinate URLs (`@lat,lon`, `?q=lat,lon`, `ll=lat,lon`, `query=lat,lon`).
/// - OpenStreetMap coordinate URLs (`mlat=...&mlon=...`, `#map=z/lat/lon`).
///
/// Ordinary numeric text such as `"Tổng tiền (100, 200)"` returns `None`.
pub fn extract_location_from_text(text: &str) -> Option<LocationData> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed == "[Tin nhắn đã thu hồi]" {
        return None;
    }

    if let Some(loc) = parse_vietnamese_coord_clause(trimmed) {
        return Some(loc);
    }
    if let Some(loc) = parse_geo_uri(trimmed) {
        return Some(loc);
    }
    if let Some(loc) = parse_map_url_in_text(trimmed) {
        return Some(loc);
    }
    None
}

fn parse_vietnamese_coord_clause(text: &str) -> Option<LocationData> {
    let (folded, byte_map) = fold_vietnamese_with_byte_map(text);
    for keyword in ["toa do", "coordinates", "coordinate"] {
        let mut search_from = 0usize;
        while let Some(rel) = folded[search_from..].find(keyword) {
            let kw_start = search_from + rel;
            let kw_end = kw_start + keyword.len();
            let orig_kw_start = byte_map[kw_start];
            let orig_kw_end = byte_map[kw_end];

            // Require word boundary before keyword so we don't match inside unrelated words.
            let prev_ok = orig_kw_start == 0
                || text[..orig_kw_start]
                    .chars()
                    .next_back()
                    .is_none_or(|c| !c.is_alphanumeric());

            if prev_ok {
                let rest = text[orig_kw_end..].trim_start();
                let after_colon = rest.strip_prefix(':').map(str::trim_start).unwrap_or(rest);
                if let Some(after_open) = after_colon.strip_prefix('(') {
                    // Bound closing-paren scan to 64 bytes so unclosed clauses run in O(n).
                    if let Some(close_idx) = after_open.bytes().take(64).position(|b| b == b')') {
                        let inner = &after_open[..close_idx];
                        if let Some((lat, lon)) = parse_coord_pair(inner) {
                            let label = clean_prefix_label(&text[..orig_kw_start]);
                            return Some(LocationData {
                                lat,
                                lon,
                                label,
                                address: None,
                                thumb_url: None,
                                map_url: None,
                                is_live: false,
                            });
                        }
                    }
                }
            }
            search_from = kw_end;
        }
    }
    None
}

fn parse_geo_uri(text: &str) -> Option<LocationData> {
    let lower = text.to_ascii_lowercase();
    let mut search_from = 0usize;
    while let Some(rel) = lower[search_from..].find("geo:") {
        let idx = search_from + rel;
        let prev_ok = idx == 0
            || text[..idx]
                .chars()
                .next_back()
                .is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '[' | '<' | '"'));
        if prev_ok {
            let after = &text[idx + 4..];
            // Bound token scan to 64 bytes so repeated `geo:` prefixes run in O(n).
            let mut token_end = after.len();
            let mut too_long = false;
            for (byte_i, c) in after.char_indices() {
                if c.is_whitespace() || matches!(c, ';' | '?' | ')' | ']' | '>' | '"') {
                    token_end = byte_i;
                    break;
                }
                if byte_i >= 64 {
                    too_long = true;
                    break;
                }
            }
            if !too_long {
                let pair = &after[..token_end];
                if let Some((lat, lon)) = parse_coord_pair(pair) {
                    let label = clean_prefix_label(&text[..idx]);
                    return Some(LocationData {
                        lat,
                        lon,
                        label,
                        address: None,
                        thumb_url: None,
                        map_url: None,
                        is_live: false,
                    });
                }
            }
        }
        search_from = idx + 4;
    }
    None
}

fn extract_url_host_and_path(url: &str) -> Option<(String, &str)> {
    let after_scheme = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let delim_idx = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let authority = &after_scheme[..delim_idx];
    // Reject userinfo (`user@host`) and empty authorities to prevent host spoofing.
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let host_raw = match authority.split_once(':') {
        Some((h, port)) => {
            if port.is_empty()
                || !port.bytes().all(|b| b.is_ascii_digit())
                || port.parse::<u16>().is_err()
            {
                return None;
            }
            h
        }
        None => authority,
    };
    let host = host_raw.to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    let path_and_rest = &after_scheme[delim_idx..];
    let path = path_and_rest.split(['?', '#']).next().unwrap_or("");
    Some((host, path))
}

fn parse_map_url_in_text(text: &str) -> Option<LocationData> {
    for raw_token in text.split_whitespace() {
        let token = raw_token.trim_matches(|c: char| {
            matches!(
                c,
                '(' | ')' | '[' | ']' | '<' | '>' | '"' | '\'' | ',' | '.'
            )
        });
        let Some((host, path)) = extract_url_host_and_path(token) else {
            continue;
        };
        let path_lower = path.to_ascii_lowercase();
        let is_gmaps = host == "maps.google.com"
            || (matches!(
                host.as_str(),
                "google.com" | "www.google.com" | "google.com.vn" | "www.google.com.vn"
            ) && (path_lower == "/maps" || path_lower.starts_with("/maps/")));
        let is_osm = matches!(host.as_str(), "openstreetmap.org" | "www.openstreetmap.org");

        if is_gmaps {
            if let Some((lat, lon)) = extract_gmaps_coords(token) {
                return Some(LocationData {
                    lat,
                    lon,
                    label: None,
                    address: None,
                    thumb_url: None,
                    map_url: Some(token.to_string()),
                    is_live: false,
                });
            }
        } else if is_osm {
            if let Some((lat, lon)) = extract_osm_coords(token) {
                return Some(LocationData {
                    lat,
                    lon,
                    label: None,
                    address: None,
                    thumb_url: None,
                    map_url: Some(token.to_string()),
                    is_live: false,
                });
            }
        }
    }
    None
}

fn extract_gmaps_coords(url: &str) -> Option<(f64, f64)> {
    // 1. Query parameters: q=lat,lon | query=lat,lon | ll=lat,lon | destination=lat,lon
    if let Some((_, query_part)) = url.split_once('?') {
        let query = query_part.split('#').next().unwrap_or(query_part);
        for kv in query.split('&') {
            let Some((k, v)) = kv.split_once('=') else {
                continue;
            };
            if matches!(
                k.to_ascii_lowercase().as_str(),
                "q" | "query" | "ll" | "destination" | "center"
            ) {
                let decoded = v.replace("%2C", ",").replace("%2c", ",").replace('+', " ");
                if let Some(coords) = parse_coord_pair(&decoded) {
                    return Some(coords);
                }
            }
        }
    }
    // 2. Path pattern: /@lat,lon,zoom...
    if let Some(at_idx) = url.find("/@") {
        let after = &url[at_idx + 2..];
        let mut parts = after.split(',');
        if let (Some(lat_s), Some(lon_s)) = (parts.next(), parts.next()) {
            if let Some(coords) = parse_coord_pair_parts(lat_s, lon_s) {
                return Some(coords);
            }
        }
    }
    None
}

fn extract_osm_coords(url: &str) -> Option<(f64, f64)> {
    // 1. Query parameters: mlat=...&mlon=...
    if let Some((_, query_part)) = url.split_once('?') {
        let query = query_part.split('#').next().unwrap_or(query_part);
        let mut mlat: Option<f64> = None;
        let mut mlon: Option<f64> = None;
        for kv in query.split('&') {
            if let Some((k, v)) = kv.split_once('=') {
                if k.eq_ignore_ascii_case("mlat") {
                    mlat = v.parse::<f64>().ok();
                } else if k.eq_ignore_ascii_case("mlon") {
                    mlon = v.parse::<f64>().ok();
                }
            }
        }
        if let (Some(lat), Some(lon)) = (mlat, mlon) {
            if is_valid_coords(lat, lon) {
                return Some((lat, lon));
            }
        }
    }
    // 2. Hash fragment: #map=zoom/lat/lon
    if let Some((_, frag)) = url.split_once("#map=") {
        let clean = frag.split('&').next().unwrap_or(frag);
        let mut parts = clean.split('/');
        let _zoom = parts.next();
        if let (Some(lat_s), Some(lon_s)) = (parts.next(), parts.next()) {
            if let Some(coords) = parse_coord_pair_parts(lat_s, lon_s) {
                return Some(coords);
            }
        }
    }
    None
}

fn parse_coord_pair(raw: &str) -> Option<(f64, f64)> {
    let mut parts = raw.split(',');
    let lat_s = parts.next()?;
    let lon_s = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    parse_coord_pair_parts(lat_s, lon_s)
}

fn parse_coord_pair_parts(lat_raw: &str, lon_raw: &str) -> Option<(f64, f64)> {
    let lat_s = lat_raw.trim().trim_end_matches('°');
    let lon_s = lon_raw.trim().trim_end_matches('°');
    if lat_s.is_empty() || lon_s.is_empty() {
        return None;
    }
    let lat = lat_s.parse::<f64>().ok()?;
    let lon = lon_s.parse::<f64>().ok()?;
    if is_valid_coords(lat, lon) {
        Some((lat, lon))
    } else {
        None
    }
}

fn clean_prefix_label(prefix: &str) -> Option<String> {
    let trimmed = prefix
        .trim()
        .trim_end_matches(['-', '–', '—', ':', '|', '•'])
        .trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Fold Vietnamese diacritics and uppercase letters to lowercase ASCII while tracking
/// the original UTF-8 byte index for each emitted byte in the folded string.
fn fold_vietnamese_with_byte_map(s: &str) -> (String, Vec<usize>) {
    let mut folded = String::with_capacity(s.len());
    let mut byte_map = Vec::with_capacity(s.len() + 1);
    for (byte_idx, ch) in s.char_indices() {
        // Skip Unicode combining diacritical marks (NFD-decomposed Vietnamese text).
        if ('\u{0300}'..='\u{036F}').contains(&ch) {
            continue;
        }
        let ascii = fold_vn_char(ch);
        folded.push(ascii);
        byte_map.push(byte_idx);
    }
    byte_map.push(s.len());
    (folded, byte_map)
}

fn fold_vn_char(c: char) -> char {
    match c {
        'a' | 'A' | 'à' | 'À' | 'á' | 'Á' | 'ả' | 'Ả' | 'ã' | 'Ã' | 'ạ' | 'Ạ' | 'ă' | 'Ă' | 'ằ'
        | 'Ằ' | 'ắ' | 'Ắ' | 'ẳ' | 'Ẳ' | 'ẵ' | 'Ẵ' | 'ặ' | 'Ặ' | 'â' | 'Â' | 'ầ' | 'Ầ' | 'ấ'
        | 'Ấ' | 'ẩ' | 'Ẩ' | 'ẫ' | 'Ẫ' | 'ậ' | 'Ậ' => 'a',
        'd' | 'D' | 'đ' | 'Đ' => 'd',
        'e' | 'E' | 'è' | 'È' | 'é' | 'É' | 'ẻ' | 'Ẻ' | 'ẽ' | 'Ẽ' | 'ẹ' | 'Ẹ' | 'ê' | 'Ê' | 'ề'
        | 'Ề' | 'ế' | 'Ế' | 'ể' | 'Ể' | 'ễ' | 'Ễ' | 'ệ' | 'Ệ' => 'e',
        'i' | 'I' | 'ì' | 'Ì' | 'í' | 'Í' | 'ỉ' | 'Ỉ' | 'ĩ' | 'Ĩ' | 'ị' | 'Ị' => 'i',
        'o' | 'O' | 'ò' | 'Ò' | 'ó' | 'Ó' | 'ỏ' | 'Ỏ' | 'õ' | 'Õ' | 'ọ' | 'Ọ' | 'ô' | 'Ô' | 'ồ'
        | 'Ồ' | 'ố' | 'Ố' | 'ổ' | 'Ổ' | 'ỗ' | 'Ỗ' | 'ộ' | 'Ộ' | 'ơ' | 'Ơ' | 'ờ' | 'Ờ' | 'ớ'
        | 'Ớ' | 'ở' | 'Ở' | 'ỡ' | 'Ỡ' | 'ợ' | 'Ợ' => 'o',
        'u' | 'U' | 'ù' | 'Ù' | 'ú' | 'Ú' | 'ủ' | 'Ủ' | 'ũ' | 'Ũ' | 'ụ' | 'Ụ' | 'ư' | 'Ư' | 'ừ'
        | 'Ừ' | 'ứ' | 'Ứ' | 'ử' | 'Ử' | 'ữ' | 'Ữ' | 'ự' | 'Ự' => 'u',
        'y' | 'Y' | 'ỳ' | 'Ỳ' | 'ý' | 'Ý' | 'ỷ' | 'Ỷ' | 'ỹ' | 'Ỹ' | 'ỵ' | 'Ỵ' => {
            'y'
        }
        other if other.is_ascii() => other.to_ascii_lowercase(),
        _ => ' ',
    }
}

fn pick_f64(obj: &Value, keys: &[&str]) -> Option<f64> {
    for &key in keys {
        if let Some(val) = obj.get(key) {
            let parsed = match val {
                Value::Number(n) => n.as_f64(),
                Value::String(s) => s.trim().parse::<f64>().ok(),
                _ => None,
            };
            if let Some(v) = parsed.filter(|v| v.is_finite()) {
                return Some(v);
            }
        }
    }
    None
}

fn pick_non_empty_str(obj: &Value, keys: &[&str]) -> Option<String> {
    for &key in keys {
        if let Some(s) = obj.get(key).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn pick_http_url(obj: &Value, keys: &[&str]) -> Option<String> {
    pick_non_empty_str(obj, keys).filter(|u| u.starts_with("https://") || u.starts_with("http://"))
}

fn pick_bool(obj: &Value, keys: &[&str]) -> bool {
    for &key in keys {
        if let Some(val) = obj.get(key) {
            match val {
                Value::Bool(b) if *b => return true,
                Value::Number(n) if n.as_i64() == Some(1) => return true,
                Value::String(s) if s.eq_ignore_ascii_case("true") || s == "1" => return true,
                _ => {}
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
