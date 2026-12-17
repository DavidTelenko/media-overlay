use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use zbus::blocking::Connection;
use zbus::zvariant::{OwnedValue, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlaybackStatus {
    Playing,
    Paused,
    Stopped,
    Unknown,
}

impl PlaybackStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Playing => "Playing",
            Self::Paused => "Paused",
            Self::Stopped => "Stopped",
            Self::Unknown => "Active",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaInput {
    pub id: String,
    pub app_key: String,
    pub app_name: String,
    pub title: String,
    pub artist: String,
    pub status: PlaybackStatus,
    pub volume: u32,
    pub muted: bool,
    pub sink_input_id: Option<u32>,
    pub mpris_bus: Option<String>,
    pub position_us: Option<i64>,
    pub length_us: Option<i64>,
    pub icon_path: Option<PathBuf>,
    pub icon_glyph: String,
}

pub fn format_time_us(us: i64) -> String {
    let total_secs = (us.max(0) / 1_000_000) as u64;
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    let secs = total_secs % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{secs:02}")
    } else {
        format!("{mins}:{secs:02}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSource {
    pub id: String,
    pub app_key: String,
    pub app_name: String,
    pub mpris_bus: Option<String>,
    pub sink_input_id: Option<u32>,
    pub last_volume: u32,
    pub muted: bool,
}

impl From<&MediaInput> for SavedSource {
    fn from(m: &MediaInput) -> Self {
        Self {
            id: m.id.clone(),
            app_key: m.app_key.clone(),
            app_name: m.app_name.clone(),
            mpris_bus: m.mpris_bus.clone(),
            sink_input_id: m.sink_input_id,
            last_volume: m.volume,
            muted: m.muted,
        }
    }
}

impl SavedSource {
    pub fn matches_exact(&self, item: &MediaInput) -> bool {
        if self.id == item.id {
            return true;
        }
        if let (Some(a), Some(b)) = (&self.mpris_bus, &item.mpris_bus) {
            return a == b;
        }
        if let (Some(a), Some(b)) = (self.sink_input_id, item.sink_input_id)
            && a == b
        {
            return true;
        }
        false
    }

    /// Resolve this saved source's position in `items`, preferring exact identity matches
    /// (`id`, `mpris_bus`, `sink_input_id`) over `app_key` fallback so distinct sources
    /// sharing an `app_key` (e.g. `plasma-browser-integration` and `chromium`) never collide.
    pub fn find_index(&self, items: &[MediaInput]) -> Option<usize> {
        if let Some(idx) = items.iter().position(|item| self.matches_exact(item)) {
            return Some(idx);
        }
        if !self.app_key.is_empty() {
            return items.iter().position(|item| item.app_key == self.app_key);
        }
        None
    }
}

#[derive(Debug, Deserialize)]
struct PactlSinkInput {
    index: u32,
    #[serde(default)]
    corked: bool,
    #[serde(default)]
    mute: bool,
    #[serde(default)]
    volume: HashMap<String, PactlChannelVolume>,
    #[serde(default)]
    properties: HashMap<String, String>,
}

#[derive(Debug, Deserialize)]
struct PactlChannelVolume {
    #[serde(default)]
    value_percent: String,
}

#[derive(Debug, Clone)]
struct MprisEntry {
    bus_name: String,
    base_name: String,
    status: PlaybackStatus,
    title: String,
    artist: String,
    art_url: String,
    volume: Option<u32>,
    position_us: Option<i64>,
    length_us: Option<i64>,
}

fn dbus_conn() -> Option<&'static Connection> {
    static CONN: OnceLock<Option<Connection>> = OnceLock::new();
    CONN.get_or_init(|| Connection::session().ok()).as_ref()
}

fn icon_cache() -> &'static Mutex<HashMap<String, Option<PathBuf>>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Option<PathBuf>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn parse_volume_percent(vol_map: &HashMap<String, PactlChannelVolume>) -> u32 {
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

pub fn fetch_sink_inputs_raw() -> Vec<u32> {
    fetch_sink_inputs().into_iter().map(|s| s.index).collect()
}

fn fetch_sink_inputs() -> Vec<PactlSinkInput> {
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

fn extract_str(val: &Value<'_>) -> Option<String> {
    match val {
        Value::Str(s) => Some(s.to_string()),
        Value::Value(inner) => extract_str(inner),
        _ => None,
    }
}

fn extract_f64(val: &Value<'_>) -> Option<f64> {
    match val {
        Value::F64(f) => Some(*f),
        Value::Value(inner) => extract_f64(inner),
        _ => None,
    }
}

fn extract_i64(val: &Value<'_>) -> Option<i64> {
    match val {
        Value::I64(n) => Some(*n),
        Value::U64(n) => i64::try_from(*n).ok(),
        Value::I32(n) => Some(*n as i64),
        Value::U32(n) => Some(*n as i64),
        Value::Value(inner) => extract_i64(inner),
        _ => None,
    }
}

fn extract_string_array_joined(val: &Value<'_>) -> Option<String> {
    match val {
        Value::Array(arr) => {
            let parts: Vec<String> = arr.iter().filter_map(extract_str).collect();
            if parts.is_empty() {
                None
            } else {
                Some(parts.join(", "))
            }
        }
        Value::Str(s) => Some(s.to_string()),
        Value::Value(inner) => extract_string_array_joined(inner),
        _ => None,
    }
}

pub fn fetch_mpris_entries_native() -> Vec<String> {
    fetch_mpris_entries()
        .into_iter()
        .map(|e| e.bus_name)
        .collect()
}

fn fetch_mpris_entries() -> Vec<MprisEntry> {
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

        let volume = props
            .get("Volume")
            .and_then(|v| extract_f64(&Value::from(v.clone())))
            .filter(|v| v.is_finite() && *v >= 0.0)
            .map(mpris_volume_to_percent);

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
                && let Ok(val) = reply.body().deserialize::<OwnedValue>() {
                    position_us = extract_i64(&Value::from(val));
                }

        let mut title = String::new();
        let mut artist = String::new();
        let mut art_url = String::new();
        let mut length_us: Option<i64> = None;

        if let Some(meta_val) = props.get("Metadata")
            && let Ok(meta_dict) = <HashMap<String, OwnedValue>>::try_from(meta_val.clone()) {
                if let Some(t) = meta_dict
                    .get("xesam:title")
                    .and_then(|v| extract_str(&Value::from(v.clone())))
                {
                    title = t.trim().to_string();
                }
                if let Some(a) = meta_dict
                    .get("xesam:artist")
                    .and_then(|v| extract_string_array_joined(&Value::from(v.clone())))
                {
                    artist = a.trim().to_string();
                }
                if let Some(u) = meta_dict
                    .get("mpris:artUrl")
                    .and_then(|v| extract_str(&Value::from(v.clone())))
                {
                    art_url = u.trim().to_string();
                }
                if let Some(len) = meta_dict
                    .get("mpris:length")
                    .and_then(|v| extract_i64(&Value::from(v.clone())))
                    && len > 0 {
                        length_us = Some(len);
                    }
            }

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
            art_url,
            volume,
            position_us,
            length_us,
        });
    }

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

    entries
}

fn normalize_title(t: &str) -> String {
    t.chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect::<String>()
        .to_lowercase()
        .trim()
        .to_string()
}

fn is_browser_name(name: &str) -> bool {
    let n = name.to_lowercase();
    n.contains("chrom")
        || n.contains("firefox")
        || n.contains("brave")
        || n.contains("vivaldi")
        || n.contains("zen")
        || n.contains("edge")
        || n.contains("opera")
        || n == "plasma-browser-integration"
}

fn canonical_app_key(raw: &str) -> String {
    let n = raw.to_lowercase();
    if n.contains("spotify") {
        "spotify".into()
    } else if is_browser_name(&n) {
        "browser".into()
    } else if n.contains("mpv") {
        "mpv".into()
    } else if n.contains("vlc") {
        "vlc".into()
    } else if n.contains("discord") || n.contains("vesktop") {
        "discord".into()
    } else {
        n
    }
}

fn sink_matches_mpris(sink: &PactlSinkInput, mpris: &MprisEntry) -> bool {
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

fn pretty_app_name(raw: &str) -> String {
    match raw.to_lowercase().as_str() {
        "spotify" => "Spotify".into(),
        "chromium" | "google-chrome" | "chrome" => "Chrome".into(),
        "plasma-browser-integration" => "Browser".into(),
        "firefox" => "Firefox".into(),
        "zen" | "zen-bin" => "Zen Browser".into(),
        "mpv" => "mpv".into(),
        "vlc" => "VLC".into(),
        "cmus" => "cmus".into(),
        "discord" | "vesktop" => "Discord".into(),
        _ => {
            let mut chars = raw.chars();
            match chars.next() {
                None => "Media".into(),
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
            }
        }
    }
}

fn app_glyph(name: &str) -> String {
    let n = name.to_lowercase();
    if n.contains("spotify") {
        "♫".into()
    } else if is_browser_name(&n) {
        "▶".into()
    } else if n.contains("mpv") || n.contains("vlc") {
        "🎬".into()
    } else if n.contains("discord") {
        "🎧".into()
    } else {
        "♪".into()
    }
}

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

pub fn discover_media() -> Vec<MediaInput> {
    let sinks = fetch_sink_inputs();
    let mpris_list = fetch_mpris_entries();

    let mut used_sinks = vec![false; sinks.len()];
    let mut items = Vec::new();

    for mpris in &mpris_list {
        let matched_idx = sinks
            .iter()
            .enumerate()
            .find(|(idx, s)| !used_sinks[*idx] && sink_matches_mpris(s, mpris))
            .map(|(idx, _)| idx);

        let (sink_id, sink_volume, muted, sink_app_name, sink_icon_name) =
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
            };
        let volume = resolve_discovered_volume(mpris.volume, sink_volume);

        let raw_app = sink_app_name
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&mpris.base_name);
        let app_name = pretty_app_name(raw_app);
        let app_key = canonical_app_key(raw_app);
        let title = if mpris.title.is_empty() {
            app_name.clone()
        } else {
            mpris.title.clone()
        };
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

        items.push(MediaInput {
            id: format!("mpris:{}", mpris.bus_name),
            app_key,
            app_name,
            title,
            artist: mpris.artist.clone(),
            status: mpris.status,
            volume,
            muted,
            sink_input_id: sink_id,
            mpris_bus: Some(mpris.bus_name.clone()),
            position_us: mpris.position_us,
            length_us: mpris.length_us,
            icon_path,
            icon_glyph,
        });
    }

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

        items.push(MediaInput {
            id: format!("sink:{}", s.index),
            app_key,
            app_name,
            title: media_name,
            artist: String::new(),
            status,
            volume: parse_volume_percent(&s.volume),
            muted: s.mute,
            sink_input_id: Some(s.index),
            mpris_bus: None,
            position_us: None,
            length_us: None,
            icon_path,
            icon_glyph: app_glyph(raw_app),
        });
    }

    items.sort_by(|a, b| {
        let rank = |s: PlaybackStatus| match s {
            PlaybackStatus::Playing => 0,
            PlaybackStatus::Paused => 1,
            PlaybackStatus::Unknown => 2,
            PlaybackStatus::Stopped => 3,
        };
        rank(a.status)
            .cmp(&rank(b.status))
            .then_with(|| a.app_name.cmp(&b.app_name))
            .then_with(|| a.id.cmp(&b.id))
    });

    items
}

/// Fast native D-Bus PlayPause (no subprocesses), falling back to sink-input mute toggle.
pub fn toggle_playback_source(source: &SavedSource) -> Result<()> {
    if let Some(bus_name) = &source.mpris_bus
        && let Some(conn) = dbus_conn()
            && conn
                .call_method(
                    Some(bus_name.as_str()),
                    "/org/mpris/MediaPlayer2",
                    Some("org.mpris.MediaPlayer2.Player"),
                    "PlayPause",
                    &(),
                )
                .is_ok()
            {
                return Ok(());
            }

    if let Some(sink_id) = source.sink_input_id {
        Command::new("pactl")
            .args(["set-sink-input-mute", &sink_id.to_string(), "toggle"])
            .status()
            .context("failed to run pactl set-sink-input-mute")?;
    }
    Ok(())
}

/// Fast native D-Bus Next track.
pub fn next_track_source(source: &SavedSource) -> Result<()> {
    if let Some(bus_name) = &source.mpris_bus
        && let Some(conn) = dbus_conn() {
            let _ = conn.call_method(
                Some(bus_name.as_str()),
                "/org/mpris/MediaPlayer2",
                Some("org.mpris.MediaPlayer2.Player"),
                "Next",
                &(),
            );
        }
    Ok(())
}

/// Fast native D-Bus Previous track.
pub fn prev_track_source(source: &SavedSource) -> Result<()> {
    if let Some(bus_name) = &source.mpris_bus
        && let Some(conn) = dbus_conn() {
            let _ = conn.call_method(
                Some(bus_name.as_str()),
                "/org/mpris/MediaPlayer2",
                Some("org.mpris.MediaPlayer2.Player"),
                "Previous",
                &(),
            );
        }
    Ok(())
}

/// Fast native D-Bus relative Seek (offset in seconds, positive = forward, negative = backward).
pub fn seek_source(source: &SavedSource, offset_secs: i64) -> Result<()> {
    if let Some(bus_name) = &source.mpris_bus
        && let Some(conn) = dbus_conn() {
            let offset_us: i64 = offset_secs.saturating_mul(1_000_000);
            let _ = conn.call_method(
                Some(bus_name.as_str()),
                "/org/mpris/MediaPlayer2",
                Some("org.mpris.MediaPlayer2.Player"),
                "Seek",
                &(offset_us,),
            );
        }
    Ok(())
}

fn mpris_volume_to_percent(vol: f64) -> u32 {
    (vol * 100.0).round().clamp(0.0, 150.0) as u32
}

fn resolve_discovered_volume(mpris_volume: Option<u32>, sink_volume: Option<u32>) -> u32 {
    mpris_volume.or(sink_volume).unwrap_or(100)
}

fn apply_volume_delta(current: u32, delta_percent: i32, max_percent: u32) -> u32 {
    (current as i32 + delta_percent).clamp(0, max_percent as i32) as u32
}

trait VolumeBackend {
    fn get_mpris_volume(&self, bus_name: &str) -> Option<u32>;
    fn set_mpris_volume(&self, bus_name: &str, percent: u32) -> Result<()>;
    fn get_sink_volume(&self, sink_id: u32) -> Option<(u32, bool)>;
    fn set_sink_volume(&self, sink_id: u32, percent: u32, unmute: bool) -> Result<()>;
}

struct LiveVolumeBackend;

impl VolumeBackend for LiveVolumeBackend {
    fn get_mpris_volume(&self, bus_name: &str) -> Option<u32> {
        let conn = dbus_conn()?;
        let reply = conn
            .call_method(
                Some(bus_name),
                "/org/mpris/MediaPlayer2",
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &("org.mpris.MediaPlayer2.Player", "Volume"),
            )
            .ok()?;
        let val: OwnedValue = reply.body().deserialize().ok()?;
        let vol = extract_f64(&Value::from(val))?;
        if !vol.is_finite() || vol < 0.0 {
            return None;
        }
        Some(mpris_volume_to_percent(vol))
    }

    fn set_mpris_volume(&self, bus_name: &str, percent: u32) -> Result<()> {
        let conn = dbus_conn().context("D-Bus session connection unavailable")?;
        let vol_f64 = (percent.min(100) as f64) / 100.0;
        conn.call_method(
            Some(bus_name),
            "/org/mpris/MediaPlayer2",
            Some("org.freedesktop.DBus.Properties"),
            "Set",
            &(
                "org.mpris.MediaPlayer2.Player",
                "Volume",
                Value::F64(vol_f64),
            ),
        )
        .context("failed to set MPRIS Volume property")?;
        Ok(())
    }

    fn get_sink_volume(&self, sink_id: u32) -> Option<(u32, bool)> {
        fetch_sink_inputs()
            .into_iter()
            .find(|s| s.index == sink_id)
            .map(|s| (parse_volume_percent(&s.volume), s.mute))
    }

    fn set_sink_volume(&self, sink_id: u32, percent: u32, unmute: bool) -> Result<()> {
        if unmute {
            let _ = Command::new("pactl")
                .args(["set-sink-input-mute", &sink_id.to_string(), "0"])
                .status();
        }
        let status = Command::new("pactl")
            .args([
                "set-sink-input-volume",
                &sink_id.to_string(),
                &format!("{percent}%"),
            ])
            .status()
            .context("failed to run pactl set-sink-input-volume")?;
        if !status.success() {
            anyhow::bail!("pactl set-sink-input-volume exited with status {status}");
        }
        Ok(())
    }
}

fn adjust_volume_with_backend(
    source: &mut SavedSource,
    delta_percent: i32,
    backend: &impl VolumeBackend,
) -> Result<u32> {
    if let Some(bus_name) = &source.mpris_bus
        && let Some(live_vol) = backend.get_mpris_volume(bus_name)
    {
        let target = apply_volume_delta(live_vol, delta_percent, 100);
        if backend.set_mpris_volume(bus_name, target).is_ok() {
            source.last_volume = target;
            return Ok(target);
        }
    }

    if let Some(sink_id) = source.sink_input_id {
        let (current, muted) = backend
            .get_sink_volume(sink_id)
            .unwrap_or((source.last_volume, source.muted));
        let target = apply_volume_delta(current, delta_percent, 150);
        let unmute = delta_percent > 0 && muted;
        backend.set_sink_volume(sink_id, target, unmute)?;
        source.last_volume = target;
        source.muted = if unmute { false } else { muted };
        return Ok(target);
    }

    anyhow::bail!("no controllable volume backend for {}", source.app_name)
}

/// Adjust volume for the saved source. Prefers native D-Bus MPRIS volume when supported,
/// reading live volume before applying the delta, and falls back to pactl sink-input volume.
pub fn adjust_volume_source(source: &mut SavedSource, delta_percent: i32) -> Result<u32> {
    adjust_volume_with_backend(source, delta_percent, &LiveVolumeBackend)
}

fn format_source_notification(item: &MediaInput) -> (String, String, String) {
    let summary = item.app_name.clone();
    let body = if !item.title.is_empty() && item.title != item.app_name {
        if item.artist.is_empty() {
            item.title.clone()
        } else {
            format!("{} · {}", item.title, item.artist)
        }
    } else {
        item.status.label().to_string()
    };
    let icon = item
        .icon_path
        .as_ref()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "media-overlay".to_string());
    (summary, body, icon)
}

trait NotificationBackend {
    fn close(&self, id: u32);
    fn notify(&self, summary: &str, body: &str, icon: &str) -> Option<u32>;
}

struct LiveNotificationBackend<'a>(&'a Connection);

impl NotificationBackend for LiveNotificationBackend<'_> {
    fn close(&self, id: u32) {
        let _ = self.0.call_method(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            Some("org.freedesktop.Notifications"),
            "CloseNotification",
            &(id,),
        );
    }

    fn notify(&self, summary: &str, body: &str, icon: &str) -> Option<u32> {
        let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
        hints.insert("transient", Value::Bool(true));
        hints.insert("urgency", Value::U8(0));
        hints.insert("desktop-entry", Value::Str("media-overlay".into()));

        let reply = self
            .0
            .call_method(
                Some("org.freedesktop.Notifications"),
                "/org/freedesktop/Notifications",
                Some("org.freedesktop.Notifications"),
                "Notify",
                &(
                    "Media Overlay",
                    0_u32,
                    icon,
                    summary,
                    body,
                    Vec::<&str>::new(),
                    hints,
                    1500_i32,
                ),
            )
            .ok()?;
        reply.body().deserialize::<u32>().ok()
    }
}

fn send_source_notification_with_backend(
    item: &MediaInput,
    last_id: &mut u32,
    backend: &dyn NotificationBackend,
) {
    if *last_id != 0 {
        backend.close(*last_id);
        *last_id = 0;
    }
    let (summary, body, icon) = format_source_notification(item);
    if let Some(id) = backend.notify(&summary, &body, &icon) {
        *last_id = id;
    }
}

/// Show a transient desktop notification for the newly selected media source.
/// Closes the prior notification and sends a fresh one (replaces_id = 0) so KDE Plasma
/// always displays it with a fresh timeout instead of dropping expired replaces_id values.
pub fn notify_source_selected(item: &MediaInput) {
    static LAST_ID: OnceLock<Mutex<u32>> = OnceLock::new();

    let Some(conn) = dbus_conn() else {
        return;
    };
    let Ok(mut last_id) = LAST_ID.get_or_init(|| Mutex::new(0)).lock() else {
        return;
    };
    send_source_notification_with_backend(item, &mut last_id, &LiveNotificationBackend(conn));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct FakeVolumeBackend {
        mpris_volume: RefCell<Option<u32>>,
        mpris_set_fails: bool,
        sink_volume: RefCell<Option<(u32, bool)>>,
        sink_set_fails: bool,
        calls: RefCell<Vec<String>>,
    }

    impl FakeVolumeBackend {
        fn new(mpris: Option<u32>, sink: Option<(u32, bool)>) -> Self {
            Self {
                mpris_volume: RefCell::new(mpris),
                mpris_set_fails: false,
                sink_volume: RefCell::new(sink),
                sink_set_fails: false,
                calls: RefCell::new(Vec::new()),
            }
        }
    }

    impl VolumeBackend for FakeVolumeBackend {
        fn get_mpris_volume(&self, bus_name: &str) -> Option<u32> {
            self.calls.borrow_mut().push(format!("mpris_get:{bus_name}"));
            *self.mpris_volume.borrow()
        }

        fn set_mpris_volume(&self, bus_name: &str, percent: u32) -> Result<()> {
            self.calls
                .borrow_mut()
                .push(format!("mpris_set:{bus_name}:{percent}"));
            if self.mpris_set_fails {
                anyhow::bail!("mpris set unsupported");
            }
            *self.mpris_volume.borrow_mut() = Some(percent);
            Ok(())
        }

        fn get_sink_volume(&self, sink_id: u32) -> Option<(u32, bool)> {
            self.calls.borrow_mut().push(format!("sink_get:{sink_id}"));
            *self.sink_volume.borrow()
        }

        fn set_sink_volume(&self, sink_id: u32, percent: u32, unmute: bool) -> Result<()> {
            self.calls
                .borrow_mut()
                .push(format!("sink_set:{sink_id}:{percent}:{unmute}"));
            if self.sink_set_fails {
                anyhow::bail!("sink set failed");
            }
            *self.sink_volume.borrow_mut() = Some((percent, false));
            Ok(())
        }
    }

    fn sample_source(mpris_bus: Option<&str>, sink_id: Option<u32>, last_volume: u32) -> SavedSource {
        SavedSource {
            id: "mpris:org.mpris.MediaPlayer2.spotify".into(),
            app_key: "spotify".into(),
            app_name: "Spotify".into(),
            mpris_bus: mpris_bus.map(str::to_string),
            sink_input_id: sink_id,
            last_volume,
            muted: false,
        }
    }

    #[test]
    fn prefers_native_mpris_and_reads_live_volume_before_delta() {
        // Simulates user changing Spotify volume in-app to 35% while cached last_volume was 80%
        // and PipeWire sink-input is still at 100%.
        let mut source = sample_source(Some("org.mpris.MediaPlayer2.spotify"), Some(42), 80);
        let backend = FakeVolumeBackend::new(Some(35), Some((100, false)));

        let new_vol = adjust_volume_with_backend(&mut source, 5, &backend).unwrap();
        assert_eq!(new_vol, 40);
        assert_eq!(source.last_volume, 40);
        assert_eq!(*backend.mpris_volume.borrow(), Some(40));
        assert_eq!(*backend.sink_volume.borrow(), Some((100, false)));
        assert_eq!(
            *backend.calls.borrow(),
            vec![
                "mpris_get:org.mpris.MediaPlayer2.spotify",
                "mpris_set:org.mpris.MediaPlayer2.spotify:40",
            ]
        );
    }

    #[test]
    fn falls_back_to_sink_when_mpris_volume_is_absent() {
        let mut source = sample_source(Some("org.mpris.MediaPlayer2.chromium.instance1"), Some(7), 90);
        let backend = FakeVolumeBackend::new(None, Some((60, false)));

        let new_vol = adjust_volume_with_backend(&mut source, 5, &backend).unwrap();
        assert_eq!(new_vol, 65);
        assert_eq!(source.last_volume, 65);
        assert_eq!(*backend.sink_volume.borrow(), Some((65, false)));
    }

    #[test]
    fn falls_back_to_sink_when_mpris_set_fails() {
        let mut source = sample_source(Some("org.mpris.MediaPlayer2.firefox.instance1"), Some(9), 50);
        let mut backend = FakeVolumeBackend::new(Some(100), Some((45, true)));
        backend.mpris_set_fails = true;

        let new_vol = adjust_volume_with_backend(&mut source, 5, &backend).unwrap();
        assert_eq!(new_vol, 50);
        assert_eq!(source.last_volume, 50);
        assert!(!source.muted);
        assert_eq!(
            *backend.calls.borrow(),
            vec![
                "mpris_get:org.mpris.MediaPlayer2.firefox.instance1",
                "mpris_set:org.mpris.MediaPlayer2.firefox.instance1:100",
                "sink_get:9",
                "sink_set:9:50:true",
            ]
        );
    }

    #[test]
    fn clamps_mpris_at_100_and_sink_at_150() {
        let mut mpris_source = sample_source(Some("org.mpris.MediaPlayer2.spotify"), Some(1), 98);
        let mpris_backend = FakeVolumeBackend::new(Some(98), Some((100, false)));
        assert_eq!(
            adjust_volume_with_backend(&mut mpris_source, 5, &mpris_backend).unwrap(),
            100
        );

        let mut sink_source = sample_source(None, Some(1), 148);
        let sink_backend = FakeVolumeBackend::new(None, Some((148, false)));
        assert_eq!(
            adjust_volume_with_backend(&mut sink_source, 5, &sink_backend).unwrap(),
            150
        );
    }

    #[test]
    fn sink_matches_mpris_ignoring_spaces_and_case() {
        let mpris = MprisEntry {
            bus_name: "org.mpris.MediaPlayer2.telegramdesktop".into(),
            base_name: "telegramdesktop".into(),
            status: PlaybackStatus::Playing,
            title: String::new(),
            artist: String::new(),
            art_url: String::new(),
            volume: None,
            position_us: None,
            length_us: None,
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

    #[test]
    fn discovered_volume_prefers_mpris_over_sink() {
        assert_eq!(resolve_discovered_volume(Some(42), Some(100)), 42);
        assert_eq!(resolve_discovered_volume(None, Some(65)), 65);
        assert_eq!(resolve_discovered_volume(None, None), 100);
    }

    #[test]
    fn formats_source_notification_with_track_artist_and_icon_fallbacks() {
        let base = MediaInput {
            id: "mpris:spotify".into(),
            app_key: "spotify".into(),
            app_name: "Spotify".into(),
            title: "Time".into(),
            artist: "Pink Floyd".into(),
            status: PlaybackStatus::Playing,
            volume: 100,
            muted: false,
            sink_input_id: None,
            mpris_bus: Some("org.mpris.MediaPlayer2.spotify".into()),
            position_us: None,
            length_us: None,
            icon_path: Some(PathBuf::from("/tmp/spotify.png")),
            icon_glyph: "♫".into(),
        };

        assert_eq!(
            format_source_notification(&base),
            (
                "Spotify".into(),
                "Time · Pink Floyd".into(),
                "/tmp/spotify.png".into()
            )
        );

        let no_artist = MediaInput {
            artist: String::new(),
            icon_path: None,
            ..base.clone()
        };
        assert_eq!(
            format_source_notification(&no_artist),
            ("Spotify".into(), "Time".into(), "media-overlay".into())
        );

        let same_title = MediaInput {
            title: "Spotify".into(),
            artist: String::new(),
            status: PlaybackStatus::Paused,
            icon_path: None,
            ..base
        };
        assert_eq!(
            format_source_notification(&same_title),
            ("Spotify".into(), "Paused".into(), "media-overlay".into())
        );
    }

    #[test]
    fn source_notification_closes_previous_and_sends_fresh_notify() {
        struct FakeNotifyBackend {
            next_id: RefCell<u32>,
            calls: RefCell<Vec<String>>,
        }
        impl NotificationBackend for FakeNotifyBackend {
            fn close(&self, id: u32) {
                self.calls.borrow_mut().push(format!("close:{id}"));
            }
            fn notify(&self, summary: &str, body: &str, _icon: &str) -> Option<u32> {
                let mut id = self.next_id.borrow_mut();
                *id += 1;
                self.calls
                    .borrow_mut()
                    .push(format!("notify:{summary}:{body}->{}", *id));
                Some(*id)
            }
        }

        let backend = FakeNotifyBackend {
            next_id: RefCell::new(10),
            calls: RefCell::new(Vec::new()),
        };
        let item = MediaInput {
            id: "mpris:spotify".into(),
            app_key: "spotify".into(),
            app_name: "Spotify".into(),
            title: "Time".into(),
            artist: String::new(),
            status: PlaybackStatus::Playing,
            volume: 100,
            muted: false,
            sink_input_id: None,
            mpris_bus: None,
            position_us: None,
            length_us: None,
            icon_path: None,
            icon_glyph: "♫".into(),
        };

        let mut last_id = 0;
        send_source_notification_with_backend(&item, &mut last_id, &backend);
        assert_eq!(last_id, 11);
        send_source_notification_with_backend(&item, &mut last_id, &backend);
        assert_eq!(last_id, 12);
        send_source_notification_with_backend(&item, &mut last_id, &backend);
        assert_eq!(last_id, 13);

        assert_eq!(
            *backend.calls.borrow(),
            vec![
                "notify:Spotify:Time->11",
                "close:11",
                "notify:Spotify:Time->12",
                "close:12",
                "notify:Spotify:Time->13",
            ]
        );
    }

    #[test]
    fn saved_source_find_index_prefers_exact_identity_over_app_key_fallback() {
        let browser_pbi = MediaInput {
            id: "mpris:org.mpris.MediaPlayer2.plasma-browser-integration".into(),
            app_key: "browser".into(),
            app_name: "Browser".into(),
            title: "Tab A".into(),
            artist: String::new(),
            status: PlaybackStatus::Paused,
            volume: 100,
            muted: false,
            sink_input_id: None,
            mpris_bus: Some("org.mpris.MediaPlayer2.plasma-browser-integration".into()),
            position_us: None,
            length_us: None,
            icon_path: None,
            icon_glyph: "▶".into(),
        };
        let chrome = MediaInput {
            id: "mpris:org.mpris.MediaPlayer2.chromium.instance279484".into(),
            app_key: "browser".into(),
            app_name: "Chrome".into(),
            title: "Tab B".into(),
            artist: String::new(),
            status: PlaybackStatus::Paused,
            volume: 100,
            muted: false,
            sink_input_id: None,
            mpris_bus: Some("org.mpris.MediaPlayer2.chromium.instance279484".into()),
            position_us: None,
            length_us: None,
            icon_path: None,
            icon_glyph: "▶".into(),
        };
        let sink_a = MediaInput {
            id: "sink:10".into(),
            app_key: "browser".into(),
            app_name: "Chrome".into(),
            title: "Audio 1".into(),
            artist: String::new(),
            status: PlaybackStatus::Playing,
            volume: 100,
            muted: false,
            sink_input_id: Some(10),
            mpris_bus: None,
            position_us: None,
            length_us: None,
            icon_path: None,
            icon_glyph: "▶".into(),
        };
        let sink_b = MediaInput {
            id: "sink:20".into(),
            sink_input_id: Some(20),
            title: "Audio 2".into(),
            ..sink_a.clone()
        };

        let items = vec![browser_pbi.clone(), chrome.clone(), sink_a.clone(), sink_b.clone()];
        assert_eq!(SavedSource::from(&browser_pbi).find_index(&items), Some(0));
        assert_eq!(SavedSource::from(&chrome).find_index(&items), Some(1));
        assert_eq!(SavedSource::from(&sink_a).find_index(&items), Some(2));
        assert_eq!(SavedSource::from(&sink_b).find_index(&items), Some(3));

        // When exact identity is gone (e.g. restarted browser with new PID), falls back to app_key.
        let restarted_chrome = SavedSource {
            id: "mpris:org.mpris.MediaPlayer2.chromium.instance999999".into(),
            app_key: "browser".into(),
            app_name: "Chrome".into(),
            mpris_bus: Some("org.mpris.MediaPlayer2.chromium.instance999999".into()),
            sink_input_id: None,
            last_volume: 100,
            muted: false,
        };
        assert_eq!(restarted_chrome.find_index(&items), Some(0));
    }
}
