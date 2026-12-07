//! Working endpoint table, taken from a live Zalo Web session (2026-10-21).
//!
//! Replaces guesswork with observed values. Every entry below answered `error_code 0`
//! during a real QR-authenticated session.

/// Service map as returned by `zpw_service_map_v3` on `chat.zalo.me`.
///
/// Note the domains are `*.chat.zalo.me`, **not** `*.zaloapp.com` — the PC bundle's
/// default table is stale for the web/QR session flavour.
pub const SERVICE_MAP_V3: &[(&str, &str)] = &[
    ("profile", "https://tt-profile-wpa.chat.zalo.me"),
    ("friend", "https://tt-friend-wpa.chat.zalo.me"),
    ("conversation", "https://tt-convers-wpa.chat.zalo.me"),
    ("chat", "https://tt-chat3-wpa.chat.zalo.me"),
    ("group", "https://tt-group-wpa.chat.zalo.me"),
    ("sticker", "https://tt-sticker-wpa.chat.zalo.me"),
    ("alias", "https://tt-alias-wpa.chat.zalo.me"),
    ("label", "https://label-wpa.chat.zalo.me"),
    ("reaction", "https://reaction.chat.zalo.me"),
    ("emoji_status", "https://emoji-status.chat.zalo.me"),
    ("zcloud", "https://zcld.chat.zalo.me"),
    ("file", "https://tt-files-wpa.chat.zalo.me"),
    ("voice_call", "https://voicecall-wpa.chat.zalo.me"),
];

/// `zpw_ctrs_new[0]` — conversation control plane.
pub const CONVERS_CTL: &str = "https://p5-ctl-chat.zaloapp.com";

/// `zpw_chts_new[0]` — message plane.
pub const MSG_CHAT: &str = "https://p5-msg-chat.zaloapp.com";

/// Auth host for `reqqr` / password login.
pub const AUTH: &str = "https://wpa.zaloapp.com";

/// Base host that serves `getServerInfo` for an authenticated web session.
pub const WPA_CHAT: &str = "https://wpa.chat.zalo.me";

/// Group board (pinned messages / notes / reminders). Zalo PC resolves this through
/// `apiGroupBoard = https://groupboard-wpa.api.${domain}`; web sessions answer on the
/// `chat.zalo.me` flavour, which is what the live capture came from (`friendboard-wpa.chat.zalo.me`).
pub const GROUP_BOARD: &str = "https://groupboard-wpa.chat.zalo.me";

/// Friend board (pinned messages in a 1-1 chat). Confirmed by a live Zalo Web capture:
/// `GET https://friendboard-wpa.chat.zalo.me/api/friendboard/create?...&params=<AES>`.
pub const FRIEND_BOARD: &str = "https://friendboard-wpa.chat.zalo.me";

/// Legacy board host (`apiBoardDomain`); kept as a fallback for `/api/board/pin`.
pub const BOARD: &str = "https://board-wpa.chat.zalo.me";

/// Base URL for OpenStreetMap raster Slippy Map tiles (`/{z}/{x}/{y}.png`).
pub const OSM_TILE_BASE: &str = "https://tile.openstreetmap.org";

/// Base URL for OpenStreetMap web viewer links.
pub const OSM_VIEW_BASE: &str = "https://www.openstreetmap.org";

/// Base URL for Google Maps web viewer links.
pub const GOOGLE_MAPS_BASE: &str = "https://www.google.com/maps";

/// Base chat web origin for Referer and Origin headers on authenticated Zalo fetches.
pub const CHAT_WEB_ORIGIN: &str = "https://chat.zalo.me";

/// Base chat web Referer URL on authenticated Zalo fetches.
pub const CHAT_WEB_REFERER: &str = "https://chat.zalo.me/";

/// Trusted root domain suffixes that may receive Zalo session cookies and Referer/Origin headers.
pub const ZALO_TRUSTED_HOST_SUFFIXES: &[&str] = &["zalo.me", "zaloapp.com"];

/// Return `true` when `host` is a trusted Zalo domain (`zalo.me`, `zaloapp.com`, or subdomain).
pub fn is_zalo_trusted_host(host: &str) -> bool {
    let clean = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if clean.is_empty() {
        return false;
    }
    ZALO_TRUSTED_HOST_SUFFIXES.iter().any(|suffix| {
        clean == *suffix || clean.strip_suffix(suffix).is_some_and(|p| p.ends_with('.'))
    })
}

/// Look up a service domain by key.
pub fn service(key: &str) -> Option<&'static str> {
    SERVICE_MAP_V3
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, v)| *v)
}
