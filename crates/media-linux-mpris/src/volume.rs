#[cfg(target_os = "linux")]
use std::process::Command;

#[cfg(target_os = "linux")]
use anyhow::Context;
use anyhow::{Result, bail};
use media_core::SavedTarget;
#[cfg(target_os = "linux")]
use media_core::VolumeControl;

#[cfg(target_os = "linux")]
use crate::client::MprisBackend;
#[cfg(target_os = "linux")]
use crate::dbus::{dbus_conn, extract_f64};
#[cfg(target_os = "linux")]
use crate::discovery::{discover_media, fetch_sink_inputs, parse_volume_percent};

pub(crate) fn mpris_volume_to_percent(vol: f64) -> u32 {
    (vol * 100.0).round().clamp(0.0, 150.0) as u32
}

pub(crate) fn resolve_discovered_volume(
    mpris_volume: Option<u32>,
    sink_volume: Option<u32>,
) -> u32 {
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

#[cfg(target_os = "linux")]
struct LiveVolumeBackend;

#[cfg(target_os = "linux")]
impl VolumeBackend for LiveVolumeBackend {
    fn get_mpris_volume(&self, bus_name: &str) -> Option<u32> {
        use zbus::zvariant::{OwnedValue, Value};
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
        use zbus::zvariant::Value;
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
            bail!("pactl set-sink-input-volume exited with status {status}");
        }
        Ok(())
    }
}

fn adjust_volume_with_backend(
    target: &mut SavedTarget,
    delta_percent: i32,
    backend: &impl VolumeBackend,
) -> Result<u32> {
    if !target.backend_id.is_empty()
        && let Some(live_vol) = backend.get_mpris_volume(&target.backend_id)
    {
        let target_vol = apply_volume_delta(live_vol, delta_percent, 100);
        if backend
            .set_mpris_volume(&target.backend_id, target_vol)
            .is_ok()
        {
            target.last_volume = target_vol;
            return Ok(target_vol);
        }
    }

    if let Some(sink_id) = target.sink_input_id {
        let (current, muted) = backend
            .get_sink_volume(sink_id)
            .unwrap_or((target.last_volume, target.muted));
        let target_vol = apply_volume_delta(current, delta_percent, 150);
        let unmute = delta_percent > 0 && muted;
        backend.set_sink_volume(sink_id, target_vol, unmute)?;
        target.last_volume = target_vol;
        target.muted = if unmute { false } else { muted };
        return Ok(target_vol);
    }

    bail!("no controllable volume backend for {}", target.app_name)
}

#[cfg(target_os = "linux")]
impl VolumeControl for MprisBackend {
    fn get_volume(&self, player_id: &str) -> Result<f64> {
        let live = LiveVolumeBackend;
        if let Some(bus) = self.bus_name_for(player_id)
            && let Some(pct) = live.get_mpris_volume(bus)
        {
            return Ok((pct as f64) / 100.0);
        }
        if let Some(sink_id) = self.sink_id_for(player_id)
            && let Some((pct, _)) = live.get_sink_volume(sink_id)
        {
            return Ok((pct as f64) / 100.0);
        }
        // Fallback: locate matching discovered snapshot (for MPRIS players without Volume property)
        if let Some(snap) = discover_media().into_iter().find(|p| p.id == player_id)
            && let Some(pct) = snap.volume
        {
            return Ok((pct as f64) / 100.0);
        }
        bail!("volume unavailable for player '{player_id}'")
    }

    fn set_volume(&self, player_id: &str, level: f64) -> Result<f64> {
        let clamped = level.clamp(0.0, 1.5);
        let pct = (clamped * 100.0).round() as u32;
        let live = LiveVolumeBackend;

        if let Some(bus) = self.bus_name_for(player_id) {
            let mpris_pct = pct.min(100);
            if live.set_mpris_volume(bus, mpris_pct).is_ok() {
                return Ok((mpris_pct as f64) / 100.0);
            }
            if let Some(snap) = discover_media().into_iter().find(|p| p.id == player_id)
                && let Some(sink_id) = snap.sink_input_id
            {
                live.set_sink_volume(sink_id, pct, pct > 0)?;
                return Ok((pct as f64) / 100.0);
            }
            bail!("failed to set volume on '{player_id}'");
        }

        if let Some(sink_id) = self.sink_id_for(player_id) {
            live.set_sink_volume(sink_id, pct, pct > 0)?;
            return Ok((pct as f64) / 100.0);
        }

        bail!("unsupported player id '{player_id}'")
    }

    fn adjust_target_volume(&self, target: &mut SavedTarget, delta_percent: i32) -> Result<u32> {
        adjust_volume_with_backend(target, delta_percent, &LiveVolumeBackend)
    }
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
                bail!("mpris set unsupported");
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
                bail!("sink set failed");
            }
            *self.sink_volume.borrow_mut() = Some((percent, false));
            Ok(())
        }
    }

    fn sample_target(mpris_bus: Option<&str>, sink_id: Option<u32>, last_volume: u32) -> SavedTarget {
        SavedTarget {
            id: "mpris:org.mpris.MediaPlayer2.spotify".into(),
            app_key: "spotify".into(),
            app_name: "Spotify".into(),
            backend_id: mpris_bus.unwrap_or_default().to_string(),
            sink_input_id: sink_id,
            last_volume,
            muted: false,
        }
    }

    #[test]
    fn prefers_native_mpris_and_reads_live_volume_before_delta() {
        let mut target = sample_target(Some("org.mpris.MediaPlayer2.spotify"), Some(42), 80);
        let backend = FakeVolumeBackend::new(Some(35), Some((100, false)));

        let new_vol = adjust_volume_with_backend(&mut target, 5, &backend).unwrap();
        assert_eq!(new_vol, 40);
        assert_eq!(target.last_volume, 40);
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
        let mut target =
            sample_target(Some("org.mpris.MediaPlayer2.chromium.instance1"), Some(7), 90);
        let backend = FakeVolumeBackend::new(None, Some((60, false)));

        let new_vol = adjust_volume_with_backend(&mut target, 5, &backend).unwrap();
        assert_eq!(new_vol, 65);
        assert_eq!(target.last_volume, 65);
        assert_eq!(*backend.sink_volume.borrow(), Some((65, false)));
    }

    #[test]
    fn falls_back_to_sink_when_mpris_set_fails() {
        let mut target =
            sample_target(Some("org.mpris.MediaPlayer2.firefox.instance1"), Some(9), 50);
        let mut backend = FakeVolumeBackend::new(Some(100), Some((45, true)));
        backend.mpris_set_fails = true;

        let new_vol = adjust_volume_with_backend(&mut target, 5, &backend).unwrap();
        assert_eq!(new_vol, 50);
        assert_eq!(target.last_volume, 50);
        assert!(!target.muted);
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
        let mut mpris_target = sample_target(Some("org.mpris.MediaPlayer2.spotify"), Some(1), 98);
        let mpris_backend = FakeVolumeBackend::new(Some(98), Some((100, false)));
        assert_eq!(
            adjust_volume_with_backend(&mut mpris_target, 5, &mpris_backend).unwrap(),
            100
        );

        let mut sink_target = sample_target(None, Some(1), 148);
        let sink_backend = FakeVolumeBackend::new(None, Some((148, false)));
        assert_eq!(
            adjust_volume_with_backend(&mut sink_target, 5, &sink_backend).unwrap(),
            150
        );
    }

    #[test]
    fn discovered_volume_prefers_mpris_over_sink() {
        assert_eq!(resolve_discovered_volume(Some(42), Some(100)), 42);
        assert_eq!(resolve_discovered_volume(None, Some(65)), 65);
        assert_eq!(resolve_discovered_volume(None, None), 100);
    }
}
