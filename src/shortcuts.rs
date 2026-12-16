use std::collections::HashSet;
use std::ffi::c_ulong;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::Duration;

use async_channel::{Receiver, Sender};
use futures_lite::StreamExt;

use crate::config::{MOD_ALT, MOD_CTRL, MOD_META, MOD_SHIFT, ResolvedKeybindings};
use crate::ipc::DaemonCommand;

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_REL: usize = 2;
const EV_ABS: usize = 3;
const SYN_REPORT: u16 = 0;

const KEY_A: usize = 30;
const KEY_M: usize = 50;
const KEY_LEFTALT: usize = 56;
const KEY_UNKNOWN: u16 = 240;
const KEY_MAX: u16 = 0x2ff;
const KEY_BITMAP_BYTES: usize = ((KEY_MAX as usize) + 1).div_ceil(8);

const BUS_VIRTUAL: u16 = 0x06;
const UINPUT_MAX_NAME_SIZE: usize = 80;
const VIRTUAL_KEYBOARD_NAME: &str = "media-overlay-virtual-keyboard";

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
const GRAB_KEY_RELEASE_WAIT_STEP: Duration = Duration::from_millis(20);
const GRAB_KEY_RELEASE_MAX_POLLS: usize = 50;
const UINPUT_SETTLE_DELAY: Duration = Duration::from_millis(100);

const fn ioc(dir: u32, ty: u8, nr: u8, size: usize) -> c_ulong {
    (((dir as u64) << 30) | ((size as u64) << 16) | ((ty as u64) << 8) | (nr as u64)) as c_ulong
}

const fn io(ty: u8, nr: u8) -> c_ulong {
    ioc(0, ty, nr, 0)
}

const fn iow<T>(ty: u8, nr: u8) -> c_ulong {
    ioc(1, ty, nr, std::mem::size_of::<T>())
}

const fn ior_len(ty: u8, nr: u8, len: usize) -> c_ulong {
    ioc(2, ty, nr, len)
}

#[repr(C)]
struct InputId {
    bustype: u16,
    vendor: u16,
    product: u16,
    version: u16,
}

#[repr(C)]
struct UinputSetup {
    id: InputId,
    name: [u8; UINPUT_MAX_NAME_SIZE],
    ff_effects_max: u32,
}

const EVIOCGRAB: c_ulong = iow::<i32>(b'E', 0x90);
const EVIOCGKEY_ALL: c_ulong = ior_len(b'E', 0x18, KEY_BITMAP_BYTES);
const UI_DEV_CREATE: c_ulong = io(b'U', 1);
const UI_DEV_DESTROY: c_ulong = io(b'U', 2);
const UI_DEV_SETUP: c_ulong = iow::<UinputSetup>(b'U', 3);
const UI_SET_EVBIT: c_ulong = iow::<i32>(b'U', 100);
const UI_SET_KEYBIT: c_ulong = iow::<i32>(b'U', 101);

unsafe extern "C" {
    fn ioctl(fd: i32, request: c_ulong, ...) -> i32;
}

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

#[derive(Debug, Default)]
struct DeviceInterceptor {
    mods: ModState,
    swallowed_keys: HashSet<u16>,
    mod_tap_cancelled: bool,
}

#[derive(Debug, PartialEq, Eq)]
struct InterceptResult {
    command: Option<ShortcutKind>,
    forward_key: bool,
    cancel_mod_tap: bool,
}

impl DeviceInterceptor {
    fn process_key(&mut self, specs: &[ShortcutSpec], code: u16, value: i32) -> InterceptResult {
        if self.mods.update(code, value) {
            if self.mods.bits() & (MOD_ALT | MOD_META) == 0 {
                self.mod_tap_cancelled = false;
            }
            return InterceptResult {
                command: None,
                forward_key: value == 0 || value == 1,
                cancel_mod_tap: false,
            };
        }

        match value {
            1 => {
                let current_mods = self.mods.bits();
                if let Some(spec) = specs
                    .iter()
                    .find(|s| s.code == code && s.mods == current_mods)
                {
                    self.swallowed_keys.insert(code);
                    let cancel_mod_tap =
                        (current_mods & (MOD_ALT | MOD_META) != 0) && !self.mod_tap_cancelled;
                    if cancel_mod_tap {
                        self.mod_tap_cancelled = true;
                    }
                    InterceptResult {
                        command: Some(spec.kind),
                        forward_key: false,
                        cancel_mod_tap,
                    }
                } else {
                    InterceptResult {
                        command: None,
                        forward_key: true,
                        cancel_mod_tap: false,
                    }
                }
            }
            2 => {
                if self.swallowed_keys.contains(&code) {
                    let current_mods = self.mods.bits();
                    let command = specs
                        .iter()
                        .find(|s| s.code == code && s.mods == current_mods && s.allow_repeat)
                        .map(|s| s.kind);
                    InterceptResult {
                        command,
                        forward_key: false,
                        cancel_mod_tap: false,
                    }
                } else {
                    InterceptResult {
                        command: None,
                        forward_key: false,
                        cancel_mod_tap: false,
                    }
                }
            }
            0 => {
                if self.swallowed_keys.remove(&code) {
                    InterceptResult {
                        command: None,
                        forward_key: false,
                        cancel_mod_tap: false,
                    }
                } else {
                    InterceptResult {
                        command: None,
                        forward_key: true,
                        cancel_mod_tap: false,
                    }
                }
            }
            _ => InterceptResult {
                command: None,
                forward_key: false,
                cancel_mod_tap: false,
            },
        }
    }
}

struct UinputKeyboard {
    file: File,
}

impl UinputKeyboard {
    fn create() -> std::io::Result<Self> {
        let file = OpenOptions::new().write(true).open("/dev/uinput")?;
        let fd = file.as_raw_fd();

        // SAFETY: Valid Linux uinput ioctl calls on an open /dev/uinput fd.
        unsafe {
            if ioctl(fd, UI_SET_EVBIT, EV_SYN as i32) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if ioctl(fd, UI_SET_EVBIT, EV_KEY as i32) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            // Register all keyboard keycodes (skipping 0x100..=0x15f BTN_* pointer/gamepad codes
            // so libinput classifies this virtual device strictly as a keyboard).
            for code in 1..=KEY_MAX {
                if (0x100..=0x15f).contains(&code) {
                    continue;
                }
                if ioctl(fd, UI_SET_KEYBIT, code as i32) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }

            let mut setup = UinputSetup {
                id: InputId {
                    bustype: BUS_VIRTUAL,
                    vendor: 0x1234,
                    product: 0x5678,
                    version: 1,
                },
                name: [0u8; UINPUT_MAX_NAME_SIZE],
                ff_effects_max: 0,
            };
            let name_bytes = VIRTUAL_KEYBOARD_NAME.as_bytes();
            let len = name_bytes.len().min(UINPUT_MAX_NAME_SIZE - 1);
            setup.name[..len].copy_from_slice(&name_bytes[..len]);

            if ioctl(fd, UI_DEV_SETUP, &setup as *const UinputSetup) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if ioctl(fd, UI_DEV_CREATE) < 0 {
                return Err(std::io::Error::last_os_error());
            }
        }

        thread::sleep(UINPUT_SETTLE_DELAY);
        Ok(Self { file })
    }

    fn emit_key(&mut self, code: u16, value: i32) {
        let key_ev = encode_input_event(EV_KEY, code, value);
        let syn_ev = encode_input_event(EV_SYN, SYN_REPORT, 0);
        let _ = self.file.write_all(&key_ev);
        let _ = self.file.write_all(&syn_ev);
    }

    fn emit_inert_tap(&mut self) {
        self.emit_key(KEY_UNKNOWN, 1);
        self.emit_key(KEY_UNKNOWN, 0);
    }
}

impl Drop for UinputKeyboard {
    fn drop(&mut self) {
        // SAFETY: Valid UI_DEV_DESTROY ioctl on our uinput fd before closing it.
        unsafe {
            let _ = ioctl(self.file.as_raw_fd(), UI_DEV_DESTROY);
        }
    }
}

fn wait_until_keys_released(file: &File) {
    let fd = file.as_raw_fd();
    let mut bitmap = [0u8; KEY_BITMAP_BYTES];
    for _ in 0..GRAB_KEY_RELEASE_MAX_POLLS {
        // SAFETY: EVIOCGKEY reads up to KEY_BITMAP_BYTES bytes into `bitmap`.
        let rc = unsafe { ioctl(fd, EVIOCGKEY_ALL, bitmap.as_mut_ptr()) };
        if rc < 0 || bitmap.iter().all(|&b| b == 0) {
            return;
        }
        thread::sleep(GRAB_KEY_RELEASE_WAIT_STEP);
    }
}

fn grab_device(file: &File) -> std::io::Result<()> {
    wait_until_keys_released(file);
    // SAFETY: EVIOCGRAB takes an integer flag (1 = grab).
    let rc = unsafe { ioctl(file.as_raw_fd(), EVIOCGRAB, 1i32) };
    if rc < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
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

fn encode_input_event(type_: u16, code: u16, value: i32) -> [u8; INPUT_EVENT_SIZE] {
    let mut buf = [0u8; INPUT_EVENT_SIZE];
    let off = 2 * std::mem::size_of::<isize>();
    buf[off..off + 2].copy_from_slice(&type_.to_ne_bytes());
    buf[off + 2..off + 4].copy_from_slice(&code.to_ne_bytes());
    buf[off + 4..off + 8].copy_from_slice(&value.to_ne_bytes());
    buf
}

fn decode_input_event(buf: &[u8; INPUT_EVENT_SIZE]) -> (u16, u16, i32) {
    let off = 2 * std::mem::size_of::<isize>();
    let type_ = u16::from_ne_bytes([buf[off], buf[off + 1]]);
    let code = u16::from_ne_bytes([buf[off + 2], buf[off + 3]]);
    let value = i32::from_ne_bytes([buf[off + 4], buf[off + 5], buf[off + 6], buf[off + 7]]);
    (type_, code, value)
}

struct DiscoveredKeyboard {
    dev_path: String,
    friendly: String,
    is_combo_pointer: bool,
}

fn discover_keyboard_devices() -> Vec<DiscoveredKeyboard> {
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
        let friendly = fs::read_to_string(dev_dir.join("name"))
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| name.clone());
        if friendly == VIRTUAL_KEYBOARD_NAME {
            continue;
        }
        let is_combo_pointer =
            has_sysfs_cap_bit(&ev_caps, EV_REL) || has_sysfs_cap_bit(&ev_caps, EV_ABS);
        let dev_path = format!("/dev/input/{name}");
        if Path::new(&dev_path).exists() {
            found.push(DiscoveredKeyboard {
                dev_path,
                friendly,
                is_combo_pointer,
            });
        }
    }
    found.sort_by(|a, b| a.dev_path.cmp(&b.dev_path));
    found
}

fn attach_new_keyboards(
    watched: &Arc<Mutex<HashSet<String>>>,
    specs: &Arc<RwLock<Vec<ShortcutSpec>>>,
    cmd_tx: &Sender<DaemonCommand>,
    uinput: &Option<Arc<Mutex<UinputKeyboard>>>,
    log_empty_hint: bool,
) {
    let keyboards = discover_keyboard_devices();
    let mut permission_denied = false;
    let mut newly_attached = 0usize;

    for kb in keyboards {
        {
            let guard = watched.lock().unwrap();
            if guard.contains(&kb.dev_path) {
                continue;
            }
        }
        match File::open(&kb.dev_path) {
            Ok(mut file) => {
                let grabbed_uinput = if let Some(uinput_dev) = uinput
                    && !kb.is_combo_pointer
                {
                    match grab_device(&file) {
                        Ok(()) => Some(Arc::clone(uinput_dev)),
                        Err(err) if err.raw_os_error() == Some(16 /* EBUSY */) => {
                            // Another exclusive grabber (e.g. keyd) already owns this device;
                            // its output virtual keyboard will be grabbed instead.
                            watched.lock().unwrap().insert(kb.dev_path.clone());
                            eprintln!(
                                "[media-overlay] skipping {} ({}): already exclusively grabbed",
                                kb.dev_path, kb.friendly
                            );
                            continue;
                        }
                        Err(err) => {
                            eprintln!(
                                "[media-overlay] EVIOCGRAB failed on {} ({}): {err}; falling back to passive mode",
                                kb.dev_path, kb.friendly
                            );
                            None
                        }
                    }
                } else {
                    None
                };

                {
                    let mut guard = watched.lock().unwrap();
                    if !guard.insert(kb.dev_path.clone()) {
                        continue;
                    }
                }
                newly_attached += 1;
                if grabbed_uinput.is_some() {
                    eprintln!(
                        "[media-overlay] grabbed evdev keyboard {} ({}) with uinput pass-through",
                        kb.dev_path, kb.friendly
                    );
                } else {
                    eprintln!(
                        "[media-overlay] watching evdev keyboard {} ({}) passively",
                        kb.dev_path, kb.friendly
                    );
                }

                let watched_clone = Arc::clone(watched);
                let specs_clone = Arc::clone(specs);
                let tx_clone = cmd_tx.clone();
                let dev_for_thread = kb.dev_path.clone();
                let _ = thread::Builder::new()
                    .name(format!(
                        "media-overlay-evdev-{}",
                        kb.dev_path.trim_start_matches("/dev/input/")
                    ))
                    .spawn(move || {
                        let mut buf = [0u8; INPUT_EVENT_SIZE];
                        let mut interceptor = DeviceInterceptor::default();
                        while file.read_exact(&mut buf).is_ok() {
                            let (type_, code, value) = decode_input_event(&buf);
                            if type_ != EV_KEY || !(0..=2).contains(&value) {
                                continue;
                            }
                            let res = {
                                let guard = specs_clone.read().unwrap();
                                interceptor.process_key(&guard, code, value)
                            };
                            if let Some(uinput_dev) = &grabbed_uinput
                                && let Ok(mut out) = uinput_dev.lock()
                            {
                                if res.cancel_mod_tap {
                                    out.emit_inert_tap();
                                }
                                if res.forward_key {
                                    out.emit_key(code, value);
                                }
                            }
                            if let Some(kind) = res.command
                                && tx_clone.send_blocking(kind.to_command()).is_err()
                            {
                                break;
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
    let uinput = match UinputKeyboard::create() {
        Ok(kb) => Some(Arc::new(Mutex::new(kb))),
        Err(err) => {
            eprintln!(
                "[media-overlay] /dev/uinput unavailable ({err}); global shortcuts will run in passive evdev mode (keys may pass through to focused apps)"
            );
            None
        }
    };

    let watched = Arc::new(Mutex::new(HashSet::new()));
    let specs = Arc::new(RwLock::new(build_specs(&initial_kb)));

    attach_new_keyboards(&watched, &specs, &tx, &uinput, true);

    enum Event {
        Reload(Box<ResolvedKeybindings>),
        Rescan,
    }

    let reload_stream = reload_rx.map(|kb| Event::Reload(Box::new(kb)));
    let rescan_stream = async_io::Timer::interval(HOTPLUG_SCAN_INTERVAL).map(|_| Event::Rescan);
    let mut merged = std::pin::pin!(futures_lite::stream::or(reload_stream, rescan_stream));

    while let Some(event) = merged.next().await {
        match event {
            Event::Reload(new_kb) => {
                if let Ok(mut guard) = specs.write() {
                    *guard = build_specs(&new_kb);
                }
                eprintln!("[media-overlay] reloaded evdev global shortcuts");
            }
            Event::Rescan => {
                attach_new_keyboards(&watched, &specs, &tx, &uinput, false);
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
    fn matches_swallows_and_cancels_mod_tap_with_left_right_modifiers() {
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

        let mut ic = DeviceInterceptor::default();
        // Press both LeftAlt and RightAlt, release RightAlt -> Alt still active.
        assert_eq!(
            ic.process_key(&specs, KEY_LEFTALT_U16, 1),
            InterceptResult {
                command: None,
                forward_key: true,
                cancel_mod_tap: false,
            }
        );
        assert_eq!(
            ic.process_key(&specs, KEY_RIGHTALT, 1),
            InterceptResult {
                command: None,
                forward_key: true,
                cancel_mod_tap: false,
            }
        );
        assert_eq!(
            ic.process_key(&specs, KEY_RIGHTALT, 0),
            InterceptResult {
                command: None,
                forward_key: true,
                cancel_mod_tap: false,
            }
        );

        // Alt+M press -> swallowed, fires ToggleOverlay, cancels standalone Alt tap.
        assert_eq!(
            ic.process_key(&specs, 50, 1),
            InterceptResult {
                command: Some(ShortcutKind::ToggleOverlay),
                forward_key: false,
                cancel_mod_tap: true,
            }
        );
        // Repeat ignored for non-repeatable toggle, still swallowed.
        assert_eq!(
            ic.process_key(&specs, 50, 2),
            InterceptResult {
                command: None,
                forward_key: false,
                cancel_mod_tap: false,
            }
        );
        // Release M -> swallowed.
        assert_eq!(
            ic.process_key(&specs, 50, 0),
            InterceptResult {
                command: None,
                forward_key: false,
                cancel_mod_tap: false,
            }
        );

        // Add Shift -> Alt+Shift+V fires on press and repeat, no duplicate mod-tap cancel.
        assert_eq!(
            ic.process_key(&specs, KEY_LEFTSHIFT, 1),
            InterceptResult {
                command: None,
                forward_key: true,
                cancel_mod_tap: false,
            }
        );
        assert_eq!(
            ic.process_key(&specs, 47, 1),
            InterceptResult {
                command: Some(ShortcutKind::VolumeDown),
                forward_key: false,
                cancel_mod_tap: false,
            }
        );
        assert_eq!(
            ic.process_key(&specs, 47, 2),
            InterceptResult {
                command: Some(ShortcutKind::VolumeDown),
                forward_key: false,
                cancel_mod_tap: false,
            }
        );
        // Release Alt before releasing V -> V release MUST STILL be swallowed.
        assert_eq!(
            ic.process_key(&specs, KEY_LEFTALT_U16, 0),
            InterceptResult {
                command: None,
                forward_key: true,
                cancel_mod_tap: false,
            }
        );
        assert_eq!(
            ic.process_key(&specs, 47, 0),
            InterceptResult {
                command: None,
                forward_key: false,
                cancel_mod_tap: false,
            }
        );
        // Release Shift, then plain V passes through normally.
        let _ = ic.process_key(&specs, KEY_LEFTSHIFT, 0);
        assert_eq!(
            ic.process_key(&specs, 47, 1),
            InterceptResult {
                command: None,
                forward_key: true,
                cancel_mod_tap: false,
            }
        );
        assert_eq!(
            ic.process_key(&specs, 47, 0),
            InterceptResult {
                command: None,
                forward_key: true,
                cancel_mod_tap: false,
            }
        );
    }

    #[test]
    fn does_not_swallow_repeat_of_key_pressed_before_modifier() {
        let specs = vec![ShortcutSpec {
            code: 47, // V
            mods: MOD_ALT,
            kind: ShortcutKind::VolumeUp,
            allow_repeat: true,
        }];
        let mut ic = DeviceInterceptor::default();
        // Press V first -> forwarded.
        assert!(ic.process_key(&specs, 47, 1).forward_key);
        // Press Alt -> forwarded.
        assert!(ic.process_key(&specs, KEY_LEFTALT_U16, 1).forward_key);
        // Repeat V -> must not fire shortcut or leave V stuck.
        assert_eq!(ic.process_key(&specs, 47, 2).command, None);
        // Release V -> forwarded cleanly to balance the initial press.
        assert!(ic.process_key(&specs, 47, 0).forward_key);
    }

    #[test]
    fn encodes_and_decodes_input_event_payload() {
        let buf = encode_input_event(EV_KEY, 50, 1);
        assert_eq!(decode_input_event(&buf), (EV_KEY, 50, 1));
    }

    #[test]
    fn ioctl_constants_match_linux_abi() {
        assert_eq!(std::mem::size_of::<UinputSetup>(), 92);
        assert_eq!(EVIOCGRAB, 0x4004_4590);
        assert_eq!(UI_DEV_CREATE, 0x0000_5501);
        assert_eq!(UI_DEV_DESTROY, 0x0000_5502);
        assert_eq!(UI_DEV_SETUP, 0x405c_5503);
        assert_eq!(UI_SET_EVBIT, 0x4004_5564);
        assert_eq!(UI_SET_KEYBIT, 0x4004_5565);
    }
}
