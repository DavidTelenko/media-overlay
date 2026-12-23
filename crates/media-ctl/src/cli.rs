use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    name = "media-ctl",
    version,
    about = "Cross-platform playerctl-compatible media CLI and GPUI overlay invocator"
)]
pub struct Cli {
    /// Comma-separated list of players to control (e.g. spotify,chromium or %any)
    #[arg(short = 'p', long = "player", global = true)]
    pub player: Option<String>,

    /// Comma-separated list of players to ignore
    #[arg(short = 'i', long = "ignore-player", global = true)]
    pub ignore_player: Option<String>,

    /// Apply command to all matching players
    #[arg(short = 'a', long = "all-players", global = true)]
    pub all_players: bool,

    /// Format output using playerctl-compatible template (e.g. '{{ artist }} - {{ title }}')
    #[arg(short = 'f', long = "format", global = true)]
    pub format: Option<String>,

    /// Block and print updated values whenever media state changes
    #[arg(short = 'F', long = "follow", global = true)]
    pub follow: bool,

    /// List names of running players that can be controlled
    #[arg(short = 'l', long = "list-all")]
    pub list_all: bool,

    /// Invoke or toggle the GPUI media selector overlay
    #[cfg(feature = "overlay")]
    #[arg(long = "overlay")]
    pub overlay: bool,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum Command {
    /// Command the player to play
    Play,
    /// Command the player to pause
    Pause,
    /// Command the player to toggle between play and pause
    #[command(aliases = ["toggle", "playpause"])]
    PlayPause,
    /// Command the player to stop
    Stop,
    /// Command the player to skip to the next track
    Next,
    /// Command the player to skip to the previous track
    #[command(alias = "prev")]
    Previous,
    /// Print or change playback position in seconds (e.g. `position`, `position 5+`, `position 5-`, `position 30`)
    Position {
        /// Optional absolute seconds or relative offset (`5+`, `5-`, `+5`, `-5`)
        #[arg(allow_hyphen_values = true)]
        offset: Option<String>,
    },
    /// Seek relative (`+5`, `-5`, `5+`, `5-`) or absolute seconds
    Seek {
        /// Seek offset in seconds
        #[arg(allow_hyphen_values = true)]
        offset: String,
    },
    /// Print the playback status of the player (Playing, Paused, Stopped)
    Status,
    /// Print metadata information for the current track (optionally filtered by key)
    Metadata {
        /// Optional metadata key (e.g. title, artist, album, mpris:artUrl, mpris:length)
        key: Option<String>,
    },
    /// Print or set the shuffle status (On, Off, Toggle)
    Shuffle {
        /// Optional target state: On, Off, or Toggle
        state: Option<String>,
    },
    /// Print or set the loop / auto-repeat status (None, Track, Playlist)
    #[command(name = "loop")]
    Loop {
        /// Optional target mode: None, Track, or Playlist
        status: Option<String>,
    },
    /// List active media players
    #[command(alias = "players")]
    List,

    /// Print or set player volume (`0.0..=1.5`, `0.1+`, `0.1-`, `+5%`, `-5%`)
    #[cfg(feature = "volume")]
    Volume {
        /// Optional target volume level or delta
        #[arg(allow_hyphen_values = true)]
        level: Option<String>,
    },

    /// Invoke or control the GPUI media selector overlay
    #[cfg(feature = "overlay")]
    Overlay {
        #[command(subcommand)]
        action: Option<OverlayAction>,
    },

    /// Run the pre-warmed GPUI overlay daemon
    #[cfg(feature = "overlay")]
    Daemon,
    /// Show the media selector popup (via running daemon)
    #[cfg(feature = "overlay")]
    Show,
    /// Hide the media selector popup (via running daemon)
    #[cfg(feature = "overlay")]
    Hide,
    /// Seek forward by configured step on the daemon's saved source
    #[cfg(feature = "overlay")]
    #[command(alias = "forward")]
    SeekForward,
    /// Seek backward by configured step on the daemon's saved source
    #[cfg(feature = "overlay")]
    #[command(alias = "backward")]
    SeekBackward,
    /// Increase volume of the daemon's saved source
    #[cfg(all(feature = "overlay", feature = "volume"))]
    #[command(alias = "vol-up")]
    VolumeUp,
    /// Decrease volume of the daemon's saved source
    #[cfg(all(feature = "overlay", feature = "volume"))]
    #[command(alias = "vol-down")]
    VolumeDown,
    /// Switch to the next active media source in the daemon
    #[cfg(feature = "overlay")]
    NextSource,
    /// Switch to the previous active media source in the daemon
    #[cfg(feature = "overlay")]
    #[command(alias = "previous-source")]
    PrevSource,
    /// Reload config.toml live in the running daemon
    #[cfg(feature = "overlay")]
    #[command(alias = "reload-config")]
    Reload,
    /// Select a media source by ID in the running daemon
    #[cfg(feature = "overlay")]
    Select {
        /// Media source ID
        id: String,
    },

    /// Install daemon, logon startup, and desktop integration
    #[cfg(all(any(target_os = "linux", windows), feature = "overlay"))]
    Setup {
        /// Skip daemon registration/start (install config/assets only)
        #[arg(long)]
        no_daemon: bool,
    },
    /// Remove daemon, logon startup, and desktop integration
    #[cfg(all(any(target_os = "linux", windows), feature = "overlay"))]
    Uninstall,
    /// Run latency benchmarks
    #[cfg(target_os = "linux")]
    Bench {
        /// Number of iterations per benchmark
        #[arg(default_value_t = 30)]
        iterations: usize,
    },
}

#[cfg(feature = "overlay")]
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum OverlayAction {
    /// Toggle the overlay popup (starts standalone popup if daemon is not running)
    Toggle,
    /// Show the overlay popup
    Show,
    /// Hide the overlay popup
    Hide,
    /// Run the pre-warmed GPUI overlay daemon
    Daemon,
    /// Launch a one-shot standalone GPUI overlay window
    Standalone,
    /// Toggle playback on the daemon's saved source
    #[command(alias = "playpause")]
    PlayPause,
    /// Next track on the daemon's saved source
    Next,
    /// Previous track on the daemon's saved source
    #[command(alias = "previous")]
    Prev,
    /// Seek forward on the daemon's saved source
    SeekForward,
    /// Seek backward on the daemon's saved source
    SeekBackward,
    /// Increase volume on the daemon's saved source
    #[cfg(feature = "volume")]
    VolumeUp,
    /// Decrease volume on the daemon's saved source
    #[cfg(feature = "volume")]
    VolumeDown,
    /// Switch to next active media source
    NextSource,
    /// Switch to previous active media source
    #[command(alias = "previous-source")]
    PrevSource,
    /// Reload overlay configuration live
    Reload,
    /// Select a specific media source by ID
    Select { id: String },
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
    fn parses_playerctl_one_shot_verbs_and_flags() {
        let cli = Cli::try_parse_from([
            "media-ctl",
            "-p",
            "spotify,chromium",
            "-i",
            "vlc",
            "-a",
            "-f",
            "{{ artist }} - {{ title }}",
            "status",
        ])
        .unwrap();
        assert_eq!(cli.player.as_deref(), Some("spotify,chromium"));
        assert_eq!(cli.ignore_player.as_deref(), Some("vlc"));
        assert!(cli.all_players);
        assert_eq!(cli.format.as_deref(), Some("{{ artist }} - {{ title }}"));
        assert_eq!(cli.command, Some(Command::Status));

        let cases: &[(&[&str], Command)] = &[
            (&["media-ctl", "play"], Command::Play),
            (&["media-ctl", "pause"], Command::Pause),
            (&["media-ctl", "play-pause"], Command::PlayPause),
            (&["media-ctl", "toggle"], Command::PlayPause),
            (&["media-ctl", "stop"], Command::Stop),
            (&["media-ctl", "next"], Command::Next),
            (&["media-ctl", "previous"], Command::Previous),
            (&["media-ctl", "prev"], Command::Previous),
            (
                &["media-ctl", "position"],
                Command::Position { offset: None },
            ),
            (
                &["media-ctl", "position", "5+"],
                Command::Position {
                    offset: Some("5+".into()),
                },
            ),
            (
                &["media-ctl", "seek", "-5"],
                Command::Seek {
                    offset: "-5".into(),
                },
            ),
            (&["media-ctl", "metadata"], Command::Metadata { key: None }),
            (
                &["media-ctl", "metadata", "xesam:title"],
                Command::Metadata {
                    key: Some("xesam:title".into()),
                },
            ),
            (
                &["media-ctl", "shuffle", "Toggle"],
                Command::Shuffle {
                    state: Some("Toggle".into()),
                },
            ),
            (
                &["media-ctl", "loop", "Playlist"],
                Command::Loop {
                    status: Some("Playlist".into()),
                },
            ),
            (&["media-ctl", "list"], Command::List),
        ];

        for (args, expected) in cases {
            let parsed = Cli::try_parse_from(*args).unwrap();
            assert_eq!(parsed.command.as_ref(), Some(expected), "for {args:?}");
        }
    }

    #[test]
    fn volume_subcommand_is_compile_time_gated() {
        let res = Cli::try_parse_from(["media-ctl", "volume", "0.1+"]);
        #[cfg(feature = "volume")]
        assert_eq!(
            res.unwrap().command,
            Some(Command::Volume {
                level: Some("0.1+".into())
            })
        );
        #[cfg(not(feature = "volume"))]
        assert!(res.is_err());
    }

    #[test]
    fn overlay_subcommand_and_flag_are_compile_time_gated() {
        let res_sub = Cli::try_parse_from(["media-ctl", "overlay"]);
        let res_flag = Cli::try_parse_from(["media-ctl", "--overlay"]);
        #[cfg(feature = "overlay")]
        {
            assert_eq!(res_sub.unwrap().command, Some(Command::Overlay { action: None }));
            assert!(res_flag.unwrap().overlay);
        }
        #[cfg(not(feature = "overlay"))]
        {
            assert!(res_sub.is_err());
            assert!(res_flag.is_err());
        }
    }

    #[cfg(all(any(target_os = "linux", windows), feature = "overlay"))]
    #[test]
    fn parses_setup_and_uninstall_commands() {
        assert_eq!(
            Cli::try_parse_from(["media-ctl", "setup"]).unwrap().command,
            Some(Command::Setup { no_daemon: false })
        );
        assert_eq!(
            Cli::try_parse_from(["media-ctl", "setup", "--no-daemon"])
                .unwrap()
                .command,
            Some(Command::Setup { no_daemon: true })
        );
        assert_eq!(
            Cli::try_parse_from(["media-ctl", "uninstall"])
                .unwrap()
                .command,
            Some(Command::Uninstall)
        );
    }
}
