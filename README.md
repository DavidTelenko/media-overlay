# media-overlay

A fast, Raycast-style media source selector overlay for Linux Wayland written in Rust and [GPUI](https://gpui.rs), running as a pre-warmed `systemd --user` daemon.

Pick a media source once from the centered frameless popup — all subsequent playback, track, seek, and per-input volume shortcuts execute directly against that selected source with sub-millisecond MPRIS2 D-Bus latency.

## Features

- **Raycast-style frameless overlay**: Centered on the primary monitor, transparent rounded card, Gruvbox Dark theme by default, live playback progress bar + timestamps (`m:ss / m:ss`), and app icons / album art.
- **Persistent target selection**: Selecting a source in the popup locks it in memory (matching across stream pauses/re-indexing). Subsequent hotkeys act directly on that source without reopening the overlay.
- **Pre-warmed GPUI daemon**: Keeps Wayland/Vulkan/fontconfig resident so the popup opens in ~20 ms, with native `zbus` MPRIS2 D-Bus calls (~0.1 ms) and zero polling loops.
- **Native per-DE global shortcuts**: Automatically uses `org.kde.KGlobalAccel` on KDE Plasma and `gsettings` custom keybindings on GNOME — no extra group permissions, native shortcut swallowing, XKB layout support, and live reload.
- **Configurable TOML config & live reload**: Customize themes, individual hex colors, volume/seek steps, and keybindings in `~/.config/media-overlay/config.toml` and reload live while the overlay is open (`Alt+R`).

## Default Keybindings

### Global (active everywhere)

| Keybinding | Action |
| --- | --- |
| `Alt+M` | Toggle the media selector overlay |
| `Alt+P` | Toggle play / pause on the selected source |
| `Alt+N` | Next track |
| `Alt+Shift+N` | Previous track |
| `Alt+.` | Seek forward 5s (supports key repeat) |
| `Alt+,` | Seek backward 5s (supports key repeat) |
| `Alt+V` | Increase volume of the selected input (+5%, supports key repeat) |
| `Alt+Shift+V` | Decrease volume of the selected input (-5%, supports key repeat) |
| `Alt+Shift+.` | Switch to the next active media source (without opening the overlay) |
| `Alt+Shift+,` | Switch to the previous active media source (without opening the overlay) |

### Overlay-only (active while the popup is open)

| Keybinding | Action |
| --- | --- |
| `Up` / `Down` or `k` / `j` | Navigate media sources |
| `Enter` or Click | Save highlighted source as target and close popup |
| `Alt+R` | Reload `config.toml` live (theme, colors, and global shortcuts) |
| `Esc` / `Alt+M` | Close popup without changing target |

## Installation

### Requirements

- Linux (Wayland; tested on KDE Plasma 6 and GNOME with PipeWire / `pactl`)
- Rust toolchain (`cargo`)

### Build, install, and enable autoload

Via Cargo directly from GitHub:

```sh
cargo install --locked --git https://github.com/DavidTelenko/media-overlay
media-overlay setup
```

Or from a local clone:

```sh
./scripts/install.sh
```

`media-overlay setup` detects your desktop environment, runs its embedded environment setup procedure (`scripts/env/kde.sh` on KDE Plasma, `scripts/env/gnome.sh` on GNOME), dynamically generates `~/.config/systemd/user/media-overlay.service` pointing to the active binary path, seeds `~/.config/media-overlay/config.toml` if absent, and enables + starts the service on `graphical-session.target`.

### Local Development

For fast local iteration without pushing to GitHub:

```sh
./scripts/dev.sh
```

This installs the local working tree using Cargo's `fast-dev` profile (`opt-level = 1`, incremental, no LTO) and re-runs `media-overlay setup` to ensure the systemd unit references the current binary and restarts the live daemon immediately. Run `./scripts/install.sh` for a full optimized release build.

### Uninstall

```sh
media-overlay uninstall
# or from a local clone:
./scripts/uninstall.sh
```

Stops and disables `media-overlay.service`, removes the systemd unit, runs desktop-environment cleanup scripts (KDE global shortcuts + KWin rules, GNOME custom keybindings), cleans up runtime sockets, and uninstalls the binary via `cargo uninstall media-overlay`.

## Configuration

Edit `~/.config/media-overlay/config.toml` (see [`config.example.toml`](config.example.toml)):

```toml
theme = "gruvbox" # "gruvbox" or "midnight"
volume_step = 5
seek_step_secs = 5

[keybindings]
toggle_overlay = "Alt+M"
play_pause = "Alt+P"
next = "Alt+N"
previous = "Alt+Shift+N"
seek_forward = "Alt+."
seek_backward = "Alt+,"
volume_up = "Alt+V"
volume_down = "Alt+Shift+V"
next_source = "Alt+Shift+."
previous_source = "Alt+Shift+,"
reload_config = "Alt+R"

# Optional per-color overrides (#RRGGBB or #RRGGBBAA):
# [colors]
# bg = "#282828f5"
# accent = "#fabd2fff"
```

Press `Alt+R` while the overlay is open (or run `media-overlay reload`) to apply changes immediately.

## CLI & Benchmarks

```sh
media-overlay toggle        # toggle overlay
media-overlay play-pause    # play/pause saved source
media-overlay next          # next track
media-overlay prev          # previous track
media-overlay seek-forward  # +5s
media-overlay seek-backward # -5s
media-overlay volume-up     # +5% on saved input
media-overlay volume-down   # -5% on saved input
media-overlay next-source   # switch to next active source
media-overlay prev-source   # switch to previous active source
media-overlay reload        # reload config.toml live
media-overlay bench 30      # run built-in latency benchmarks
```
