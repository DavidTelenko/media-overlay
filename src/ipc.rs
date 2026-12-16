use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result};
use async_channel::Sender;

#[derive(Debug)]
pub enum DaemonCommand {
    ToggleOverlay,
    ShowOverlay,
    HideOverlay,
    PlayPause,
    NextTrack,
    PrevTrack,
    SeekForward,
    SeekBackward,
    VolumeUp,
    VolumeDown,
    NextSource,
    PrevSource,
    ReloadConfig,
    Select(String),
    BenchOpen(std::sync::mpsc::Sender<u64>),
}

impl DaemonCommand {
    pub fn to_wire(&self) -> Option<String> {
        match self {
            Self::ToggleOverlay => Some("toggle".into()),
            Self::ShowOverlay => Some("show".into()),
            Self::HideOverlay => Some("hide".into()),
            Self::PlayPause => Some("play-pause".into()),
            Self::NextTrack => Some("next".into()),
            Self::PrevTrack => Some("prev".into()),
            Self::SeekForward => Some("seek-forward".into()),
            Self::SeekBackward => Some("seek-backward".into()),
            Self::VolumeUp => Some("volume-up".into()),
            Self::VolumeDown => Some("volume-down".into()),
            Self::NextSource => Some("next-source".into()),
            Self::PrevSource => Some("prev-source".into()),
            Self::ReloadConfig => Some("reload".into()),
            Self::Select(id) => Some(format!("select:{id}")),
            Self::BenchOpen(_) => None,
        }
    }

    pub fn from_wire(s: &str) -> Option<Self> {
        let trimmed = s.trim();
        if let Some(id) = trimmed.strip_prefix("select:") {
            return Some(Self::Select(id.to_string()));
        }
        match trimmed {
            "toggle" => Some(Self::ToggleOverlay),
            "show" => Some(Self::ShowOverlay),
            "hide" => Some(Self::HideOverlay),
            "play-pause" | "playpause" => Some(Self::PlayPause),
            "next" => Some(Self::NextTrack),
            "prev" | "previous" => Some(Self::PrevTrack),
            "seek-forward" | "forward" => Some(Self::SeekForward),
            "seek-backward" | "backward" => Some(Self::SeekBackward),
            "volume-up" | "vol-up" => Some(Self::VolumeUp),
            "volume-down" | "vol-down" => Some(Self::VolumeDown),
            "next-source" => Some(Self::NextSource),
            "prev-source" | "previous-source" => Some(Self::PrevSource),
            "reload" | "reload-config" => Some(Self::ReloadConfig),
            _ => None,
        }
    }
}

pub fn daemon_socket_path() -> PathBuf {
    let runtime_dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".to_string());
    PathBuf::from(runtime_dir).join("media-overlay.sock")
}

pub fn send_command(cmd: &DaemonCommand) -> Result<()> {
    let Some(wire) = cmd.to_wire() else {
        return Ok(());
    };
    let path = daemon_socket_path();
    let mut stream = UnixStream::connect(&path).with_context(|| {
        format!(
            "failed to connect to media-overlay daemon at {} (is media-overlay.service running?)",
            path.display()
        )
    })?;
    writeln!(stream, "{wire}")?;
    stream.flush()?;
    Ok(())
}

pub fn send_ping() -> Result<()> {
    let path = daemon_socket_path();
    let mut stream = UnixStream::connect(&path)?;
    stream.set_read_timeout(Some(Duration::from_millis(500)))?;
    writeln!(stream, "ping")?;
    stream.flush()?;
    let mut line = String::new();
    let mut reader = BufReader::new(stream);
    reader.read_line(&mut line)?;
    Ok(())
}

pub fn send_bench_open() -> Result<Duration> {
    let path = daemon_socket_path();
    let mut stream = UnixStream::connect(&path)?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    writeln!(stream, "bench-open")?;
    stream.flush()?;
    let mut line = String::new();
    let mut reader = BufReader::new(stream);
    reader.read_line(&mut line)?;
    let micros: u64 = line.trim().parse().context("invalid bench-open response")?;
    Ok(Duration::from_micros(micros))
}

pub fn spawn_daemon_ipc_server(tx: Sender<DaemonCommand>) -> Result<()> {
    let path = daemon_socket_path();
    if path.exists() {
        let _ = std::fs::remove_file(&path);
    }

    let listener = UnixListener::bind(&path)
        .with_context(|| format!("failed to bind IPC socket at {}", path.display()))?;

    thread::Builder::new()
        .name("media-overlay-ipc".into())
        .spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let Ok(cloned) = stream.try_clone() else {
                    continue;
                };
                let mut reader = BufReader::new(cloned);
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap_or(0) > 0 {
                    let trimmed = line.trim();
                    if trimmed == "ping" {
                        let _ = writeln!(stream, "pong");
                        let _ = stream.flush();
                    } else if trimmed == "bench-open" {
                        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
                        if tx.send_blocking(DaemonCommand::BenchOpen(reply_tx)).is_ok()
                            && let Ok(micros) = reply_rx.recv_timeout(Duration::from_secs(2)) {
                                let _ = writeln!(stream, "{micros}");
                                let _ = stream.flush();
                            }
                    } else if let Some(cmd) = DaemonCommand::from_wire(trimmed)
                        && tx.send_blocking(cmd).is_err() {
                            return;
                        }
                    line.clear();
                }
            }
        })?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_cycling_commands_roundtrip_over_wire() {
        assert_eq!(DaemonCommand::NextSource.to_wire().as_deref(), Some("next-source"));
        assert_eq!(DaemonCommand::PrevSource.to_wire().as_deref(), Some("prev-source"));
        assert!(matches!(
            DaemonCommand::from_wire("next-source"),
            Some(DaemonCommand::NextSource)
        ));
        assert!(matches!(
            DaemonCommand::from_wire("prev-source"),
            Some(DaemonCommand::PrevSource)
        ));
        assert!(matches!(
            DaemonCommand::from_wire("previous-source"),
            Some(DaemonCommand::PrevSource)
        ));
    }
}
