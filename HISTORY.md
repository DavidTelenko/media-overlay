# HISTORY

- [x] feat: ensure that app does not show up on the gnome bar and instead shows up in the tray with correct icon (there should be .desktop file generation or something like this). (SNI tray via ksni + hidden .desktop entry written by `setup`; GNOME needs the AppIndicator extension.)
- [x] fix: in telegram and chrome the overlay shows two audio sources (Telegramdesktop track and Telegram Playback Stream or Chrome and Chrome Playback). When I select Playback Stream and pause it instead of pausing it mutes application. We don't need those streams.
- [x] fix: when I set a volume and then use +5 bind it resets the volume level to whatever is set in the app (e.g spotify). Use native MPRIS volume control where possible.
- [x] fix: make sure that when I press the keybind there is no printable effect in any input buffer.
- [x] chore: organize scripts in a directory.
- [x] fix: revert evdev to native per-DE global shortcuts (KDE KGlobalAccel / GNOME gsettings) with embedded per-DE setup scripts.
- [x] feat: add alt+> and alt+< to iterate over current sources without opening menu with alt+m.
- [x] fix: ensure all sources are visible in overlay, currently if there's more than 4 items it tends to clip the last item. Ensure that the size of the overlay fits 3 items and then it just scrolls to the next one.
- [x] feat: add icons to the overlay (play/paused/stopped, recording-style active circle) and a custom media-overlay SVG icon for the overlay header, notifications, and hicolor icon theme.
- [x] fix: the border in the overlay is wacky, make sure it's always visible, and add a little bit of margin to the whole window (outside of the border, make it fully transparent).
- [x] fix: ensure next_source/prev_source iterates over all entries regardless of UI visible list limit or shared app_key values.
- [x] refactor: convert repository into cross-platform Cargo workspace (`media-core`, `media-linux-mpris`, `media-win-smtc`, `media-gpui-overlay`, `media-ctl`) with compile-time capability stripping, `playerctl`-compatible CLI, decoupled GPUI overlay invocator, `justfile`, and Linux/Windows lifecycle scripts.
- [x] fix: prevent overlay popup from opening maximized/fullscreen before resizing by enforcing minimum bounds, observing window bounds to immediately unmaximize/exit fullscreen, deferring transient maximized frames, and constraining the card to fixed dimensions.
- [x] fix: modify install and mount entries for supported platforms in `~/.configs` for this app, ensure it can automatically install and setup daemon on all platforms. (Added Windows `media-ctl setup`/`uninstall` lifecycle support, updated `~/.configs` Linux and Windows manifests to install `media-ctl` with post-install `media-ctl setup`, and renamed/mounted `configs/media-ctl` on both platforms.)
- [x] fix: hide overlay and keeper windows from the taskbar/switcher on Linux (Wayland `org_kde_plasma_shell` skip-taskbar/skip-switcher + keeper surface unmapping) and Windows (`WS_EX_TOOLWINDOW` + `ITaskbarList::DeleteTab` + owned-console detachment), and add a native Windows system tray (`Shell_NotifyIconW`) alongside the Linux SNI tray.
- [x] fix: stop unmapping the GPUI-managed Wayland keeper `wl_surface` (which caused `xdg_surface` protocol error 3 and broke overlay popups on KWin/Wayland) and instead apply an empty input region on the keeper surface alongside `org_kde_plasma_shell` skip-taskbar/skip-switcher.
