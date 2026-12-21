# media-ctl

A cross-platform `playerctl`-compatible media CLI and Raycast-style [GPUI](https://gpui.rs) media selector overlay written in Rust for Linux (**MPRIS v2**) and Windows (**SMTC / GSMTC**).

## Workspace Architecture

```text
media-ctl/
├── Cargo.toml
├── justfile                    # Cross-platform task runner (dev, install, uninstall, check)
├── crates/
│   ├── media-core/             # Domain types, PlayerId/PlayerSelector, Timeline interpolation, traits
│   ├── media-linux-mpris/      # Linux MPRIS v2 D-Bus + PipeWire/pactl volume backend
│   ├── media-win-smtc/         # Windows GSMTC/SMTC worker thread + HWND interop publisher
│   ├── media-gpui-overlay/     # Decoupled GPUI overlay crate (independent of zbus/windows-rs)
│   └── media-ctl/              # playerctl-compatible CLI + GPUI overlay invocator
└── scripts/
    ├── linux/{dev,install,uninstall}.sh
    ├── windows/{dev,install,uninstall}.ps1
    └── env/{kde,gnome}.sh
```

Capabilities not supported by Windows SMTC/GSMTC (such as per-player `volume`) are stripped at **compile time** via Cargo features (`volume`) and `#[cfg(...)]`—no runtime `NotSupported` stubs.

## CLI Usage

One-shot `playerctl`-compatible verbs are always non-blocking (unless `-F`/`--follow` is passed):

```sh
media-ctl list                         # list active players (or -l / --list-all)
media-ctl status                       # Playing | Paused | Stopped
media-ctl status -f "{{ artist }} - {{ title }} [{{ status }}]" -F
media-ctl metadata [KEY]               # track metadata or single key
media-ctl play | pause | play-pause | toggle | stop
media-ctl next | previous | prev
media-ctl position [5+ | 5- | 30]      # print or seek playback position
media-ctl seek +5 | -5 | 45
media-ctl shuffle [On | Off | Toggle]
media-ctl loop [None | Track | Playlist]
media-ctl volume [0.5 | 0.1+ | 0.1- | +5%]   # Linux builds with `volume` feature only
```

Player selection flags: `-p, --player <LIST>`, `-i, --ignore-player <LIST>`, `-a, --all-players`, `-f, --format <TEMPLATE>`, `-F, --follow`.

### GPUI Overlay Invocator

```sh
media-ctl overlay                      # toggle overlay (or launch standalone if daemon isn't running)
media-ctl --overlay                    # shorthand for `media-ctl overlay`
media-ctl overlay show | hide | toggle | daemon | standalone
media-ctl daemon                       # run pre-warmed GPUI overlay daemon
```

## Installation & Development

Using [`just`](https://github.com/casey/just) (dispatches automatically to Linux `.sh` or Windows `.ps1` scripts):

```sh
just dev        # fast-dev build & reload (Linux: overlay+volume; Windows: overlay only)
just install    # release build + user daemon / logon startup (--no-daemon / -NoDaemon to skip daemon)
just uninstall  # stop daemon, remove startup registration, delete binary
just check      # feature-matrix cargo check, clippy -D warnings, and tests
```

Or run platform scripts directly:

- **Linux:** `./scripts/linux/dev.sh` (or `./scripts/dev.sh`), `./scripts/linux/install.sh [--no-daemon]`, `./scripts/linux/uninstall.sh`
- **Windows:** `.\scripts\windows\dev.ps1`, `.\scripts\windows\install.ps1 [-NoDaemon]`, `.\scripts\windows\uninstall.ps1`

## Configuration

Config is loaded from `~/.config/media-ctl/config.toml` on Linux (falling back to `~/.config/media-overlay/config.toml` if present) and `%APPDATA%\media-ctl\config.toml` on Windows. See [`config.example.toml`](config.example.toml).
