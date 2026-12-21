use std::collections::HashMap;
#[cfg(target_os = "linux")]
use std::path::{Path, PathBuf};
#[cfg(all(target_os = "linux", feature = "volume"))]
use std::process::Command;
#[cfg(target_os = "linux")]
use std::sync::{Mutex, OnceLock};

#[cfg(feature = "volume")]
use serde::Deserialize;

use media_core::is_browser_name;
#[cfg(target_os = "linux")]
use media_core::{
    LoopStatus, PlaybackStatus, PlayerSnapshot, Timeline, TrackMetadata, app_glyph,
    canonical_app_key, now_unix_ms, pretty_app_name,
};

#[cfg(target_os = "linux")]
use crate::dbus::{
    dbus_conn, extract_bool, extract_f64, extract_i64, extract_str, extract_string_array,
};
#[cfg(feature = "volume")]
use crate::volume::resolve_discovered_volume;

#[cfg(feature = "volume")]
#[derive(Debug, Deserialize)]
pub(crate) struct PactlSinkInput {
    pub index: u32,
    #[serde(default)]
    pub corked: bool,
    #[serde(default)]
    pub mute: bool,
    #[serde(default)]
    pub volume: HashMap<String, PactlChannelVolume>,
    #[serde(default)]
    pub properties: HashMap<String, String>,
}

#[cfg(feature = "volume")]
#[derive(Debug, Deserialize)]
pub(crate) struct PactlChannelVolume {
    #[serde(default)]
    pub value_percent: String,
}

#[derive(Debug, Clone)]
pub(crate) struct MprisEntry {
    pub bus_name: String,
    pub base_name: String,
    #[cfg(target_os = "linux")]
    pub status: PlaybackStatus,
    #[cfg(target_os = "linux")]
    pub title: String,
    #[cfg(target_os = "linux")]
    pub artist: String,
    #[cfg(target_os = "linux")]
    pub artists: Vec<String>,
    #[cfg(target_os = "linux")]
    pub album: String,
    #[cfg(target_os = "linux")]
    pub art_url: String,
    #[cfg(target_os = "linux")]
    pub track_id: Option<String>,
    #[cfg(all(target_os = "linux", feature = "volume"))]
    pub volume: Option<u32>,
    #[cfg(target_os = "linux")]
    pub position_us: Option<i64>,
    #[cfg(target_os = "linux")]
    pub length_us: Option<i64>,
    #[cfg(target_os = "linux")]
    pub rate: f64,
    #[cfg(target_os = "linux")]
    pub shuffle: Option<bool>,
    #[cfg(target_os = "linux")]
    pub loop_status: Option<LoopStatus>,
    #[cfg(target_os = "linux")]
    pub can_seek: bool,
}

#[cfg(feature = "volume")]
pub(crate) fn parse_volume_percent(vol_map: &HashMap<String, PactlChannelVolume>) -> u32 {
    let mut sum: u32 = 0;
    let mut count: u32 = 0;
    for ch in vol_map.values() {
        if let Ok(v) = ch.value_percent.trim().trim_end_matches('%').parse::<u32>() {
            sum += v;
            count += 1;
        }
    }
    sum.checked_div(count).unwrap_or(100)
}

#[cfg(all(target_os = "linux", feature = "volume"))]
pub fn fetch_sink_inputs_raw() -> Vec<u32> {
    fetch_sink_inputs().into_iter().map(|s| s.index).collect()
}

#[cfg(all(target_os = "linux", feature = "volume"))]
pub(crate) fn fetch_sink_inputs() -> Vec<PactlSinkInput> {
    let output = Command::new("pactl")
        .args(["-f", "json", "list", "sink-inputs"])
        .output();

    let Ok(output) = output else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    serde_json::from_slice(&output.stdout).unwrap_or_default()
}

#[cfg(target_os = "linux")]
fn icon_cache() -> &'static Mutex<HashMap<String, Option<PathBuf>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<PathBuf>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

#[cfg(target_os = "linux")]
pub fn fetch_mpris_entries_native() -> Vec<String> {
    fetch_mpris_entries()
        .into_iter()
        .map(|e| e.bus_name)
        .collect()
}

#[cfg(target_os = "linux")]
pub(crate) fn fetch_mpris_entries() -> Vec<MprisEntry> {
    use zbus::zvariant::{OwnedValue, Value};

    let Some(conn) = dbus_conn() else {
        return Vec::new();
    };

    let names: Vec<String> = match conn.call_method(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        Some("org.freedesktop.DBus"),
        "ListNames",
        &(),
    ) {
        Ok(reply) => reply.body().deserialize().unwrap_or_default(),
        Err(_) => return Vec::new(),
    };

    let mut entries = Vec::new();
    for bus_name in names
        .into_iter()
        .filter(|n| n.starts_with("org.mpris.MediaPlayer2."))
    {
        let props: HashMap<String, OwnedValue> = match conn.call_method(
            Some(bus_name.as_str()),
            "/org/mpris/MediaPlayer2",
            Some("org.freedesktop.DBus.Properties"),
            "GetAll",
            &("org.mpris.MediaPlayer2.Player",),
        ) {
            Ok(reply) => reply.body().deserialize().unwrap_or_default(),
            Err(_) => continue,
        };

        let status = props
            .get("PlaybackStatus")
            .and_then(|v| extract_str(&Value::from(v.clone())))
            .map(|s| match s.as_str() {
                "Playing" => PlaybackStatus::Playing,
                "Paused" => PlaybackStatus::Paused,
                "Stopped" => PlaybackStatus::Stopped,
                _ => PlaybackStatus::Unknown,
            })
            .unwrap_or(PlaybackStatus::Unknown);

        #[cfg(feature = "volume")]
        let volume = props
            .get("Volume")
            .and_then(|v| extract_f64(&Value::from(v.clone())))
            .filter(|v| v.is_finite() && *v >= 0.0)
            .map(crate::volume::mpris_volume_to_percent);

        let rate = props
            .get("Rate")
            .and_then(|v| extract_f64(&Value::from(v.clone())))
            .filter(|r| r.is_finite() && *r > 0.0)
            .unwrap_or(1.0);

        let shuffle = props
            .get("Shuffle")
            .and_then(|v| extract_bool(&Value::from(v.clone())));

        let loop_status = props
            .get("LoopStatus")
            .and_then(|v| extract_str(&Value::from(v.clone())))
            .and_then(|s| s.parse::<LoopStatus>().ok());

        let can_seek = props
            .get("CanSeek")
            .and_then(|v| extract_bool(&Value::from(v.clone())))
            .unwrap_or(true);

        let mut position_us = props
            .get("Position")
            .and_then(|v| extract_i64(&Value::from(v.clone())));

        if position_us.is_none()
            && let Ok(reply) = conn.call_method(
                Some(bus_name.as_str()),
                "/org/mpris/MediaPlayer2",
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &("org.mpris.MediaPlayer2.Player", "Position"),
            )
            && let Ok(val) = reply.body().deserialize::<OwnedValue>()
        {
            position_us = extract_i64(&Value::from(val));
        }

        let mut title = String::new();
        let mut artists = Vec::new();
        let mut album = String::new();
        let mut art_url = String::new();
        let mut track_id: Option<String> = None;
        let mut length_us: Option<i64> = None;

        if let Some(meta_val) = props.get("Metadata")
            && let Ok(meta_dict) = <HashMap<String, OwnedValue>>::try_from(meta_val.clone())
        {
            if let Some(t) = meta_dict
                .get("xesam:title")
                .and_then(|v| extract_str(&Value::from(v.clone())))
            {
                title = t.trim().to_string();
            }
            if let Some(a_val) = meta_dict.get("xesam:artist") {
                artists = extract_string_array(&Value::from(a_val.clone()))
                    .into_iter()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
            }
            if let Some(alb) = meta_dict
                .get("xesam:album")
                .and_then(|v| extract_str(&Value::from(v.clone())))
            {
                album = alb.trim().to_string();
            }
            if let Some(u) = meta_dict
                .get("mpris:artUrl")
                .and_then(|v| extract_str(&Value::from(v.clone())))
            {
                art_url = u.trim().to_string();
            }
            if let Some(tid) = meta_dict
                .get("mpris:trackid")
                .and_then(|v| extract_str(&Value::from(v.clone())))
                && !tid.is_empty()
            {
                track_id = Some(tid);
            }
            if let Some(len) = meta_dict
                .get("mpris:length")
                .and_then(|v| extract_i64(&Value::from(v.clone())))
                && len > 0
            {
                length_us = Some(len);
            }
        }

        let artist = artists.join(", ");
        let short = bus_name
            .strip_prefix("org.mpris.MediaPlayer2.")
            .unwrap_or(&bus_name);
        let base_name = short.split('.').next().unwrap_or(short).to_lowercase();

        entries.push(MprisEntry {
            bus_name,
            base_name,
            status,
            title,
            artist,
            artists,
            album,
            art_url,
            track_id,
            #[cfg(feature = "volume")]
            volume,
            position_us,
            length_us,
            rate,
            shuffle,
            loop_status,
            can_seek,
        });
    }

    deduplicate_browser_entries(&mut entries);
    entries
}

#[cfg(target_os = "linux")]
fn deduplicate_browser_entries(entries: &mut Vec<MprisEntry>) {
    // Deduplicate browser MPRIS when KDE's plasma-browser-integration duplicates chromium/firefox.
    let has_pbi = entries
        .iter()
        .any(|e| e.base_name == "plasma-browser-integration");
    if has_pbi {
        let pbi_titles: Vec<String> = entries
            .iter()
            .filter(|e| e.base_name == "plasma-browser-integration")
            .map(|e| normalize_title(&e.title))
            .filter(|t| !t.is_empty())
            .collect();

        entries.retain(|e| {
            if is_browser_name(&e.base_name) && e.base_name != "plasma-browser-integration" {
                let norm = normalize_title(&e.title);
                if norm.is_empty() {
                    return true;
                }
                !pbi_titles
                    .iter()
                    .any(|p| p == &norm || norm.contains(p) || p.contains(&norm))
            } else {
                true
            }
        });
    }
}

pub(crate) fn normalize_title(t: &str) -> String {
    t.chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect::<String>()
        .to_lowercase()
        .trim()
        .to_string()
}

#[cfg(feature = "volume")]
pub(crate) fn sink_matches_mpris(sink: &PactlSinkInput, mpris: &MprisEntry) -> bool {
    let app = sink
        .properties
        .get("application.name")
        .map(|s| s.to_lowercase())
        .unwrap_or_default();
    let bin = sink
        .properties
        .get("application.process.binary")
        .map(|s| s.to_lowercase())
        .unwrap_or_default();
    let node = sink
        .properties
        .get("node.name")
        .map(|s| s.to_lowercase())
        .unwrap_or_default();

    let mb = &mpris.base_name;
    let squash = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>();
    let mbs = squash(mb);
    if !mbs.is_empty() && (squash(&app) == mbs || squash(&bin) == mbs) {
        return true;
    }
    // Streams that only carry a short node name (e.g. "Telegram" for "telegramdesktop").
    let nodes = squash(&node);
    if nodes.len() >= 4 && mbs.starts_with(&nodes) {
        return true;
    }
    if app == *mb || bin == *mb || node == *mb {
        return true;
    }
    if !mb.is_empty() && (app.contains(mb) || bin.contains(mb)) {
        return true;
    }
    if mb == "plasma-browser-integration"
        && (is_browser_name(&app) || is_browser_name(&bin) || is_browser_name(&node))
    {
        return true;
    }
    if is_browser_name(mb) && (is_browser_name(&app) || is_browser_name(&bin)) {
        return true;
    }
    false
}

#[cfg(target_os = "linux")]
fn resolve_art_or_icon(art_url: &str, candidates: &[String]) -> Option<PathBuf> {
    if let Some(path_str) = art_url.strip_prefix("file://") {
        let p = PathBuf::from(path_str);
        if p.is_file() {
            return Some(p);
        }
    }

    for candidate in candidates {
        let key = candidate.trim().to_lowercase();
        if key.is_empty() {
            continue;
        }
        if let Some(cached) = icon_cache().lock().ok().and_then(|c| c.get(&key).cloned()) {
            if cached.is_some() {
                return cached;
            }
            continue;
        }
        let found = find_system_icon(&key);
        if let Ok(mut cache) = icon_cache().lock() {
            cache.insert(key, found.clone());
        }
        if found.is_some() {
            return found;
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn find_system_icon(name: &str) -> Option<PathBuf> {
    let aliases: Vec<&str> = match name {
        "spotify" => vec!["spotify-client", "spotify", "com.spotify.Client"],
        "chromium" | "google-chrome" | "chrome" | "plasma-browser-integration" => {
            vec!["google-chrome", "chromium", "chromium-browser", "web-browser"]
        }
        "firefox" => vec!["firefox", "org.mozilla.firefox"],
        "mpv" => vec!["mpv", "io.mpv.Mpv"],
        "vlc" => vec!["vlc", "org.videolan.VLC"],
        "discord" => vec!["discord", "com.discordapp.Discord"],
        other => vec![other],
    };

    let home = std::env::var("HOME").unwrap_or_default();
    let search_dirs = [
        format!("{home}/.local/share/icons/hicolor/128x128/apps"),
        format!("{home}/.local/share/icons/hicolor/64x64/apps"),
        format!("{home}/.local/share/icons/hicolor/48x48/apps"),
        format!("{home}/.local/share/icons/hicolor/scalable/apps"),
        "/usr/share/icons/hicolor/128x128/apps".to_string(),
        "/usr/share/icons/hicolor/64x64/apps".to_string(),
        "/usr/share/icons/hicolor/48x48/apps".to_string(),
        "/usr/share/icons/hicolor/256x256/apps".to_string(),
        "/usr/share/icons/breeze-dark/apps/48".to_string(),
        "/usr/share/icons/breeze/apps/48".to_string(),
        "/usr/share/pixmaps".to_string(),
    ];
    let exts = ["png", "svg", "webp"];

    for alias in aliases {
        for dir in &search_dirs {
            for ext in exts {
                let candidate = Path::new(dir).join(format!("{alias}.{ext}"));
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

#[cfg(target_os = "linux")]
pub fn discover_media() -> Vec<PlayerSnapshot> {
    let mpris_list = fetch_mpris_entries();
    let now_ms = now_unix_ms();

    #[cfg(feature = "volume")]
    let sinks = fetch_sink_inputs();
    #[cfg(feature = "volume")]
    let mut used_sinks = vec![false; sinks.len()];

    let mut items = Vec::new();

    for mpris in &mpris_list {
        #[cfg(feature = "volume")]
        let (sink_id, sink_volume, muted, sink_app_name, sink_icon_name) = {
            let matched_idx = sinks
                .iter()
                .enumerate()
                .find(|(idx, s)| !used_sinks[*idx] && sink_matches_mpris(s, mpris))
                .map(|(idx, _)| idx);

            if let Some(idx) = matched_idx {
                used_sinks[idx] = true;
                let s = &sinks[idx];
                (
                    Some(s.index),
                    Some(parse_volume_percent(&s.volume)),
                    s.mute,
                    s.properties.get("application.name").cloned(),
                    s.properties.get("application.icon_name").cloned(),
                )
            } else {
                (None, None, false, None, None)
            }
        };

        #[cfg(not(feature = "volume"))]
        let (sink_app_name, sink_icon_name): (Option<String>, Option<String>) = (None, None);

        #[cfg(feature = "volume")]
        let volume = Some(resolve_discovered_volume(mpris.volume, sink_volume));

        let raw_app = sink_app_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&mpris.base_name);
        let app_name = pretty_app_name(raw_app);
        let app_key = canonical_app_key(raw_app);
        let icon_glyph = app_glyph(raw_app);

        let mut icon_candidates = Vec::new();
        if let Some(ic) = sink_icon_name {
            icon_candidates.push(ic);
        }
        icon_candidates.push(mpris.base_name.clone());
        if let Some(sa) = sink_app_name {
            icon_candidates.push(sa);
        }
        let icon_path = resolve_art_or_icon(&mpris.art_url, &icon_candidates);

        let timeline = mpris.position_us.map(|pos| {
            Timeline::with_rate_and_timestamp(pos, mpris.length_us, mpris.rate, Some(now_ms))
        });

        items.push(PlayerSnapshot {
            id: format!("mpris:{}", mpris.bus_name),
            app_key,
            app_name,
            backend_id: mpris.bus_name.clone(),
            metadata: TrackMetadata {
                title: mpris.title.clone(),
                artist: mpris.artist.clone(),
                artists: mpris.artists.clone(),
                album: mpris.album.clone(),
                art_url: (!mpris.art_url.is_empty()).then(|| mpris.art_url.clone()),
                track_id: mpris.track_id.clone(),
                length_us: mpris.length_us,
            },
            status: mpris.status,
            timeline,
            shuffle: mpris.shuffle,
            loop_status: mpris.loop_status,
            can_seek: mpris.can_seek,
            icon_path,
            icon_glyph,
            #[cfg(feature = "volume")]
            volume,
            #[cfg(feature = "volume")]
            muted,
            #[cfg(feature = "volume")]
            sink_input_id: sink_id,
        });
    }

    #[cfg(feature = "volume")]
    for (idx, s) in sinks.iter().enumerate() {
        if used_sinks[idx] || mpris_list.iter().any(|m| sink_matches_mpris(s, m)) {
            // Secondary streams of an app that already has an MPRIS entry
            // (e.g. "Playback Stream") are not separate sources.
            continue;
        }
        let raw_app = s
            .properties
            .get("application.name")
            .or_else(|| s.properties.get("application.process.binary"))
            .or_else(|| s.properties.get("node.name"))
            .map(String::as_str)
            .unwrap_or("Audio Stream");
        let app_name = pretty_app_name(raw_app);
        let app_key = canonical_app_key(raw_app);
        let media_name = s
            .properties
            .get("media.name")
            .cloned()
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| app_name.clone());

        let mut icon_candidates = Vec::new();
        if let Some(ic) = s.properties.get("application.icon_name") {
            icon_candidates.push(ic.clone());
        }
        if let Some(bin) = s.properties.get("application.process.binary") {
            icon_candidates.push(bin.clone());
        }
        icon_candidates.push(raw_app.to_string());

        let icon_path = resolve_art_or_icon("", &icon_candidates);
        let status = if s.corked {
            PlaybackStatus::Paused
        } else {
            PlaybackStatus::Playing
        };

        items.push(PlayerSnapshot {
            id: format!("sink:{}", s.index),
            app_key,
            app_name,
            backend_id: String::new(),
            metadata: TrackMetadata {
                title: media_name,
                ..TrackMetadata::default()
            },
            status,
            timeline: None,
            shuffle: None,
            loop_status: None,
            can_seek: false,
            icon_path,
            icon_glyph: app_glyph(raw_app),
            volume: Some(parse_volume_percent(&s.volume)),
            muted: s.mute,
            sink_input_id: Some(s.index),
        });
    }

    items.sort_by(|a, b| {
        a.status
            .sort_rank()
            .cmp(&b.status.sort_rank())
            .then_with(|| a.app_name.cmp(&b.app_name))
            .then_with(|| a.id.cmp(&b.id))
    });

    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_title_strips_punctuation_and_case() {
        assert_eq!(normalize_title("  Hello, World! (Live) "), "hello world live");
    }

    #[cfg(feature = "volume")]
    #[test]
    fn sink_matches_mpris_ignoring_spaces_and_case() {
        let mpris = MprisEntry {
            bus_name: "org.mpris.MediaPlayer2.telegramdesktop".into(),
            base_name: "telegramdesktop".into(),
            #[cfg(target_os = "linux")]
            status: PlaybackStatus::Playing,
            #[cfg(target_os = "linux")]
            title: String::new(),
            #[cfg(target_os = "linux")]
            artist: String::new(),
            #[cfg(target_os = "linux")]
            artists: Vec::new(),
            #[cfg(target_os = "linux")]
            album: String::new(),
            #[cfg(target_os = "linux")]
            art_url: String::new(),
            #[cfg(target_os = "linux")]
            track_id: None,
            #[cfg(target_os = "linux")]
            volume: None,
            #[cfg(target_os = "linux")]
            position_us: None,
            #[cfg(target_os = "linux")]
            length_us: None,
            #[cfg(target_os = "linux")]
            rate: 1.0,
            #[cfg(target_os = "linux")]
            shuffle: None,
            #[cfg(target_os = "linux")]
            loop_status: None,
            #[cfg(target_os = "linux")]
            can_seek: true,
        };
        let sink = PactlSinkInput {
            index: 1,
            corked: false,
            mute: false,
            volume: HashMap::new(),
            properties: HashMap::from([("application.name".into(), "Telegram Desktop".into())]),
        };
        assert!(sink_matches_mpris(&sink, &mpris));

        let node_only = PactlSinkInput {
            properties: HashMap::from([("node.name".into(), "Telegram".into())]),
            ..sink
        };
        assert!(sink_matches_mpris(&node_only, &mpris));
    }
}
