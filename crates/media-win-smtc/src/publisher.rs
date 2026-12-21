use anyhow::{Result, anyhow};
use media_core::PlaybackStatus;
use windows::Media::{
    MediaPlaybackStatus, MediaPlaybackType, SystemMediaTransportControls,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
use windows_core::HSTRING;

/// HWND-bound SystemMediaTransportControls publisher for desktop Win32 / GPUI windows.
pub struct HwndSmtcPublisher {
    controls: SystemMediaTransportControls,
}

impl HwndSmtcPublisher {
    /// Binds SMTC publishing to an existing Win32 `HWND`.
    pub fn for_hwnd(hwnd: HWND) -> Result<Self> {
        let interop: ISystemMediaTransportControlsInterop =
            windows_core::factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()
                .map_err(|e| anyhow!("ISystemMediaTransportControlsInterop factory failed: {e}"))?;
        let controls: SystemMediaTransportControls = unsafe { interop.GetForWindow(hwnd) }
            .map_err(|e| anyhow!("ISystemMediaTransportControlsInterop::GetForWindow failed: {e}"))?;

        controls
            .SetIsEnabled(true)
            .map_err(|e| anyhow!("SMTC SetIsEnabled failed: {e}"))?;
        controls
            .SetIsPlayEnabled(true)
            .map_err(|e| anyhow!("SMTC SetIsPlayEnabled failed: {e}"))?;
        controls
            .SetIsPauseEnabled(true)
            .map_err(|e| anyhow!("SMTC SetIsPauseEnabled failed: {e}"))?;
        controls
            .SetIsNextEnabled(true)
            .map_err(|e| anyhow!("SMTC SetIsNextEnabled failed: {e}"))?;
        controls
            .SetIsPreviousEnabled(true)
            .map_err(|e| anyhow!("SMTC SetIsPreviousEnabled failed: {e}"))?;

        Ok(Self { controls })
    }

    pub fn set_status(&self, status: PlaybackStatus) -> Result<()> {
        let smtc_status = match status {
            PlaybackStatus::Playing => MediaPlaybackStatus::Playing,
            PlaybackStatus::Paused => MediaPlaybackStatus::Paused,
            PlaybackStatus::Stopped => MediaPlaybackStatus::Stopped,
            PlaybackStatus::Unknown => MediaPlaybackStatus::Changing,
        };
        self.controls
            .SetPlaybackStatus(smtc_status)
            .map_err(|e| anyhow!("SMTC SetPlaybackStatus failed: {e}"))
    }

    pub fn update_metadata(&self, title: &str, artist: &str, album: &str) -> Result<()> {
        let updater = self
            .controls
            .DisplayUpdater()
            .map_err(|e| anyhow!("SMTC DisplayUpdater failed: {e}"))?;
        updater
            .SetType(MediaPlaybackType::Music)
            .map_err(|e| anyhow!("SMTC SetType failed: {e}"))?;
        let music = updater
            .MusicProperties()
            .map_err(|e| anyhow!("SMTC MusicProperties failed: {e}"))?;
        music
            .SetTitle(&HSTRING::from(title))
            .map_err(|e| anyhow!("SMTC SetTitle failed: {e}"))?;
        music
            .SetArtist(&HSTRING::from(artist))
            .map_err(|e| anyhow!("SMTC SetArtist failed: {e}"))?;
        music
            .SetAlbumTitle(&HSTRING::from(album))
            .map_err(|e| anyhow!("SMTC SetAlbumTitle failed: {e}"))?;
        updater
            .Update()
            .map_err(|e| anyhow!("SMTC DisplayUpdater::Update failed: {e}"))
    }

    pub fn controls(&self) -> &SystemMediaTransportControls {
        &self.controls
    }
}
