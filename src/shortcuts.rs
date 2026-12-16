use std::thread;

use anyhow::Result;
use async_channel::{Receiver, Sender};
use futures_lite::StreamExt;
use zbus::zvariant::OwnedObjectPath;
use zbus::{Connection, proxy};

use crate::config::ResolvedKeybindings;
use crate::ipc::DaemonCommand;

const COMPONENT_UNIQUE: &str = "media-overlay";
const COMPONENT_FRIENDLY: &str = "Media Overlay";

// KGlobalAccel flags: SetPresent (0x2) | NoAutoloading (0x4)
const SET_PRESENT_NO_AUTOLOADING: u32 = 0x2 | 0x4;

#[derive(Debug, Clone, Copy)]
enum ShortcutKind {
    PlayPause,
    NextTrack,
    PrevTrack,
    SeekForward,
    SeekBackward,
    VolumeUp,
    VolumeDown,
    ToggleOverlay,
}

impl ShortcutKind {
    fn to_command(self) -> DaemonCommand {
        match self {
            Self::PlayPause => DaemonCommand::PlayPause,
            Self::NextTrack => DaemonCommand::NextTrack,
            Self::PrevTrack => DaemonCommand::PrevTrack,
            Self::SeekForward => DaemonCommand::SeekForward,
            Self::SeekBackward => DaemonCommand::SeekBackward,
            Self::VolumeUp => DaemonCommand::VolumeUp,
            Self::VolumeDown => DaemonCommand::VolumeDown,
            Self::ToggleOverlay => DaemonCommand::ToggleOverlay,
        }
    }
}

#[derive(Debug, Clone)]
struct ShortcutSpec {
    action_unique: &'static str,
    action_friendly: &'static str,
    key: i32,
    kind: ShortcutKind,
    allow_repeat: bool,
}

fn build_specs(kb: &ResolvedKeybindings) -> Vec<ShortcutSpec> {
    vec![
        ShortcutSpec {
            action_unique: "play-pause",
            action_friendly: "Toggle Selected Media Playback",
            key: kb.play_pause.qt_key,
            kind: ShortcutKind::PlayPause,
            allow_repeat: false,
        },
        ShortcutSpec {
            action_unique: "next",
            action_friendly: "Selected Media Next Track",
            key: kb.next.qt_key,
            kind: ShortcutKind::NextTrack,
            allow_repeat: false,
        },
        ShortcutSpec {
            action_unique: "previous",
            action_friendly: "Selected Media Previous Track",
            key: kb.previous.qt_key,
            kind: ShortcutKind::PrevTrack,
            allow_repeat: false,
        },
        ShortcutSpec {
            action_unique: "seek-forward",
            action_friendly: "Selected Media Seek Forward",
            key: kb.seek_forward.qt_key,
            kind: ShortcutKind::SeekForward,
            allow_repeat: true,
        },
        ShortcutSpec {
            action_unique: "seek-backward",
            action_friendly: "Selected Media Seek Backward",
            key: kb.seek_backward.qt_key,
            kind: ShortcutKind::SeekBackward,
            allow_repeat: true,
        },
        ShortcutSpec {
            action_unique: "volume-up",
            action_friendly: "Selected Media Volume Up",
            key: kb.volume_up.qt_key,
            kind: ShortcutKind::VolumeUp,
            allow_repeat: true,
        },
        ShortcutSpec {
            action_unique: "volume-down",
            action_friendly: "Selected Media Volume Down",
            key: kb.volume_down.qt_key,
            kind: ShortcutKind::VolumeDown,
            allow_repeat: true,
        },
        ShortcutSpec {
            action_unique: "toggle-overlay",
            action_friendly: "Toggle Media Overlay",
            key: kb.toggle_overlay.qt_key,
            kind: ShortcutKind::ToggleOverlay,
            allow_repeat: false,
        },
    ]
}

type ShortcutInfoTuple = (
    String,
    String,
    String,
    String,
    String,
    String,
    Vec<i32>,
    Vec<i32>,
);

#[proxy(
    interface = "org.kde.KGlobalAccel",
    default_service = "org.kde.kglobalaccel",
    default_path = "/kglobalaccel"
)]
trait KGlobalAccel {
    #[zbus(name = "doRegister")]
    fn do_register(&self, action_id: Vec<String>) -> zbus::Result<()>;

    #[zbus(name = "setShortcut")]
    fn set_shortcut(
        &self,
        action_id: Vec<String>,
        keys: Vec<i32>,
        flags: u32,
    ) -> zbus::Result<Vec<i32>>;

    #[zbus(name = "setForeignShortcut")]
    fn set_foreign_shortcut(&self, action_id: Vec<String>, keys: Vec<i32>) -> zbus::Result<()>;

    #[zbus(name = "getGlobalShortcutsByKey")]
    fn get_global_shortcuts_by_key(&self, key: i32) -> zbus::Result<Vec<ShortcutInfoTuple>>;

    #[zbus(name = "getComponent")]
    fn get_component(&self, component_unique: &str) -> zbus::Result<OwnedObjectPath>;
}

#[proxy(
    interface = "org.kde.kglobalaccel.Component",
    default_service = "org.kde.kglobalaccel"
)]
trait KGlobalAccelComponent {
    #[zbus(signal, name = "globalShortcutPressed")]
    fn global_shortcut_pressed(
        &self,
        component_unique: String,
        shortcut_unique: String,
        timestamp: i64,
    ) -> zbus::Result<()>;

    #[zbus(signal, name = "globalShortcutRepeated")]
    fn global_shortcut_repeated(
        &self,
        component_unique: String,
        shortcut_unique: String,
        timestamp: i64,
    ) -> zbus::Result<()>;
}

pub fn spawn_global_shortcuts(
    tx: Sender<DaemonCommand>,
    initial_kb: ResolvedKeybindings,
    reload_rx: Receiver<ResolvedKeybindings>,
) {
    let _ = thread::Builder::new()
        .name("media-overlay-shortcuts".into())
        .spawn(move || {
            async_io::block_on(async move {
                if let Err(err) = run_kglobalaccel_loop(tx, initial_kb, reload_rx).await {
                    eprintln!("[media-overlay] global shortcuts unavailable: {err:#}");
                }
            });
        });
}

async fn apply_specs(kga: &KGlobalAccelProxy<'_>, specs: &[ShortcutSpec]) -> Result<()> {
    for spec in specs {
        if let Ok(existing) = kga.get_global_shortcuts_by_key(spec.key).await {
            for (unique, friendly, comp_unique, comp_friendly, _, _, _, _) in existing {
                if comp_unique != COMPONENT_UNIQUE {
                    let foreign_id = vec![
                        comp_unique.clone(),
                        unique.clone(),
                        comp_friendly,
                        friendly,
                    ];
                    if let Err(err) = kga.set_foreign_shortcut(foreign_id, vec![]).await {
                        eprintln!(
                            "[media-overlay] failed to unbind conflicting shortcut {comp_unique}/{unique}: {err}"
                        );
                    } else {
                        eprintln!(
                            "[media-overlay] overrode conflicting shortcut {comp_unique}/{unique} for {}",
                            spec.action_unique
                        );
                    }
                }
            }
        }

        let action_id = vec![
            COMPONENT_UNIQUE.to_string(),
            spec.action_unique.to_string(),
            COMPONENT_FRIENDLY.to_string(),
            spec.action_friendly.to_string(),
        ];

        kga.do_register(action_id.clone()).await?;
        let assigned = kga
            .set_shortcut(action_id, vec![spec.key], SET_PRESENT_NO_AUTOLOADING)
            .await?;
        eprintln!(
            "[media-overlay] registered global shortcut {} -> {:?}",
            spec.action_unique, assigned
        );
    }
    Ok(())
}

async fn run_kglobalaccel_loop(
    tx: Sender<DaemonCommand>,
    initial_kb: ResolvedKeybindings,
    reload_rx: Receiver<ResolvedKeybindings>,
) -> Result<()> {
    let conn = Connection::session().await?;
    let kga = KGlobalAccelProxy::new(&conn).await?;

    let mut specs = build_specs(&initial_kb);
    apply_specs(&kga, &specs).await?;

    let comp_path = kga.get_component(COMPONENT_UNIQUE).await?;
    let component = KGlobalAccelComponentProxy::builder(&conn)
        .path(comp_path)?
        .build()
        .await?;

    let pressed = component.receive_global_shortcut_pressed().await?;
    let repeated = component.receive_global_shortcut_repeated().await?;

    enum Event {
        Pressed(String),
        Repeated(String),
        Reload(ResolvedKeybindings),
    }

    let pressed_stream = pressed.map(|sig| sig.args().ok().map(|a| Event::Pressed(a.shortcut_unique)));
    let repeated_stream = repeated.map(|sig| sig.args().ok().map(|a| Event::Repeated(a.shortcut_unique)));
    let reload_stream = reload_rx.map(|kb| Some(Event::Reload(kb)));

    let key_stream = futures_lite::stream::or(pressed_stream, repeated_stream);
    let mut merged = std::pin::pin!(futures_lite::stream::or(key_stream, reload_stream));

    while let Some(maybe_event) = merged.next().await {
        let Some(event) = maybe_event else {
            continue;
        };
        match event {
            Event::Reload(new_kb) => {
                specs = build_specs(&new_kb);
                if let Err(err) = apply_specs(&kga, &specs).await {
                    eprintln!("[media-overlay] failed to rebind global shortcuts: {err:#}");
                }
            }
            Event::Pressed(action) => {
                if let Some(spec) = specs.iter().find(|s| s.action_unique == action) {
                    if tx.send(spec.kind.to_command()).await.is_err() {
                        break;
                    }
                }
            }
            Event::Repeated(action) => {
                if let Some(spec) = specs.iter().find(|s| s.action_unique == action) {
                    if spec.allow_repeat && tx.send(spec.kind.to_command()).await.is_err() {
                        break;
                    }
                }
            }
        }
    }

    Ok(())
}
