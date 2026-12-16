use std::path::PathBuf;

use anyhow::{Result, bail};
use serde::Deserialize;

// Modifier bitmasks for DE-independent Linux evdev global shortcuts.
pub const MOD_SHIFT: u8 = 1 << 0;
pub const MOD_CTRL: u8 = 1 << 1;
pub const MOD_ALT: u8 = 1 << 2;
pub const MOD_META: u8 = 1 << 3;

#[derive(Debug, Clone)]
pub struct ParsedKey {
    pub evdev_code: u16,
    pub evdev_mods: u8,
    pub gpui_key: String,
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
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg).join("media-overlay/config.toml");
        }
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

    let mut theme = match raw.theme.as_deref().unwrap_or("gruvbox").to_lowercase().as_str() {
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
    apply_hex(&raw.colors.progress_fill_active, &mut theme.progress_fill_active);

    let keybindings = ResolvedKeybindings {
        toggle_overlay: parse_or_default(raw.keybindings.toggle_overlay.as_deref(), "Alt+M"),
        play_pause: parse_or_default(raw.keybindings.play_pause.as_deref(), "Alt+P"),
        next: parse_or_default(raw.keybindings.next.as_deref(), "Alt+N"),
        previous: parse_or_default(raw.keybindings.previous.as_deref(), "Alt+Shift+N"),
        seek_forward: parse_or_default(raw.keybindings.seek_forward.as_deref(), "Alt+."),
        seek_backward: parse_or_default(raw.keybindings.seek_backward.as_deref(), "Alt+,"),
        volume_up: parse_or_default(raw.keybindings.volume_up.as_deref(), "Alt+V"),
        volume_down: parse_or_default(raw.keybindings.volume_down.as_deref(), "Alt+Shift+V"),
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
    if let Some(s) = opt {
        if let Some(val) = parse_hex_rgba(s) {
            *target = val;
        }
    }
}

fn parse_hex_rgba(s: &str) -> Option<u32> {
    let hex = s.trim().trim_start_matches('#');
    match hex.len() {
        6 => u32::from_str_radix(hex, 16).ok().map(|rgb| (rgb << 8) | 0xff),
        8 => u32::from_str_radix(hex, 16).ok(),
        _ => None,
    }
}

fn parse_or_default(spec: Option<&str>, default: &str) -> ParsedKey {
    if let Some(s) = spec {
        match parse_keybinding(s) {
            Ok(parsed) => return parsed,
            Err(err) => {
                eprintln!("[media-overlay] invalid keybinding '{s}': {err}; falling back to {default}");
            }
        }
    }
    parse_keybinding(default).expect("default keybinding must be valid")
}

pub fn parse_keybinding(spec: &str) -> Result<ParsedKey> {
    let mut evdev_mods: u8 = 0;
    let mut gpui_parts: Vec<String> = Vec::new();
    let mut display_parts: Vec<String> = Vec::new();
    let mut main_key: Option<(u16, String, String)> = None;

    for raw_part in spec.split('+') {
        let part = raw_part.trim();
        if part.is_empty() {
            continue;
        }
        match part.to_lowercase().as_str() {
            "alt" => {
                evdev_mods |= MOD_ALT;
                gpui_parts.push("alt".into());
                display_parts.push("Alt".into());
            }
            "shift" => {
                evdev_mods |= MOD_SHIFT;
                gpui_parts.push("shift".into());
                display_parts.push("Shift".into());
            }
            "ctrl" | "control" => {
                evdev_mods |= MOD_CTRL;
                gpui_parts.push("ctrl".into());
                display_parts.push("Ctrl".into());
            }
            "meta" | "super" | "win" | "cmd" => {
                evdev_mods |= MOD_META;
                gpui_parts.push("super".into());
                display_parts.push("Super".into());
            }
            key => {
                let (evdev_code, gpui_name, disp_name) = parse_key_token(key)?;
                main_key = Some((evdev_code, gpui_name, disp_name));
            }
        }
    }

    let Some((evdev_code, gpui_name, disp_name)) = main_key else {
        bail!("missing main key in '{spec}'");
    };

    gpui_parts.push(gpui_name);
    display_parts.push(disp_name);

    Ok(ParsedKey {
        evdev_code,
        evdev_mods,
        gpui_key: gpui_parts.join("-"),
        display: display_parts.join("+"),
    })
}

fn parse_key_token(token: &str) -> Result<(u16, String, String)> {
    if token.len() == 1 {
        let ch = token.chars().next().unwrap();
        if ch.is_ascii_alphabetic() {
            let lower = ch.to_ascii_lowercase();
            let upper = ch.to_ascii_uppercase();
            let code = match lower {
                'q' => 16,
                'w' => 17,
                'e' => 18,
                'r' => 19,
                't' => 20,
                'y' => 21,
                'u' => 22,
                'i' => 23,
                'o' => 24,
                'p' => 25,
                'a' => 30,
                's' => 31,
                'd' => 32,
                'f' => 33,
                'g' => 34,
                'h' => 35,
                'j' => 36,
                'k' => 37,
                'l' => 38,
                'z' => 44,
                'x' => 45,
                'c' => 46,
                'v' => 47,
                'b' => 48,
                'n' => 49,
                'm' => 50,
                _ => unreachable!(),
            };
            return Ok((code, lower.to_string(), upper.to_string()));
        }
        if ch.is_ascii_digit() {
            let code = match ch {
                '1' => 2,
                '2' => 3,
                '3' => 4,
                '4' => 5,
                '5' => 6,
                '6' => 7,
                '7' => 8,
                '8' => 9,
                '9' => 10,
                '0' => 11,
                _ => unreachable!(),
            };
            let s = ch.to_string();
            return Ok((code, s.clone(), s));
        }
    }

    match token {
        "space" => Ok((57, "space".into(), "Space".into())),
        "tab" => Ok((15, "tab".into(), "Tab".into())),
        "return" | "enter" => Ok((28, "enter".into(), "Enter".into())),
        "escape" | "esc" => Ok((1, "escape".into(), "Esc".into())),
        "up" => Ok((103, "up".into(), "Up".into())),
        "down" => Ok((108, "down".into(), "Down".into())),
        "left" => Ok((105, "left".into(), "Left".into())),
        "right" => Ok((106, "right".into(), "Right".into())),
        "comma" | "," => Ok((51, ",".into(), ",".into())),
        "period" | "." => Ok((52, ".".into(), ".".into())),
        "slash" | "/" => Ok((53, "/".into(), "/".into())),
        "minus" | "-" => Ok((12, "-".into(), "-".into())),
        "equal" | "=" => Ok((13, "=".into(), "=".into())),
        f if f.starts_with('f') => {
            if let Ok(num) = f[1..].parse::<u16>() {
                let code = match num {
                    1..=10 => Some(58 + num),
                    11 => Some(87),
                    12 => Some(88),
                    _ => None,
                };
                if let Some(code) = code {
                    return Ok((code, format!("f{num}"), format!("F{num}")));
                }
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
    fn parses_default_keybindings_for_evdev_and_gpui() {
        let cases = [
            ("Alt+M", 50, MOD_ALT, "alt-m", "Alt+M"),
            ("Alt+P", 25, MOD_ALT, "alt-p", "Alt+P"),
            ("Alt+Shift+N", 49, MOD_ALT | MOD_SHIFT, "alt-shift-n", "Alt+Shift+N"),
            ("Alt+.", 52, MOD_ALT, "alt-.", "Alt+."),
            ("Alt+,", 51, MOD_ALT, "alt-,", "Alt+,"),
            ("Alt+V", 47, MOD_ALT, "alt-v", "Alt+V"),
            ("Ctrl+Super+F5", 63, MOD_CTRL | MOD_META, "ctrl-super-f5", "Ctrl+Super+F5"),
            ("F12", 88, 0, "f12", "F12"),
        ];

        for (spec, code, mods, gpui, disp) in cases {
            let parsed = parse_keybinding(spec).expect("valid keybinding");
            assert_eq!(parsed.evdev_code, code, "evdev_code for {spec}");
            assert_eq!(parsed.evdev_mods, mods, "evdev_mods for {spec}");
            assert_eq!(parsed.gpui_key, gpui, "gpui for {spec}");
            assert_eq!(parsed.display, disp, "display for {spec}");
        }
    }
}
