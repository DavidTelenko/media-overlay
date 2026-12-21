mod backend;
#[cfg(target_os = "linux")]
mod bench;
mod cli;
#[cfg(feature = "overlay")]
mod ipc;
#[cfg(all(target_os = "linux", feature = "overlay"))]
mod lifecycle;
#[cfg(all(windows, feature = "overlay"))]
mod lifecycle_win;
#[cfg(all(target_os = "linux", feature = "overlay"))]
mod shortcuts;
#[cfg(all(windows, feature = "overlay"))]
mod shortcuts_win;
#[cfg(all(any(target_os = "linux", target_os = "windows"), feature = "overlay"))]
mod tray;

#[cfg(feature = "overlay")]
use std::sync::Arc;

use anyhow::{Result, bail};
use clap::Parser;
use media_core::{
    LoopStatus, MediaBackend, MediaEvent, PlayerSelector, PlayerSnapshot, SeekOffset, ShuffleArg,
    format_template,
};
#[cfg(feature = "volume")]
use media_core::{VolumeControl, VolumeSpec};

use crate::backend::PlatformBackend;
#[cfg(feature = "overlay")]
use crate::cli::OverlayAction;
use crate::cli::{Cli, Command};

fn main() -> Result<()> {
    let cli = Cli::parse();

    if cli.list_all {
        let backend = PlatformBackend::new()?;
        return run_list(&backend);
    }

    #[cfg(feature = "overlay")]
    if cli.overlay && cli.command.is_none() {
        return invoke_overlay(None);
    }

    let Some(cmd) = cli.command else {
        let mut help_cmd = <Cli as clap::CommandFactory>::command();
        help_cmd.print_help()?;
        println!();
        return Ok(());
    };

    let selector = PlayerSelector::from_cli(
        cli.player.as_deref(),
        cli.ignore_player.as_deref(),
        cli.all_players,
    );

    match cmd {
        #[cfg(feature = "overlay")]
        Command::Overlay { action } => invoke_overlay(action),
        #[cfg(feature = "overlay")]
        Command::Daemon => run_daemon(),
        #[cfg(feature = "overlay")]
        Command::Show => ipc::send_command(&media_gpui_overlay::OverlayCommand::ShowOverlay),
        #[cfg(feature = "overlay")]
        Command::Hide => ipc::send_command(&media_gpui_overlay::OverlayCommand::HideOverlay),
        #[cfg(feature = "overlay")]
        Command::SeekForward => {
            ipc::send_command(&media_gpui_overlay::OverlayCommand::SeekForward)
        }
        #[cfg(feature = "overlay")]
        Command::SeekBackward => {
            ipc::send_command(&media_gpui_overlay::OverlayCommand::SeekBackward)
        }
        #[cfg(all(feature = "overlay", feature = "volume"))]
        Command::VolumeUp => ipc::send_command(&media_gpui_overlay::OverlayCommand::VolumeUp),
        #[cfg(all(feature = "overlay", feature = "volume"))]
        Command::VolumeDown => ipc::send_command(&media_gpui_overlay::OverlayCommand::VolumeDown),
        #[cfg(feature = "overlay")]
        Command::NextSource => ipc::send_command(&media_gpui_overlay::OverlayCommand::NextSource),
        #[cfg(feature = "overlay")]
        Command::PrevSource => ipc::send_command(&media_gpui_overlay::OverlayCommand::PrevSource),
        #[cfg(feature = "overlay")]
        Command::Reload => ipc::send_command(&media_gpui_overlay::OverlayCommand::ReloadConfig),
        #[cfg(feature = "overlay")]
        Command::Select { id } => {
            ipc::send_command(&media_gpui_overlay::OverlayCommand::Select(id))
        }
        #[cfg(all(target_os = "linux", feature = "overlay"))]
        Command::Setup { no_daemon } => lifecycle::run_setup(no_daemon),
        #[cfg(all(windows, feature = "overlay"))]
        Command::Setup { no_daemon } => lifecycle_win::run_setup(no_daemon),
        #[cfg(all(target_os = "linux", feature = "overlay"))]
        Command::Uninstall => lifecycle::run_uninstall(),
        #[cfg(all(windows, feature = "overlay"))]
        Command::Uninstall => lifecycle_win::run_uninstall(),
        #[cfg(target_os = "linux")]
        Command::Bench { iterations } => {
            bench::run_benchmarks(iterations);
            Ok(())
        }
        other => {
            let backend = PlatformBackend::new()?;
            run_oneshot_command(&backend, &selector, cli.format.as_deref(), cli.follow, other)
        }
    }
}

fn run_list(backend: &PlatformBackend) -> Result<()> {
    let players = backend.list_players()?;
    if players.is_empty() {
        eprintln!("No players found");
        return Ok(());
    }
    for p in players {
        println!("{}", p.player_instance());
    }
    Ok(())
}

fn resolve_targets<'a>(
    players: &'a [PlayerSnapshot],
    selector: &PlayerSelector,
) -> Result<Vec<&'a PlayerSnapshot>> {
    let targets = selector.select(players);
    if targets.is_empty() {
        bail!("No players could handle this command");
    }
    Ok(targets)
}

fn run_oneshot_command(
    backend: &PlatformBackend,
    selector: &PlayerSelector,
    format: Option<&str>,
    follow: bool,
    cmd: Command,
) -> Result<()> {
    if matches!(cmd, Command::List) {
        return run_list(backend);
    }

    if follow {
        return run_follow(backend, selector, format, cmd);
    }

    let players = backend.list_players()?;
    let targets = resolve_targets(&players, selector)?;

    match cmd {
        Command::Play => {
            for p in targets {
                backend.play(&p.id)?;
            }
        }
        Command::Pause => {
            for p in targets {
                backend.pause(&p.id)?;
            }
        }
        Command::PlayPause => {
            for p in targets {
                backend.play_pause(&p.id)?;
            }
        }
        Command::Stop => {
            for p in targets {
                backend.stop(&p.id)?;
            }
        }
        Command::Next => {
            for p in targets {
                backend.next(&p.id)?;
            }
        }
        Command::Previous => {
            for p in targets {
                backend.previous(&p.id)?;
            }
        }
        Command::Position { offset: Some(raw) } => {
            let offset = SeekOffset::parse(&raw)?;
            for p in targets {
                backend.seek(&p.id, offset)?;
            }
        }
        Command::Position { offset: None } => {
            for p in targets {
                print_position(backend, p, format)?;
            }
        }
        Command::Seek { offset } => {
            let parsed = SeekOffset::parse(&offset)?;
            for p in targets {
                backend.seek(&p.id, parsed)?;
            }
        }
        Command::Status => {
            for p in targets {
                print_status(p, format);
            }
        }
        Command::Metadata { key } => {
            for p in targets {
                print_metadata(p, key.as_deref(), format);
            }
        }
        Command::Shuffle { state: None } => {
            for p in targets {
                match p.shuffle {
                    Some(true) => println!("On"),
                    Some(false) => println!("Off"),
                    None => println!("Unknown"),
                }
            }
        }
        Command::Shuffle { state: Some(raw) } => {
            let arg: ShuffleArg = raw.parse()?;
            for p in targets {
                let target_val = match arg {
                    ShuffleArg::On => true,
                    ShuffleArg::Off => false,
                    ShuffleArg::Toggle => !p.shuffle.unwrap_or(false),
                };
                backend.set_shuffle(&p.id, target_val)?;
            }
        }
        Command::Loop { status: None } => {
            for p in targets {
                match p.loop_status {
                    Some(ls) => println!("{ls}"),
                    None => println!("None"),
                }
            }
        }
        Command::Loop { status: Some(raw) } => {
            let mode: LoopStatus = raw.parse()?;
            for p in targets {
                backend.set_loop_status(&p.id, mode)?;
            }
        }
        #[cfg(feature = "volume")]
        Command::Volume { level: None } => {
            for p in targets {
                print_volume(backend, p, format)?;
            }
        }
        #[cfg(feature = "volume")]
        Command::Volume { level: Some(raw) } => {
            let spec = VolumeSpec::parse(&raw)?;
            for p in targets {
                let target_level = match spec {
                    VolumeSpec::Absolute(v) => v,
                    VolumeSpec::Delta(d) => backend.get_volume(&p.id).unwrap_or(1.0) + d,
                };
                backend.set_volume(&p.id, target_level)?;
            }
        }
        _ => {}
    }

    Ok(())
}

fn print_status(p: &PlayerSnapshot, format: Option<&str>) {
    if let Some(tpl) = format {
        println!("{}", format_template(tpl, p));
    } else {
        println!("{}", p.status);
    }
}

fn print_position(
    backend: &PlatformBackend,
    p: &PlayerSnapshot,
    format: Option<&str>,
) -> Result<()> {
    if let Some(tpl) = format {
        println!("{}", format_template(tpl, p));
        return Ok(());
    }
    let pos_us = backend.position(&p.id)?.or_else(|| p.position_us());
    if let Some(us) = pos_us {
        println!("{:.6}", (us as f64) / 1_000_000.0);
    } else {
        println!("0.000000");
    }
    Ok(())
}

#[cfg(feature = "volume")]
fn print_volume(
    backend: &PlatformBackend,
    p: &PlayerSnapshot,
    format: Option<&str>,
) -> Result<()> {
    if let Some(tpl) = format {
        println!("{}", format_template(tpl, p));
        return Ok(());
    }
    let level = backend.get_volume(&p.id)?;
    println!("{level:.6}");
    Ok(())
}

fn print_metadata(p: &PlayerSnapshot, key: Option<&str>, format: Option<&str>) {
    if let Some(tpl) = format {
        println!("{}", format_template(tpl, p));
        return;
    }

    if let Some(k) = key {
        let val = format_template(&format!("{{{{ {k} }}}}"), p);
        println!("{val}");
        return;
    }

    let name = p.player_name();
    if let Some(tid) = &p.metadata.track_id {
        println!("{name:<14} mpris:trackid       {tid}");
    }
    if let Some(len) = p.length_us() {
        println!("{name:<14} mpris:length        {len}");
    }
    if let Some(art) = &p.metadata.art_url {
        println!("{name:<14} mpris:artUrl        {art}");
    }
    if !p.metadata.album.is_empty() {
        println!("{name:<14} xesam:album         {}", p.metadata.album);
    }
    if !p.metadata.artist.is_empty() {
        println!("{name:<14} xesam:artist        {}", p.metadata.artist);
    }
    if !p.metadata.title.is_empty() {
        println!("{name:<14} xesam:title         {}", p.metadata.title);
    }
}

fn render_follow_line(
    backend: &PlatformBackend,
    p: &PlayerSnapshot,
    format: Option<&str>,
    cmd: &Command,
) -> String {
    if let Some(tpl) = format {
        return format_template(tpl, p);
    }
    match cmd {
        Command::Status => p.status.to_string(),
        Command::Metadata { key: Some(k) } => format_template(&format!("{{{{ {k} }}}}"), p),
        Command::Metadata { key: None } => format_template("{{ artist }} - {{ title }}", p),
        Command::Position { .. } => {
            let us = backend
                .position(&p.id)
                .ok()
                .flatten()
                .or_else(|| p.position_us())
                .unwrap_or(0);
            format!("{:.6}", (us as f64) / 1_000_000.0)
        }
        #[cfg(feature = "volume")]
        Command::Volume { .. } => {
            let v = backend.get_volume(&p.id).unwrap_or(0.0);
            format!("{v:.6}")
        }
        _ => p.status.to_string(),
    }
}

fn run_follow(
    backend: &PlatformBackend,
    selector: &PlayerSelector,
    format: Option<&str>,
    cmd: Command,
) -> Result<()> {
    let mut last_output: Option<String> = None;
    let emit = |players: &[PlayerSnapshot], last: &mut Option<String>| {
        let lines: Vec<String> = selector
            .select(players)
            .into_iter()
            .map(|p| render_follow_line(backend, p, format, &cmd))
            .collect();
        let joined = lines.join("\n");
        if last.as_deref() != Some(joined.as_str()) {
            if !joined.is_empty() {
                println!("{joined}");
            }
            *last = Some(joined);
        }
    };

    if let Ok(initial) = backend.list_players() {
        emit(&initial, &mut last_output);
    }

    let rx = backend.watch()?;
    while let Ok(event) = rx.recv() {
        match event {
            MediaEvent::SnapshotUpdated(players) => emit(&players, &mut last_output),
            MediaEvent::ActivePlayerChanged(_) | MediaEvent::PlayerRemoved(_) => {
                if let Ok(players) = backend.list_players() {
                    emit(&players, &mut last_output);
                }
            }
        }
    }

    Ok(())
}

#[cfg(feature = "overlay")]
fn invoke_overlay(action: Option<OverlayAction>) -> Result<()> {
    use media_gpui_overlay::OverlayCommand;

    match action.unwrap_or(OverlayAction::Toggle) {
        OverlayAction::Daemon => run_daemon(),
        OverlayAction::Standalone => run_standalone(),
        OverlayAction::Toggle => {
            if ipc::send_command(&OverlayCommand::ToggleOverlay).is_err() {
                // Out-of-the-box invocator: launch standalone overlay if daemon isn't running.
                run_standalone()?;
            }
            Ok(())
        }
        OverlayAction::Show => {
            if ipc::send_command(&OverlayCommand::ShowOverlay).is_err() {
                run_standalone()?;
            }
            Ok(())
        }
        OverlayAction::Hide => ipc::send_command(&OverlayCommand::HideOverlay),
        OverlayAction::PlayPause => ipc::send_command(&OverlayCommand::PlayPause),
        OverlayAction::Next => ipc::send_command(&OverlayCommand::NextTrack),
        OverlayAction::Prev => ipc::send_command(&OverlayCommand::PrevTrack),
        OverlayAction::SeekForward => ipc::send_command(&OverlayCommand::SeekForward),
        OverlayAction::SeekBackward => ipc::send_command(&OverlayCommand::SeekBackward),
        #[cfg(feature = "volume")]
        OverlayAction::VolumeUp => ipc::send_command(&OverlayCommand::VolumeUp),
        #[cfg(feature = "volume")]
        OverlayAction::VolumeDown => ipc::send_command(&OverlayCommand::VolumeDown),
        OverlayAction::NextSource => ipc::send_command(&OverlayCommand::NextSource),
        OverlayAction::PrevSource => ipc::send_command(&OverlayCommand::PrevSource),
        OverlayAction::Reload => ipc::send_command(&OverlayCommand::ReloadConfig),
        OverlayAction::Select { id } => ipc::send_command(&OverlayCommand::Select(id)),
    }
}

#[cfg(feature = "overlay")]
#[cfg_attr(not(windows), allow(dead_code))]
fn should_detach_console_for_process_count(attached_process_count: u32) -> bool {
    attached_process_count == 1
}

/// Detaches a dedicated Windows console window if Windows spawned one exclusively for this
/// process (e.g. logon startup via `HKCU\...\Run` or a shortcut), preventing a console
/// taskbar button while leaving inherited interactive terminals untouched.
#[cfg(all(windows, feature = "overlay"))]
fn detach_owned_console() {
    use windows::Win32::System::Console::{FreeConsole, GetConsoleProcessList};

    let mut pids = [0u32; 2];
    let count = unsafe { GetConsoleProcessList(&mut pids) };
    if should_detach_console_for_process_count(count) {
        let _ = unsafe { FreeConsole() };
    }
}

#[cfg(feature = "overlay")]
fn run_standalone() -> Result<()> {
    #[cfg(windows)]
    detach_owned_console();

    let cfg = media_gpui_overlay::load_config();
    let backend = PlatformBackend::new()?;
    let controller = Arc::new(crate::backend::BackendOverlayController::new(backend, None));
    media_gpui_overlay::run_standalone_overlay(cfg, controller);
    Ok(())
}

#[cfg(feature = "overlay")]
fn run_daemon() -> Result<()> {
    #[cfg(windows)]
    detach_owned_console();

    #[cfg(target_os = "linux")]
    lifecycle::ensure_app_icon_installed();

    let cfg = media_gpui_overlay::load_config();
    let (tx, rx) = async_channel::unbounded::<media_gpui_overlay::OverlayCommand>();

    ipc::spawn_daemon_ipc_server(tx.clone())?;

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    tray::spawn_tray(tx.clone());

    #[cfg(target_os = "linux")]
    let reload_tx = {
        let (reload_tx, reload_rx) =
            async_channel::unbounded::<media_gpui_overlay::ResolvedKeybindings>();
        shortcuts::spawn_global_shortcuts(tx.clone(), cfg.keybindings.clone(), reload_rx);
        Some(reload_tx)
    };
    #[cfg(windows)]
    let reload_tx = {
        let (reload_tx, reload_rx) =
            async_channel::unbounded::<media_gpui_overlay::ResolvedKeybindings>();
        shortcuts_win::spawn_global_shortcuts(tx.clone(), cfg.keybindings.clone(), reload_rx);
        Some(reload_tx)
    };
    #[cfg(not(any(target_os = "linux", windows)))]
    let reload_tx = None;

    let backend = PlatformBackend::new()?;

    // Forward live backend events into the GPUI overlay loop.
    if let Ok(event_rx) = backend.watch() {
        let ev_tx = tx;
        let _ = std::thread::Builder::new()
            .name("media-ctl-events".into())
            .spawn(move || {
                while let Ok(ev) = event_rx.recv() {
                    if let MediaEvent::SnapshotUpdated(snaps) = ev
                        && ev_tx
                            .send_blocking(media_gpui_overlay::OverlayCommand::RefreshSnapshots(
                                snaps,
                            ))
                            .is_err()
                    {
                        break;
                    }
                }
            });
    }

    let controller = Arc::new(crate::backend::BackendOverlayController::new(
        backend, reload_tx,
    ));
    media_gpui_overlay::run_prewarmed_overlay_daemon(rx, cfg, controller);
    Ok(())
}

#[cfg(all(test, feature = "overlay"))]
mod tests {
    use super::*;

    #[test]
    fn detach_console_only_when_process_owns_console_exclusively() {
        assert!(!should_detach_console_for_process_count(0));
        assert!(should_detach_console_for_process_count(1));
        assert!(!should_detach_console_for_process_count(2));
    }
}
