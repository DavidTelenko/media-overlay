mod assets;
mod bench;
mod config;
mod ipc;
mod lifecycle;
mod media;
mod shortcuts;
mod tray;
mod ui;

use anyhow::Result;
use clap::{Parser, Subcommand};

use crate::ipc::DaemonCommand;

#[derive(Debug, Parser)]
#[command(name = "media-overlay", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
enum Command {
    /// Run the pre-warmed GPUI overlay daemon (default)
    Daemon,
    /// Toggle the Raycast-style media selector popup
    Toggle,
    /// Show the media selector popup
    Show,
    /// Hide the media selector popup
    Hide,
    /// Toggle playback of the saved media source
    #[command(alias = "playpause")]
    PlayPause,
    /// Next track on the saved media source
    Next,
    /// Previous track on the saved media source
    #[command(alias = "previous")]
    Prev,
    /// Seek forward on the saved media source
    #[command(alias = "forward")]
    SeekForward,
    /// Seek backward on the saved media source
    #[command(alias = "backward")]
    SeekBackward,
    /// Increase volume of the saved media source
    #[command(alias = "vol-up")]
    VolumeUp,
    /// Decrease volume of the saved media source
    #[command(alias = "vol-down")]
    VolumeDown,
    /// Switch to the next active media source
    NextSource,
    /// Switch to the previous active media source
    #[command(alias = "previous-source")]
    PrevSource,
    /// Reload config.toml live
    #[command(alias = "reload-config")]
    Reload,
    /// Select a media source by ID
    Select {
        /// Media source ID
        id: String,
    },
    /// Install systemd user daemon, autoload, and desktop integration
    Setup,
    /// Completely remove daemon, shortcuts, desktop rules, and binary
    Uninstall,
    /// Run latency benchmarks
    Bench {
        /// Number of iterations per benchmark
        #[arg(default_value_t = 30)]
        iterations: usize,
    },
}

impl Command {
    fn into_daemon_command(self) -> Option<DaemonCommand> {
        match self {
            Self::Toggle => Some(DaemonCommand::ToggleOverlay),
            Self::Show => Some(DaemonCommand::ShowOverlay),
            Self::Hide => Some(DaemonCommand::HideOverlay),
            Self::PlayPause => Some(DaemonCommand::PlayPause),
            Self::Next => Some(DaemonCommand::NextTrack),
            Self::Prev => Some(DaemonCommand::PrevTrack),
            Self::SeekForward => Some(DaemonCommand::SeekForward),
            Self::SeekBackward => Some(DaemonCommand::SeekBackward),
            Self::VolumeUp => Some(DaemonCommand::VolumeUp),
            Self::VolumeDown => Some(DaemonCommand::VolumeDown),
            Self::NextSource => Some(DaemonCommand::NextSource),
            Self::PrevSource => Some(DaemonCommand::PrevSource),
            Self::Reload => Some(DaemonCommand::ReloadConfig),
            Self::Select { id } => Some(DaemonCommand::Select(id)),
            Self::Daemon | Self::Setup | Self::Uninstall | Self::Bench { .. } => None,
        }
    }
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command.unwrap_or(Command::Daemon) {
        Command::Daemon => run_daemon(),
        Command::Setup => lifecycle::run_setup(),
        Command::Uninstall => lifecycle::run_uninstall(),
        Command::Bench { iterations } => {
            bench::run_benchmarks(iterations);
            Ok(())
        }
        other => {
            if let Some(cmd) = other.into_daemon_command() {
                ipc::send_command(&cmd)?;
            }
            Ok(())
        }
    }
}

fn run_daemon() -> Result<()> {
    lifecycle::ensure_app_icon_installed();
    let cfg = config::load_config();
    let (tx, rx) = async_channel::unbounded::<DaemonCommand>();
    let (reload_tx, reload_rx) = async_channel::unbounded::<config::ResolvedKeybindings>();

    ipc::spawn_daemon_ipc_server(tx.clone())?;
    tray::spawn_tray(tx.clone());
    shortcuts::spawn_global_shortcuts(tx, cfg.keybindings.clone(), reload_rx);

    ui::run_prewarmed_gpui_daemon(rx, cfg, reload_tx);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn verify_cli_definition() {
        Cli::command().debug_assert();
    }

    #[test]
    fn no_subcommand_defaults_to_none() {
        let cli = Cli::try_parse_from(["media-overlay"]).unwrap();
        assert_eq!(cli.command, None);
    }

    #[test]
    fn parses_all_subcommands_and_aliases() {
        let cases: &[(&[&str], Command)] = &[
            (&["media-overlay", "daemon"], Command::Daemon),
            (&["media-overlay", "toggle"], Command::Toggle),
            (&["media-overlay", "show"], Command::Show),
            (&["media-overlay", "hide"], Command::Hide),
            (&["media-overlay", "play-pause"], Command::PlayPause),
            (&["media-overlay", "playpause"], Command::PlayPause),
            (&["media-overlay", "next"], Command::Next),
            (&["media-overlay", "prev"], Command::Prev),
            (&["media-overlay", "previous"], Command::Prev),
            (&["media-overlay", "seek-forward"], Command::SeekForward),
            (&["media-overlay", "forward"], Command::SeekForward),
            (&["media-overlay", "seek-backward"], Command::SeekBackward),
            (&["media-overlay", "backward"], Command::SeekBackward),
            (&["media-overlay", "volume-up"], Command::VolumeUp),
            (&["media-overlay", "vol-up"], Command::VolumeUp),
            (&["media-overlay", "volume-down"], Command::VolumeDown),
            (&["media-overlay", "vol-down"], Command::VolumeDown),
            (&["media-overlay", "next-source"], Command::NextSource),
            (&["media-overlay", "prev-source"], Command::PrevSource),
            (&["media-overlay", "previous-source"], Command::PrevSource),
            (&["media-overlay", "reload"], Command::Reload),
            (&["media-overlay", "reload-config"], Command::Reload),
            (
                &["media-overlay", "select", "spotify"],
                Command::Select {
                    id: "spotify".to_string(),
                },
            ),
            (&["media-overlay", "setup"], Command::Setup),
            (&["media-overlay", "uninstall"], Command::Uninstall),
            (&["media-overlay", "bench"], Command::Bench { iterations: 30 }),
            (
                &["media-overlay", "bench", "50"],
                Command::Bench { iterations: 50 },
            ),
        ];

        for (args, expected) in cases {
            let cli = Cli::try_parse_from(*args).unwrap_or_else(|e| panic!("failed {args:?}: {e}"));
            assert_eq!(cli.command.as_ref(), Some(expected), "for args {args:?}");
        }
    }

    #[test]
    fn daemon_commands_map_to_expected_wire_values() {
        let cases = [
            (Command::Toggle, "toggle"),
            (Command::Show, "show"),
            (Command::Hide, "hide"),
            (Command::PlayPause, "play-pause"),
            (Command::Next, "next"),
            (Command::Prev, "prev"),
            (Command::SeekForward, "seek-forward"),
            (Command::SeekBackward, "seek-backward"),
            (Command::VolumeUp, "volume-up"),
            (Command::VolumeDown, "volume-down"),
            (Command::NextSource, "next-source"),
            (Command::PrevSource, "prev-source"),
            (Command::Reload, "reload"),
            (
                Command::Select {
                    id: "player-1".to_string(),
                },
                "select:player-1",
            ),
        ];

        for (cmd, expected_wire) in cases {
            let daemon_cmd = cmd.into_daemon_command().expect("expected daemon command");
            assert_eq!(daemon_cmd.to_wire().as_deref(), Some(expected_wire));
        }

        assert!(Command::Daemon.into_daemon_command().is_none());
        assert!(Command::Setup.into_daemon_command().is_none());
        assert!(Command::Uninstall.into_daemon_command().is_none());
        assert!(Command::Bench { iterations: 10 }.into_daemon_command().is_none());
    }

    #[test]
    fn rejects_unknown_subcommand_and_invalid_bench_count() {
        assert!(Cli::try_parse_from(["media-overlay", "nope"]).is_err());
        assert!(Cli::try_parse_from(["media-overlay", "bench", "abc"]).is_err());
        assert!(Cli::try_parse_from(["media-overlay", "select"]).is_err());
    }
}
