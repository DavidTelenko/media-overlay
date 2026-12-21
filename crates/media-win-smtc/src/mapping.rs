use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;

use media_core::{LoopStatus, PlaybackStatus, canonical_app_key, pretty_app_name};

/// 100-nanosecond intervals between 1601-01-01 (Windows FILETIME epoch) and 1970-01-01 (Unix epoch).
const WINDOWS_TO_UNIX_EPOCH_TICKS: i64 = 116_444_736_000_000_000;

/// Converts Windows `TimeSpan.Duration` (100ns ticks) to microseconds.
pub fn ticks_to_us(ticks_100ns: i64) -> i64 {
    ticks_100ns / 10
}

/// Converts microseconds to Windows `TimeSpan.Duration` (100ns ticks).
pub fn us_to_ticks(us: i64) -> i64 {
    us.saturating_mul(10)
}

/// Converts a WinRT `DateTime.UniversalTime` (100ns ticks since 1601-01-01 UTC)
/// to Unix epoch milliseconds.
pub fn winrt_datetime_to_unix_ms(universal_time: i64) -> Option<u64> {
    if universal_time <= WINDOWS_TO_UNIX_EPOCH_TICKS {
        return None;
    }
    let unix_ticks = universal_time - WINDOWS_TO_UNIX_EPOCH_TICKS;
    u64::try_from(unix_ticks / 10_000).ok()
}

/// Maps `GlobalSystemMediaTransportControlsSessionPlaybackStatus` raw i32 to `PlaybackStatus`.
pub fn playback_status_from_raw(raw: i32) -> PlaybackStatus {
    match raw {
        4 => PlaybackStatus::Playing,
        5 => PlaybackStatus::Paused,
        3 | 0 => PlaybackStatus::Stopped,
        _ => PlaybackStatus::Unknown,
    }
}

/// Maps `MediaPlaybackAutoRepeatMode` raw i32 to `LoopStatus`.
pub fn loop_status_from_raw(raw: i32) -> LoopStatus {
    match raw {
        1 => LoopStatus::Track,
        2 => LoopStatus::Playlist,
        _ => LoopStatus::None,
    }
}

/// Maps `LoopStatus` to `MediaPlaybackAutoRepeatMode` raw i32.
pub fn loop_status_to_raw(status: LoopStatus) -> i32 {
    match status {
        LoopStatus::None => 0,
        LoopStatus::Track => 1,
        LoopStatus::Playlist => 2,
    }
}

/// Normalizes a Windows `SourceAppUserModelId` (AUMID) into `(app_key, display_name)`.
///
/// Examples:
/// - `"SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"` -> `("spotify", "Spotify")`
/// - `"Chrome"` / `"chrome.exe"` -> `("browser", "Chrome")`
/// - `"MSEdge"` / `"msedge.exe"` -> `("browser", "Edge")`
/// - `"C:\\Program Files\\VideoLAN\\VLC\\vlc.exe"` -> `("vlc", "VLC")`
pub fn normalize_aumid(aumid: &str) -> (String, String) {
    let trimmed = aumid.trim();
    if trimmed.is_empty() {
        return ("media".into(), "Media".into());
    }

    // Store AUMID format: PackageFamilyName!AppId -> prefer trailing AppId if readable,
    // otherwise fall back to the prefix before '_'.
    let candidate = if let Some((_, app_id)) = trimmed.rsplit_once('!') {
        let app_id = app_id.trim();
        if !app_id.is_empty() && !app_id.eq_ignore_ascii_case("app") {
            app_id
        } else {
            trimmed.split('_').next().unwrap_or(trimmed)
        }
    } else {
        trimmed
    };

    // Strip directory paths if the AUMID is an executable path.
    let base = candidate
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(candidate);

    // Strip `.exe` suffix (case-insensitive).
    let stem = if base.len() > 4 && base[base.len() - 4..].eq_ignore_ascii_case(".exe") {
        &base[..base.len() - 4]
    } else {
        base
    };

    let lower = stem.to_ascii_lowercase();
    let app_key = canonical_app_key(&lower);
    let app_name = if lower.contains("spotify") {
        "Spotify".into()
    } else if lower.contains("msedge") {
        "Edge".into()
    } else if lower.contains("chrome") {
        "Chrome".into()
    } else if lower.contains("firefox") {
        "Firefox".into()
    } else if lower.contains("brave") {
        "Brave".into()
    } else {
        pretty_app_name(stem)
    };

    (app_key, app_name)
}

/// Computes a deterministic temp cache path for a session thumbnail payload.
pub fn thumbnail_cache_path(aumid: &str, bytes: &[u8]) -> PathBuf {
    let mut hasher = DefaultHasher::new();
    aumid.hash(&mut hasher);
    bytes.hash(&mut hasher);
    let hash = hasher.finish();
    let ext = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "png"
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        "jpg"
    } else if bytes.starts_with(b"RIFF") && bytes.len() >= 12 && &bytes[8..12] == b"WEBP" {
        "webp"
    } else {
        "bin"
    };
    std::env::temp_dir()
        .join("media-ctl-thumbs")
        .join(format!("{hash:016x}.{ext}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_store_and_desktop_aumids() {
        assert_eq!(
            normalize_aumid("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"),
            ("spotify".into(), "Spotify".into())
        );
        assert_eq!(
            normalize_aumid("chrome.exe"),
            ("browser".into(), "Chrome".into())
        );
        assert_eq!(
            normalize_aumid("C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe"),
            ("browser".into(), "Edge".into())
        );
        assert_eq!(
            normalize_aumid("C:\\Program Files\\VideoLAN\\VLC\\vlc.exe"),
            ("vlc".into(), "VLC".into())
        );
        assert_eq!(
            normalize_aumid("AppleInc.AppleMusicWin_nzyj5cx40ttqa!App"),
            (
                "appleinc.applemusicwin".into(),
                "AppleInc.AppleMusicWin".into()
            )
        );
    }

    #[test]
    fn converts_ticks_and_winrt_datetimes() {
        assert_eq!(ticks_to_us(15_000_000), 1_500_000);
        assert_eq!(us_to_ticks(1_500_000), 15_000_000);

        // 2025-01-01T00:00:00Z = 1735689600 seconds since Unix epoch
        let unix_ms: u64 = 1_735_689_600_000;
        let winrt_ticks = WINDOWS_TO_UNIX_EPOCH_TICKS + (unix_ms as i64) * 10_000;
        assert_eq!(winrt_datetime_to_unix_ms(winrt_ticks), Some(unix_ms));
        assert_eq!(winrt_datetime_to_unix_ms(0), None);
    }

    #[test]
    fn maps_smtc_status_and_repeat_modes() {
        assert_eq!(playback_status_from_raw(4), PlaybackStatus::Playing);
        assert_eq!(playback_status_from_raw(5), PlaybackStatus::Paused);
        assert_eq!(playback_status_from_raw(3), PlaybackStatus::Stopped);
        assert_eq!(playback_status_from_raw(2), PlaybackStatus::Unknown);

        assert_eq!(loop_status_from_raw(0), LoopStatus::None);
        assert_eq!(loop_status_from_raw(1), LoopStatus::Track);
        assert_eq!(loop_status_from_raw(2), LoopStatus::Playlist);
        assert_eq!(loop_status_to_raw(LoopStatus::Playlist), 2);
    }

    #[test]
    fn detects_thumbnail_extensions() {
        let png = thumbnail_cache_path("spotify", b"\x89PNG\r\n\x1a\nrest");
        assert_eq!(png.extension().and_then(|e| e.to_str()), Some("png"));
        let jpg = thumbnail_cache_path("spotify", b"\xff\xd8\xff\xe0rest");
        assert_eq!(jpg.extension().and_then(|e| e.to_str()), Some("jpg"));
    }
}
