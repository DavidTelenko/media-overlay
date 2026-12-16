use std::path::PathBuf;

use anyhow::{Result, bail};
use serde::Deserialize;

// Qt::Modifier bitmasks used by KDE KGlobalAccel.
const QT_SHIFT: i32 = 0x0200_0000;
const QT_CTRL: i32 = 0x0400_0000;
const QT_ALT: i32 = 0x0800_0000;
const QT_META: i32 = 0x1000_0000;

#[derive(Debug, Clone)]
pub struct ParsedKey {
    pub qt_key: i32,
    pub gpui_key: String,
    pub gtk_accel: String,
    pub display: String,
}

#[derive(Debug, Clone, Copy)]
pub struct ThemePalette {
    pub bg: u32,
    pub surface: u32,
    pub surface_hover: u32,
    pub surface_active: u32,
    pub border: u32,
    pub border_focus: u32,
    pub border_active: u32,
    pub text: u32,
    pub text_muted: u32,
    pub accent: u32,
    pub playing: u32,
    pub paused: u32,
    pub progress_bg: u32,
    pub progress_fill: u32,
    pub progress_fill_active: u32,
}

impl ThemePalette {
    pub fn gruvbox() -> Self {
        Self {
            bg: 0x2828_28f5,
            surface: 0x3230_2fcc,
            surface_hover: 0x3c38_36ee,
            surface_active: 0x3c38_36dd,
            border: 0x5049_45cc,
            border_focus: 0xfabd_2fcc,
            border_active: 0xb8bb_2699,
            text: 0xebdb_b2ff,
            text_muted: 0xa899_84ff,
            accent: 0xfabd_2fff,
            playing: 0xb8bb_26ff,
            paused: 0xfe80_19ff,
            progress_bg: 0x5049_45aa,
            progress_fill: 0xd799_21ff,
            progress_fill_active: 0xb8bb_26ff,
        }
    }

    pub fn midnight() -> Self {
        Self {
            bg: 0x1113_1cf5,
            surface: 0xffff_ff07,
            surface_hover: 0x818c_f830,
            surface_active: 0x34d3_9914,
            border: 0xffff_ff18,
            border_focus: 0x818c_f8bb,
            border_active: 0x34d3_9966,
            text: 0xf8fa_fcff,
            text_muted: 0x94a3_b8ff,
            accent: 0x818c_f8ff,
            playing: 0x34d3_99ff,
            paused: 0xfbbf_24ff,
            progress_bg: 0xffff_ff1a,
            progress_fill: 0x818c_f8ff,
            progress_fill_active: 0x34d3_99ff,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedKeybindings {
    pub toggle_overlay: ParsedKey,
    pub play_pause: ParsedKey,
    pub next: ParsedKey,
    pub previous: ParsedKey,
    pub seek_forward: ParsedKey,
    pub seek_backward: ParsedKey,
    pub volume_up: ParsedKey,
    pub volume_down: ParsedKey,
    pub next_source: ParsedKey,
    pub previous_source: ParsedKey,
    pub reload_config: ParsedKey,
}

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub theme: ThemePalette,
    pub keybindings: ResolvedKeybindings,
    pub volume_step: i32,
    pub seek_step_secs: i64,
}

#[derive(Debug, Deserialize, Default)]
struct RawConfig {
    #[serde(default)]
    theme: Option<String>,
    #[serde(default)]
    volume_step: Option<i32>,
    #[serde(default)]
    seek_step_secs: Option<i64>,
    #[serde(default)]
    keybindings: RawKeybindings,
    #[serde(default)]
    colors: RawColors,
}

#[derive(Debug, Deserialize, Default)]
struct RawKeybindings {
    toggle_overlay: Option<String>,
    play_pause: Option<String>,
    next: Option<String>,
    previous: Option<String>,
    seek_forward: Option<String>,
    seek_backward: Option<String>,
    volume_up: Option<String>,
    volume_down: Option<String>,
    next_source: Option<String>,
    previous_source: Option<String>,
    reload_config: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct RawColors {
    bg: Option<String>,
    surface: Option<String>,
    surface_hover: Option<String>,
    surface_active: Option<String>,
    border: Option<String>,
    border_focus: Option<String>,
    border_active: Option<String>,
    text: Option<String>,
    text_muted: Option<String>,
    accent: Option<String>,
    playing: Option<String>,
    paused: Option<String>,
    progress_bg: Option<String>,
    progress_fill: Option<String>,
    progress_fill_active: Option<String>,
}

pub fn config_path() -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME")
        && !xdg.is_empty()
    {
        return PathBuf::from(xdg).join("media-overlay/config.toml");
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".config/media-overlay/config.toml")
}

pub fn load_config() -> AppConfig {
    let path = config_path();
    let raw: RawConfig = match std::fs::read_to_string(&path) {
        Ok(content) => match toml::from_str(&content) {
            Ok(parsed) => parsed,
            Err(err) => {
                eprintln!(
                    "[media-overlay] invalid config at {}: {err}; using defaults",
                    path.display()
                );
                RawConfig::default()
            }
        },
        Err(_) => RawConfig::default(),
    };

    let mut theme = match raw
        .theme
        .as_deref()
        .unwrap_or("gruvbox")
        .to_lowercase()
        .as_str()
    {
        "midnight" => ThemePalette::midnight(),
        _ => ThemePalette::gruvbox(),
    };

    apply_hex(&raw.colors.bg, &mut theme.bg);
    apply_hex(&raw.colors.surface, &mut theme.surface);
    apply_hex(&raw.colors.surface_hover, &mut theme.surface_hover);
    apply_hex(&raw.colors.surface_active, &mut theme.surface_active);
    apply_hex(&raw.colors.border, &mut theme.border);
    apply_hex(&raw.colors.border_focus, &mut theme.border_focus);
    apply_hex(&raw.colors.border_active, &mut theme.border_active);
    apply_hex(&raw.colors.text, &mut theme.text);
    apply_hex(&raw.colors.text_muted, &mut theme.text_muted);
    apply_hex(&raw.colors.accent, &mut theme.accent);
    apply_hex(&raw.colors.playing, &mut theme.playing);
    apply_hex(&raw.colors.paused, &mut theme.paused);
    apply_hex(&raw.colors.progress_bg, &mut theme.progress_bg);
    apply_hex(&raw.colors.progress_fill, &mut theme.progress_fill);
    apply_hex(
        &raw.colors.progress_fill_active,
        &mut theme.progress_fill_active,
    );

    let keybindings = ResolvedKeybindings {
        toggle_overlay: parse_or_default(raw.keybindings.toggle_overlay.as_deref(), "Alt+M"),
        play_pause: parse_or_default(raw.keybindings.play_pause.as_deref(), "Alt+P"),
        next: parse_or_default(raw.keybindings.next.as_deref(), "Alt+N"),
        previous: parse_or_default(raw.keybindings.previous.as_deref(), "Alt+Shift+N"),
        seek_forward: parse_or_default(raw.keybindings.seek_forward.as_deref(), "Alt+."),
        seek_backward: parse_or_default(raw.keybindings.seek_backward.as_deref(), "Alt+,"),
        volume_up: parse_or_default(raw.keybindings.volume_up.as_deref(), "Alt+V"),
        volume_down: parse_or_default(raw.keybindings.volume_down.as_deref(), "Alt+Shift+V"),
        next_source: parse_or_default(raw.keybindings.next_source.as_deref(), "Alt+Shift+."),
        previous_source: parse_or_default(raw.keybindings.previous_source.as_deref(), "Alt+Shift+,"),
        reload_config: parse_or_default(raw.keybindings.reload_config.as_deref(), "Alt+R"),
    };

    let volume_step = raw.volume_step.unwrap_or(5).clamp(1, 25);
    let seek_step_secs = raw.seek_step_secs.unwrap_or(5).clamp(1, 120);

    AppConfig {
        theme,
        keybindings,
        volume_step,
        seek_step_secs,
    }
}

fn apply_hex(opt: &Option<String>, target: &mut u32) {
    if let Some(s) = opt
        && let Some(val) = parse_hex_rgba(s)
    {
        *target = val;
    }
}

fn parse_hex_rgba(s: &str) -> Option<u32> {
    let hex = s.trim().trim_start_matches('#');
    match hex.len() {
        6 => u32::from_str_radix(hex, 16)
            .ok()
            .map(|rgb| (rgb << 8) | 0xff),
        8 => u32::from_str_radix(hex, 16).ok(),
        _ => None,
    }
}

fn parse_or_default(spec: Option<&str>, default: &str) -> ParsedKey {
    if let Some(s) = spec {
        match parse_keybinding(s) {
            Ok(parsed) => return parsed,
            Err(err) => {
                eprintln!(
                    "[media-overlay] invalid keybinding '{s}': {err}; falling back to {default}"
                );
            }
        }
    }
    parse_keybinding(default).expect("default keybinding must be valid")
}

pub fn parse_keybinding(spec: &str) -> Result<ParsedKey> {
    let mut qt_mods: i32 = 0;
    let mut gpui_parts: Vec<String> = Vec::new();
    let mut gtk_mods = String::new();
    let mut display_parts: Vec<String> = Vec::new();
    let mut main_key: Option<(i32, String, String, String)> = None;

    for raw_part in spec.split('+') {
        let part = raw_part.trim();
        if part.is_empty() {
            continue;
        }
        match part.to_lowercase().as_str() {
            "alt" => {
                qt_mods |= QT_ALT;
                gpui_parts.push("alt".into());
                gtk_mods.push_str("<Alt>");
                display_parts.push("Alt".into());
            }
            "shift" => {
                qt_mods |= QT_SHIFT;
                gpui_parts.push("shift".into());
                gtk_mods.push_str("<Shift>");
                display_parts.push("Shift".into());
            }
            "ctrl" | "control" => {
                qt_mods |= QT_CTRL;
                gpui_parts.push("ctrl".into());
                gtk_mods.push_str("<Control>");
                display_parts.push("Ctrl".into());
            }
            "meta" | "super" | "win" | "cmd" => {
                qt_mods |= QT_META;
                gpui_parts.push("super".into());
                gtk_mods.push_str("<Super>");
                display_parts.push("Super".into());
            }
            key => {
                let (qt_code, gpui_name, gtk_name, disp_name) = parse_key_token(key)?;
                main_key = Some((qt_code, gpui_name, gtk_name, disp_name));
            }
        }
    }

    let Some((qt_code, gpui_name, gtk_name, disp_name)) = main_key else {
        bail!("missing main key in '{spec}'");
    };

    // On XKB/Qt/GTK/GPUI, Shift is consumed for shifted punctuation (Shift+. -> '>', Shift+, -> '<').
    let (qt_code, gpui_name, gtk_name) = if (qt_mods & QT_SHIFT) != 0 {
        match qt_code {
            0x2E => {
                qt_mods &= !QT_SHIFT;
                gpui_parts.retain(|p| p != "shift");
                gtk_mods = gtk_mods.replace("<Shift>", "");
                (0x3E, ">".into(), "greater".into())
            }
            0x2C => {
                qt_mods &= !QT_SHIFT;
                gpui_parts.retain(|p| p != "shift");
                gtk_mods = gtk_mods.replace("<Shift>", "");
                (0x3C, "<".into(), "less".into())
            }
            _ => (qt_code, gpui_name, gtk_name),
        }
    } else {
        (qt_code, gpui_name, gtk_name)
    };

    gpui_parts.push(gpui_name);
    display_parts.push(disp_name);

    Ok(ParsedKey {
        qt_key: qt_mods | qt_code,
        gpui_key: gpui_parts.join("-"),
        gtk_accel: format!("{gtk_mods}{gtk_name}"),
        display: display_parts.join("+"),
    })
}

fn parse_key_token(token: &str) -> Result<(i32, String, String, String)> {
    if token.len() == 1 {
        let ch = token.chars().next().unwrap();
        if ch.is_ascii_alphabetic() {
            let upper = ch.to_ascii_uppercase();
            let lower = ch.to_ascii_lowercase();
            return Ok((
                upper as i32,
                lower.to_string(),
                lower.to_string(),
                upper.to_string(),
            ));
        }
        if ch.is_ascii_digit() {
            let s = ch.to_string();
            return Ok((ch as i32, s.clone(), s.clone(), s));
        }
    }

    match token {
        "space" => Ok((0x20, "space".into(), "space".into(), "Space".into())),
        "tab" => Ok((0x0100_0001, "tab".into(), "Tab".into(), "Tab".into())),
        "return" | "enter" => Ok((0x0100_0004, "enter".into(), "Return".into(), "Enter".into())),
        "escape" | "esc" => Ok((0x0100_0000, "escape".into(), "Escape".into(), "Esc".into())),
        "up" => Ok((0x0100_0013, "up".into(), "Up".into(), "Up".into())),
        "down" => Ok((0x0100_0015, "down".into(), "Down".into(), "Down".into())),
        "left" => Ok((0x0100_0012, "left".into(), "Left".into(), "Left".into())),
        "right" => Ok((0x0100_0014, "right".into(), "Right".into(), "Right".into())),
        "comma" | "," => Ok((0x2C, ",".into(), "comma".into(), ",".into())),
        "period" | "." => Ok((0x2E, ".".into(), "period".into(), ".".into())),
        "slash" | "/" => Ok((0x2F, "/".into(), "slash".into(), "/".into())),
        "minus" | "-" => Ok((0x2D, "-".into(), "minus".into(), "-".into())),
        "equal" | "=" => Ok((0x3D, "=".into(), "equal".into(), "=".into())),
        f if f.starts_with('f') => {
            if let Ok(num) = f[1..].parse::<i32>()
                && (1..=12).contains(&num)
            {
                return Ok((
                    0x0100_002f + num,
                    format!("f{num}"),
                    format!("F{num}"),
                    format!("F{num}"),
                ));
            }
            bail!("unsupported key '{token}'")
        }
        _ => bail!("unsupported key '{token}'"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_default_keybindings_for_qt_gpui_and_gtk() {
        let cases = [
            ("Alt+M", QT_ALT | ('M' as i32), "alt-m", "<Alt>m", "Alt+M"),
            (
                "Alt+Shift+N",
                QT_ALT | QT_SHIFT | ('N' as i32),
                "alt-shift-n",
                "<Alt><Shift>n",
                "Alt+Shift+N",
            ),
            ("Alt+.", QT_ALT | 0x2E, "alt-.", "<Alt>period", "Alt+."),
            ("Alt+,", QT_ALT | 0x2C, "alt-,", "<Alt>comma", "Alt+,"),
            (
                "Alt+Shift+.",
                QT_ALT | 0x3E,
                "alt->",
                "<Alt>greater",
                "Alt+Shift+.",
            ),
            (
                "Alt+Shift+,",
                QT_ALT | 0x3C,
                "alt-<",
                "<Alt>less",
                "Alt+Shift+,",
            ),
            (
                "Ctrl+Super+F5",
                QT_CTRL | QT_META | 0x0100_0034,
                "ctrl-super-f5",
                "<Control><Super>F5",
                "Ctrl+Super+F5",
            ),
        ];

        for (spec, qt, gpui, gtk, disp) in cases {
            let parsed = parse_keybinding(spec).expect("valid keybinding");
            assert_eq!(parsed.qt_key, qt, "qt_key for {spec}");
            assert_eq!(parsed.gpui_key, gpui, "gpui for {spec}");
            assert_eq!(parsed.gtk_accel, gtk, "gtk for {spec}");
            assert_eq!(parsed.display, disp, "display for {spec}");
        }
    }
}
