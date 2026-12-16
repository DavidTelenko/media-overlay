use std::process::Command;
use std::thread;

use anyhow::{Context, Result};
use async_channel::{Receiver, Sender};
use futures_lite::StreamExt;
use zbus::zvariant::OwnedObjectPath;
use zbus::{Connection, proxy};

use crate::config::ResolvedKeybindings;
use crate::ipc::DaemonCommand;

const COMPONENT_UNIQUE: &str = "media-overlay";
const COMPONENT_FRIENDLY: &str = "Media Overlay";

const GNOME_MEDIA_KEYS_SCHEMA: &str = "org.gnome.settings-daemon.plugins.media-keys";
const GNOME_CUSTOM_KEYBINDING_SCHEMA: &str =
    "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding";
const GNOME_CUSTOM_PATH_PREFIX: &str =
    "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/media-overlay-";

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
    NextSource,
    PrevSource,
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
            Self::NextSource => DaemonCommand::NextSource,
            Self::PrevSource => DaemonCommand::PrevSource,
            Self::ToggleOverlay => DaemonCommand::ToggleOverlay,
        }
    }
}

#[derive(Debug, Clone)]
struct ShortcutSpec {
    action_unique: &'static str,
    action_friendly: &'static str,
    key: i32,
    gtk_accel: String,
    kind: ShortcutKind,
    allow_repeat: bool,
}

fn build_specs(kb: &ResolvedKeybindings) -> Vec<ShortcutSpec> {
    vec![
        ShortcutSpec {
            action_unique: "play-pause",
            action_friendly: "Toggle Selected Media Playback",
            key: kb.play_pause.qt_key,
            gtk_accel: kb.play_pause.gtk_accel.clone(),
            kind: ShortcutKind::PlayPause,
            allow_repeat: false,
        },
        ShortcutSpec {
            action_unique: "next",
            action_friendly: "Selected Media Next Track",
            key: kb.next.qt_key,
            gtk_accel: kb.next.gtk_accel.clone(),
            kind: ShortcutKind::NextTrack,
            allow_repeat: false,
        },
        ShortcutSpec {
            action_unique: "previous",
            action_friendly: "Selected Media Previous Track",
            key: kb.previous.qt_key,
            gtk_accel: kb.previous.gtk_accel.clone(),
            kind: ShortcutKind::PrevTrack,
            allow_repeat: false,
        },
        ShortcutSpec {
            action_unique: "seek-forward",
            action_friendly: "Selected Media Seek Forward",
            key: kb.seek_forward.qt_key,
            gtk_accel: kb.seek_forward.gtk_accel.clone(),
            kind: ShortcutKind::SeekForward,
            allow_repeat: true,
        },
        ShortcutSpec {
            action_unique: "seek-backward",
            action_friendly: "Selected Media Seek Backward",
            key: kb.seek_backward.qt_key,
            gtk_accel: kb.seek_backward.gtk_accel.clone(),
            kind: ShortcutKind::SeekBackward,
            allow_repeat: true,
        },
        ShortcutSpec {
            action_unique: "volume-up",
            action_friendly: "Selected Media Volume Up",
            key: kb.volume_up.qt_key,
            gtk_accel: kb.volume_up.gtk_accel.clone(),
            kind: ShortcutKind::VolumeUp,
            allow_repeat: true,
        },
        ShortcutSpec {
            action_unique: "volume-down",
            action_friendly: "Selected Media Volume Down",
            key: kb.volume_down.qt_key,
            gtk_accel: kb.volume_down.gtk_accel.clone(),
            kind: ShortcutKind::VolumeDown,
            allow_repeat: true,
        },
        ShortcutSpec {
            action_unique: "next-source",
            action_friendly: "Select Next Media Source",
            key: kb.next_source.qt_key,
            gtk_accel: kb.next_source.gtk_accel.clone(),
            kind: ShortcutKind::NextSource,
            allow_repeat: false,
        },
        ShortcutSpec {
            action_unique: "previous-source",
            action_friendly: "Select Previous Media Source",
            key: kb.previous_source.qt_key,
            gtk_accel: kb.previous_source.gtk_accel.clone(),
            kind: ShortcutKind::PrevSource,
            allow_repeat: false,
        },
        ShortcutSpec {
            action_unique: "toggle-overlay",
            action_friendly: "Toggle Media Overlay",
            key: kb.toggle_overlay.qt_key,
            gtk_accel: kb.toggle_overlay.gtk_accel.clone(),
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
                if let Err(kga_err) =
                    run_kglobalaccel_loop(tx, initial_kb.clone(), reload_rx.clone()).await
                {
                    if is_gnome_shortcuts_available() {
                        if let Err(gnome_err) =
                            run_gnome_shortcuts_loop(initial_kb, reload_rx).await
                        {
                            eprintln!(
                                "[media-overlay] GNOME global shortcuts failed: {gnome_err:#}"
                            );
                        }
                        return;
                    }
                    eprintln!("[media-overlay] global shortcuts unavailable: {kga_err:#}");
                }
            });
        });
}

fn action_id_for(spec: &ShortcutSpec) -> Vec<String> {
    vec![
        COMPONENT_UNIQUE.to_string(),
        spec.action_unique.to_string(),
        COMPONENT_FRIENDLY.to_string(),
        spec.action_friendly.to_string(),
    ]
}

async fn apply_specs(kga: &KGlobalAccelProxy<'_>, specs: &[ShortcutSpec]) -> Result<()> {
    // Clear existing bindings for our actions first so swapping or reassigning
    // keys between media-overlay actions on live reload cannot self-conflict.
    for spec in specs {
        let action_id = action_id_for(spec);
        kga.do_register(action_id.clone()).await?;
        let _ = kga
            .set_shortcut(action_id, vec![], SET_PRESENT_NO_AUTOLOADING)
            .await;
    }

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

        let action_id = action_id_for(spec);
        let assigned = kga
            .set_shortcut(action_id, vec![spec.key], SET_PRESENT_NO_AUTOLOADING)
            .await?;
        if assigned.is_empty() || assigned == [0] {
            eprintln!(
                "[media-overlay] warning: global shortcut {} failed to bind key {:#x} (assigned {:?})",
                spec.action_unique, spec.key, assigned
            );
        } else {
            eprintln!(
                "[media-overlay] registered global shortcut {} -> {:?}",
                spec.action_unique, assigned
            );
        }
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
    let comp = KGlobalAccelComponentProxy::builder(&conn)
        .path(comp_path)?
        .build()
        .await?;

    let pressed = comp.receive_global_shortcut_pressed().await?;
    let repeated = comp.receive_global_shortcut_repeated().await?;

    enum Event {
        Pressed(String),
        Repeated(String),
        Reload(Box<ResolvedKeybindings>),
    }

    let pressed_stream = pressed.filter_map(|sig| {
        let args = sig.args().ok()?;
        if args.component_unique == COMPONENT_UNIQUE {
            Some(Event::Pressed(args.shortcut_unique))
        } else {
            None
        }
    });

    let repeated_stream = repeated.filter_map(|sig| {
        let args = sig.args().ok()?;
        if args.component_unique == COMPONENT_UNIQUE {
            Some(Event::Repeated(args.shortcut_unique))
        } else {
            None
        }
    });

    let reload_stream = reload_rx.map(|kb| Event::Reload(Box::new(kb)));

    let mut merged = std::pin::pin!(futures_lite::stream::or(
        futures_lite::stream::or(pressed_stream, repeated_stream),
        reload_stream
    ));

    while let Some(event) = merged.next().await {
        match event {
            Event::Reload(new_kb) => {
                specs = build_specs(&new_kb);
                if let Err(err) = apply_specs(&kga, &specs).await {
                    eprintln!("[media-overlay] failed to rebind global shortcuts: {err:#}");
                }
            }
            Event::Pressed(action) => {
                if let Some(spec) = specs.iter().find(|s| s.action_unique == action)
                    && tx.send(spec.kind.to_command()).await.is_err()
                {
                    break;
                }
            }
            Event::Repeated(action) => {
                if let Some(spec) = specs.iter().find(|s| s.action_unique == action)
                    && spec.allow_repeat
                    && tx.send(spec.kind.to_command()).await.is_err()
                {
                    break;
                }
            }
        }
    }

    Ok(())
}

fn is_gnome_shortcuts_available() -> bool {
    Command::new("gsettings")
        .args(["list-keys", GNOME_MEDIA_KEYS_SCHEMA])
        .output()
        .is_ok_and(|o| o.status.success())
}

fn current_exe_command() -> String {
    std::env::current_exe()
        .ok()
        .map(|p| std::fs::canonicalize(&p).unwrap_or(p))
        .and_then(|p| p.to_str().map(ToOwned::to_owned))
        .unwrap_or_else(|| "media-overlay".to_string())
}

fn read_gnome_custom_paths() -> Result<Vec<String>> {
    let out = Command::new("gsettings")
        .args(["get", GNOME_MEDIA_KEYS_SCHEMA, "custom-keybindings"])
        .output()
        .context("failed to invoke gsettings get")?;
    if !out.status.success() {
        anyhow::bail!(
            "gsettings get custom-keybindings failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(parse_gsettings_str_list(&String::from_utf8_lossy(
        &out.stdout,
    )))
}

fn write_gnome_custom_paths(paths: &[String]) -> Result<()> {
    let val = format_gsettings_str_list(paths);
    let out = Command::new("gsettings")
        .args(["set", GNOME_MEDIA_KEYS_SCHEMA, "custom-keybindings", &val])
        .output()
        .context("failed to invoke gsettings set")?;
    if !out.status.success() {
        anyhow::bail!(
            "gsettings set custom-keybindings failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

fn read_gnome_binding(path: &str) -> Option<String> {
    let schema = format!("{GNOME_CUSTOM_KEYBINDING_SCHEMA}:{path}");
    let out = Command::new("gsettings")
        .args(["get", &schema, "binding"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
    Some(raw.trim_matches('\'').to_string())
}

fn normalize_gtk_accel(accel: &str) -> String {
    let lower = accel.trim().to_ascii_lowercase();
    let mut mods: Vec<&str> = Vec::new();
    let mut rest = lower.as_str();
    while let Some(after_open) = rest.strip_prefix('<') {
        let Some(end) = after_open.find('>') else {
            break;
        };
        let token = &after_open[..end];
        let canonical = match token {
            "ctrl" | "control" | "primary" => "control",
            other => other,
        };
        mods.push(canonical);
        rest = &after_open[end + 1..];
    }
    mods.sort_unstable();
    mods.dedup();
    let mut out = String::new();
    for m in mods {
        out.push('<');
        out.push_str(m);
        out.push('>');
    }
    out.push_str(rest);
    out
}

fn apply_gnome_specs(specs: &[ShortcutSpec]) -> Result<()> {
    let exe = current_exe_command();
    let existing_paths = read_gnome_custom_paths()?;

    let preserved: Vec<String> = existing_paths
        .into_iter()
        .filter(|p| !p.starts_with(GNOME_CUSTOM_PATH_PREFIX))
        .collect();

    let foreign_bindings: Vec<(String, String)> = preserved
        .iter()
        .filter_map(|p| {
            let binding = read_gnome_binding(p)?;
            if binding.is_empty() {
                None
            } else {
                Some((p.clone(), normalize_gtk_accel(&binding)))
            }
        })
        .collect();

    let mut managed_paths = Vec::with_capacity(specs.len());
    for spec in specs {
        let Some(wire_cmd) = spec.kind.to_command().to_wire() else {
            continue;
        };
        let norm = normalize_gtk_accel(&spec.gtk_accel);
        for (foreign_path, foreign_norm) in &foreign_bindings {
            if foreign_norm == &norm {
                eprintln!(
                    "[media-overlay] warning: GNOME custom shortcut {foreign_path} also binds '{}' (may shadow '{}')",
                    spec.gtk_accel, spec.action_unique
                );
            }
        }

        let path = format!("{GNOME_CUSTOM_PATH_PREFIX}{}/", spec.action_unique);
        let schema = format!("{GNOME_CUSTOM_KEYBINDING_SCHEMA}:{path}");
        let command = format!("{exe} {wire_cmd}");

        for (key, value) in [
            ("name", spec.action_friendly),
            ("command", command.as_str()),
            ("binding", spec.gtk_accel.as_str()),
        ] {
            let status = Command::new("gsettings")
                .args(["set", &schema, key, value])
                .status()
                .with_context(|| format!("failed to set {schema} {key}"))?;
            if !status.success() {
                anyhow::bail!("gsettings set {schema} {key} exited with {status}");
            }
        }
        managed_paths.push(path);
    }

    let mut all_paths = preserved;
    all_paths.extend(managed_paths);
    write_gnome_custom_paths(&all_paths)?;
    eprintln!(
        "[media-overlay] registered {} GNOME global shortcuts via gsettings",
        specs.len()
    );
    Ok(())
}

async fn run_gnome_shortcuts_loop(
    initial_kb: ResolvedKeybindings,
    reload_rx: Receiver<ResolvedKeybindings>,
) -> Result<()> {
    let specs = build_specs(&initial_kb);
    apply_gnome_specs(&specs)?;

    while let Ok(new_kb) = reload_rx.recv().await {
        let specs = build_specs(&new_kb);
        if let Err(err) = apply_gnome_specs(&specs) {
            eprintln!("[media-overlay] failed to rebind GNOME global shortcuts: {err:#}");
        }
    }
    Ok(())
}

fn parse_gsettings_str_list(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    let inner = trimmed
        .strip_prefix("@as ")
        .unwrap_or(trimmed)
        .trim()
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or("")
        .trim();
    if inner.is_empty() {
        return Vec::new();
    }
    inner
        .split(',')
        .map(str::trim)
        .filter_map(|item| {
            let unquoted = item
                .strip_prefix('\'')
                .and_then(|s| s.strip_suffix('\''))
                .or_else(|| item.strip_prefix('"').and_then(|s| s.strip_suffix('"')))
                .unwrap_or(item);
            if unquoted.is_empty() {
                None
            } else {
                Some(unquoted.to_string())
            }
        })
        .collect()
}

fn format_gsettings_str_list(items: &[String]) -> String {
    if items.is_empty() {
        return "@as []".to_string();
    }
    let quoted: Vec<String> = items.iter().map(|s| format!("'{s}'")).collect();
    format!("[{}]", quoted.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats_gsettings_string_lists() {
        assert_eq!(parse_gsettings_str_list("@as []"), Vec::<String>::new());
        assert_eq!(parse_gsettings_str_list("[]"), Vec::<String>::new());
        assert_eq!(
            parse_gsettings_str_list("['/a/custom0/', '/a/custom1/']"),
            vec!["/a/custom0/".to_string(), "/a/custom1/".to_string()]
        );
        assert_eq!(format_gsettings_str_list(&[]), "@as []");
        assert_eq!(
            format_gsettings_str_list(&["/a/".into(), "/b/".into()]),
            "['/a/', '/b/']"
        );
    }

    #[test]
    fn normalizes_gtk_accelerators_independent_of_modifier_order() {
        assert_eq!(
            normalize_gtk_accel("<Shift><Alt>n"),
            normalize_gtk_accel("<Alt><Shift>N")
        );
        assert_eq!(
            normalize_gtk_accel("<Ctrl><Alt>p"),
            normalize_gtk_accel("<Control><Alt>p")
        );
    }

    #[test]
    fn build_specs_includes_source_cycling_shortcuts() {
        let kb = ResolvedKeybindings {
            toggle_overlay: crate::config::parse_keybinding("Alt+M").unwrap(),
            play_pause: crate::config::parse_keybinding("Alt+P").unwrap(),
            next: crate::config::parse_keybinding("Alt+N").unwrap(),
            previous: crate::config::parse_keybinding("Alt+Shift+N").unwrap(),
            seek_forward: crate::config::parse_keybinding("Alt+.").unwrap(),
            seek_backward: crate::config::parse_keybinding("Alt+,").unwrap(),
            volume_up: crate::config::parse_keybinding("Alt+V").unwrap(),
            volume_down: crate::config::parse_keybinding("Alt+Shift+V").unwrap(),
            next_source: crate::config::parse_keybinding("Alt+Shift+.").unwrap(),
            previous_source: crate::config::parse_keybinding("Alt+Shift+,").unwrap(),
            reload_config: crate::config::parse_keybinding("Alt+R").unwrap(),
        };
        let specs = build_specs(&kb);
        let next_src = specs
            .iter()
            .find(|s| s.action_unique == "next-source")
            .expect("next-source spec");
        assert_eq!(next_src.key, 0x0800_0000 | 0x3E);
        assert_eq!(next_src.gtk_accel, "<Alt>greater");
        assert!(!next_src.allow_repeat);

        let prev_src = specs
            .iter()
            .find(|s| s.action_unique == "previous-source")
            .expect("previous-source spec");
        assert_eq!(prev_src.key, 0x0800_0000 | 0x3C);
        assert_eq!(prev_src.gtk_accel, "<Alt>less");
        assert!(!prev_src.allow_repeat);
    }
}
