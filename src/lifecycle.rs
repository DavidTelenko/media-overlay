use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use zbus::blocking::Connection;

const DEFAULT_CONFIG: &str = r#"# media-overlay configuration
# Available built-in themes: "gruvbox", "midnight"
theme = "gruvbox"
volume_step = 5
seek_step_secs = 5

[keybindings]
# Global shortcuts (managed per desktop environment: KDE KGlobalAccel / GNOME gsettings)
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

const GLOBAL_ACTIONS: &[&str] = &[
    "play-pause",
    "next",
    "previous",
    "seek-forward",
    "seek-backward",
    "volume-up",
    "volume-down",
    "next-source",
    "previous-source",
    "toggle-overlay",
];

const KDE_ENV_SCRIPT: &str = include_str!("../scripts/env/kde.sh");
const GNOME_ENV_SCRIPT: &str = include_str!("../scripts/env/gnome.sh");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DesktopEnv {
    Kde,
    Gnome,
    Unknown,
}

impl DesktopEnv {
    fn from_env_strings(
        xdg_current: Option<&str>,
        xdg_session: Option<&str>,
        desktop_session: Option<&str>,
    ) -> Option<Self> {
        for raw in [xdg_current, xdg_session, desktop_session]
            .into_iter()
            .flatten()
        {
            let lower = raw.trim().to_ascii_lowercase();
            if lower.is_empty() {
                continue;
            }
            if lower.contains("kde") || lower.contains("plasma") {
                return Some(Self::Kde);
            }
            if lower.contains("gnome") || lower.contains("ubuntu") || lower.contains("pop") {
                return Some(Self::Gnome);
            }
        }
        None
    }

    fn detect() -> Self {
        let xdg_current = std::env::var("XDG_CURRENT_DESKTOP").ok();
        let xdg_session = std::env::var("XDG_SESSION_DESKTOP").ok();
        let desktop_session = std::env::var("DESKTOP_SESSION").ok();

        if let Some(env) = Self::from_env_strings(
            xdg_current.as_deref(),
            xdg_session.as_deref(),
            desktop_session.as_deref(),
        ) {
            return env;
        }

        if has_cmd("kwriteconfig6") {
            return Self::Kde;
        }
        if Command::new("gsettings")
            .args(["list-keys", "org.gnome.settings-daemon.plugins.media-keys"])
            .output()
            .is_ok_and(|o| o.status.success())
        {
            return Self::Gnome;
        }

        Self::Unknown
    }

    fn label(self) -> &'static str {
        match self {
            Self::Kde => "KDE Plasma",
            Self::Gnome => "GNOME",
            Self::Unknown => "Unknown",
        }
    }

    fn env_script(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::Kde => Some(("kde.sh", KDE_ENV_SCRIPT)),
            Self::Gnome => Some(("gnome.sh", GNOME_ENV_SCRIPT)),
            Self::Unknown => None,
        }
    }
}

fn home_dir() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".to_string()))
}

fn systemd_unit_path() -> PathBuf {
    home_dir().join(".config/systemd/user/media-overlay.service")
}

fn app_icon_path_for(xdg_data_home: Option<&str>, home: &str) -> PathBuf {
    let data_home = xdg_data_home
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(home).join(".local/share"));
    data_home.join("icons/hicolor/scalable/apps/media-overlay.svg")
}

fn app_icon_path() -> PathBuf {
    let xdg = std::env::var("XDG_DATA_HOME").ok();
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    app_icon_path_for(xdg.as_deref(), &home)
}

fn refresh_icon_cache(icon_path: &std::path::Path) {
    // icon_path is <data_home>/icons/hicolor/scalable/apps/media-overlay.svg
    if let Some(hicolor_dir) = icon_path
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
        && has_cmd("gtk-update-icon-cache")
    {
        let _ = Command::new("gtk-update-icon-cache")
            .args(["-f", "-t"])
            .arg(hicolor_dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

fn install_app_icon() -> Result<PathBuf> {
    let icon_path = app_icon_path();
    if let Some(parent) = icon_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&icon_path, crate::assets::APP_ICON_SVG)
        .with_context(|| format!("failed to write {}", icon_path.display()))?;
    refresh_icon_cache(&icon_path);
    Ok(icon_path)
}

pub fn ensure_app_icon_installed() {
    let icon_path = app_icon_path();
    if !icon_path.exists() {
        let _ = install_app_icon();
    }
}

fn systemd_unit_content(exe_str: &str, env: DesktopEnv) -> String {
    let (after_extra, wants_line) = match env {
        DesktopEnv::Kde => (
            " plasma-kglobalaccel.service",
            "Wants=plasma-kglobalaccel.service\n",
        ),
        DesktopEnv::Gnome | DesktopEnv::Unknown => ("", ""),
    };
    format!(
        "[Unit]\n\
         Description=GPUI Media Input Selector Overlay Daemon\n\
         Documentation=https://github.com/DavidTelenko/media-overlay\n\
         PartOf=graphical-session.target\n\
         After=graphical-session.target pipewire-pulse.service{after_extra}\n\
         {wants_line}\n\
         [Service]\n\
         Type=simple\n\
         ExecStart={exe_str} daemon\n\
         Restart=on-failure\n\
         RestartSec=2\n\
         Environment=RUST_LOG=info\n\n\
         [Install]\n\
         WantedBy=graphical-session.target\n"
    )
}

fn has_cmd(name: &str) -> bool {
    Command::new("sh")
        .args(["-c", &format!("command -v {name} >/dev/null 2>&1")])
        .status()
        .is_ok_and(|s| s.success())
}

fn run_env_script(name: &str, script: &str, action: &str) -> Result<()> {
    let mut child = Command::new("bash")
        .args(["-s", "--", action])
        .stdin(Stdio::piped())
        .spawn()
        .with_context(|| format!("failed to spawn bash for {name} ({action})"))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(script.as_bytes())
            .with_context(|| format!("failed to pipe {name} into bash"))?;
    }

    let status = child
        .wait()
        .with_context(|| format!("failed to wait on {name} ({action})"))?;
    if !status.success() {
        bail!("environment script {name} ({action}) exited with {status}");
    }
    Ok(())
}

fn unregister_kglobalaccel_dbus() {
    if let Ok(conn) = Connection::session() {
        for action in GLOBAL_ACTIONS {
            let _ = conn.call_method(
                Some("org.kde.kglobalaccel"),
                "/kglobalaccel",
                Some("org.kde.KGlobalAccel"),
                "unregister",
                &("media-overlay", *action),
            );
        }
    }
}

pub fn run_setup() -> Result<()> {
    let raw_exe =
        std::env::current_exe().context("failed to determine current executable path")?;
    let exe = std::fs::canonicalize(&raw_exe).unwrap_or(raw_exe);
    let exe_str = exe.to_string_lossy();

    let env = DesktopEnv::detect();
    println!("==> Detected desktop environment: {}", env.label());

    // Seed default config if none exists (never overwrite existing config or dotfiles symlink).
    let cfg_path = crate::config::config_path();
    if !cfg_path.exists() {
        if let Some(parent) = cfg_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&cfg_path, DEFAULT_CONFIG)?;
        println!("==> Created default config at {}", cfg_path.display());
    }

    // Write systemd user unit pointing to the active binary.
    let unit_path = systemd_unit_path();
    if let Some(parent) = unit_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let unit_content = systemd_unit_content(&exe_str, env);
    // Remove symlink if a previous symlink existed so we write a clean unit file.
    if unit_path.symlink_metadata().is_ok() {
        let _ = std::fs::remove_file(&unit_path);
    }
    std::fs::write(&unit_path, unit_content)
        .with_context(|| format!("failed to write {}", unit_path.display()))?;
    println!("==> Installed systemd user unit at {}", unit_path.display());

    let icon_path = install_app_icon()?;
    println!("==> Installed app icon at {}", icon_path.display());

    // Run desktop-environment-specific setup procedure.
    if let Some((name, script)) = env.env_script() {
        run_env_script(name, script, "setup")?;
    } else {
        eprintln!(
            "==> Warning: unrecognized desktop environment; skipping DE-specific setup. \
             Bind keys in your compositor to `media-overlay toggle`, `media-overlay play-pause`, etc."
        );
    }

    println!("==> Enabling and starting media-overlay.service...");
    let _ = Command::new("systemctl")
        .args(["--user", "daemon-reload"])
        .status();
    let _ = Command::new("systemctl")
        .args(["--user", "enable", "--now", "media-overlay.service"])
        .status();
    let _ = Command::new("systemctl")
        .args(["--user", "restart", "media-overlay.service"])
        .status();

    println!("==> media-overlay setup complete.");
    Ok(())
}

pub fn run_uninstall() -> Result<()> {
    println!("==> Stopping and disabling media-overlay.service...");
    let _ = Command::new("systemctl")
        .args(["--user", "disable", "--now", "media-overlay.service"])
        .status();

    let unit_path = systemd_unit_path();
    if unit_path.symlink_metadata().is_ok() {
        let _ = std::fs::remove_file(&unit_path);
        println!("==> Removed {}", unit_path.display());
    }
    let _ = Command::new("systemctl")
        .args(["--user", "daemon-reload"])
        .status();

    println!("==> Cleaning up desktop environment integration...");
    unregister_kglobalaccel_dbus();
    for (name, script) in [("kde.sh", KDE_ENV_SCRIPT), ("gnome.sh", GNOME_ENV_SCRIPT)] {
        if let Err(err) = run_env_script(name, script, "uninstall") {
            eprintln!("==> Warning: {err:#}");
        }
    }

    let runtime_dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".to_string());
    for file in [
        "media-overlay.sock",
        "media-overlay-ui.sock",
        "media-overlay-state.json",
    ] {
        let p = PathBuf::from(&runtime_dir).join(file);
        if p.exists() {
            let _ = std::fs::remove_file(p);
        }
    }

    let icon_path = app_icon_path();
    if icon_path.symlink_metadata().is_ok() {
        let _ = std::fs::remove_file(&icon_path);
        refresh_icon_cache(&icon_path);
        println!("==> Removed {}", icon_path.display());
    }

    let local_bin = home_dir().join(".local/bin/media-overlay");
    if local_bin.symlink_metadata().is_ok() {
        let _ = std::fs::remove_file(&local_bin);
        println!("==> Removed {}", local_bin.display());
    }

    let cargo_bin = home_dir().join(".cargo/bin/media-overlay");
    if cargo_bin.exists() && has_cmd("cargo") {
        println!("==> Running cargo uninstall media-overlay...");
        let _ = Command::new("cargo")
            .args(["uninstall", "media-overlay"])
            .status();
    } else if cargo_bin.symlink_metadata().is_ok() {
        let _ = std::fs::remove_file(&cargo_bin);
    }

    println!("==> media-overlay completely uninstalled.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_desktop_env_from_session_vars() {
        assert_eq!(
            DesktopEnv::from_env_strings(Some("KDE"), None, None),
            Some(DesktopEnv::Kde)
        );
        assert_eq!(
            DesktopEnv::from_env_strings(Some("ubuntu:GNOME"), None, None),
            Some(DesktopEnv::Gnome)
        );
        assert_eq!(
            DesktopEnv::from_env_strings(None, Some("plasma"), None),
            Some(DesktopEnv::Kde)
        );
        assert_eq!(
            DesktopEnv::from_env_strings(None, None, Some("gnome-wayland")),
            Some(DesktopEnv::Gnome)
        );
        assert_eq!(
            DesktopEnv::from_env_strings(Some("Hyprland"), None, None),
            None
        );
    }

    #[test]
    fn systemd_unit_adds_kglobalaccel_only_on_kde() {
        let kde_unit = systemd_unit_content("/usr/bin/media-overlay", DesktopEnv::Kde);
        assert!(kde_unit.contains("Wants=plasma-kglobalaccel.service"));
        assert!(kde_unit.contains(
            "After=graphical-session.target pipewire-pulse.service plasma-kglobalaccel.service"
        ));
        assert!(kde_unit.contains("ExecStart=/usr/bin/media-overlay daemon"));

        let gnome_unit = systemd_unit_content("/usr/bin/media-overlay", DesktopEnv::Gnome);
        assert!(!gnome_unit.contains("plasma-kglobalaccel.service"));
        assert!(gnome_unit.contains("ExecStart=/usr/bin/media-overlay daemon"));
    }

    #[test]
    fn app_icon_path_uses_xdg_data_home_or_local_share() {
        assert_eq!(
            app_icon_path_for(Some("/custom/data"), "/home/alice"),
            PathBuf::from("/custom/data/icons/hicolor/scalable/apps/media-overlay.svg")
        );
        assert_eq!(
            app_icon_path_for(None, "/home/alice"),
            PathBuf::from("/home/alice/.local/share/icons/hicolor/scalable/apps/media-overlay.svg")
        );
        assert_eq!(
            app_icon_path_for(Some("  "), "/home/alice"),
            PathBuf::from("/home/alice/.local/share/icons/hicolor/scalable/apps/media-overlay.svg")
        );
    }

    #[test]
    fn embedded_env_scripts_pass_bash_syntax_check() {
        for (name, script) in [("kde.sh", KDE_ENV_SCRIPT), ("gnome.sh", GNOME_ENV_SCRIPT)] {
            let mut child = Command::new("bash")
                .args(["-n"])
                .stdin(Stdio::piped())
                .spawn()
                .expect("spawn bash -n");
            child
                .stdin
                .take()
                .unwrap()
                .write_all(script.as_bytes())
                .unwrap();
            let status = child.wait().unwrap();
            assert!(status.success(), "{name} failed bash -n syntax check");
        }
    }
}
