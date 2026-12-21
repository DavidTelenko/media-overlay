use serde::{Deserialize, Serialize};

use crate::model::PlayerSnapshot;

/// Canonical identifier for a media player across platforms.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PlayerId {
    pub raw: String,
    pub app_key: String,
    pub instance: String,
}

impl PlayerId {
    pub fn from_snapshot(snap: &PlayerSnapshot) -> Self {
        Self {
            raw: snap.id.clone(),
            app_key: snap.app_key.clone(),
            instance: snap.player_instance().to_string(),
        }
    }

    /// Checks whether this player matches a `playerctl`-style filter pattern
    /// (`%any`, exact ID, instance prefix, base player name, or `app_key`).
    pub fn matches_pattern(&self, pattern: &str) -> bool {
        let p = pattern.trim();
        if p.is_empty() {
            return false;
        }
        if p == "%any" || p == "*" {
            return true;
        }
        let pl = p.to_ascii_lowercase();
        let raw_l = self.raw.to_ascii_lowercase();
        let inst_l = self.instance.to_ascii_lowercase();
        let base_l = inst_l.split('.').next().unwrap_or(&inst_l);
        let key_l = self.app_key.to_ascii_lowercase();

        raw_l == pl
            || inst_l == pl
            || base_l == pl
            || key_l == pl
            || inst_l.starts_with(&format!("{pl}."))
            || wildcard_match(&pl, &inst_l)
            || wildcard_match(&pl, &key_l)
    }
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    if !pattern.contains('*') {
        return false;
    }
    let parts: Vec<&str> = pattern.split('*').collect();
    let mut rest = text;
    for (idx, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if idx == 0 {
            if let Some(after) = rest.strip_prefix(part) {
                rest = after;
            } else {
                return false;
            }
        } else if idx == parts.len() - 1 {
            return rest.ends_with(part);
        } else if let Some(pos) = rest.find(part) {
            rest = &rest[pos + part.len()..];
        } else {
            return false;
        }
    }
    true
}

/// `playerctl`-compatible player selection criteria (`--player`, `--ignore-player`, `--all-players`).
#[derive(Debug, Clone, Default)]
pub struct PlayerSelector {
    pub include: Vec<String>,
    pub ignore: Vec<String>,
    pub all_players: bool,
}

impl PlayerSelector {
    pub fn from_cli(
        players: Option<&str>,
        ignore: Option<&str>,
        all_players: bool,
    ) -> Self {
        let split_csv = |s: &str| -> Vec<String> {
            s.split(',')
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(ToOwned::to_owned)
                .collect()
        };
        Self {
            include: players.map(split_csv).unwrap_or_default(),
            ignore: ignore.map(split_csv).unwrap_or_default(),
            all_players,
        }
    }

    /// Resolves matching players in priority order.
    ///
    /// - Filtered out by `ignore` first.
    /// - If `include` is non-empty, selects players matching patterns in priority order of `include`.
    /// - Returns all matched players when `all_players` is true, or the highest-priority single player.
    pub fn select<'a>(&self, players: &'a [PlayerSnapshot]) -> Vec<&'a PlayerSnapshot> {
        let candidates: Vec<(&'a PlayerSnapshot, PlayerId)> = players
            .iter()
            .map(|p| (p, PlayerId::from_snapshot(p)))
            .filter(|(_, id)| !self.ignore.iter().any(|ig| id.matches_pattern(ig)))
            .collect();

        let mut matched: Vec<&'a PlayerSnapshot> = Vec::new();
        if self.include.is_empty() {
            matched.extend(candidates.into_iter().map(|(p, _)| p));
        } else {
            for pat in &self.include {
                for (p, id) in &candidates {
                    if id.matches_pattern(pat) && !matched.iter().any(|m| m.id == p.id) {
                        matched.push(*p);
                    }
                }
            }
        }

        if self.all_players {
            matched
        } else {
            matched.into_iter().take(1).collect()
        }
    }
}

/// Persisted target selection held in memory by the overlay/daemon across refreshes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedTarget {
    pub id: String,
    pub app_key: String,
    pub app_name: String,
    pub backend_id: String,
    #[cfg(feature = "volume")]
    pub sink_input_id: Option<u32>,
    #[cfg(feature = "volume")]
    pub last_volume: u32,
    #[cfg(feature = "volume")]
    pub muted: bool,
}

impl From<&PlayerSnapshot> for SavedTarget {
    fn from(snap: &PlayerSnapshot) -> Self {
        Self {
            id: snap.id.clone(),
            app_key: snap.app_key.clone(),
            app_name: snap.app_name.clone(),
            backend_id: snap.backend_id.clone(),
            #[cfg(feature = "volume")]
            sink_input_id: snap.sink_input_id,
            #[cfg(feature = "volume")]
            last_volume: snap.volume.unwrap_or(100),
            #[cfg(feature = "volume")]
            muted: snap.muted,
        }
    }
}

impl SavedTarget {
    pub fn matches_exact(&self, item: &PlayerSnapshot) -> bool {
        if self.id == item.id {
            return true;
        }
        if !self.backend_id.is_empty() && !item.backend_id.is_empty() {
            return self.backend_id == item.backend_id;
        }
        #[cfg(feature = "volume")]
        if let (Some(a), Some(b)) = (self.sink_input_id, item.sink_input_id)
            && a == b
        {
            return true;
        }
        false
    }

    /// Resolve this saved target's position in `items`, preferring exact identity matches
    /// (`id`, `backend_id`, `sink_input_id`) over `app_key` fallback so distinct sources
    /// sharing an `app_key` never collide.
    pub fn find_index(&self, items: &[PlayerSnapshot]) -> Option<usize> {
        if let Some(idx) = items.iter().position(|item| self.matches_exact(item)) {
            return Some(idx);
        }
        if !self.app_key.is_empty() {
            return items.iter().position(|item| item.app_key == self.app_key);
        }
        None
    }
}

/// Computes the next or previous source index for cyclic source switching.
pub fn cycle_source_index(
    items: &[PlayerSnapshot],
    saved_target: Option<&SavedTarget>,
    forward: bool,
) -> Option<usize> {
    let len = items.len();
    if len == 0 {
        return None;
    }
    let next_idx = match saved_target.and_then(|s| s.find_index(items)) {
        Some(idx) if forward => (idx + 1) % len,
        Some(idx) => (idx + len - 1) % len,
        None if forward => 0,
        None => len - 1,
    };
    Some(next_idx)
}

pub fn is_browser_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.contains("chrom")
        || n.contains("firefox")
        || n.contains("brave")
        || n.contains("vivaldi")
        || n.contains("zen")
        || n.contains("edge")
        || n.contains("opera")
        || n == "plasma-browser-integration"
}

pub fn canonical_app_key(raw: &str) -> String {
    let n = raw.to_ascii_lowercase();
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

pub fn pretty_app_name(raw: &str) -> String {
    match raw.to_ascii_lowercase().as_str() {
        "spotify" => "Spotify".into(),
        "chromium" | "google-chrome" | "chrome" => "Chrome".into(),
        "plasma-browser-integration" => "Browser".into(),
        "firefox" => "Firefox".into(),
        "msedge" | "edge" => "Edge".into(),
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

pub fn app_glyph(name: &str) -> String {
    let n = name.to_ascii_lowercase();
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{PlaybackStatus, TrackMetadata};

    fn snap(id: &str, app_key: &str, backend_id: &str) -> PlayerSnapshot {
        PlayerSnapshot {
            id: id.into(),
            app_key: app_key.into(),
            app_name: pretty_app_name(app_key),
            backend_id: backend_id.into(),
            metadata: TrackMetadata::default(),
            status: PlaybackStatus::Playing,
            timeline: None,
            shuffle: None,
            loop_status: None,
            can_seek: true,
            icon_path: None,
            icon_glyph: app_glyph(app_key),
            #[cfg(feature = "volume")]
            volume: Some(100),
            #[cfg(feature = "volume")]
            muted: false,
            #[cfg(feature = "volume")]
            sink_input_id: None,
        }
    }

    #[test]
    fn player_selector_honors_priority_ignore_wildcard_and_all() {
        let items = vec![
            snap("mpris:org.mpris.MediaPlayer2.chromium.instance1", "browser", "org.mpris.MediaPlayer2.chromium.instance1"),
            snap("mpris:org.mpris.MediaPlayer2.spotify", "spotify", "org.mpris.MediaPlayer2.spotify"),
            snap("mpris:org.mpris.MediaPlayer2.vlc", "vlc", "org.mpris.MediaPlayer2.vlc"),
        ];

        // Priority list picks spotify over chromium
        let sel = PlayerSelector::from_cli(Some("spotify,chromium"), None, false);
        let picked = sel.select(&items);
        assert_eq!(picked.len(), 1);
        assert_eq!(picked[0].app_key, "spotify");

        // All players with priority list returns both in requested order
        let sel_all = PlayerSelector::from_cli(Some("vlc,spotify"), None, true);
        let picked_all = sel_all.select(&items);
        assert_eq!(
            picked_all.iter().map(|p| p.app_key.as_str()).collect::<Vec<_>>(),
            vec!["vlc", "spotify"]
        );

        // Ignore filters out chromium, %any picks remaining
        let sel_ig = PlayerSelector::from_cli(Some("%any"), Some("chromium"), false);
        let picked_ig = sel_ig.select(&items);
        assert_eq!(picked_ig[0].app_key, "spotify");

        // Glob matching
        let sel_glob = PlayerSelector::from_cli(Some("chrom*"), None, false);
        assert_eq!(sel_glob.select(&items)[0].app_key, "browser");
    }

    #[test]
    fn saved_target_prefers_exact_identity_over_app_key_fallback() {
        let pbi = snap(
            "mpris:org.mpris.MediaPlayer2.plasma-browser-integration",
            "browser",
            "org.mpris.MediaPlayer2.plasma-browser-integration",
        );
        let chrome = snap(
            "mpris:org.mpris.MediaPlayer2.chromium.instance123",
            "browser",
            "org.mpris.MediaPlayer2.chromium.instance123",
        );
        let items = vec![pbi.clone(), chrome.clone()];

        assert_eq!(SavedTarget::from(&pbi).find_index(&items), Some(0));
        assert_eq!(SavedTarget::from(&chrome).find_index(&items), Some(1));

        // Restarted browser with new instance falls back to app_key
        let restarted = SavedTarget::from(&snap(
            "mpris:org.mpris.MediaPlayer2.chromium.instance999",
            "browser",
            "org.mpris.MediaPlayer2.chromium.instance999",
        ));
        assert_eq!(restarted.find_index(&items), Some(0));
    }

    #[test]
    fn cycle_source_index_wraps_across_all_items() {
        let items = vec![
            snap("a", "spotify", "org.mpris.MediaPlayer2.spotify"),
            snap("b", "browser", "org.mpris.MediaPlayer2.chromium"),
            snap("c", "mpv", "org.mpris.MediaPlayer2.mpv"),
        ];
        assert_eq!(cycle_source_index(&items, None, true), Some(0));
        assert_eq!(cycle_source_index(&items, None, false), Some(2));

        let s0 = SavedTarget::from(&items[0]);
        let s2 = SavedTarget::from(&items[2]);
        assert_eq!(cycle_source_index(&items, Some(&s0), true), Some(1));
        assert_eq!(cycle_source_index(&items, Some(&s2), true), Some(0));
        assert_eq!(cycle_source_index(&items, Some(&s0), false), Some(2));
    }
}
