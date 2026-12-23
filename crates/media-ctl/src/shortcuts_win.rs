use std::sync::{Arc, Mutex};
use std::thread;

use async_channel::{Receiver, Sender};
use media_gpui_overlay::{OverlayCommand, ResolvedKeybindings};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_APP, WM_HOTKEY,
};

const WM_RELOAD_HOTKEYS: u32 = WM_APP + 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WinShortcutSpec {
    id: i32,
    name: &'static str,
    mods: u32,
    vk: u32,
    allow_repeat: bool,
    command: OverlayCommandKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OverlayCommandKind {
    ToggleOverlay,
    PlayPause,
    NextTrack,
    PrevTrack,
    SeekForward,
    SeekBackward,
    #[cfg(feature = "volume")]
    VolumeUp,
    #[cfg(feature = "volume")]
    VolumeDown,
    NextSource,
    PrevSource,
}

impl OverlayCommandKind {
    fn to_command(self) -> OverlayCommand {
        match self {
            Self::ToggleOverlay => OverlayCommand::ToggleOverlay,
            Self::PlayPause => OverlayCommand::PlayPause,
            Self::NextTrack => OverlayCommand::NextTrack,
            Self::PrevTrack => OverlayCommand::PrevTrack,
            Self::SeekForward => OverlayCommand::SeekForward,
            Self::SeekBackward => OverlayCommand::SeekBackward,
            #[cfg(feature = "volume")]
            Self::VolumeUp => OverlayCommand::VolumeUp,
            #[cfg(feature = "volume")]
            Self::VolumeDown => OverlayCommand::VolumeDown,
            Self::NextSource => OverlayCommand::NextSource,
            Self::PrevSource => OverlayCommand::PrevSource,
        }
    }
}

fn build_win_specs(kb: &ResolvedKeybindings) -> Vec<WinShortcutSpec> {
    vec![
        WinShortcutSpec {
            id: 1,
            name: "toggle_overlay",
            mods: kb.toggle_overlay.win_mods,
            vk: kb.toggle_overlay.win_vk,
            allow_repeat: false,
            command: OverlayCommandKind::ToggleOverlay,
        },
        WinShortcutSpec {
            id: 2,
            name: "play_pause",
            mods: kb.play_pause.win_mods,
            vk: kb.play_pause.win_vk,
            allow_repeat: false,
            command: OverlayCommandKind::PlayPause,
        },
        WinShortcutSpec {
            id: 3,
            name: "next",
            mods: kb.next.win_mods,
            vk: kb.next.win_vk,
            allow_repeat: false,
            command: OverlayCommandKind::NextTrack,
        },
        WinShortcutSpec {
            id: 4,
            name: "previous",
            mods: kb.previous.win_mods,
            vk: kb.previous.win_vk,
            allow_repeat: false,
            command: OverlayCommandKind::PrevTrack,
        },
        WinShortcutSpec {
            id: 5,
            name: "seek_forward",
            mods: kb.seek_forward.win_mods,
            vk: kb.seek_forward.win_vk,
            allow_repeat: true,
            command: OverlayCommandKind::SeekForward,
        },
        WinShortcutSpec {
            id: 6,
            name: "seek_backward",
            mods: kb.seek_backward.win_mods,
            vk: kb.seek_backward.win_vk,
            allow_repeat: true,
            command: OverlayCommandKind::SeekBackward,
        },
        #[cfg(feature = "volume")]
        WinShortcutSpec {
            id: 7,
            name: "volume_up",
            mods: kb.volume_up.win_mods,
            vk: kb.volume_up.win_vk,
            allow_repeat: true,
            command: OverlayCommandKind::VolumeUp,
        },
        #[cfg(feature = "volume")]
        WinShortcutSpec {
            id: 8,
            name: "volume_down",
            mods: kb.volume_down.win_mods,
            vk: kb.volume_down.win_vk,
            allow_repeat: true,
            command: OverlayCommandKind::VolumeDown,
        },
        WinShortcutSpec {
            id: 9,
            name: "next_source",
            mods: kb.next_source.win_mods,
            vk: kb.next_source.win_vk,
            allow_repeat: false,
            command: OverlayCommandKind::NextSource,
        },
        WinShortcutSpec {
            id: 10,
            name: "previous_source",
            mods: kb.previous_source.win_mods,
            vk: kb.previous_source.win_vk,
            allow_repeat: false,
            command: OverlayCommandKind::PrevSource,
        },
    ]
}

fn effective_modifiers(spec: &WinShortcutSpec) -> HOT_KEY_MODIFIERS {
    let mut mods = HOT_KEY_MODIFIERS(spec.mods);
    if !spec.allow_repeat {
        mods |= MOD_NOREPEAT;
    }
    mods
}

fn register_specs(specs: &[WinShortcutSpec]) -> Vec<i32> {
    let mut registered = Vec::with_capacity(specs.len());
    for spec in specs {
        let mods = effective_modifiers(spec);
        // SAFETY: RegisterHotKey with hwnd = None registers a thread-scoped hotkey
        // delivered as WM_HOTKEY to the calling thread's message queue.
        let res = unsafe { RegisterHotKey(None, spec.id, mods, spec.vk) };
        match res {
            Ok(()) => registered.push(spec.id),
            Err(err) => {
                eprintln!(
                    "[media-ctl] warning: failed to register global hotkey '{}' (mods={:#x}, vk={:#x}): {err}",
                    spec.name, mods.0, spec.vk
                );
            }
        }
    }
    registered
}

fn unregister_ids(ids: &[i32]) {
    for &id in ids {
        // SAFETY: UnregisterHotKey unregisters a previously registered thread-scoped hotkey.
        let _ = unsafe { UnregisterHotKey(None, id) };
    }
}

pub fn spawn_global_shortcuts(
    tx: Sender<OverlayCommand>,
    initial_kb: ResolvedKeybindings,
    reload_rx: Receiver<ResolvedKeybindings>,
) {
    let _ = thread::Builder::new()
        .name("media-ctl-shortcuts".into())
        .spawn(move || {
            let mut msg = MSG::default();
            // SAFETY: PeekMessageW with PM_NOREMOVE ensures this thread's Win32 message queue
            // exists before another thread calls PostThreadMessageW targeting it.
            unsafe {
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            }

            let tid = unsafe { GetCurrentThreadId() };
            let pending_reload: Arc<Mutex<Option<ResolvedKeybindings>>> =
                Arc::new(Mutex::new(None));
            let pending_clone = Arc::clone(&pending_reload);

            let _ = thread::Builder::new()
                .name("media-ctl-shortcuts-reload".into())
                .spawn(move || {
                    while let Ok(new_kb) = reload_rx.recv_blocking() {
                        if let Ok(mut slot) = pending_clone.lock() {
                            *slot = Some(new_kb);
                        }
                        // SAFETY: tid is a valid Win32 thread ID with an initialized message queue.
                        let _ = unsafe {
                            PostThreadMessageW(tid, WM_RELOAD_HOTKEYS, WPARAM(0), LPARAM(0))
                        };
                    }
                });

            let mut specs = build_win_specs(&initial_kb);
            let mut registered = register_specs(&specs);

            loop {
                // SAFETY: GetMessageW blocks until a message arrives for this thread.
                let status = unsafe { GetMessageW(&mut msg, None, 0, 0) };
                if status.0 <= 0 {
                    break;
                }

                match msg.message {
                    WM_HOTKEY => {
                        let id = msg.wParam.0 as i32;
                        if let Some(spec) = specs.iter().find(|s| s.id == id)
                            && tx.send_blocking(spec.command.to_command()).is_err()
                        {
                            break;
                        }
                    }
                    WM_RELOAD_HOTKEYS => {
                        let new_kb = pending_reload.lock().ok().and_then(|mut s| s.take());
                        if let Some(kb) = new_kb {
                            unregister_ids(&registered);
                            specs = build_win_specs(&kb);
                            registered = register_specs(&specs);
                        }
                    }
                    _ => {}
                }
            }

            unregister_ids(&registered);
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use media_gpui_overlay::parse_keybinding;

    #[test]
    fn builds_all_windows_hotkey_specs_with_expected_repeat_flags() {
        let kb = ResolvedKeybindings {
            toggle_overlay: parse_keybinding("Alt+M").unwrap(),
            play_pause: parse_keybinding("Alt+P").unwrap(),
            next: parse_keybinding("Alt+N").unwrap(),
            previous: parse_keybinding("Alt+Shift+N").unwrap(),
            seek_forward: parse_keybinding("Alt+.").unwrap(),
            seek_backward: parse_keybinding("Alt+,").unwrap(),
            #[cfg(feature = "volume")]
            volume_up: parse_keybinding("Alt+V").unwrap(),
            #[cfg(feature = "volume")]
            volume_down: parse_keybinding("Alt+Shift+V").unwrap(),
            next_source: parse_keybinding("Alt+Shift+.").unwrap(),
            previous_source: parse_keybinding("Alt+Shift+,").unwrap(),
            reload_config: parse_keybinding("Alt+R").unwrap(),
        };

        let specs = build_win_specs(&kb);
        let toggle = specs.iter().find(|s| s.name == "toggle_overlay").unwrap();
        assert_eq!(toggle.vk, 'M' as u32);
        assert_eq!(effective_modifiers(toggle).0 & MOD_NOREPEAT.0, MOD_NOREPEAT.0);

        let seek_fwd = specs.iter().find(|s| s.name == "seek_forward").unwrap();
        assert_eq!(seek_fwd.vk, 0xBE);
        assert_eq!(effective_modifiers(seek_fwd).0 & MOD_NOREPEAT.0, 0);

        let next_src = specs.iter().find(|s| s.name == "next_source").unwrap();
        assert_eq!(next_src.vk, 0xBE);
        assert_eq!(next_src.mods, 0x0001 | 0x0004);
        assert_eq!(
            effective_modifiers(next_src).0 & MOD_NOREPEAT.0,
            MOD_NOREPEAT.0
        );
    }
}
