#[cfg(all(target_os = "windows", feature = "volume"))]
compile_error!(
    "the `volume` feature is not supported on Windows SMTC/GSMTC; build without `--features volume`"
);

use std::sync::mpsc::Receiver;

use anyhow::Result;
use media_core::{LoopStatus, MediaBackend, MediaEvent, PlayerSnapshot, SeekOffset};
#[cfg(feature = "volume")]
use media_core::{SavedTarget, VolumeControl};

#[cfg(feature = "overlay")]
use async_channel::Sender;
#[cfg(feature = "overlay")]
use media_gpui_overlay::{OverlayController, ResolvedKeybindings};

#[cfg(target_os = "linux")]
type InnerBackend = media_linux_mpris::MprisBackend;
#[cfg(windows)]
type InnerBackend = media_win_smtc::SmtcBackend;

/// Platform-selected media backend (`MprisBackend` on Linux, `SmtcBackend` on Windows).
pub struct PlatformBackend {
    inner: InnerBackend,
}

impl PlatformBackend {
    pub fn new() -> Result<Self> {
        #[cfg(target_os = "linux")]
        {
            Ok(Self {
                inner: media_linux_mpris::MprisBackend::new(),
            })
        }
        #[cfg(windows)]
        {
            Ok(Self {
                inner: media_win_smtc::SmtcBackend::new()?,
            })
        }
    }
}

impl MediaBackend for PlatformBackend {
    fn list_players(&self) -> Result<Vec<PlayerSnapshot>> {
        self.inner.list_players()
    }

    fn play(&self, player_id: &str) -> Result<()> {
        self.inner.play(player_id)
    }

    fn pause(&self, player_id: &str) -> Result<()> {
        self.inner.pause(player_id)
    }

    fn play_pause(&self, player_id: &str) -> Result<()> {
        self.inner.play_pause(player_id)
    }

    fn stop(&self, player_id: &str) -> Result<()> {
        self.inner.stop(player_id)
    }

    fn next(&self, player_id: &str) -> Result<()> {
        self.inner.next(player_id)
    }

    fn previous(&self, player_id: &str) -> Result<()> {
        self.inner.previous(player_id)
    }

    fn seek(&self, player_id: &str, offset: SeekOffset) -> Result<()> {
        self.inner.seek(player_id, offset)
    }

    fn position(&self, player_id: &str) -> Result<Option<i64>> {
        self.inner.position(player_id)
    }

    fn set_shuffle(&self, player_id: &str, shuffle: bool) -> Result<()> {
        self.inner.set_shuffle(player_id, shuffle)
    }

    fn set_loop_status(&self, player_id: &str, status: LoopStatus) -> Result<()> {
        self.inner.set_loop_status(player_id, status)
    }

    fn watch(&self) -> Result<Receiver<MediaEvent>> {
        self.inner.watch()
    }
}

#[cfg(all(target_os = "linux", feature = "volume"))]
impl VolumeControl for PlatformBackend {
    fn get_volume(&self, player_id: &str) -> Result<f64> {
        self.inner.get_volume(player_id)
    }

    fn set_volume(&self, player_id: &str, level: f64) -> Result<f64> {
        self.inner.set_volume(player_id, level)
    }

    fn adjust_target_volume(&self, target: &mut SavedTarget, delta_percent: i32) -> Result<u32> {
        self.inner.adjust_target_volume(target, delta_percent)
    }
}

/// Bridges `PlatformBackend` into `media-gpui-overlay`'s backend-agnostic `OverlayController`.
#[cfg(feature = "overlay")]
pub struct BackendOverlayController {
    backend: PlatformBackend,
    reload_tx: Option<Sender<ResolvedKeybindings>>,
}

#[cfg(feature = "overlay")]
impl BackendOverlayController {
    pub fn new(
        backend: PlatformBackend,
        reload_tx: Option<Sender<ResolvedKeybindings>>,
    ) -> Self {
        Self { backend, reload_tx }
    }
}

#[cfg(feature = "overlay")]
impl OverlayController for BackendOverlayController {
    fn discover(&self) -> Vec<PlayerSnapshot> {
        self.backend.list_players().unwrap_or_default()
    }

    fn toggle_playback(&self, target: &media_core::SavedTarget) -> Result<()> {
        self.backend.play_pause(&target.id)
    }

    fn next_track(&self, target: &media_core::SavedTarget) -> Result<()> {
        self.backend.next(&target.id)
    }

    fn prev_track(&self, target: &media_core::SavedTarget) -> Result<()> {
        self.backend.previous(&target.id)
    }

    fn seek(&self, target: &media_core::SavedTarget, offset_secs: i64) -> Result<()> {
        self.backend
            .seek(&target.id, SeekOffset::Relative(offset_secs.saturating_mul(1_000_000)))
    }

    #[cfg(feature = "volume")]
    fn adjust_volume(
        &self,
        target: &mut media_core::SavedTarget,
        delta_percent: i32,
    ) -> Result<u32> {
        self.backend.adjust_target_volume(target, delta_percent)
    }

    fn notify_source_selected(&self, item: &PlayerSnapshot) {
        #[cfg(target_os = "linux")]
        media_linux_mpris::notify_source_selected(item);
        #[cfg(not(target_os = "linux"))]
        let _ = item;
    }

    fn on_config_reloaded(&self, kb: &ResolvedKeybindings) {
        if let Some(tx) = &self.reload_tx {
            let _ = tx.try_send(kb.clone());
        }
    }
}
