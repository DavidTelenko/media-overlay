use std::sync::mpsc::Sender as StdSender;

use anyhow::Result;
use media_core::{PlayerSnapshot, SavedTarget};

use crate::config::ResolvedKeybindings;

/// Commands accepted by the pre-warmed GPUI overlay event loop.
///
/// Volume variants are compiled out completely when the `volume` feature is disabled.
#[derive(Debug)]
pub enum OverlayCommand {
    ToggleOverlay,
    ShowOverlay,
    HideOverlay,
    PlayPause,
    NextTrack,
    PrevTrack,
    SeekForward,
    SeekBackward,
    #[cfg(feature = "volume")]
    VolumeUp,
    #[cfg(feature = "volume")]
    VolumeDown,
    NextSource,
    PrevSource,
    ReloadConfig,
    Select(String),
    RefreshSnapshots(Vec<PlayerSnapshot>),
    BenchOpen(StdSender<u64>),
}

impl OverlayCommand {
    pub fn to_wire(&self) -> Option<String> {
        match self {
            Self::ToggleOverlay => Some("toggle".into()),
            Self::ShowOverlay => Some("show".into()),
            Self::HideOverlay => Some("hide".into()),
            Self::PlayPause => Some("play-pause".into()),
            Self::NextTrack => Some("next".into()),
            Self::PrevTrack => Some("prev".into()),
            Self::SeekForward => Some("seek-forward".into()),
            Self::SeekBackward => Some("seek-backward".into()),
            #[cfg(feature = "volume")]
            Self::VolumeUp => Some("volume-up".into()),
            #[cfg(feature = "volume")]
            Self::VolumeDown => Some("volume-down".into()),
            Self::NextSource => Some("next-source".into()),
            Self::PrevSource => Some("prev-source".into()),
            Self::ReloadConfig => Some("reload".into()),
            Self::Select(id) => Some(format!("select:{id}")),
            Self::RefreshSnapshots(_) | Self::BenchOpen(_) => None,
        }
    }

    pub fn from_wire(s: &str) -> Option<Self> {
        let trimmed = s.trim();
        if let Some(id) = trimmed.strip_prefix("select:") {
            return Some(Self::Select(id.to_string()));
        }
        match trimmed {
            "toggle" => Some(Self::ToggleOverlay),
            "show" => Some(Self::ShowOverlay),
            "hide" => Some(Self::HideOverlay),
            "play-pause" | "playpause" => Some(Self::PlayPause),
            "next" => Some(Self::NextTrack),
            "prev" | "previous" => Some(Self::PrevTrack),
            "seek-forward" | "forward" => Some(Self::SeekForward),
            "seek-backward" | "backward" => Some(Self::SeekBackward),
            #[cfg(feature = "volume")]
            "volume-up" | "vol-up" => Some(Self::VolumeUp),
            #[cfg(feature = "volume")]
            "volume-down" | "vol-down" => Some(Self::VolumeDown),
            "next-source" => Some(Self::NextSource),
            "prev-source" | "previous-source" => Some(Self::PrevSource),
            "reload" | "reload-config" => Some(Self::ReloadConfig),
            _ => None,
        }
    }
}

/// Decoupled action & discovery callback interface injected into `media-gpui-overlay`.
///
/// Keeps `media-gpui-overlay` independent of `zbus` and `windows-rs`.
pub trait OverlayController: Send + Sync + 'static {
    fn discover(&self) -> Vec<PlayerSnapshot>;
    fn toggle_playback(&self, target: &SavedTarget) -> Result<()>;
    fn next_track(&self, target: &SavedTarget) -> Result<()>;
    fn prev_track(&self, target: &SavedTarget) -> Result<()>;
    fn seek(&self, target: &SavedTarget, offset_secs: i64) -> Result<()>;

    #[cfg(feature = "volume")]
    fn adjust_volume(&self, target: &mut SavedTarget, delta_percent: i32) -> Result<u32>;

    fn notify_source_selected(&self, item: &PlayerSnapshot);
    fn on_config_reloaded(&self, kb: &ResolvedKeybindings);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_commands_roundtrip() {
        assert_eq!(
            OverlayCommand::NextSource.to_wire().as_deref(),
            Some("next-source")
        );
        assert_eq!(
            OverlayCommand::PrevSource.to_wire().as_deref(),
            Some("prev-source")
        );
        assert!(matches!(
            OverlayCommand::from_wire("next-source"),
            Some(OverlayCommand::NextSource)
        ));
        assert!(matches!(
            OverlayCommand::from_wire("previous-source"),
            Some(OverlayCommand::PrevSource)
        ));

        #[cfg(feature = "volume")]
        {
            assert_eq!(
                OverlayCommand::VolumeUp.to_wire().as_deref(),
                Some("volume-up")
            );
            assert!(matches!(
                OverlayCommand::from_wire("vol-down"),
                Some(OverlayCommand::VolumeDown)
            ));
        }
        #[cfg(not(feature = "volume"))]
        {
            assert!(OverlayCommand::from_wire("volume-up").is_none());
            assert!(OverlayCommand::from_wire("volume-down").is_none());
        }
    }
}
