use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result};
use async_channel::Sender;
use media_gpui_overlay::OverlayCommand;

#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};

#[cfg(windows)]
use std::net::{TcpListener, TcpStream};

#[cfg(unix)]
pub fn daemon_socket_path() -> PathBuf {
    let runtime_dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".to_string());
    PathBuf::from(runtime_dir).join("media-ctl.sock")
}

#[cfg(windows)]
pub fn daemon_addr_path() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA")
        .or_else(|_| std::env::var("TEMP"))
        .unwrap_or_else(|_| ".".to_string());
    PathBuf::from(base).join("media-ctl").join("daemon.addr")
}

#[cfg(unix)]
fn connect_stream() -> Result<UnixStream> {
    let path = daemon_socket_path();
    UnixStream::connect(&path).with_context(|| {
        format!(
            "failed to connect to media-ctl daemon at {} (is media-ctl.service running?)",
            path.display()
        )
    })
}

#[cfg(windows)]
fn connect_stream() -> Result<TcpStream> {
    let path = daemon_addr_path();
    let addr = std::fs::read_to_string(&path).with_context(|| {
        format!(
            "media-ctl daemon is not running (missing {})",
            path.display()
        )
    })?;
    TcpStream::connect(addr.trim())
        .with_context(|| format!("failed to connect to media-ctl daemon at {}", addr.trim()))
}

pub fn send_command(cmd: &OverlayCommand) -> Result<()> {
    let Some(wire) = cmd.to_wire() else {
        return Ok(());
    };
    let mut stream = connect_stream()?;
    writeln!(stream, "{wire}")?;
    stream.flush()?;
    Ok(())
}

#[cfg(target_os = "linux")]
pub fn send_ping() -> Result<()> {
    let mut stream = connect_stream()?;
    stream.set_read_timeout(Some(Duration::from_millis(500)))?;
    writeln!(stream, "ping")?;
    stream.flush()?;
    let mut line = String::new();
    let mut reader = BufReader::new(stream);
    reader.read_line(&mut line)?;
    Ok(())
}

#[cfg(target_os = "linux")]
pub fn send_bench_open() -> Result<Duration> {
    let mut stream = connect_stream()?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    writeln!(stream, "bench-open")?;
    stream.flush()?;
    let mut line = String::new();
    let mut reader = BufReader::new(stream);
    reader.read_line(&mut line)?;
    let micros: u64 = line.trim().parse().context("invalid bench-open response")?;
    Ok(Duration::from_micros(micros))
}

fn handle_client_lines<R: BufRead, W: Write>(
    mut reader: R,
    mut writer: W,
    tx: &Sender<OverlayCommand>,
) -> bool {
    let mut line = String::new();
    while reader.read_line(&mut line).unwrap_or(0) > 0 {
        let trimmed = line.trim();
        if trimmed == "ping" {
            let _ = writeln!(writer, "pong");
            let _ = writer.flush();
        } else if trimmed == "bench-open" {
            let (reply_tx, reply_rx) = std::sync::mpsc::channel();
            if tx.send_blocking(OverlayCommand::BenchOpen(reply_tx)).is_ok()
                && let Ok(micros) = reply_rx.recv_timeout(Duration::from_secs(2))
            {
                let _ = writeln!(writer, "{micros}");
                let _ = writer.flush();
            }
        } else if let Some(cmd) = OverlayCommand::from_wire(trimmed)
            && tx.send_blocking(cmd).is_err()
        {
            return false;
        }
        line.clear();
    }
    true
}

#[cfg(unix)]
pub fn spawn_daemon_ipc_server(tx: Sender<OverlayCommand>) -> Result<()> {
    let path = daemon_socket_path();
    if path.exists() {
        let _ = std::fs::remove_file(&path);
    }

    let listener = UnixListener::bind(&path)
        .with_context(|| format!("failed to bind IPC socket at {}", path.display()))?;

    thread::Builder::new()
        .name("media-ctl-ipc".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let Ok(cloned) = stream.try_clone() else {
                    continue;
                };
                if !handle_client_lines(BufReader::new(cloned), stream, &tx) {
                    return;
                }
            }
        })?;

    Ok(())
}

#[cfg(windows)]
pub fn spawn_daemon_ipc_server(tx: Sender<OverlayCommand>) -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .context("failed to bind localhost IPC listener for media-ctl daemon")?;
    let addr = listener.local_addr()?;

    let addr_file = daemon_addr_path();
    if let Some(parent) = addr_file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&addr_file, addr.to_string())
        .with_context(|| format!("failed to write {}", addr_file.display()))?;

    thread::Builder::new()
        .name("media-ctl-ipc".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let Ok(cloned) = stream.try_clone() else {
                    continue;
                };
                if !handle_client_lines(BufReader::new(cloned), stream, &tx) {
                    return;
                }
            }
        })?;

    Ok(())
}
