use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use async_channel::{Receiver, Sender};
use futures_lite::StreamExt;

use crate::config::{MOD_ALT, MOD_CTRL, MOD_META, MOD_SHIFT, ResolvedKeybindings};
use crate::ipc::DaemonCommand;

const EV_KEY: u16 = 1;

const KEY_A: usize = 30;
const KEY_M: usize = 50;
const KEY_LEFTALT: usize = 56;

const KEY_LEFTCTRL: u16 = 29;
const KEY_LEFTSHIFT: u16 = 42;
const KEY_RIGHTSHIFT: u16 = 54;
const KEY_LEFTALT_U16: u16 = 56;
const KEY_RIGHTCTRL: u16 = 97;
const KEY_RIGHTALT: u16 = 100;
const KEY_LEFTMETA: u16 = 125;
const KEY_RIGHTMETA: u16 = 126;

// Linux `struct input_event`: `timeval` (2 * isize) + `type` (u16) + `code` (u16) + `value` (i32).
const INPUT_EVENT_SIZE: usize = 2 * std::mem::size_of::<isize>() + 8;

const HOTPLUG_SCAN_INTERVAL: Duration = Duration::from_secs(5);

const GNOME_MEDIA_KEYS_SCHEMA: &str = "org.gnome.settings-daemon.plugins.media-keys";
const GNOME_CUSTOM_KEYBINDING_SCHEMA: &str =
    "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding";
const GNOME_CUSTOM_PATH_PREFIX: &str =
    "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/media-overlay-";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    code: u16,
    mods: u8,
    kind: ShortcutKind,
    allow_repeat: bool,
}

fn build_specs(kb: &ResolvedKeybindings) -> Vec<ShortcutSpec> {
    vec![
        ShortcutSpec {
            code: kb.play_pause.evdev_code,
            mods: kb.play_pause.evdev_mods,
            kind: ShortcutKind::PlayPause,
            allow_repeat: false,
        },
        ShortcutSpec {
            code: kb.next.evdev_code,
            mods: kb.next.evdev_mods,
            kind: ShortcutKind::NextTrack,
            allow_repeat: false,
        },
        ShortcutSpec {
            code: kb.previous.evdev_code,
            mods: kb.previous.evdev_mods,
            kind: ShortcutKind::PrevTrack,
            allow_repeat: false,
        },
        ShortcutSpec {
            code: kb.seek_forward.evdev_code,
            mods: kb.seek_forward.evdev_mods,
            kind: ShortcutKind::SeekForward,
            allow_repeat: true,
        },
        ShortcutSpec {
            code: kb.seek_backward.evdev_code,
            mods: kb.seek_backward.evdev_mods,
            kind: ShortcutKind::SeekBackward,
            allow_repeat: true,
        },
        ShortcutSpec {
            code: kb.volume_up.evdev_code,
            mods: kb.volume_up.evdev_mods,
            kind: ShortcutKind::VolumeUp,
            allow_repeat: true,
        },
        ShortcutSpec {
            code: kb.volume_down.evdev_code,
            mods: kb.volume_down.evdev_mods,
            kind: ShortcutKind::VolumeDown,
            allow_repeat: true,
        },
        ShortcutSpec {
            code: kb.toggle_overlay.evdev_code,
            mods: kb.toggle_overlay.evdev_mods,
            kind: ShortcutKind::ToggleOverlay,
            allow_repeat: false,
        },
    ]
}

#[derive(Debug, Default, Clone, Copy)]
struct ModState {
    lshift: bool,
    rshift: bool,
    lctrl: bool,
    rctrl: bool,
    lalt: bool,
    ralt: bool,
    lmeta: bool,
    rmeta: bool,
}

impl ModState {
    fn update(&mut self, code: u16, value: i32) -> bool {
        let pressed = value != 0;
        match code {
            KEY_LEFTSHIFT => self.lshift = pressed,
            KEY_RIGHTSHIFT => self.rshift = pressed,
            KEY_LEFTCTRL => self.lctrl = pressed,
            KEY_RIGHTCTRL => self.rctrl = pressed,
            KEY_LEFTALT_U16 => self.lalt = pressed,
            KEY_RIGHTALT => self.ralt = pressed,
            KEY_LEFTMETA => self.lmeta = pressed,
            KEY_RIGHTMETA => self.rmeta = pressed,
            _ => return false,
        }
        true
    }

    fn bits(self) -> u8 {
        let mut mask = 0;
        if self.lshift || self.rshift {
            mask |= MOD_SHIFT;
        }
        if self.lctrl || self.rctrl {
            mask |= MOD_CTRL;
        }
        if self.lalt || self.ralt {
            mask |= MOD_ALT;
        }
        if self.lmeta || self.rmeta {
            mask |= MOD_META;
        }
        mask
    }
}

#[derive(Debug)]
struct KeyEvent {
    device: String,
    code: u16,
    value: i32,
}

fn has_sysfs_cap_bit(caps_line: &str, bit: usize) -> bool {
    let word_bits = usize::BITS as usize;
    let target_word = bit / word_bits;
    let target_offset = bit % word_bits;
    let Some(hex_word) = caps_line.split_whitespace().rev().nth(target_word) else {
        return false;
    };
    usize::from_str_radix(hex_word, 16)
        .map(|val| (val & (1usize << target_offset)) != 0)
        .unwrap_or(false)
}

fn is_keyboard_caps(ev_caps: &str, key_caps: &str) -> bool {
    has_sysfs_cap_bit(ev_caps, EV_KEY as usize)
        && has_sysfs_cap_bit(key_caps, KEY_A)
        && has_sysfs_cap_bit(key_caps, KEY_M)
        && has_sysfs_cap_bit(key_caps, KEY_LEFTALT)
}

fn decode_input_event(buf: &[u8; INPUT_EVENT_SIZE]) -> (u16, u16, i32) {
    let off = 2 * std::mem::size_of::<isize>();
    let type_ = u16::from_ne_bytes([buf[off], buf[off + 1]]);
    let code = u16::from_ne_bytes([buf[off + 2], buf[off + 3]]);
    let value = i32::from_ne_bytes([buf[off + 4], buf[off + 5], buf[off + 6], buf[off + 7]]);
    (type_, code, value)
}

fn discover_keyboard_devices() -> Vec<(String, String)> {
    let Ok(entries) = fs::read_dir("/sys/class/input") else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with("event") {
            continue;
        }
        let dev_dir = entry.path().join("device");
        let Ok(ev_caps) = fs::read_to_string(dev_dir.join("capabilities/ev")) else {
            continue;
        };
        let Ok(key_caps) = fs::read_to_string(dev_dir.join("capabilities/key")) else {
            continue;
        };
        if !is_keyboard_caps(&ev_caps, &key_caps) {
            continue;
        }
        let dev_path = format!("/dev/input/{name}");
        if Path::new(&dev_path).exists() {
            let friendly = fs::read_to_string(dev_dir.join("name"))
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|_| name.clone());
            found.push((dev_path, friendly));
        }
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

fn match_shortcut(
    specs: &[ShortcutSpec],
    mods: &mut ModState,
    code: u16,
    value: i32,
) -> Option<ShortcutKind> {
    if mods.update(code, value) {
        return None;
    }
    if value != 1 && value != 2 {
        return None;
    }
    let current_mods = mods.bits();
    specs
        .iter()
        .find(|s| s.code == code && s.mods == current_mods && (value == 1 || s.allow_repeat))
        .map(|s| s.kind)
}

fn attach_new_keyboards(
    watched: &Arc<Mutex<HashSet<String>>>,
    key_tx: &Sender<KeyEvent>,
    log_empty_hint: bool,
) {
    let keyboards = discover_keyboard_devices();
    let mut permission_denied = false;
    let mut newly_attached = 0usize;

    for (dev_path, friendly) in keyboards {
        {
            let guard = watched.lock().unwrap();
            if guard.contains(&dev_path) {
                continue;
            }
        }
        match File::open(&dev_path) {
            Ok(mut file) => {
                {
                    let mut guard = watched.lock().unwrap();
                    if !guard.insert(dev_path.clone()) {
                        continue;
                    }
                }
                newly_attached += 1;
                eprintln!("[media-overlay] watching evdev keyboard {dev_path} ({friendly})");
                let watched_clone = Arc::clone(watched);
                let tx_clone = key_tx.clone();
                let dev_for_thread = dev_path.clone();
                let _ = thread::Builder::new()
                    .name(format!("media-overlay-evdev-{}", dev_path.trim_start_matches("/dev/input/")))
                    .spawn(move || {
                        let mut buf = [0u8; INPUT_EVENT_SIZE];
                        while file.read_exact(&mut buf).is_ok() {
                            let (type_, code, value) = decode_input_event(&buf);
                            if type_ == EV_KEY && (0..=2).contains(&value) {
                                let ev = KeyEvent {
                                    device: dev_for_thread.clone(),
                                    code,
                                    value,
                                };
                                if tx_clone.send_blocking(ev).is_err() {
                                    break;
                                }
                            }
                        }
                        if let Ok(mut guard) = watched_clone.lock() {
                            guard.remove(&dev_for_thread);
                        }
                    });
            }
            Err(err) => {
                if err.kind() == std::io::ErrorKind::PermissionDenied {
                    permission_denied = true;
                }
            }
        }
    }

    if log_empty_hint && newly_attached == 0 {
        if permission_denied {
            eprintln!(
                "[media-overlay] evdev global shortcuts unavailable: permission denied on /dev/input/event* (add user to 'input' group: sudo usermod -aG input $USER)"
            );
        } else {
            eprintln!("[media-overlay] evdev global shortcuts: no keyboard devices found");
        }
    }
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
                run_evdev_loop(tx, initial_kb, reload_rx).await;
            });
        });
}

async fn run_evdev_loop(
    tx: Sender<DaemonCommand>,
    initial_kb: ResolvedKeybindings,
    reload_rx: Receiver<ResolvedKeybindings>,
) {
    let watched = Arc::new(Mutex::new(HashSet::new()));
    let (key_tx, key_rx) = async_channel::unbounded::<KeyEvent>();

    attach_new_keyboards(&watched, &key_tx, true);

    let mut specs = build_specs(&initial_kb);
    let mut device_mods: HashMap<String, ModState> = HashMap::new();

    enum Event {
        Key(KeyEvent),
        Reload(Box<ResolvedKeybindings>),
        Rescan,
    }

    let key_stream = key_rx.map(Event::Key);
    let reload_stream = reload_rx.map(|kb| Event::Reload(Box::new(kb)));
    let rescan_stream = async_io::Timer::interval(HOTPLUG_SCAN_INTERVAL).map(|_| Event::Rescan);

    let merged_kr = futures_lite::stream::or(key_stream, reload_stream);
    let mut merged = std::pin::pin!(futures_lite::stream::or(merged_kr, rescan_stream));

    while let Some(event) = merged.next().await {
        match event {
            Event::Key(ev) => {
                let mods = device_mods.entry(ev.device).or_default();
                if let Some(kind) = match_shortcut(&specs, mods, ev.code, ev.value)
                    && tx.send(kind.to_command()).await.is_err() {
                        break;
                    }
            }
            Event::Reload(new_kb) => {
                specs = build_specs(&new_kb);
                eprintln!("[media-overlay] reloaded evdev global shortcuts");
            }
            Event::Rescan => {
                attach_new_keyboards(&watched, &key_tx, false);
            }
        }
    }
}

/// Remove any legacy `media-overlay-*` GNOME custom keybindings registered by earlier versions.
pub fn unregister_gnome_shortcuts() {
    let has_schema = Command::new("gsettings")
        .args(["list-keys", GNOME_MEDIA_KEYS_SCHEMA])
        .output()
        .is_ok_and(|o| o.status.success());
    if !has_schema {
        return;
    }
    let Ok(out) = Command::new("gsettings")
        .args(["get", GNOME_MEDIA_KEYS_SCHEMA, "custom-keybindings"])
        .output()
    else {
        return;
    };
    if !out.status.success() {
        return;
    }
    let paths = parse_gsettings_str_list(&String::from_utf8_lossy(&out.stdout));
    let mut kept = Vec::new();
    let mut removed = Vec::new();
    for path in paths {
        if path.starts_with(GNOME_CUSTOM_PATH_PREFIX) {
            removed.push(path);
        } else {
            kept.push(path);
        }
    }
    if removed.is_empty() {
        return;
    }
    let val = format_gsettings_str_list(&kept);
    let _ = Command::new("gsettings")
        .args(["set", GNOME_MEDIA_KEYS_SCHEMA, "custom-keybindings", &val])
        .status();
    for path in removed {
        let schema = format!("{GNOME_CUSTOM_KEYBINDING_SCHEMA}:{path}");
        for key in ["name", "command", "binding"] {
            let _ = Command::new("gsettings")
                .args(["reset", &schema, key])
                .status();
        }
    }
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
    fn detects_keyboard_from_sysfs_capabilities() {
        let kb_ev = "120003";
        let kb_key = "10000000000000 0 ffffffffffffff0f ffffffffffffffff ffffffffffffffff fffffffffffffffe";
        assert!(is_keyboard_caps(kb_ev, kb_key));

        let power_ev = "3";
        let power_key = "8000 10000000000000 0";
        assert!(!is_keyboard_caps(power_ev, power_key));

        let pointer_ev = "f";
        let pointer_key = "ff0000 0 0 0 0";
        assert!(!is_keyboard_caps(pointer_ev, pointer_key));
    }

    #[test]
    fn matches_press_repeat_and_left_right_modifiers() {
        let specs = vec![
            ShortcutSpec {
                code: 50, // M
                mods: MOD_ALT,
                kind: ShortcutKind::ToggleOverlay,
                allow_repeat: false,
            },
            ShortcutSpec {
                code: 47, // V
                mods: MOD_ALT | MOD_SHIFT,
                kind: ShortcutKind::VolumeDown,
                allow_repeat: true,
            },
        ];

        let mut mods = ModState::default();
        // Press both LeftAlt and RightAlt, release RightAlt -> Alt still active.
        assert_eq!(match_shortcut(&specs, &mut mods, KEY_LEFTALT_U16, 1), None);
        assert_eq!(match_shortcut(&specs, &mut mods, KEY_RIGHTALT, 1), None);
        assert_eq!(match_shortcut(&specs, &mut mods, KEY_RIGHTALT, 0), None);
        assert_eq!(
            match_shortcut(&specs, &mut mods, 50, 1),
            Some(ShortcutKind::ToggleOverlay)
        );
        // Repeat ignored for non-repeatable toggle.
        assert_eq!(match_shortcut(&specs, &mut mods, 50, 2), None);

        // Add Shift -> Alt+Shift+V fires on press and repeat.
        assert_eq!(match_shortcut(&specs, &mut mods, KEY_LEFTSHIFT, 1), None);
        assert_eq!(
            match_shortcut(&specs, &mut mods, 47, 1),
            Some(ShortcutKind::VolumeDown)
        );
        assert_eq!(
            match_shortcut(&specs, &mut mods, 47, 2),
            Some(ShortcutKind::VolumeDown)
        );
        // Release Alt -> no match.
        assert_eq!(match_shortcut(&specs, &mut mods, KEY_LEFTALT_U16, 0), None);
        assert_eq!(match_shortcut(&specs, &mut mods, 47, 1), None);
    }

    #[test]
    fn decodes_input_event_payload() {
        let mut buf = [0u8; INPUT_EVENT_SIZE];
        let off = 2 * std::mem::size_of::<isize>();
        buf[off..off + 2].copy_from_slice(&EV_KEY.to_ne_bytes());
        buf[off + 2..off + 4].copy_from_slice(&50u16.to_ne_bytes());
        buf[off + 4..off + 8].copy_from_slice(&1i32.to_ne_bytes());
        assert_eq!(decode_input_event(&buf), (EV_KEY, 50, 1));
    }
}
