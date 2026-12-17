# Mission & Scope

Refactor the repository into a Cargo workspace with a `playerctl`-compatible CLI and out-of-the-box GPUI overlay invocator (`media-ctl`) for Linux (**MPRIS v2**) and Windows (**SMTC / GSMTC**).

**Hard constraints:**

- **Compile-time capability stripping:** Any feature not natively supported by SMTC/GSMTC (such as `volume`) must be gated behind Cargo features and `#[cfg(...)]` so CLI subcommands, parser arms, and trait methods are **omitted at build time** on Windows—no `NotSupported` runtime stubs or `#[allow(dead_code)]`.
- **Decoupled GPUI overlay:** `media-gpui-overlay` must remain independent of `zbus` and `windows-rs`, driven by `media-core` state snapshots/events and action callbacks.
- **No invented crates/APIs:** Verify exact crate versions, feature flags, and `windows` / `zbus` / `gpui` APIs against current manifests and `Cargo.lock` before committing.

## Workspace & Script Layout

```text
media-ctl/
├── Cargo.toml
├── AGENTS.md
├── justfile                    # Cross-platform task runner (dev, install, uninstall, checks)
├── crates/
│   ├── media-core/          # Shared domain types, PlayerId matching, Timeline interpolation, traits
│   ├── media-linux-mpris/   # Extracted from existing Linux monolith (zbus + volume impl)
│   ├── media-win-smtc/      # Windows GSMTC/SMTC backend (worker thread + HWND interop)
│   ├── media-gpui-overlay/  # Reusable GPUI overlay crate (view/state model, IPC/channel hooks)
│   └── media-ctl/           # Thin clap CLI + out-of-the-box GPUI overlay invocator
└── scripts/
    ├── linux/
    │   ├── dev.sh           # Fast cargo profile build + link/mount for rapid iteration
    │   ├── install.sh       # Install binary + systemd --user unit + enable --now
    │   └── uninstall.sh     # Stop/disable unit, remove unit & binary
    └── windows/
        ├── dev.ps1          # Build without `volume` feature + copy/link to dev bin
        ├── install.ps1      # Copy exe to %LOCALAPPDATA%\Programs\media-ctl + user logon startup
        └── uninstall.ps1    # Stop process, remove logon entry, delete install dir

```

## Task Runner (`justfile`) Requirements

- Expose three primary cross-platform recipes: `dev`, `install`, and `uninstall`, dispatching to `scripts/linux/*.sh` on Linux and `scripts/windows/*.ps1` on Windows.
- **Build & feature parity in scripts:**
- Linux scripts enable `volume` (and `overlay` where applicable); Windows scripts explicitly omit `volume` so stripped builds are enforced in daily iteration.
- Separate binary installation from daemon/auto-start registration where needed (e.g., an optional no-daemon flag on Windows, since GUI/SMTC sessions cannot rely on Session 0 services).

- **CLI vs. overlay execution:** Keep one-shot commands (`play`, `pause`, `toggle`, `next`, `prev`, `stop`, `status`, `position`, `seek`) non-blocking; invoke `media-gpui-overlay` via `media-ctl overlay` (or `--overlay`) without blocking normal CLI verbs.

## Windows SMTC / GSMTC Capability Baseline

- **Supported:** Session enumeration/active-session tracking (`SourceAppUserModelId`), play/pause/toggle/stop/next/prev/ff/rw, playback status, shuffle & auto-repeat modes, metadata & thumbnail streams, timeline/seeking (`TryChangePlaybackPositionAsync`, subject to per-player support), and `HWND`-bound SMTC publishing.
- **Stripped at compile time:** Master/per-app volume & mute (CoreAudio/WASAPI, outside SMTC), MPRIS `TrackList` mutations, and D-Bus introspection semantics.

## Implementation Order (Milestones)

1. **Scaffold & Core:** Create `media-core`, centralize `#[cfg]` capability flags, and add CI `cargo check --no-default-features` verification.
2. **Linux Extraction:** Decompose the existing Linux monolith into `media-linux-mpris` (discovery, client/session, signals/watch, volume, formatting) while preserving CLI behavior.
3. **Windows Backend:** Implement `media-win-smtc` on a dedicated worker thread with explicit apartment/channel boundaries.
4. **Overlay Crate & CLI Wiring:** Extract `media-gpui-overlay`, wire `media-ctl` as both CLI and overlay invocator, and keep `media-ctl overlay` decoupled from one-shot commands.
5. **Runner & Lifecycle Scripts:** Add `justfile` and `scripts/{linux,windows}/{dev,install,uninstall}.*`, then verify `cargo clippy --all-targets -- -D warnings` and feature-matrix checks.
