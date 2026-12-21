use std::sync::mpsc::{self, Receiver};
use std::thread;

use anyhow::Result;
use futures_lite::StreamExt;
use media_core::MediaEvent;
use zbus::{Connection, MatchRule, MessageStream};

use crate::discovery::discover_media;

/// Spawns a background D-Bus signal listener for MPRIS property and bus-name changes.
pub fn spawn_watcher() -> Result<Receiver<MediaEvent>> {
    let (tx, rx) = mpsc::channel();

    thread::Builder::new()
        .name("media-mpris-watch".into())
        .spawn(move || {
            async_io::block_on(async move {
                let Ok(conn) = Connection::session().await else {
                    return;
                };

                let props_rule = MatchRule::builder()
                    .msg_type(zbus::message::Type::Signal)
                    .interface("org.freedesktop.DBus.Properties")
                    .ok()
                    .and_then(|b| b.member("PropertiesChanged").ok())
                    .and_then(|b| b.path("/org/mpris/MediaPlayer2").ok())
                    .map(|b| b.build());

                let names_rule = MatchRule::builder()
                    .msg_type(zbus::message::Type::Signal)
                    .interface("org.freedesktop.DBus")
                    .ok()
                    .and_then(|b| b.member("NameOwnerChanged").ok())
                    .map(|b| b.build());

                if let Some(rule) = props_rule {
                    let _ = conn
                        .call_method(
                            Some("org.freedesktop.DBus"),
                            "/org/freedesktop/DBus",
                            Some("org.freedesktop.DBus"),
                            "AddMatch",
                            &(rule.to_string(),),
                        )
                        .await;
                }
                if let Some(rule) = names_rule {
                    let _ = conn
                        .call_method(
                            Some("org.freedesktop.DBus"),
                            "/org/freedesktop/DBus",
                            Some("org.freedesktop.DBus"),
                            "AddMatch",
                            &(rule.to_string(),),
                        )
                        .await;
                }

                let mut stream = MessageStream::from(&conn);
                while let Some(msg) = stream.next().await {
                    let Ok(msg) = msg else {
                        continue;
                    };
                    let header = msg.header();
                    let iface = header.interface().map(|i| i.as_str()).unwrap_or_default();
                    let member = header.member().map(|m| m.as_str()).unwrap_or_default();
                    let path = header.path().map(|p| p.as_str()).unwrap_or_default();

                    let relevant = if iface == "org.freedesktop.DBus.Properties"
                        && member == "PropertiesChanged"
                        && path == "/org/mpris/MediaPlayer2"
                    {
                        true
                    } else if iface == "org.freedesktop.DBus" && member == "NameOwnerChanged" {
                        msg.body()
                            .deserialize::<(String, String, String)>()
                            .is_ok_and(|(name, _, _)| name.starts_with("org.mpris.MediaPlayer2."))
                    } else {
                        false
                    };

                    if relevant && tx.send(MediaEvent::SnapshotUpdated(discover_media())).is_err() {
                        break;
                    }
                }
            });
        })?;

    Ok(rx)
}
