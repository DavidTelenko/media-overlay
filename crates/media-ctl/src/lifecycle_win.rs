use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result, bail};

const RUN_KEY_PATH: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE_NAME: &str = "media-ctl";

const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const DEFAULT_CONFIG: &str = r#"# media-ctl configuration
# Available built-in themes: "gruvbox", "midnight"
theme = "gruvbox"
volume_step = 5
seek_step_secs = 5

[keybindings]
# Global shortcuts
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

# Overlay-only shortcut (active only while the overlay is open)
reload_config = "Alt+R"
"#;

fn normalize_exe_path(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        PathBuf::from(stripped)
    } else {
        path.to_path_buf()
    }
}

fn run_key_value(exe: &Path) -> String {
    format!("\"{}\" daemon", exe.display())
}

fn daemon_addr_path_for(local_app_data: Option<&str>) -> PathBuf {
    let base = local_app_data
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("media-ctl").join("daemon.addr")
}

fn stop_other_instances() {
    let self_pid = std::process::id();
    let filter = format!("PID ne {self_pid}");
    let status = Command::new("taskkill.exe")
        .args(["/F", "/FI", &filter, "/IM", "media-ctl.exe"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if status.is_ok_and(|s| s.success()) {
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn register_logon_startup(exe: &Path) -> Result<()> {
    let value = run_key_value(exe);
    let output = Command::new("reg.exe")
        .args([
            "add",
            RUN_KEY_PATH,
            "/v",
            RUN_VALUE_NAME,
            "/t",
            "REG_SZ",
            "/d",
            &value,
            "/f",
        ])
        .output()
        .context("failed to execute reg.exe to register logon startup")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "reg.exe add failed with {}: {}",
            output.status,
            stderr.trim()
        );
    }
    Ok(())
}

fn unregister_logon_startup() -> Result<()> {
    let output = Command::new("reg.exe")
        .args(["delete", RUN_KEY_PATH, "/v", RUN_VALUE_NAME, "/f"])
        .output()
        .context("failed to execute reg.exe to remove logon startup")?;
    if output.status.success() {
        println!(
            "==> Removed user logon startup entry {}\\{}",
            RUN_KEY_PATH, RUN_VALUE_NAME
        );
    }
    Ok(())
}

fn spawn_daemon(exe: &Path) -> Result<()> {
    Command::new(exe)
        .arg("daemon")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW)
        .spawn()
        .with_context(|| format!("failed to start daemon {}", exe.display()))?;
    Ok(())
}

pub fn run_setup(no_daemon: bool) -> Result<()> {
    let raw_exe =
        std::env::current_exe().context("failed to determine current executable path")?;
    let exe = normalize_exe_path(&std::fs::canonicalize(&raw_exe).unwrap_or(raw_exe));

    let cfg_path = media_gpui_overlay::config_path();
    if !cfg_path.exists() {
        if let Some(parent) = cfg_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&cfg_path, DEFAULT_CONFIG)?;
        println!("==> Created default config at {}", cfg_path.display());
    }

    if !no_daemon {
        register_logon_startup(&exe)?;
        println!(
            "==> Registered user logon startup at {}\\{}",
            RUN_KEY_PATH, RUN_VALUE_NAME
        );

        stop_other_instances();
        println!("==> Starting media-ctl daemon...");
        spawn_daemon(&exe)?;
    } else {
        println!("==> Skipping logon daemon registration (--no-daemon specified).");
    }

    println!("==> media-ctl setup complete.");
    Ok(())
}

pub fn run_uninstall() -> Result<()> {
    println!("==> Stopping media-ctl daemon...");
    stop_other_instances();

    unregister_logon_startup()?;

    let local_app_data = std::env::var("LOCALAPPDATA").ok();
    let addr_file = daemon_addr_path_for(local_app_data.as_deref());
    if addr_file.exists() {
        let _ = std::fs::remove_file(&addr_file);
        println!("==> Removed {}", addr_file.display());
    }

    println!("==> media-ctl daemon and startup registration removed.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_exe_path_strips_verbatim_prefix() {
        assert_eq!(
            normalize_exe_path(Path::new(r"\\?\C:\Users\alice\.cargo\bin\media-ctl.exe")),
            PathBuf::from(r"C:\Users\alice\.cargo\bin\media-ctl.exe")
        );
        assert_eq!(
            normalize_exe_path(Path::new(r"C:\Users\alice\.cargo\bin\media-ctl.exe")),
            PathBuf::from(r"C:\Users\alice\.cargo\bin\media-ctl.exe")
        );
    }

    #[test]
    fn run_key_value_quotes_executable_path() {
        let val = run_key_value(Path::new(r"C:\Program Files\media-ctl\media-ctl.exe"));
        assert_eq!(val, r#""C:\Program Files\media-ctl\media-ctl.exe" daemon"#);
    }

    #[test]
    fn daemon_addr_path_uses_local_app_data() {
        assert_eq!(
            daemon_addr_path_for(Some(r"C:\Users\alice\AppData\Local")),
            PathBuf::from(r"C:\Users\alice\AppData\Local\media-ctl\daemon.addr")
        );
        assert_eq!(
            daemon_addr_path_for(None),
            PathBuf::from(r".\media-ctl\daemon.addr")
        );
    }
}
