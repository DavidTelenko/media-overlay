use std::collections::HashMap;
#[cfg(feature = "volume")]
use std::process::Command;
use std::sync::mpsc::Receiver;

use anyhow::{Context, Result, bail};
use media_core::{LoopStatus, MediaBackend, MediaEvent, PlayerSnapshot, SeekOffset};
use zbus::zvariant::{ObjectPath, OwnedValue, Value};

use crate::dbus::{dbus_conn, extract_i64, extract_str};
use crate::discovery::discover_media;
use crate::signals;

/// Linux MPRIS v2 D-Bus media backend (plus optional PipeWire/pactl volume support).
#[derive(Debug, Default, Clone)]
pub struct MprisBackend;

impl MprisBackend {
    pub fn new() -> Self {
        Self
    }

    pub(crate) fn bus_name_for<'a>(&self, player_id: &'a str) -> Option<&'a str> {
        if let Some(bus) = player_id.strip_prefix("mpris:") {
            Some(bus)
        } else if player_id.starts_with("org.mpris.MediaPlayer2.") {
            Some(player_id)
        } else {
            None
        }
    }

    #[cfg(feature = "volume")]
    pub(crate) fn sink_id_for(&self, player_id: &str) -> Option<u32> {
        player_id
            .strip_prefix("sink:")
            .and_then(|s| s.parse::<u32>().ok())
    }

    fn call_player_method(&self, bus_name: &str, method: &str) -> Result<()> {
        let conn = dbus_conn().context("D-Bus session connection unavailable")?;
        conn.call_method(
            Some(bus_name),
            "/org/mpris/MediaPlayer2",
            Some("org.mpris.MediaPlayer2.Player"),
            method,
            &(),
        )
        .with_context(|| format!("MPRIS {method} failed on {bus_name}"))?;
        Ok(())
    }

    fn current_track_id(&self, bus_name: &str) -> Option<String> {
        let conn = dbus_conn()?;
        let reply = conn
            .call_method(
                Some(bus_name),
                "/org/mpris/MediaPlayer2",
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &("org.mpris.MediaPlayer2.Player", "Metadata"),
            )
            .ok()?;
        let val: OwnedValue = reply.body().deserialize().ok()?;
        let meta = <HashMap<String, OwnedValue>>::try_from(val).ok()?;
        meta.get("mpris:trackid")
            .and_then(|v| extract_str(&Value::from(v.clone())))
            .filter(|s| !s.is_empty())
    }
}

impl MediaBackend for MprisBackend {
    fn list_players(&self) -> Result<Vec<PlayerSnapshot>> {
        Ok(discover_media())
    }

    fn play(&self, player_id: &str) -> Result<()> {
        if let Some(bus) = self.bus_name_for(player_id) {
            return self.call_player_method(bus, "Play");
        }
        #[cfg(feature = "volume")]
        if let Some(sink_id) = self.sink_id_for(player_id) {
            Command::new("pactl")
                .args(["set-sink-input-mute", &sink_id.to_string(), "0"])
                .status()
                .context("failed to run pactl set-sink-input-mute")?;
            return Ok(());
        }
        bail!("unsupported player id '{player_id}'")
    }

    fn pause(&self, player_id: &str) -> Result<()> {
        if let Some(bus) = self.bus_name_for(player_id) {
            return self.call_player_method(bus, "Pause");
        }
        #[cfg(feature = "volume")]
        if let Some(sink_id) = self.sink_id_for(player_id) {
            Command::new("pactl")
                .args(["set-sink-input-mute", &sink_id.to_string(), "1"])
                .status()
                .context("failed to run pactl set-sink-input-mute")?;
            return Ok(());
        }
        bail!("unsupported player id '{player_id}'")
    }

    fn play_pause(&self, player_id: &str) -> Result<()> {
        if let Some(bus) = self.bus_name_for(player_id) {
            return self.call_player_method(bus, "PlayPause");
        }
        #[cfg(feature = "volume")]
        if let Some(sink_id) = self.sink_id_for(player_id) {
            Command::new("pactl")
                .args(["set-sink-input-mute", &sink_id.to_string(), "toggle"])
                .status()
                .context("failed to run pactl set-sink-input-mute")?;
            return Ok(());
        }
        bail!("unsupported player id '{player_id}'")
    }

    fn stop(&self, player_id: &str) -> Result<()> {
        let Some(bus) = self.bus_name_for(player_id) else {
            return Ok(());
        };
        self.call_player_method(bus, "Stop")
    }

    fn next(&self, player_id: &str) -> Result<()> {
        let Some(bus) = self.bus_name_for(player_id) else {
            return Ok(());
        };
        self.call_player_method(bus, "Next")
    }

    fn previous(&self, player_id: &str) -> Result<()> {
        let Some(bus) = self.bus_name_for(player_id) else {
            return Ok(());
        };
        self.call_player_method(bus, "Previous")
    }

    fn seek(&self, player_id: &str, offset: SeekOffset) -> Result<()> {
        let Some(bus) = self.bus_name_for(player_id) else {
            return Ok(());
        };
        let conn = dbus_conn().context("D-Bus session connection unavailable")?;
        match offset {
            SeekOffset::Relative(delta_us) => {
                conn.call_method(
                    Some(bus),
                    "/org/mpris/MediaPlayer2",
                    Some("org.mpris.MediaPlayer2.Player"),
                    "Seek",
                    &(delta_us,),
                )
                .with_context(|| format!("MPRIS Seek failed on {bus}"))?;
            }
            SeekOffset::Absolute(target_us) => {
                let target_us = target_us.max(0);
                if let Some(track_id) = self.current_track_id(bus)
                    && let Ok(obj_path) = ObjectPath::try_from(track_id.as_str())
                {
                    conn.call_method(
                        Some(bus),
                        "/org/mpris/MediaPlayer2",
                        Some("org.mpris.MediaPlayer2.Player"),
                        "SetPosition",
                        &(obj_path, target_us),
                    )
                    .with_context(|| format!("MPRIS SetPosition failed on {bus}"))?;
                    return Ok(());
                }
                let current = self.position(player_id)?.unwrap_or(0);
                let delta = target_us.saturating_sub(current);
                conn.call_method(
                    Some(bus),
                    "/org/mpris/MediaPlayer2",
                    Some("org.mpris.MediaPlayer2.Player"),
                    "Seek",
                    &(delta,),
                )
                .with_context(|| format!("MPRIS relative fallback Seek failed on {bus}"))?;
            }
        }
        Ok(())
    }

    fn position(&self, player_id: &str) -> Result<Option<i64>> {
        let Some(bus) = self.bus_name_for(player_id) else {
            return Ok(None);
        };
        let conn = dbus_conn().context("D-Bus session connection unavailable")?;
        let reply = conn.call_method(
            Some(bus),
            "/org/mpris/MediaPlayer2",
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &("org.mpris.MediaPlayer2.Player", "Position"),
        );
        let Ok(reply) = reply else {
            return Ok(None);
        };
        let Ok(val) = reply.body().deserialize::<OwnedValue>() else {
            return Ok(None);
        };
        Ok(extract_i64(&Value::from(val)))
    }

    fn set_shuffle(&self, player_id: &str, shuffle: bool) -> Result<()> {
        let Some(bus) = self.bus_name_for(player_id) else {
            return Ok(());
        };
        let conn = dbus_conn().context("D-Bus session connection unavailable")?;
        conn.call_method(
            Some(bus),
            "/org/mpris/MediaPlayer2",
            Some("org.freedesktop.DBus.Properties"),
            "Set",
            &(
                "org.mpris.MediaPlayer2.Player",
                "Shuffle",
                Value::Bool(shuffle),
            ),
        )
        .with_context(|| format!("MPRIS set Shuffle failed on {bus}"))?;
        Ok(())
    }

    fn set_loop_status(&self, player_id: &str, status: LoopStatus) -> Result<()> {
        let Some(bus) = self.bus_name_for(player_id) else {
            return Ok(());
        };
        let conn = dbus_conn().context("D-Bus session connection unavailable")?;
        let status_str = status.to_string();
        conn.call_method(
            Some(bus),
            "/org/mpris/MediaPlayer2",
            Some("org.freedesktop.DBus.Properties"),
            "Set",
            &(
                "org.mpris.MediaPlayer2.Player",
                "LoopStatus",
                Value::Str(status_str.as_str().into()),
            ),
        )
        .with_context(|| format!("MPRIS set LoopStatus failed on {bus}"))?;
        Ok(())
    }

    fn watch(&self) -> Result<Receiver<MediaEvent>> {
        signals::spawn_watcher()
    }
}
