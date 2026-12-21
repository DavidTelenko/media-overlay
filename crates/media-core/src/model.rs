use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

/// Current playback state of a media player.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PlaybackStatus {
    Playing,
    Paused,
    Stopped,
    #[default]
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

    pub fn sort_rank(self) -> u8 {
        match self {
            Self::Playing => 0,
            Self::Paused => 1,
            Self::Unknown => 2,
            Self::Stopped => 3,
        }
    }
}

impl fmt::Display for PlaybackStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Playing => f.write_str("Playing"),
            Self::Paused => f.write_str("Paused"),
            Self::Stopped => f.write_str("Stopped"),
            Self::Unknown => f.write_str("Unknown"),
        }
    }
}

/// Loop / auto-repeat mode shared by MPRIS v2 and Windows GSMTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoopStatus {
    None,
    Track,
    Playlist,
}

impl fmt::Display for LoopStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => f.write_str("None"),
            Self::Track => f.write_str("Track"),
            Self::Playlist => f.write_str("Playlist"),
        }
    }
}

impl FromStr for LoopStatus {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "none" | "off" => Ok(Self::None),
            "track" | "one" => Ok(Self::Track),
            "playlist" | "list" | "all" => Ok(Self::Playlist),
            other => bail!("invalid loop status '{other}' (expected None, Track, or Playlist)"),
        }
    }
}

/// Argument for `shuffle` command (`On`, `Off`, `Toggle`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShuffleArg {
    On,
    Off,
    Toggle,
}

impl FromStr for ShuffleArg {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "on" | "true" | "1" => Ok(Self::On),
            "off" | "false" | "0" => Ok(Self::Off),
            "toggle" => Ok(Self::Toggle),
            other => bail!("invalid shuffle argument '{other}' (expected On, Off, or Toggle)"),
        }
    }
}

/// Metadata for the currently active track.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TrackMetadata {
    pub title: String,
    pub artist: String,
    pub artists: Vec<String>,
    pub album: String,
    pub art_url: Option<String>,
    pub track_id: Option<String>,
    pub length_us: Option<i64>,
}

/// Returns current Unix epoch time in milliseconds.
pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Snapshot of a player's playback timeline supporting live client-side interpolation.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Timeline {
    /// Last reported playback position in microseconds.
    pub position_us: i64,
    /// Total track duration in microseconds, if known.
    pub length_us: Option<i64>,
    /// Playback speed multiplier (1.0 = normal speed).
    pub rate: f64,
    /// Unix epoch timestamp in milliseconds when `position_us` was sampled.
    pub updated_at_ms: Option<u64>,
}

impl Timeline {
    pub fn new(position_us: i64, length_us: Option<i64>) -> Self {
        Self {
            position_us: position_us.max(0),
            length_us: length_us.filter(|&l| l > 0),
            rate: 1.0,
            updated_at_ms: Some(now_unix_ms()),
        }
    }

    pub fn with_rate_and_timestamp(
        position_us: i64,
        length_us: Option<i64>,
        rate: f64,
        updated_at_ms: Option<u64>,
    ) -> Self {
        let rate = if rate.is_finite() && rate >= 0.0 {
            rate
        } else {
            1.0
        };
        Self {
            position_us: position_us.max(0),
            length_us: length_us.filter(|&l| l > 0),
            rate,
            updated_at_ms,
        }
    }

    /// Interpolates the current playback position in microseconds at `now_ms`.
    ///
    /// Only advances when `status == PlaybackStatus::Playing`; otherwise returns the
    /// clamped base position without drift.
    pub fn interpolated_position_us(&self, status: PlaybackStatus, now_ms: u64) -> i64 {
        let base = self.position_us.max(0);
        let projected = if status == PlaybackStatus::Playing
            && let Some(updated) = self.updated_at_ms
        {
            let elapsed_ms = now_ms.saturating_sub(updated);
            let delta_us = ((elapsed_ms as f64) * 1000.0 * self.rate).round() as i64;
            base.saturating_add(delta_us.max(0))
        } else {
            base
        };

        if let Some(len) = self.length_us.filter(|&l| l > 0) {
            projected.clamp(0, len)
        } else {
            projected.max(0)
        }
    }

    /// Interpolates the playback position at the current wall clock time.
    pub fn current_position_us(&self, status: PlaybackStatus) -> i64 {
        self.interpolated_position_us(status, now_unix_ms())
    }
}

/// Format microseconds as `m:ss` or `h:mm:ss`.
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

/// Relative or absolute seek offset (in microseconds), compatible with `playerctl` syntax.
///
/// Accepts:
/// - `5+` or `+5` -> `Relative(+5_000_000)`
/// - `5-` or `-5` -> `Relative(-5_000_000)`
/// - `30` or `30.5` -> `Absolute(30_500_000)`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeekOffset {
    Relative(i64),
    Absolute(i64),
}

impl SeekOffset {
    pub fn parse(raw: &str) -> Result<Self> {
        let s = raw.trim();
        if s.is_empty() {
            bail!("empty seek offset");
        }
        if let Some(num) = s.strip_suffix('+') {
            let secs: f64 = num
                .parse()
                .map_err(|_| anyhow::anyhow!("invalid seek offset '{raw}'"))?;
            if !secs.is_finite() || secs < 0.0 {
                bail!("invalid seek offset '{raw}'");
            }
            return Ok(Self::Relative((secs * 1_000_000.0).round() as i64));
        }
        if let Some(num) = s.strip_suffix('-') {
            let secs: f64 = num
                .parse()
                .map_err(|_| anyhow::anyhow!("invalid seek offset '{raw}'"))?;
            if !secs.is_finite() || secs < 0.0 {
                bail!("invalid seek offset '{raw}'");
            }
            return Ok(Self::Relative(-((secs * 1_000_000.0).round() as i64)));
        }
        if let Some(num) = s.strip_prefix('+') {
            let secs: f64 = num
                .parse()
                .map_err(|_| anyhow::anyhow!("invalid seek offset '{raw}'"))?;
            if !secs.is_finite() || secs < 0.0 {
                bail!("invalid seek offset '{raw}'");
            }
            return Ok(Self::Relative((secs * 1_000_000.0).round() as i64));
        }
        if let Some(num) = s.strip_prefix('-') {
            let secs: f64 = num
                .parse()
                .map_err(|_| anyhow::anyhow!("invalid seek offset '{raw}'"))?;
            if !secs.is_finite() || secs < 0.0 {
                bail!("invalid seek offset '{raw}'");
            }
            return Ok(Self::Relative(-((secs * 1_000_000.0).round() as i64)));
        }

        let secs: f64 = s
            .parse()
            .map_err(|_| anyhow::anyhow!("invalid seek offset '{raw}'"))?;
        if !secs.is_finite() || secs < 0.0 {
            bail!("invalid seek offset '{raw}'");
        }
        Ok(Self::Absolute((secs * 1_000_000.0).round() as i64))
    }
}

/// Volume specification for `media-ctl volume` (`0.5`, `0.1+`, `0.1-`, `+5%`, `-5%`, `50%`).
#[cfg(feature = "volume")]
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VolumeSpec {
    Absolute(f64),
    Delta(f64),
}

#[cfg(feature = "volume")]
impl VolumeSpec {
    pub fn parse(raw: &str) -> Result<Self> {
        let s = raw.trim();
        if s.is_empty() {
            bail!("empty volume specification");
        }

        let (is_percent, body) = if let Some(b) = s.strip_suffix('%') {
            (true, b)
        } else {
            (false, s)
        };
        let scale = if is_percent { 0.01 } else { 1.0 };

        let (relative, sign, num_str) = if let Some(n) = body.strip_suffix('+') {
            (true, 1.0, n)
        } else if let Some(n) = body.strip_suffix('-') {
            (true, -1.0, n)
        } else if let Some(n) = body.strip_prefix('+') {
            (true, 1.0, n)
        } else if let Some(n) = body.strip_prefix('-') {
            (true, -1.0, n)
        } else {
            (false, 1.0, body)
        };

        let val: f64 = num_str
            .parse()
            .map_err(|_| anyhow::anyhow!("invalid volume '{raw}'"))?;
        if !val.is_finite() || val < 0.0 {
            bail!("invalid volume '{raw}'");
        }

        let scaled = val * scale;
        if relative {
            Ok(Self::Delta(sign * scaled))
        } else {
            Ok(Self::Absolute(scaled.clamp(0.0, 1.5)))
        }
    }
}

/// Complete snapshot of a discovered media player/source.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayerSnapshot {
    pub id: String,
    pub app_key: String,
    pub app_name: String,
    /// Platform-native backend identifier (e.g. MPRIS bus name or Windows AUMID).
    pub backend_id: String,
    pub metadata: TrackMetadata,
    pub status: PlaybackStatus,
    pub timeline: Option<Timeline>,
    pub shuffle: Option<bool>,
    pub loop_status: Option<LoopStatus>,
    pub can_seek: bool,
    pub icon_path: Option<PathBuf>,
    pub icon_glyph: String,
    #[cfg(feature = "volume")]
    pub volume: Option<u32>,
    #[cfg(feature = "volume")]
    pub muted: bool,
    #[cfg(feature = "volume")]
    pub sink_input_id: Option<u32>,
}

impl PlayerSnapshot {
    /// Display title, falling back to `app_name` when track title is empty.
    pub fn display_title(&self) -> &str {
        if self.metadata.title.is_empty() {
            &self.app_name
        } else {
            &self.metadata.title
        }
    }

    /// Position in microseconds (interpolated if timeline is available).
    pub fn position_us(&self) -> Option<i64> {
        self.timeline
            .map(|t| t.current_position_us(self.status))
    }

    /// Length in microseconds from timeline or metadata.
    pub fn length_us(&self) -> Option<i64> {
        self.timeline
            .and_then(|t| t.length_us)
            .or(self.metadata.length_us)
    }

    /// Short player name as expected by `playerctl` (`{{ playerName }}`).
    pub fn player_name(&self) -> &str {
        if let Some(rest) = self.backend_id.strip_prefix("org.mpris.MediaPlayer2.") {
            rest.split('.').next().unwrap_or(rest)
        } else if !self.app_key.is_empty() {
            &self.app_key
        } else {
            &self.app_name
        }
    }

    /// Full instance identifier as expected by `playerctl` (`{{ playerInstance }}`).
    pub fn player_instance(&self) -> &str {
        self.backend_id
            .strip_prefix("org.mpris.MediaPlayer2.")
            .unwrap_or(&self.backend_id)
    }
}

/// Event emitted by a backend's live watcher stream.
#[derive(Debug, Clone)]
pub enum MediaEvent {
    SnapshotUpdated(Vec<PlayerSnapshot>),
    ActivePlayerChanged(Option<String>),
    PlayerRemoved(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeline_interpolates_only_while_playing_and_clamps_to_length() {
        let tl = Timeline::with_rate_and_timestamp(
            10_000_000,
            Some(20_000_000),
            1.0,
            Some(1_000),
        );

        assert_eq!(tl.interpolated_position_us(PlaybackStatus::Playing, 1_000), 10_000_000);
        assert_eq!(tl.interpolated_position_us(PlaybackStatus::Playing, 4_500), 13_500_000);
        // Clamped to length_us
        assert_eq!(tl.interpolated_position_us(PlaybackStatus::Playing, 50_000), 20_000_000);
        // Paused/Stopped never advance
        assert_eq!(tl.interpolated_position_us(PlaybackStatus::Paused, 50_000), 10_000_000);
        assert_eq!(tl.interpolated_position_us(PlaybackStatus::Stopped, 50_000), 10_000_000);
    }

    #[test]
    fn timeline_respects_playback_rate() {
        let tl = Timeline::with_rate_and_timestamp(0, Some(60_000_000), 2.0, Some(10_000));
        assert_eq!(tl.interpolated_position_us(PlaybackStatus::Playing, 12_500), 5_000_000);
    }

    #[test]
    fn parses_seek_offsets_in_playerctl_and_signed_forms() {
        assert_eq!(SeekOffset::parse("5+").unwrap(), SeekOffset::Relative(5_000_000));
        assert_eq!(SeekOffset::parse("+5").unwrap(), SeekOffset::Relative(5_000_000));
        assert_eq!(SeekOffset::parse("2.5-").unwrap(), SeekOffset::Relative(-2_500_000));
        assert_eq!(SeekOffset::parse("-10").unwrap(), SeekOffset::Relative(-10_000_000));
        assert_eq!(SeekOffset::parse("42").unwrap(), SeekOffset::Absolute(42_000_000));
        assert_eq!(SeekOffset::parse("12.5").unwrap(), SeekOffset::Absolute(12_500_000));
        assert!(SeekOffset::parse("").is_err());
        assert!(SeekOffset::parse("abc").is_err());
        assert!(SeekOffset::parse("NaN").is_err());
    }

    #[test]
    fn parses_loop_and_shuffle_args() {
        assert_eq!("none".parse::<LoopStatus>().unwrap(), LoopStatus::None);
        assert_eq!("Track".parse::<LoopStatus>().unwrap(), LoopStatus::Track);
        assert_eq!("Playlist".parse::<LoopStatus>().unwrap(), LoopStatus::Playlist);
        assert!("bogus".parse::<LoopStatus>().is_err());

        assert_eq!("on".parse::<ShuffleArg>().unwrap(), ShuffleArg::On);
        assert_eq!("Off".parse::<ShuffleArg>().unwrap(), ShuffleArg::Off);
        assert_eq!("toggle".parse::<ShuffleArg>().unwrap(), ShuffleArg::Toggle);
        assert!("maybe".parse::<ShuffleArg>().is_err());
    }

    #[test]
    fn formats_microseconds_to_timestamps() {
        assert_eq!(format_time_us(-5_000_000), "0:00");
        assert_eq!(format_time_us(0), "0:00");
        assert_eq!(format_time_us(65_000_000), "1:05");
        assert_eq!(format_time_us(3_661_000_000), "1:01:01");
    }

    #[cfg(feature = "volume")]
    #[test]
    fn parses_volume_specs() {
        assert_eq!(VolumeSpec::parse("0.5").unwrap(), VolumeSpec::Absolute(0.5));
        assert_eq!(VolumeSpec::parse("0.1+").unwrap(), VolumeSpec::Delta(0.1));
        assert_eq!(VolumeSpec::parse("0.1-").unwrap(), VolumeSpec::Delta(-0.1));
        assert_eq!(VolumeSpec::parse("+5%").unwrap(), VolumeSpec::Delta(0.05));
        assert_eq!(VolumeSpec::parse("-10%").unwrap(), VolumeSpec::Delta(-0.10));
        assert_eq!(VolumeSpec::parse("80%").unwrap(), VolumeSpec::Absolute(0.8));
        assert!(VolumeSpec::parse("invalid").is_err());
    }
}
