mod bench;
mod config;
mod ipc;
mod lifecycle;
mod media;
mod shortcuts;
mod ui;

use anyhow::Result;

use crate::ipc::DaemonCommand;

fn print_usage() {
    eprintln!(
        "Usage: media-overlay [COMMAND]\n\n\
         Commands:\n  \
           daemon         Run the pre-warmed GPUI overlay daemon (default)\n  \
           toggle         Toggle the Raycast-style media selector popup\n  \
           show           Show the media selector popup\n  \
           hide           Hide the media selector popup\n  \
           play-pause     Toggle playback of the saved media source\n  \
           next           Next track on the saved media source\n  \
           prev           Previous track on the saved media source\n  \
           seek-forward   Seek forward on the saved media source\n  \
           seek-backward  Seek backward on the saved media source\n  \
           volume-up      Increase volume of the saved media source\n  \
           volume-down    Decrease volume of the saved media source\n  \
           next-source    Switch to the next active media source\n  \
           prev-source    Switch to the previous active media source\n  \
           reload         Reload config.toml live\n  \
           setup          Install systemd user daemon, autoload, and KWin rules\n  \
           uninstall      Completely remove daemon, shortcuts, KWin rules, and binary\n  \
           bench [N]      Run latency benchmarks (default N=30)"
    );
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if let Some(first) = args.first().map(String::as_str) {
        match first {
            "-h" | "--help" | "help" => {
                print_usage();
                return Ok(());
            }
            "daemon" => {
                run_daemon()?;
                return Ok(());
            }
            "setup" => {
                lifecycle::run_setup()?;
                return Ok(());
            }
            "uninstall" => {
                lifecycle::run_uninstall()?;
                return Ok(());
            }
            "bench" => {
                let iters = args
                    .get(1)
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(30);
                bench::run_benchmarks(iters);
                return Ok(());
            }
            other => {
                if let Some(cmd) = DaemonCommand::from_wire(other) {
                    ipc::send_command(&cmd)?;
                    return Ok(());
                }
                eprintln!("Unknown command: {other}");
                print_usage();
                std::process::exit(2);
            }
        }
    }

    run_daemon()
}

fn run_daemon() -> Result<()> {
    let cfg = config::load_config();
    let (tx, rx) = async_channel::unbounded::<DaemonCommand>();
    let (reload_tx, reload_rx) = async_channel::unbounded::<config::ResolvedKeybindings>();

    ipc::spawn_daemon_ipc_server(tx.clone())?;
    shortcuts::spawn_global_shortcuts(tx, cfg.keybindings.clone(), reload_rx);

    ui::run_prewarmed_gpui_daemon(rx, cfg, reload_tx);
    Ok(())
}
