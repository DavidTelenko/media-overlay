use std::collections::HashSet;
use std::ffi::c_ulong;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant};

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
const VIRTUAL_VENDOR: u16 = 0x1234;
const VIRTUAL_PRODUCT: u16 = 0x5678;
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
const UINPUT_SYSFS_WAIT_STEP: Duration = Duration::from_millis(20);
const UINPUT_SYSFS_MAX_POLLS: usize = 25;
const UINPUT_SETTLE_DELAY: Duration = Duration::from_millis(250);
const PROBE_TIMEOUT: Duration = Duration::from_millis(300);
const WATCHDOG_INTERVAL: Duration = Duration::from_millis(250);

const MAX_UNACKED_EVENTS: u64 = 16;
const MAX_UNACKED_DURATION: Duration = Duration::from_millis(250);
const LOOP_WINDOW: Duration = Duration::from_millis(100);
const MAX_EVENTS_PER_WINDOW: u32 = 150;

const POLLIN: i16 = 0x0001;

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

#[repr(C)]
struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

unsafe extern "C" {
    fn ioctl(fd: i32, request: c_ulong, ...) -> i32;
    fn poll(fds: *mut PollFd, nfds: c_ulong, timeout_ms: i32) -> i32;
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

struct DeliveryHealth {
    emitted: u64,
    observed: u64,
    first_unacked_at: Option<Instant>,
    window_start: Instant,
    window_events: u32,
}

impl DeliveryHealth {
    fn new(now: Instant) -> Self {
        Self {
            emitted: 0,
            observed: 0,
            first_unacked_at: None,
            window_start: now,
            window_events: 0,
        }
    }

    fn record_emitted(&mut self, count: u64, now: Instant) -> Option<&'static str> {
        self.emitted = self.emitted.saturating_add(count);
        if self.emitted > self.observed && self.first_unacked_at.is_none() {
            self.first_unacked_at = Some(now);
        }

        if now.duration_since(self.window_start) >= LOOP_WINDOW {
            self.window_start = now;
            self.window_events = count.min(u32::MAX as u64) as u32;
        } else {
            self.window_events = self
                .window_events
                .saturating_add(count.min(u32::MAX as u64) as u32);
        }

        if self.window_events > MAX_EVENTS_PER_WINDOW {
            return Some("feedback loop detected (excessive event rate)");
        }
        if self.emitted.saturating_sub(self.observed) >= MAX_UNACKED_EVENTS {
            return Some("virtual keyboard stopped delivering events (unacknowledged burst)");
        }
        self.check_timeout(now)
    }

    fn record_observed(&mut self, count: u64) {
        self.observed = self.observed.saturating_add(count);
        if self.observed >= self.emitted {
            self.first_unacked_at = None;
        }
    }

    fn check_timeout(&self, now: Instant) -> Option<&'static str> {
        if self.emitted > self.observed
            && self
                .first_unacked_at
                .is_some_and(|since| now.duration_since(since) >= MAX_UNACKED_DURATION)
        {
            return Some("virtual keyboard delivery timed out (possibly grabbed by another process)");
        }
        None
    }
}

trait VirtualKeyboardBackend: Send {
    fn emit_key(&mut self, code: u16, value: i32) -> io::Result<()>;
}

trait KeyOutput: Send + Sync {
    fn is_active(&self) -> bool;
    fn emit_key(&self, code: u16, value: i32);
    fn emit_inert_tap(&self);
}

struct UinputKeyboard {
    file: File,
}

impl UinputKeyboard {
    fn create() -> io::Result<Self> {
        let file = OpenOptions::new().write(true).open("/dev/uinput")?;
        let fd = file.as_raw_fd();

        // SAFETY: Valid Linux uinput ioctl calls on an open /dev/uinput fd.
        unsafe {
            if ioctl(fd, UI_SET_EVBIT, EV_SYN as i32) < 0 {
                return Err(io::Error::last_os_error());
            }
            if ioctl(fd, UI_SET_EVBIT, EV_KEY as i32) < 0 {
                return Err(io::Error::last_os_error());
            }
            // Register keyboard keycodes, skipping pointer/gamepad BTN_* ranges so libinput
            // classifies this virtual device strictly as a keyboard.
            for code in 1..=KEY_MAX {
                if (0x100..=0x15f).contains(&code) || (0x2c0..=0x2e7).contains(&code) {
                    continue;
                }
                if ioctl(fd, UI_SET_KEYBIT, code as i32) < 0 {
                    return Err(io::Error::last_os_error());
                }
            }

            let mut setup = UinputSetup {
                id: InputId {
                    bustype: BUS_VIRTUAL,
                    vendor: VIRTUAL_VENDOR,
                    product: VIRTUAL_PRODUCT,
                    version: 1,
                },
                name: [0u8; UINPUT_MAX_NAME_SIZE],
                ff_effects_max: 0,
            };
            let name_bytes = VIRTUAL_KEYBOARD_NAME.as_bytes();
            let len = name_bytes.len().min(UINPUT_MAX_NAME_SIZE - 1);
            setup.name[..len].copy_from_slice(&name_bytes[..len]);

            if ioctl(fd, UI_DEV_SETUP, &setup as *const UinputSetup) < 0 {
                return Err(io::Error::last_os_error());
            }
            if ioctl(fd, UI_DEV_CREATE) < 0 {
                return Err(io::Error::last_os_error());
            }
        }

        Ok(Self { file })
    }
}

impl VirtualKeyboardBackend for UinputKeyboard {
    fn emit_key(&mut self, code: u16, value: i32) -> io::Result<()> {
        let key_ev = encode_input_event(EV_KEY, code, value);
        let syn_ev = encode_input_event(EV_SYN, SYN_REPORT, 0);
        self.file.write_all(&key_ev)?;
        self.file.write_all(&syn_ev)?;
        Ok(())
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

fn find_virtual_keyboard_dev_path() -> Option<String> {
    let entries = fs::read_dir("/sys/class/input").ok()?;
    let expected_vendor = format!("{VIRTUAL_VENDOR:04x}");
    let expected_product = format!("{VIRTUAL_PRODUCT:04x}");
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with("event") {
            continue;
        }
        let dev_dir = entry.path().join("device");
        let Ok(dev_name) = fs::read_to_string(dev_dir.join("name")) else {
            continue;
        };
        if dev_name.trim() != VIRTUAL_KEYBOARD_NAME {
            continue;
        }
        let Ok(vendor) = fs::read_to_string(dev_dir.join("id/vendor")) else {
            continue;
        };
        let Ok(product) = fs::read_to_string(dev_dir.join("id/product")) else {
            continue;
        };
        if vendor.trim().eq_ignore_ascii_case(&expected_vendor)
            && product.trim().eq_ignore_ascii_case(&expected_product)
        {
            let dev_path = format!("/dev/input/{name}");
            if Path::new(&dev_path).exists() {
                return Some(dev_path);
            }
        }
    }
    None
}

fn poll_readable(fd: RawFd, timeout_ms: i32) -> io::Result<bool> {
    loop {
        let mut pfd = PollFd {
            fd,
            events: POLLIN,
            revents: 0,
        };
        // SAFETY: Valid pointer to a single PollFd struct with nfds = 1.
        let rc = unsafe { poll(&mut pfd, 1, timeout_ms) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        return Ok(rc > 0 && (pfd.revents & POLLIN) != 0);
    }
}

fn verify_uinput_delivery(uinput: &mut UinputKeyboard, monitor: &mut File) -> Result<(), String> {
    let monitor_fd = monitor.as_raw_fd();

    // 1. Probe EVIOCGRAB on our own virtual keyboard: if another daemon (e.g. keyd, kanata)
    //    has already exclusively grabbed it, EBUSY is returned immediately.
    // SAFETY: EVIOCGRAB takes an integer flag (1 = grab, 0 = release).
    let grab_rc = unsafe { ioctl(monitor_fd, EVIOCGRAB, 1i32) };
    if grab_rc < 0 {
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(16 /* EBUSY */) {
            return Err(
                "virtual keyboard was exclusively grabbed by another process (e.g. keyd)"
                    .to_string(),
            );
        }
        return Err(format!("virtual keyboard EVIOCGRAB probe failed: {err}"));
    }
    // SAFETY: Immediately release our probe grab so ungrabbed readers receive events.
    unsafe {
        let _ = ioctl(monitor_fd, EVIOCGRAB, 0i32);
    }

    // 2. Drain any stale buffered events before the loopback probe.
    let mut buf = [0u8; INPUT_EVENT_SIZE];
    while poll_readable(monitor_fd, 0).unwrap_or(false) {
        if monitor.read_exact(&mut buf).is_err() {
            break;
        }
    }

    // 3. Emit an inert KEY_UNKNOWN tap and verify our ungrabbed monitor receives both events.
    //    If another process grabbed the virtual keyboard right after our probe, the kernel
    //    routes these events exclusively to that grabber and our monitor will time out.
    uinput
        .emit_key(KEY_UNKNOWN, 1)
        .and_then(|()| uinput.emit_key(KEY_UNKNOWN, 0))
        .map_err(|err| format!("virtual keyboard loopback write failed: {err}"))?;

    let deadline = Instant::now() + PROBE_TIMEOUT;
    let mut saw_press = false;
    let mut saw_release = false;
    while Instant::now() < deadline {
        let remaining_ms = deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .min(i32::MAX as u128) as i32;
        if !poll_readable(monitor_fd, remaining_ms)
            .map_err(|err| format!("virtual keyboard monitor poll failed: {err}"))?
        {
            break;
        }
        monitor
            .read_exact(&mut buf)
            .map_err(|err| format!("virtual keyboard monitor read failed: {err}"))?;
        match decode_input_event(&buf) {
            (EV_KEY, KEY_UNKNOWN, 1) => saw_press = true,
            (EV_KEY, KEY_UNKNOWN, 0) => saw_release = true,
            _ => {}
        }
        if saw_press && saw_release {
            return Ok(());
        }
    }

    Err(
        "virtual keyboard loopback probe timed out (events not reaching ungrabbed readers)"
            .to_string(),
    )
}

struct GrabController {
    active: AtomicBool,
    grabbed_fds: Mutex<Vec<RawFd>>,
    uinput: Mutex<Option<Box<dyn VirtualKeyboardBackend>>>,
    health: Mutex<DeliveryHealth>,
    #[cfg(test)]
    on_disarm: Option<Box<dyn Fn() + Send + Sync>>,
}

impl GrabController {
    fn create_verified() -> Result<Arc<Self>, String> {
        let mut uinput =
            UinputKeyboard::create().map_err(|err| format!("/dev/uinput unavailable ({err})"))?;

        let mut dev_path = None;
        for _ in 0..UINPUT_SYSFS_MAX_POLLS {
            if let Some(path) = find_virtual_keyboard_dev_path() {
                dev_path = Some(path);
                break;
            }
            thread::sleep(UINPUT_SYSFS_WAIT_STEP);
        }
        let dev_path = dev_path.ok_or_else(|| {
            "virtual keyboard device node did not appear in /sys/class/input".to_string()
        })?;

        // Wait for udev and any external keyboard grabbers (e.g. keyd, kanata) to react.
        thread::sleep(UINPUT_SETTLE_DELAY);

        let mut monitor = File::open(&dev_path)
            .map_err(|err| format!("cannot open virtual keyboard {dev_path} for monitor: {err}"))?;

        verify_uinput_delivery(&mut uinput, &mut monitor)?;

        let controller = Arc::new(Self {
            active: AtomicBool::new(true),
            grabbed_fds: Mutex::new(Vec::new()),
            uinput: Mutex::new(Some(Box::new(uinput))),
            health: Mutex::new(DeliveryHealth::new(Instant::now())),
            #[cfg(test)]
            on_disarm: None,
        });

        let monitor_ctrl = Arc::clone(&controller);
        let _ = thread::Builder::new()
            .name("media-overlay-uinput-monitor".into())
            .spawn(move || {
                let mut buf = [0u8; INPUT_EVENT_SIZE];
                while monitor.read_exact(&mut buf).is_ok() {
                    let (type_, _code, value) = decode_input_event(&buf);
                    if type_ == EV_KEY && (0..=2).contains(&value) {
                        monitor_ctrl.record_observed(1);
                    }
                }
                if monitor_ctrl.is_active() {
                    monitor_ctrl.disarm("virtual keyboard monitor closed unexpectedly");
                }
            });

        Ok(controller)
    }

    #[cfg(test)]
    fn from_backend_for_test(
        backend: Box<dyn VirtualKeyboardBackend>,
        on_disarm: Option<Box<dyn Fn() + Send + Sync>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            active: AtomicBool::new(true),
            grabbed_fds: Mutex::new(Vec::new()),
            uinput: Mutex::new(Some(backend)),
            health: Mutex::new(DeliveryHealth::new(Instant::now())),
            on_disarm,
        })
    }

    fn register_grabbed(&self, fd: RawFd) -> bool {
        let mut fds = self.grabbed_fds.lock().unwrap();
        if !self.active.load(Ordering::SeqCst) {
            return false;
        }
        fds.push(fd);
        true
    }

    fn unregister_grabbed(&self, fd: RawFd) {
        let mut fds = self.grabbed_fds.lock().unwrap();
        if let Some(pos) = fds.iter().position(|&f| f == fd) {
            fds.swap_remove(pos);
        }
        // SAFETY: fd is guaranteed open while GrabbedDevice holds its File.
        unsafe {
            let _ = ioctl(fd, EVIOCGRAB, 0i32);
        }
    }

    fn record_observed(&self, count: u64) {
        if let Ok(mut health) = self.health.lock() {
            health.record_observed(count);
        }
    }

    fn check_watchdog(&self, now: Instant) {
        if !self.is_active() {
            return;
        }
        let reason = self
            .health
            .lock()
            .ok()
            .and_then(|health| health.check_timeout(now));
        if let Some(reason) = reason {
            self.disarm(reason);
        }
    }

    fn disarm(&self, reason: &str) {
        if !self.active.swap(false, Ordering::SeqCst) {
            return;
        }
        eprintln!(
            "[media-overlay] SAFETY FALLBACK: releasing all keyboard grabs ({reason}); switching to passive evdev mode"
        );
        if let Ok(fds) = self.grabbed_fds.lock() {
            for &fd in fds.iter() {
                // SAFETY: Every registered fd is guaranteed alive until GrabbedDevice::drop
                // removes it under `grabbed_fds`.
                unsafe {
                    let _ = ioctl(fd, EVIOCGRAB, 0i32);
                }
            }
        }
        if let Ok(mut uinput) = self.uinput.lock() {
            *uinput = None;
        }
        #[cfg(test)]
        if let Some(cb) = &self.on_disarm {
            cb();
        }
    }
}

impl KeyOutput for GrabController {
    fn is_active(&self) -> bool {
        self.active.load(Ordering::SeqCst)
    }

    fn emit_key(&self, code: u16, value: i32) {
        if !self.is_active() {
            return;
        }
        let write_result = {
            let Ok(mut guard) = self.uinput.lock() else {
                self.disarm("uinput mutex poisoned");
                return;
            };
            match guard.as_mut() {
                Some(dev) => dev.emit_key(code, value),
                None => return,
            }
        };
        if let Err(err) = write_result {
            self.disarm(&format!("uinput write failed: {err}"));
            return;
        }
        let unhealthy = self
            .health
            .lock()
            .ok()
            .and_then(|mut h| h.record_emitted(1, Instant::now()));
        if let Some(reason) = unhealthy {
            self.disarm(reason);
        }
    }

    fn emit_inert_tap(&self) {
        self.emit_key(KEY_UNKNOWN, 1);
        self.emit_key(KEY_UNKNOWN, 0);
    }
}

struct GrabbedDevice {
    file: File,
    grab_controller: Option<Arc<GrabController>>,
}

impl Drop for GrabbedDevice {
    fn drop(&mut self) {
        if let Some(controller) = &self.grab_controller {
            controller.unregister_grabbed(self.file.as_raw_fd());
        }
    }
}

fn process_evdev_stream<R: Read, O: KeyOutput>(
    mut reader: R,
    specs: &RwLock<Vec<ShortcutSpec>>,
    cmd_tx: &Sender<DaemonCommand>,
    output: Option<&O>,
) {
    let mut buf = [0u8; INPUT_EVENT_SIZE];
    let mut interceptor = DeviceInterceptor::default();
    while reader.read_exact(&mut buf).is_ok() {
        let (type_, code, value) = decode_input_event(&buf);
        if type_ != EV_KEY || !(0..=2).contains(&value) {
            continue;
        }
        let res = {
            let guard = specs.read().unwrap();
            interceptor.process_key(&guard, code, value)
        };
        if let Some(out) = output
            && out.is_active()
        {
            if res.cancel_mod_tap {
                out.emit_inert_tap();
            }
            if res.forward_key {
                out.emit_key(code, value);
            }
        }
        if let Some(kind) = res.command
            && cmd_tx.send_blocking(kind.to_command()).is_err()
        {
            break;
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

fn grab_device(file: &File) -> io::Result<()> {
    wait_until_keys_released(file);
    // SAFETY: EVIOCGRAB takes an integer flag (1 = grab).
    let rc = unsafe { ioctl(file.as_raw_fd(), EVIOCGRAB, 1i32) };
    if rc < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn ungrab_device(file: &File) {
    // SAFETY: EVIOCGRAB takes an integer flag (0 = release).
    unsafe {
        let _ = ioctl(file.as_raw_fd(), EVIOCGRAB, 0i32);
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
    grab_controller: &Option<Arc<GrabController>>,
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
            Ok(file) => {
                let active_controller = if let Some(ctrl) = grab_controller
                    && ctrl.is_active()
                    && !kb.is_combo_pointer
                {
                    match grab_device(&file) {
                        Ok(()) => {
                            if ctrl.register_grabbed(file.as_raw_fd()) {
                                Some(Arc::clone(ctrl))
                            } else {
                                // Controller was disarmed concurrently; release grab immediately.
                                ungrab_device(&file);
                                None
                            }
                        }
                        Err(err) if err.raw_os_error() == Some(16 /* EBUSY */) => {
                            // Another exclusive grabber (e.g. keyd) already owns this device;
                            // its output virtual keyboard will be watched instead.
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

                let mut dev = GrabbedDevice {
                    file,
                    grab_controller: active_controller,
                };

                {
                    let mut guard = watched.lock().unwrap();
                    if !guard.insert(kb.dev_path.clone()) {
                        continue;
                    }
                }
                newly_attached += 1;
                if dev.grab_controller.is_some() {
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
                        let ctrl = dev.grab_controller.clone();
                        process_evdev_stream(
                            &mut dev.file,
                            &specs_clone,
                            &tx_clone,
                            ctrl.as_deref(),
                        );
                        drop(dev);
                        if let Ok(mut guard) = watched_clone.lock() {
                            guard.remove(&dev_for_thread);
                        }
                    });
            }
            Err(err) => {
                if err.kind() == io::ErrorKind::PermissionDenied {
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
    let grab_controller = match GrabController::create_verified() {
        Ok(ctrl) => Some(ctrl),
        Err(reason) => {
            eprintln!(
                "[media-overlay] uinput pass-through disabled ({reason}); running in passive evdev mode so your keyboard stays responsive (if using keyd, add '-{VIRTUAL_VENDOR:04x}:{VIRTUAL_PRODUCT:04x}' under [ids] to enable shortcut swallowing)"
            );
            None
        }
    };

    let watched = Arc::new(Mutex::new(HashSet::new()));
    let specs = Arc::new(RwLock::new(build_specs(&initial_kb)));

    attach_new_keyboards(&watched, &specs, &tx, &grab_controller, true);

    enum Event {
        Reload(Box<ResolvedKeybindings>),
        Rescan,
        Watchdog,
    }

    let reload_stream = reload_rx.map(|kb| Event::Reload(Box::new(kb)));
    let rescan_stream = async_io::Timer::interval(HOTPLUG_SCAN_INTERVAL).map(|_| Event::Rescan);
    let watchdog_stream = async_io::Timer::interval(WATCHDOG_INTERVAL).map(|_| Event::Watchdog);
    let mut merged = std::pin::pin!(futures_lite::stream::or(
        futures_lite::stream::or(reload_stream, rescan_stream),
        watchdog_stream
    ));

    while let Some(event) = merged.next().await {
        match event {
            Event::Reload(new_kb) => {
                if let Ok(mut guard) = specs.write() {
                    *guard = build_specs(&new_kb);
                }
                eprintln!("[media-overlay] reloaded evdev global shortcuts");
            }
            Event::Rescan => {
                attach_new_keyboards(&watched, &specs, &tx, &grab_controller, false);
            }
            Event::Watchdog => {
                if let Some(ctrl) = &grab_controller {
                    ctrl.check_watchdog(Instant::now());
                }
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

    #[test]
    fn delivery_health_tracks_normal_typing_without_false_positives() {
        let mut now = Instant::now();
        let mut health = DeliveryHealth::new(now);
        for _ in 0..500 {
            assert_eq!(health.record_emitted(1, now), None);
            now += Duration::from_millis(5);
            health.record_observed(1);
            assert_eq!(health.check_timeout(now), None);
        }
    }

    #[test]
    fn delivery_health_trips_on_unacked_burst() {
        let now = Instant::now();
        let mut health = DeliveryHealth::new(now);
        for _ in 0..(MAX_UNACKED_EVENTS - 1) {
            assert_eq!(health.record_emitted(1, now), None);
        }
        assert!(health.record_emitted(1, now).is_some());
    }

    #[test]
    fn delivery_health_trips_on_unacked_timeout() {
        let now = Instant::now();
        let mut health = DeliveryHealth::new(now);
        assert_eq!(health.record_emitted(1, now), None);
        assert_eq!(
            health.check_timeout(now + MAX_UNACKED_DURATION - Duration::from_millis(1)),
            None
        );
        assert!(health.check_timeout(now + MAX_UNACKED_DURATION).is_some());
    }

    #[test]
    fn delivery_health_trips_on_feedback_loop_rate() {
        let now = Instant::now();
        let mut health = DeliveryHealth::new(now);
        let mut tripped = false;
        for _ in 0..=(MAX_EVENTS_PER_WINDOW + 1) {
            if health.record_emitted(1, now).is_some() {
                tripped = true;
                break;
            }
            health.record_observed(1);
        }
        assert!(tripped, "excessive event rate must trip feedback loop breaker");
    }

    /// Blocking `Read` adapter backed by an `async_channel::Receiver<[u8; INPUT_EVENT_SIZE]>`.
    struct ChannelEventReader {
        rx: Receiver<[u8; INPUT_EVENT_SIZE]>,
        pending: Vec<u8>,
    }

    impl ChannelEventReader {
        fn new(rx: Receiver<[u8; INPUT_EVENT_SIZE]>) -> Self {
            Self {
                rx,
                pending: Vec::new(),
            }
        }
    }

    impl Read for ChannelEventReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.pending.is_empty() {
                let Ok(ev) = self.rx.recv_blocking() else {
                    return Ok(0);
                };
                self.pending.extend_from_slice(&ev);
            }
            let n = buf.len().min(self.pending.len());
            buf[..n].copy_from_slice(&self.pending[..n]);
            self.pending.drain(..n);
            Ok(n)
        }
    }

    struct MockVirtualKeyboard {
        compositor_tx: Sender<(u16, i32)>,
        hijacked: Arc<AtomicBool>,
        fail_writes: Arc<AtomicBool>,
        feedback_tx: Option<Sender<[u8; INPUT_EVENT_SIZE]>>,
        observer: Arc<Mutex<Option<Arc<GrabController>>>>,
    }

    impl VirtualKeyboardBackend for MockVirtualKeyboard {
        fn emit_key(&mut self, code: u16, value: i32) -> io::Result<()> {
            if self.fail_writes.load(Ordering::SeqCst) {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "simulated uinput write failure",
                ));
            }
            if let Some(loop_tx) = &self.feedback_tx {
                // Simulate keyd grabbing our virtual keyboard and bouncing the event back
                // into the grabbed input device without delivering it to the compositor.
                let _ = loop_tx.try_send(encode_input_event(EV_KEY, code, value));
                return Ok(());
            }
            if !self.hijacked.load(Ordering::SeqCst) {
                let _ = self.compositor_tx.send_blocking((code, value));
                if let Some(ctrl) = self.observer.lock().unwrap().as_ref() {
                    ctrl.record_observed(1);
                }
            }
            Ok(())
        }
    }

    fn test_specs() -> Arc<RwLock<Vec<ShortcutSpec>>> {
        Arc::new(RwLock::new(vec![ShortcutSpec {
            code: 50, // M
            mods: MOD_ALT,
            kind: ShortcutKind::ToggleOverlay,
            allow_repeat: false,
        }]))
    }

    #[test]
    fn e2e_normal_typing_and_shortcut_swallowing() {
        let (in_tx, in_rx) = async_channel::unbounded();
        let (cmd_tx, cmd_rx) = async_channel::unbounded();
        let (comp_tx, comp_rx) = async_channel::unbounded();
        let observer: Arc<Mutex<Option<Arc<GrabController>>>> = Arc::new(Mutex::new(None));

        let backend = MockVirtualKeyboard {
            compositor_tx: comp_tx,
            hijacked: Arc::new(AtomicBool::new(false)),
            fail_writes: Arc::new(AtomicBool::new(false)),
            feedback_tx: None,
            observer: Arc::clone(&observer),
        };
        let ctrl = GrabController::from_backend_for_test(Box::new(backend), None);
        *observer.lock().unwrap() = Some(Arc::clone(&ctrl));

        // Simulate typing "h", "i", then Alt+M shortcut, then "a".
        let sequence: &[(u16, i32)] = &[
            (35, 1),              // H down
            (35, 0),              // H up
            (23, 1),              // I down
            (23, 0),              // I up
            (KEY_LEFTALT_U16, 1), // Alt down
            (50, 1),              // M down -> swallowed + ToggleOverlay + inert tap
            (50, 0),              // M up   -> swallowed
            (KEY_LEFTALT_U16, 0), // Alt up
            (30, 1),              // A down
            (30, 0),              // A up
        ];
        for &(code, val) in sequence {
            in_tx
                .send_blocking(encode_input_event(EV_KEY, code, val))
                .unwrap();
        }
        drop(in_tx);

        process_evdev_stream(
            ChannelEventReader::new(in_rx),
            &test_specs(),
            &cmd_tx,
            Some(ctrl.as_ref()),
        );

        assert!(ctrl.is_active(), "healthy pass-through must stay active");

        let mut cmds = Vec::new();
        while let Ok(cmd) = cmd_rx.try_recv() {
            cmds.push(cmd);
        }
        assert_eq!(cmds.len(), 1);
        assert!(matches!(cmds[0], DaemonCommand::ToggleOverlay));

        let mut delivered = Vec::new();
        while let Ok(ev) = comp_rx.try_recv() {
            delivered.push(ev);
        }
        assert_eq!(
            delivered,
            vec![
                (35, 1),
                (35, 0),
                (23, 1),
                (23, 0),
                (KEY_LEFTALT_U16, 1),
                (KEY_UNKNOWN, 1),
                (KEY_UNKNOWN, 0),
                (KEY_LEFTALT_U16, 0),
                (30, 1),
                (30, 0),
            ],
            "all regular keys must reach the compositor while Alt+M is cleanly swallowed"
        );
    }

    #[test]
    fn e2e_mid_session_grabber_hijack_auto_ungrabs_so_typing_continues() {
        let (in_tx, in_rx) = async_channel::unbounded();
        let (cmd_tx, cmd_rx) = async_channel::unbounded();
        let (comp_tx, comp_rx) = async_channel::unbounded();
        let hijacked = Arc::new(AtomicBool::new(false));
        let disarmed_flag = Arc::new(AtomicBool::new(false));
        let disarmed_cb_flag = Arc::clone(&disarmed_flag);
        let observer: Arc<Mutex<Option<Arc<GrabController>>>> = Arc::new(Mutex::new(None));

        let backend = MockVirtualKeyboard {
            compositor_tx: comp_tx,
            hijacked: Arc::clone(&hijacked),
            fail_writes: Arc::new(AtomicBool::new(false)),
            feedback_tx: None,
            observer: Arc::clone(&observer),
        };
        let ctrl = GrabController::from_backend_for_test(
            Box::new(backend),
            Some(Box::new(move || {
                disarmed_cb_flag.store(true, Ordering::SeqCst);
            })),
        );
        *observer.lock().unwrap() = Some(Arc::clone(&ctrl));

        let specs = test_specs();
        let ctrl_thread = Arc::clone(&ctrl);
        let handle = thread::spawn(move || {
            process_evdev_stream(
                ChannelEventReader::new(in_rx),
                &specs,
                &cmd_tx,
                Some(ctrl_thread.as_ref()),
            );
        });

        // 1. Healthy typing reaches compositor.
        in_tx.send_blocking(encode_input_event(EV_KEY, 30, 1)).unwrap();
        in_tx.send_blocking(encode_input_event(EV_KEY, 30, 0)).unwrap();
        assert_eq!(comp_rx.recv_blocking().unwrap(), (30, 1));
        assert_eq!(comp_rx.recv_blocking().unwrap(), (30, 0));
        assert!(ctrl.is_active());

        // 2. External grabber (e.g. keyd) hijacks the virtual keyboard mid-session.
        hijacked.store(true, Ordering::SeqCst);
        in_tx.send_blocking(encode_input_event(EV_KEY, 31, 1)).unwrap();
        in_tx.send_blocking(encode_input_event(EV_KEY, 31, 0)).unwrap();

        // Wait briefly for the reader thread to emit those two events, then fire watchdog.
        thread::sleep(Duration::from_millis(20));
        ctrl.check_watchdog(Instant::now() + MAX_UNACKED_DURATION + Duration::from_millis(10));

        assert!(!ctrl.is_active(), "controller must auto-disarm when hijacked");
        assert!(
            disarmed_flag.load(Ordering::SeqCst),
            "disarm callback / EVIOCGRAB release must run"
        );

        // 3. Shortcuts STILL fire in passive mode after auto-disarm!
        in_tx
            .send_blocking(encode_input_event(EV_KEY, KEY_LEFTALT_U16, 1))
            .unwrap();
        in_tx.send_blocking(encode_input_event(EV_KEY, 50, 1)).unwrap();
        in_tx.send_blocking(encode_input_event(EV_KEY, 50, 0)).unwrap();
        in_tx
            .send_blocking(encode_input_event(EV_KEY, KEY_LEFTALT_U16, 0))
            .unwrap();
        drop(in_tx);

        handle.join().unwrap();
        assert!(matches!(
            cmd_rx.try_recv(),
            Ok(DaemonCommand::ToggleOverlay)
        ));
    }

    #[test]
    fn e2e_feedback_loop_trips_circuit_breaker_and_restores_keyboard() {
        let (in_tx, in_rx) = async_channel::unbounded();
        let (cmd_tx, _cmd_rx) = async_channel::unbounded();
        let (comp_tx, _comp_rx) = async_channel::unbounded();
        let disarmed_flag = Arc::new(AtomicBool::new(false));
        let disarmed_cb_flag = Arc::clone(&disarmed_flag);

        let backend = MockVirtualKeyboard {
            compositor_tx: comp_tx,
            hijacked: Arc::new(AtomicBool::new(true)),
            fail_writes: Arc::new(AtomicBool::new(false)),
            feedback_tx: Some(in_tx.clone()),
            observer: Arc::new(Mutex::new(None)),
        };
        let ctrl = GrabController::from_backend_for_test(
            Box::new(backend),
            Some(Box::new(move || {
                disarmed_cb_flag.store(true, Ordering::SeqCst);
            })),
        );

        // Inject a SINGLE keypress into a closed feedback loop (exact b3e0541 + keyd failure mode).
        in_tx.send_blocking(encode_input_event(EV_KEY, 30, 1)).unwrap();
        drop(in_tx);

        let started = Instant::now();
        process_evdev_stream(
            ChannelEventReader::new(in_rx),
            &test_specs(),
            &cmd_tx,
            Some(ctrl.as_ref()),
        );

        assert!(
            started.elapsed() < Duration::from_secs(1),
            "feedback loop must break immediately, not hang or spin CPU"
        );
        assert!(!ctrl.is_active(), "feedback loop must disarm grab controller");
        assert!(
            disarmed_flag.load(Ordering::SeqCst),
            "all keyboard grabs must be released on feedback loop"
        );
    }

    #[test]
    fn e2e_uinput_write_failure_disarms_and_releases_grab() {
        let (in_tx, in_rx) = async_channel::unbounded();
        let (cmd_tx, _cmd_rx) = async_channel::unbounded();
        let (comp_tx, _comp_rx) = async_channel::unbounded();
        let disarmed_flag = Arc::new(AtomicBool::new(false));
        let disarmed_cb_flag = Arc::clone(&disarmed_flag);

        let backend = MockVirtualKeyboard {
            compositor_tx: comp_tx,
            hijacked: Arc::new(AtomicBool::new(false)),
            fail_writes: Arc::new(AtomicBool::new(true)),
            feedback_tx: None,
            observer: Arc::new(Mutex::new(None)),
        };
        let ctrl = GrabController::from_backend_for_test(
            Box::new(backend),
            Some(Box::new(move || {
                disarmed_cb_flag.store(true, Ordering::SeqCst);
            })),
        );

        in_tx.send_blocking(encode_input_event(EV_KEY, 30, 1)).unwrap();
        drop(in_tx);

        process_evdev_stream(
            ChannelEventReader::new(in_rx),
            &test_specs(),
            &cmd_tx,
            Some(ctrl.as_ref()),
        );

        assert!(!ctrl.is_active());
        assert!(disarmed_flag.load(Ordering::SeqCst));
    }

    #[test]
    fn e2e_live_kernel_uinput_never_locks_out_host_keyboard() {
        // Only run the real-kernel E2E check when this environment has /dev/uinput write access.
        if OpenOptions::new().write(true).open("/dev/uinput").is_err() {
            return;
        }

        match GrabController::create_verified() {
            Err(reason) => {
                // On hosts running keyd/kanata with wildcard `[ids] *`, create_verified MUST
                // refuse grab mode and destroy the virtual keyboard cleanly so the user's
                // keyboard is NEVER locked out.
                assert!(
                    !reason.is_empty(),
                    "fallback reason must be descriptive for diagnostics"
                );
                // Give udev a brief moment to remove the destroyed virtual keyboard node.
                thread::sleep(Duration::from_millis(100));
                assert!(
                    find_virtual_keyboard_dev_path().is_none(),
                    "failed self-test must destroy media-overlay-virtual-keyboard cleanly"
                );
            }
            Ok(ctrl) => {
                // On hosts without a conflicting grabber, verify real end-to-end delivery works
                // AND that a mid-session external EVIOCGRAB on our virtual keyboard triggers
                // automatic disarm + cleanup.
                let dev_path = find_virtual_keyboard_dev_path()
                    .expect("verified virtual keyboard must exist in /sys/class/input");
                ctrl.emit_inert_tap();
                thread::sleep(Duration::from_millis(50));
                assert!(ctrl.is_active(), "healthy live virtual keyboard stays active");

                // Simulate keyd starting mid-session and grabbing our virtual keyboard.
                let hijacker = File::open(&dev_path).expect("open virtual keyboard");
                grab_device(&hijacker).expect("hijacker grabs virtual keyboard");

                // Emit inert taps -> monitor cannot observe them -> watchdog disarms.
                ctrl.emit_inert_tap();
                thread::sleep(Duration::from_millis(20));
                ctrl.check_watchdog(
                    Instant::now() + MAX_UNACKED_DURATION + Duration::from_millis(10),
                );
                assert!(
                    !ctrl.is_active(),
                    "live virtual keyboard must auto-disarm when externally grabbed"
                );
                drop(hijacker);
                drop(ctrl);
                thread::sleep(Duration::from_millis(100));
                assert!(
                    find_virtual_keyboard_dev_path().is_none(),
                    "disarmed virtual keyboard must be destroyed cleanly"
                );
            }
        }
    }
}
