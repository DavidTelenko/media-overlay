use std::sync::mpsc::Receiver;

use anyhow::Result;

use crate::model::{LoopStatus, MediaEvent, PlayerSnapshot, SeekOffset};
#[cfg(feature = "volume")]
use crate::player::SavedTarget;

/// Platform-agnostic media control backend shared by Linux MPRIS v2 and Windows GSMTC/SMTC.
///
/// Capabilities unavailable on Windows SMTC/GSMTC (such as per-player volume) are intentionally
/// absent from this core trait and live in feature-gated capability traits instead.
pub trait MediaBackend: Send + Sync {
    fn list_players(&self) -> Result<Vec<PlayerSnapshot>>;

    fn play(&self, player_id: &str) -> Result<()>;
    fn pause(&self, player_id: &str) -> Result<()>;
    fn play_pause(&self, player_id: &str) -> Result<()>;
    fn stop(&self, player_id: &str) -> Result<()>;
    fn next(&self, player_id: &str) -> Result<()>;
    fn previous(&self, player_id: &str) -> Result<()>;

    fn seek(&self, player_id: &str, offset: SeekOffset) -> Result<()>;
    fn position(&self, player_id: &str) -> Result<Option<i64>>;

    fn set_shuffle(&self, player_id: &str, shuffle: bool) -> Result<()>;
    fn set_loop_status(&self, player_id: &str, status: LoopStatus) -> Result<()>;

    /// Subscribe to live player/property change notifications for `--follow` and overlay updates.
    fn watch(&self) -> Result<Receiver<MediaEvent>>;
}

/// Optional volume control capability, compiled only when the `volume` Cargo feature is enabled.
#[cfg(feature = "volume")]
pub trait VolumeControl: Send + Sync {
    /// Get current volume as a normalized float (`0.0..=1.5`).
    fn get_volume(&self, player_id: &str) -> Result<f64>;

    /// Set absolute volume (`0.0..=1.5`), returning the applied level.
    fn set_volume(&self, player_id: &str, level: f64) -> Result<f64>;

    /// Apply a relative percentage delta to a saved overlay target, returning the new percent.
    fn adjust_target_volume(&self, target: &mut SavedTarget, delta_percent: i32) -> Result<u32>;
}
