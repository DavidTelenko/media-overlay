/// Extracts the normalized lowercase executable/app stem from a Windows AUMID or file path.
///
/// Examples:
/// - `"Spotify.exe"` -> `"spotify"`
/// - `"C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe"` -> `"chrome"`
/// - `"SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"` -> `"spotify"`
pub(crate) fn extract_app_stem(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }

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

    let base = candidate
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(candidate);

    let stem = if base.len() > 4 && base[base.len() - 4..].eq_ignore_ascii_case(".exe") {
        &base[..base.len() - 4]
    } else {
        base
    };

    stem.to_ascii_lowercase()
}

/// Returns true if a WASAPI audio session (identified by its session identifier string and
/// owning process executable path) corresponds to the given SMTC AUMID / `player_id`.
pub(crate) fn matches_audio_session(
    player_id: &str,
    session_id: &str,
    exe_path: Option<&str>,
) -> bool {
    let aumid = player_id.strip_prefix("smtc:").unwrap_or(player_id).trim();
    if aumid.is_empty() {
        return false;
    }

    let target_stem = extract_app_stem(aumid);
    if target_stem.is_empty() {
        return false;
    }

    if let Some(exe) = exe_path {
        let exe_stem = extract_app_stem(exe);
        if !exe_stem.is_empty() && exe_stem == target_stem {
            return true;
        }
    }

    let session_lower = session_id.to_ascii_lowercase();
    let aumid_lower = aumid.to_ascii_lowercase();

    // Direct match on package family name (before '!') or full AUMID in the WASAPI session ID.
    if session_lower.contains(&aumid_lower) {
        return true;
    }
    if let Some((pkg_family, _)) = aumid_lower.rsplit_once('!')
        && !pkg_family.is_empty()
        && session_lower.contains(pkg_family)
    {
        return true;
    }

    // Match `<stem>.exe` inside the WASAPI session identifier string.
    let exe_needle = format!("{target_stem}.exe");
    session_lower.contains(&exe_needle)
}

pub(crate) fn apply_volume_delta(current: u32, delta_percent: i32) -> u32 {
    (current as i32 + delta_percent).clamp(0, 100) as u32
}

pub(crate) fn float_to_percent(level: f32) -> u32 {
    (level.clamp(0.0, 1.0) * 100.0).round() as u32
}

#[cfg(windows)]
mod win_audio {
    use std::ptr;

    use anyhow::{Context, Result, bail};
    use media_core::{SavedTarget, VolumeControl};
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Media::Audio::{
        IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator, ISimpleAudioVolume,
        MMDeviceEnumerator, eMultimedia, eRender,
    };
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
        CoUninitialize,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows::core::{Interface, PWSTR};

    use super::{apply_volume_delta, float_to_percent, matches_audio_session};
    use crate::worker::SmtcBackend;

    struct ComGuard {
        should_uninit: bool,
    }

    impl ComGuard {
        fn init() -> Self {
            // SAFETY: CoInitializeEx initializes COM for the calling thread; if already
            // initialized with a different concurrency model (RPC_E_CHANGED_MODE), we simply
            // use the existing apartment without uninitializing it on drop.
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            Self {
                should_uninit: hr.is_ok(),
            }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe { CoUninitialize() };
            }
        }
    }

    fn process_image_path(pid: u32) -> Option<String> {
        if pid == 0 {
            return None;
        }
        // SAFETY: OpenProcess with PROCESS_QUERY_LIMITED_INFORMATION is safe to call on any PID
        // and the handle is closed immediately after querying the image name.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = unsafe {
            QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_FORMAT(0),
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
        }
        .is_ok();
        unsafe {
            let _ = CloseHandle(handle);
        }
        if !ok || len == 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&buf[..len as usize]))
    }

    fn with_matching_sessions<F>(player_id: &str, mut f: F) -> Result<usize>
    where
        F: FnMut(&ISimpleAudioVolume) -> Result<()>,
    {
        let _com = ComGuard::init();

        // SAFETY: Standard WASAPI COM enumeration on the default multimedia render endpoint.
        let enumerator: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
                .context("failed to create MMDeviceEnumerator")?;
        let device = unsafe { enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia) }
            .context("failed to get default audio render endpoint")?;
        let manager: IAudioSessionManager2 = unsafe { device.Activate(CLSCTX_ALL, None) }
            .context("failed to activate IAudioSessionManager2")?;
        let session_enum = unsafe { manager.GetSessionEnumerator() }
            .context("failed to get WASAPI session enumerator")?;
        let count = unsafe { session_enum.GetCount() }
            .context("failed to get WASAPI session count")?;

        let mut matched = 0usize;
        for idx in 0..count {
            let Ok(ctrl) = (unsafe { session_enum.GetSession(idx) }) else {
                continue;
            };
            let Ok(ctrl2) = ctrl.cast::<IAudioSessionControl2>() else {
                continue;
            };
            let pid = unsafe { ctrl2.GetProcessId() }.unwrap_or(0);
            if pid == 0 {
                continue;
            }

            let session_id = unsafe { ctrl2.GetSessionIdentifier() }
                .ok()
                .map(|pwstr| {
                    let s = unsafe { pwstr.to_string() }.unwrap_or_default();
                    unsafe { CoTaskMemFree(Some(pwstr.0.cast())) };
                    s
                })
                .unwrap_or_default();

            let exe_path = process_image_path(pid);
            if !matches_audio_session(player_id, &session_id, exe_path.as_deref()) {
                continue;
            }

            if let Ok(vol) = ctrl.cast::<ISimpleAudioVolume>() {
                f(&vol)?;
                matched += 1;
            }
        }

        Ok(matched)
    }

    /// Queries the current WASAPI per-application volume percent (`0..=100`) and mute state.
    pub(crate) fn query_app_volume(player_id: &str) -> Option<(u32, bool)> {
        let mut found: Option<(u32, bool)> = None;
        let _ = with_matching_sessions(player_id, |vol| {
            if found.is_none() {
                let level = unsafe { vol.GetMasterVolume() }.unwrap_or(1.0);
                let muted = unsafe { vol.GetMute() }.map(|b| b.as_bool()).unwrap_or(false);
                found = Some((float_to_percent(level), muted));
            }
            Ok(())
        });
        found
    }

    /// Sets the WASAPI volume (`0.0..=1.0`) for all audio sessions belonging to `player_id`.
    pub(crate) fn set_app_volume(player_id: &str, level: f32, unmute: bool) -> Result<f32> {
        let clamped = level.clamp(0.0, 1.0);
        let matched = with_matching_sessions(player_id, |vol| {
            if unmute {
                let _ = unsafe { vol.SetMute(false, ptr::null()) };
            }
            unsafe { vol.SetMasterVolume(clamped, ptr::null()) }
                .context("ISimpleAudioVolume::SetMasterVolume failed")?;
            Ok(())
        })?;

        if matched == 0 {
            bail!("no active Windows audio session found for '{player_id}'");
        }
        Ok(clamped)
    }

    impl VolumeControl for SmtcBackend {
        fn get_volume(&self, player_id: &str) -> Result<f64> {
            let (percent, _) = query_app_volume(player_id)
                .with_context(|| format!("no active Windows audio session found for '{player_id}'"))?;
            Ok((percent as f64) / 100.0)
        }

        fn set_volume(&self, player_id: &str, level: f64) -> Result<f64> {
            let applied = set_app_volume(player_id, level as f32, level > 0.0)?;
            Ok(applied as f64)
        }

        fn adjust_target_volume(
            &self,
            target: &mut SavedTarget,
            delta_percent: i32,
        ) -> Result<u32> {
            let lookup = if !target.backend_id.is_empty() {
                target.backend_id.as_str()
            } else {
                target.id.as_str()
            };
            let (current, muted) = query_app_volume(lookup)
                .with_context(|| format!("no active Windows audio session found for '{lookup}'"))?;
            let next = apply_volume_delta(current, delta_percent);
            let unmute = muted && delta_percent > 0;
            set_app_volume(lookup, (next as f32) / 100.0, unmute)?;
            target.last_volume = next;
            target.muted = muted && !unmute;
            Ok(next)
        }
    }
}

#[cfg(windows)]
pub(crate) use win_audio::query_app_volume;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_app_stems_from_desktop_and_store_aumids() {
        assert_eq!(extract_app_stem("Spotify.exe"), "spotify");
        assert_eq!(
            extract_app_stem("C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe"),
            "chrome"
        );
        assert_eq!(
            extract_app_stem("SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify"),
            "spotify"
        );
    }

    #[test]
    fn matches_wasapi_sessions_by_exe_path_and_session_identifier() {
        assert!(matches_audio_session(
            "smtc:Spotify.exe",
            r"{0.0.0.00000000}.{guid}|\Device\HarddiskVolume3\Users\u\AppData\Roaming\Spotify\Spotify.exe%b{0000}",
            Some(r"C:\Users\u\AppData\Roaming\Spotify\Spotify.exe")
        ));
        assert!(matches_audio_session(
            "chrome.exe",
            r"{0.0.0.00000000}.{guid}|chrome.exe%b{0000}",
            Some(r"C:\Program Files\Google\Chrome\Application\chrome.exe")
        ));
        assert!(matches_audio_session(
            "SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify",
            r"{0.0.0.00000000}.{guid}|SpotifyAB.SpotifyMusic_zpdnekdrzrea0!Spotify%b{0000}",
            None
        ));
        assert!(!matches_audio_session(
            "Spotify.exe",
            r"{0.0.0.00000000}.{guid}|chrome.exe%b{0000}",
            Some(r"C:\Program Files\Google\Chrome\Application\chrome.exe")
        ));
    }

    #[test]
    fn clamps_volume_deltas_between_zero_and_hundred() {
        assert_eq!(apply_volume_delta(50, 5), 55);
        assert_eq!(apply_volume_delta(98, 5), 100);
        assert_eq!(apply_volume_delta(3, -5), 0);
        assert_eq!(float_to_percent(0.556), 56);
    }
}
