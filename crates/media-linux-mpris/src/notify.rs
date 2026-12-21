#[cfg(target_os = "linux")]
use std::collections::HashMap;
#[cfg(target_os = "linux")]
use std::sync::{Mutex, OnceLock};

use media_core::PlayerSnapshot;

#[cfg(target_os = "linux")]
use crate::dbus::dbus_conn;

pub fn format_source_notification(item: &PlayerSnapshot) -> (String, String, String) {
    let summary = item.app_name.clone();
    let title = &item.metadata.title;
    let artist = &item.metadata.artist;
    let body = if !title.is_empty() && title != &item.app_name {
        if artist.is_empty() {
            title.clone()
        } else {
            format!("{title} · {artist}")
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

#[cfg(target_os = "linux")]
struct LiveNotificationBackend<'a>(&'a zbus::blocking::Connection);

#[cfg(target_os = "linux")]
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
        use zbus::zvariant::Value;
        let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
        hints.insert("transient", Value::Bool(true));
        hints.insert("urgency", Value::U8(0));
        hints.insert("desktop-entry", Value::Str("media-ctl".into()));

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
    item: &PlayerSnapshot,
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
#[cfg(target_os = "linux")]
pub fn notify_source_selected(item: &PlayerSnapshot) {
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
    use media_core::{PlaybackStatus, TrackMetadata};
    use std::cell::RefCell;
    use std::path::PathBuf;

    fn sample_snap() -> PlayerSnapshot {
        PlayerSnapshot {
            id: "mpris:spotify".into(),
            app_key: "spotify".into(),
            app_name: "Spotify".into(),
            backend_id: "org.mpris.MediaPlayer2.spotify".into(),
            metadata: TrackMetadata {
                title: "Time".into(),
                artist: "Pink Floyd".into(),
                ..TrackMetadata::default()
            },
            status: PlaybackStatus::Playing,
            timeline: None,
            shuffle: None,
            loop_status: None,
            can_seek: true,
            icon_path: Some(PathBuf::from("/tmp/spotify.png")),
            icon_glyph: "♫".into(),
            #[cfg(feature = "volume")]
            volume: Some(100),
            #[cfg(feature = "volume")]
            muted: false,
            #[cfg(feature = "volume")]
            sink_input_id: None,
        }
    }

    #[test]
    fn formats_source_notification_with_track_artist_and_icon_fallbacks() {
        let base = sample_snap();
        assert_eq!(
            format_source_notification(&base),
            (
                "Spotify".into(),
                "Time · Pink Floyd".into(),
                "/tmp/spotify.png".into()
            )
        );

        let mut no_artist = base.clone();
        no_artist.metadata.artist.clear();
        no_artist.icon_path = None;
        assert_eq!(
            format_source_notification(&no_artist),
            ("Spotify".into(), "Time".into(), "media-overlay".into())
        );

        let mut same_title = base;
        same_title.metadata.title = "Spotify".into();
        same_title.metadata.artist.clear();
        same_title.status = PlaybackStatus::Paused;
        same_title.icon_path = None;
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
        let mut item = sample_snap();
        item.metadata.artist.clear();
        item.icon_path = None;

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
}
