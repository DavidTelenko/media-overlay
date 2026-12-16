use std::path::PathBuf;
use std::process::Command;

use anyhow::{Context, Result};
use zbus::blocking::Connection;

const DEFAULT_CONFIG: &str = r#"# media-overlay configuration
# Available built-in themes: "gruvbox", "midnight"
theme = "gruvbox"
volume_step = 5
seek_step_secs = 5

[keybindings]
# Global shortcuts (override built-in KDE shortcuts)
toggle_overlay = "Alt+M"
play_pause = "Alt+P"
next = "Alt+N"
previous = "Alt+Shift+N"
seek_forward = "Alt+."
seek_backward = "Alt+,"
volume_up = "Alt+V"
volume_down = "Alt+Shift+V"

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
    "toggle-overlay",
];

fn home_dir() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".to_string()))
}

fn systemd_unit_path() -> PathBuf {
    home_dir().join(".config/systemd/user/media-overlay.service")
}

fn is_kde_session() -> bool {
    match std::env::var("XDG_CURRENT_DESKTOP") {
        Ok(desktop) if !desktop.trim().is_empty() => desktop.to_ascii_lowercase().contains("kde"),
        _ => has_cmd("kwriteconfig6"),
    }
}

fn systemd_unit_content(exe_str: &str, kde: bool) -> String {
    let (after_extra, wants_line) = if kde {
        (" plasma-kglobalaccel.service", "Wants=plasma-kglobalaccel.service\n")
    } else {
        ("", "")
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

fn run_kwrite(group: &str, key: &str, val: &str) {
    let _ = Command::new("kwriteconfig6")
        .args([
            "--file",
            "kwinrulesrc",
            "--group",
            group,
            "--key",
            key,
            val,
        ])
        .status();
}

fn delete_kwrite_group(group: &str) {
    let _ = Command::new("kwriteconfig6")
        .args(["--file", "kwinrulesrc", "--group", group, "--delete"])
        .status();
}

fn read_kwin_rules_list() -> Vec<String> {
    let out = Command::new("kreadconfig6")
        .args(["--file", "kwinrulesrc", "--group", "General", "--key", "rules"])
        .output();
    match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
            .trim()
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect(),
        _ => Vec::new(),
    }
}

fn write_kwin_rules_list(rules: &[String]) {
    let joined = rules.join(",");
    run_kwrite("General", "rules", &joined);
    run_kwrite("General", "count", &rules.len().to_string());
    if has_cmd("qdbus6") {
        let _ = Command::new("qdbus6")
            .args(["org.kde.KWin", "/KWin", "reconfigure"])
            .status();
    }
}

fn install_kwin_rules() {
    if !is_kde_session() || !has_cmd("kwriteconfig6") {
        return;
    }

    println!("==> Configuring KDE KWin Raycast-style overlay window rules...");
    let popup = "media-overlay-popup";
    for (k, v) in [
        ("Description", "Media Overlay Popup"),
        ("wmclass", "media-overlay"),
        ("wmclassmatch", "1"),
        ("types", "1"),
        ("noborder", "true"),
        ("noborderrule", "2"),
        ("above", "true"),
        ("aboverule", "2"),
        ("placement", "4"),
        ("placementrule", "2"),
        ("screen", "0"),
        ("screenrule", "2"),
        ("fullscreen", "false"),
        ("fullscreenrule", "2"),
        ("maximizehoriz", "false"),
        ("maximizehorizrule", "2"),
        ("maximizevert", "false"),
        ("maximizevertrule", "2"),
        ("skiptaskbar", "true"),
        ("skiptaskbarrule", "2"),
        ("skippager", "true"),
        ("skippagerrule", "2"),
        ("skipswitcher", "true"),
        ("skipswitcherrule", "2"),
    ] {
        run_kwrite(popup, k, v);
    }

    let keeper = "media-overlay-keeper";
    for (k, v) in [
        ("Description", "Media Overlay Pre-warmed Keeper"),
        ("wmclass", "media-overlay-keeper"),
        ("wmclassmatch", "1"),
        ("types", "1"),
        ("minimized", "true"),
        ("minimizedrule", "2"),
        ("noborder", "true"),
        ("noborderrule", "2"),
        ("acceptfocus", "false"),
        ("acceptfocusrule", "2"),
        ("opacityactive", "0"),
        ("opacityactiverule", "2"),
        ("opacityinactive", "0"),
        ("opacityinactiverule", "2"),
        ("skiptaskbar", "true"),
        ("skiptaskbarrule", "2"),
        ("skippager", "true"),
        ("skippagerrule", "2"),
        ("skipswitcher", "true"),
        ("skipswitcherrule", "2"),
    ] {
        run_kwrite(keeper, k, v);
    }

    let mut rules = read_kwin_rules_list();
    for id in [popup, keeper] {
        if !rules.iter().any(|r| r == id) {
            rules.push(id.to_string());
        }
    }
    write_kwin_rules_list(&rules);
}

fn remove_kwin_rules() {
    if !has_cmd("kwriteconfig6") {
        return;
    }

    println!("==> Removing KDE KWin overlay window rules...");
    let popup = "media-overlay-popup";
    let keeper = "media-overlay-keeper";
    delete_kwrite_group(popup);
    delete_kwrite_group(keeper);

    // Strip any leftover keys in those sections from ~/.config/kwinrulesrc cleanly.
    let rc_path = home_dir().join(".config/kwinrulesrc");
    if let Ok(content) = std::fs::read_to_string(&rc_path) {
        let mut filtered = Vec::new();
        let mut skipping = false;
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('[') && trimmed.ends_with(']') {
                skipping = trimmed == "[media-overlay-popup]" || trimmed == "[media-overlay-keeper]";
            }
            if !skipping {
                filtered.push(line);
            }
        }
        let _ = std::fs::write(&rc_path, filtered.join("\n") + "\n");
    }

    let mut rules = read_kwin_rules_list();
    rules.retain(|r| r != popup && r != keeper);
    write_kwin_rules_list(&rules);
}

fn unregister_kglobalaccel() {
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
    let unit_content = systemd_unit_content(&exe_str, is_kde_session());
    // Remove symlink if a previous symlink existed so we write a clean unit file.
    if unit_path.symlink_metadata().is_ok() {
        let _ = std::fs::remove_file(&unit_path);
    }
    std::fs::write(&unit_path, unit_content)
        .with_context(|| format!("failed to write {}", unit_path.display()))?;
    println!("==> Installed systemd user unit at {}", unit_path.display());

    install_kwin_rules();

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

    println!("==> Unregistering global shortcuts...");
    unregister_kglobalaccel();
    crate::shortcuts::unregister_gnome_shortcuts();

    remove_kwin_rules();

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
    fn systemd_unit_omits_kde_service_on_non_kde() {
        let gnome_unit = systemd_unit_content("/usr/bin/media-overlay", false);
        assert!(!gnome_unit.contains("plasma-kglobalaccel.service"));
        assert!(gnome_unit.contains("ExecStart=/usr/bin/media-overlay daemon"));

        let kde_unit = systemd_unit_content("/usr/bin/media-overlay", true);
        assert!(kde_unit.contains("Wants=plasma-kglobalaccel.service"));
        assert!(kde_unit.contains("After=graphical-session.target pipewire-pulse.service plasma-kglobalaccel.service"));
    }
}
