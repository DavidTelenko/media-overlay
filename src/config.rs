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
            border: 0xffff_ff38,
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
    load_config_with_warnings().0
}

pub fn load_config_with_warnings() -> (AppConfig, Vec<String>) {
    let path = config_path();
    let mut warnings = Vec::new();
    let raw: RawConfig = match std::fs::read_to_string(&path) {
        Ok(content) => match toml::from_str(&content) {
            Ok(parsed) => parsed,
            Err(err) => {
                let msg = format!(
                    "invalid config at {}: {err}; using defaults",
                    path.display()
                );
                eprintln!("[media-overlay] {msg}");
                warnings.push(msg);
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
        toggle_overlay: parse_or_default(
            raw.keybindings.toggle_overlay.as_deref(),
            "Alt+M",
            &mut warnings,
        ),
        play_pause: parse_or_default(
            raw.keybindings.play_pause.as_deref(),
            "Alt+P",
            &mut warnings,
        ),
        next: parse_or_default(raw.keybindings.next.as_deref(), "Alt+N", &mut warnings),
        previous: parse_or_default(
            raw.keybindings.previous.as_deref(),
            "Alt+Shift+N",
            &mut warnings,
        ),
        seek_forward: parse_or_default(
            raw.keybindings.seek_forward.as_deref(),
            "Alt+.",
            &mut warnings,
        ),
        seek_backward: parse_or_default(
            raw.keybindings.seek_backward.as_deref(),
            "Alt+,",
            &mut warnings,
        ),
        volume_up: parse_or_default(raw.keybindings.volume_up.as_deref(), "Alt+V", &mut warnings),
        volume_down: parse_or_default(
            raw.keybindings.volume_down.as_deref(),
            "Alt+Shift+V",
            &mut warnings,
        ),
        next_source: parse_or_default(
            raw.keybindings.next_source.as_deref(),
            "Alt+Shift+.",
            &mut warnings,
        ),
        previous_source: parse_or_default(
            raw.keybindings.previous_source.as_deref(),
            "Alt+Shift+,",
            &mut warnings,
        ),
        reload_config: parse_or_default(
            raw.keybindings.reload_config.as_deref(),
            "Alt+R",
            &mut warnings,
        ),
    };

    let volume_step = raw.volume_step.unwrap_or(5).clamp(1, 25);
    let seek_step_secs = raw.seek_step_secs.unwrap_or(5).clamp(1, 120);

    (
        AppConfig {
            theme,
            keybindings,
            volume_step,
            seek_step_secs,
        },
        warnings,
    )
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

fn parse_or_default(spec: Option<&str>, default: &str, warnings: &mut Vec<String>) -> ParsedKey {
    if let Some(s) = spec {
        match parse_keybinding(s) {
            Ok(parsed) => return parsed,
            Err(err) => {
                let msg = format!("invalid keybinding '{s}': {err}; falling back to {default}");
                eprintln!("[media-overlay] {msg}");
                warnings.push(msg);
            }
        }
    }
    parse_keybinding(default).expect("default keybinding must be valid")
}

struct SymbolSpec {
    ch: char,
    aliases: &'static [&'static str],
    gtk_name: &'static str,
    shifted: Option<char>,
    is_shifted: bool,
}

const SYMBOLS: &[SymbolSpec] = &[
    SymbolSpec {
        ch: '`',
        aliases: &["grave", "backtick", "quoteleft"],
        gtk_name: "grave",
        shifted: Some('~'),
        is_shifted: false,
    },
    SymbolSpec {
        ch: '~',
        aliases: &["tilde", "asciitilde"],
        gtk_name: "asciitilde",
        shifted: None,
        is_shifted: true,
    },
    SymbolSpec {
        ch: '1',
        aliases: &[],
        gtk_name: "1",
        shifted: Some('!'),
        is_shifted: false,
    },
    SymbolSpec {
        ch: '!',
        aliases: &["exclam", "bang"],
        gtk_name: "exclam",
        shifted: None,
        is_shifted: true,
    },
    SymbolSpec {
        ch: '2',
        aliases: &[],
        gtk_name: "2",
        shifted: Some('@'),
        is_shifted: false,
    },
    SymbolSpec {
        ch: '@',
        aliases: &["at"],
        gtk_name: "at",
        shifted: None,
        is_shifted: true,
    },
    SymbolSpec {
        ch: '3',
        aliases: &[],
        gtk_name: "3",
        shifted: Some('#'),
        is_shifted: false,
    },
    SymbolSpec {
        ch: '#',
        aliases: &["numbersign", "hash"],
        gtk_name: "numbersign",
        shifted: None,
        is_shifted: true,
    },
    SymbolSpec {
        ch: '4',
        aliases: &[],
        gtk_name: "4",
        shifted: Some('$'),
        is_shifted: false,
    },
    SymbolSpec {
        ch: '$',
        aliases: &["dollar"],
        gtk_name: "dollar",
        shifted: None,
        is_shifted: true,
    },
    SymbolSpec {
        ch: '5',
        aliases: &[],
        gtk_name: "5",
        shifted: Some('%'),
        is_shifted: false,
    },
    SymbolSpec {
        ch: '%',
        aliases: &["percent"],
        gtk_name: "percent",
        shifted: None,
        is_shifted: true,
    },
    SymbolSpec {
        ch: '6',
        aliases: &[],
        gtk_name: "6",
        shifted: Some('^'),
        is_shifted: false,
    },
    SymbolSpec {
        ch: '^',
        aliases: &["asciicircum", "caret"],
        gtk_name: "asciicircum",
        shifted: None,
        is_shifted: true,
    },
    SymbolSpec {
        ch: '7',
        aliases: &[],
        gtk_name: "7",
        shifted: Some('&'),
        is_shifted: false,
    },
    SymbolSpec {
        ch: '&',
        aliases: &["ampersand"],
        gtk_name: "ampersand",
        shifted: None,
        is_shifted: true,
    },
    SymbolSpec {
        ch: '8',
        aliases: &[],
        gtk_name: "8",
        shifted: Some('*'),
        is_shifted: false,
    },
    SymbolSpec {
        ch: '*',
        aliases: &["asterisk", "star"],
        gtk_name: "asterisk",
        shifted: None,
        is_shifted: true,
    },
    SymbolSpec {
        ch: '9',
        aliases: &[],
        gtk_name: "9",
        shifted: Some('('),
        is_shifted: false,
    },
    SymbolSpec {
        ch: '(',
        aliases: &["parenleft"],
        gtk_name: "parenleft",
        shifted: None,
        is_shifted: true,
    },
    SymbolSpec {
        ch: '0',
        aliases: &[],
        gtk_name: "0",
        shifted: Some(')'),
        is_shifted: false,
    },
    SymbolSpec {
        ch: ')',
        aliases: &["parenright"],
        gtk_name: "parenright",
        shifted: None,
        is_shifted: true,
    },
    SymbolSpec {
        ch: '-',
        aliases: &["minus", "dash"],
        gtk_name: "minus",
        shifted: Some('_'),
        is_shifted: false,
    },
    SymbolSpec {
        ch: '_',
        aliases: &["underscore"],
        gtk_name: "underscore",
        shifted: None,
        is_shifted: true,
    },
    SymbolSpec {
        ch: '=',
        aliases: &["equal", "equals"],
        gtk_name: "equal",
        shifted: Some('+'),
        is_shifted: false,
    },
    SymbolSpec {
        ch: '+',
        aliases: &["plus"],
        gtk_name: "plus",
        shifted: None,
        is_shifted: true,
    },
    SymbolSpec {
        ch: '[',
        aliases: &["bracketleft"],
        gtk_name: "bracketleft",
        shifted: Some('{'),
        is_shifted: false,
    },
    SymbolSpec {
        ch: '{',
        aliases: &["braceleft"],
        gtk_name: "braceleft",
        shifted: None,
        is_shifted: true,
    },
    SymbolSpec {
        ch: ']',
        aliases: &["bracketright"],
        gtk_name: "bracketright",
        shifted: Some('}'),
        is_shifted: false,
    },
    SymbolSpec {
        ch: '}',
        aliases: &["braceright"],
        gtk_name: "braceright",
        shifted: None,
        is_shifted: true,
    },
    SymbolSpec {
        ch: '\\',
        aliases: &["backslash"],
        gtk_name: "backslash",
        shifted: Some('|'),
        is_shifted: false,
    },
    SymbolSpec {
        ch: '|',
        aliases: &["bar", "pipe"],
        gtk_name: "bar",
        shifted: None,
        is_shifted: true,
    },
    SymbolSpec {
        ch: ';',
        aliases: &["semicolon"],
        gtk_name: "semicolon",
        shifted: Some(':'),
        is_shifted: false,
    },
    SymbolSpec {
        ch: ':',
        aliases: &["colon"],
        gtk_name: "colon",
        shifted: None,
        is_shifted: true,
    },
    SymbolSpec {
        ch: '\'',
        aliases: &["apostrophe", "quote"],
        gtk_name: "apostrophe",
        shifted: Some('"'),
        is_shifted: false,
    },
    SymbolSpec {
        ch: '"',
        aliases: &["quotedbl", "doublequote"],
        gtk_name: "quotedbl",
        shifted: None,
        is_shifted: true,
    },
    SymbolSpec {
        ch: ',',
        aliases: &["comma"],
        gtk_name: "comma",
        shifted: Some('<'),
        is_shifted: false,
    },
    SymbolSpec {
        ch: '<',
        aliases: &["less"],
        gtk_name: "less",
        shifted: None,
        is_shifted: true,
    },
    SymbolSpec {
        ch: '.',
        aliases: &["period", "dot"],
        gtk_name: "period",
        shifted: Some('>'),
        is_shifted: false,
    },
    SymbolSpec {
        ch: '>',
        aliases: &["greater"],
        gtk_name: "greater",
        shifted: None,
        is_shifted: true,
    },
    SymbolSpec {
        ch: '/',
        aliases: &["slash"],
        gtk_name: "slash",
        shifted: Some('?'),
        is_shifted: false,
    },
    SymbolSpec {
        ch: '?',
        aliases: &["question"],
        gtk_name: "question",
        shifted: None,
        is_shifted: true,
    },
];

struct SpecialKeySpec {
    aliases: &'static [&'static str],
    qt_code: i32,
    gpui_name: &'static str,
    gtk_name: &'static str,
    display: &'static str,
}

const SPECIAL_KEYS: &[SpecialKeySpec] = &[
    SpecialKeySpec {
        aliases: &["space"],
        qt_code: 0x20,
        gpui_name: "space",
        gtk_name: "space",
        display: "Space",
    },
    SpecialKeySpec {
        aliases: &["escape", "esc"],
        qt_code: 0x0100_0000,
        gpui_name: "escape",
        gtk_name: "Escape",
        display: "Esc",
    },
    SpecialKeySpec {
        aliases: &["tab"],
        qt_code: 0x0100_0001,
        gpui_name: "tab",
        gtk_name: "Tab",
        display: "Tab",
    },
    SpecialKeySpec {
        aliases: &["backspace", "bs"],
        qt_code: 0x0100_0003,
        gpui_name: "backspace",
        gtk_name: "BackSpace",
        display: "Backspace",
    },
    SpecialKeySpec {
        aliases: &["return", "enter"],
        qt_code: 0x0100_0004,
        gpui_name: "enter",
        gtk_name: "Return",
        display: "Enter",
    },
    SpecialKeySpec {
        aliases: &["insert", "ins"],
        qt_code: 0x0100_0006,
        gpui_name: "insert",
        gtk_name: "Insert",
        display: "Insert",
    },
    SpecialKeySpec {
        aliases: &["delete", "del"],
        qt_code: 0x0100_0007,
        gpui_name: "delete",
        gtk_name: "Delete",
        display: "Delete",
    },
    SpecialKeySpec {
        aliases: &["home"],
        qt_code: 0x0100_0010,
        gpui_name: "home",
        gtk_name: "Home",
        display: "Home",
    },
    SpecialKeySpec {
        aliases: &["end"],
        qt_code: 0x0100_0011,
        gpui_name: "end",
        gtk_name: "End",
        display: "End",
    },
    SpecialKeySpec {
        aliases: &["left"],
        qt_code: 0x0100_0012,
        gpui_name: "left",
        gtk_name: "Left",
        display: "Left",
    },
    SpecialKeySpec {
        aliases: &["up"],
        qt_code: 0x0100_0013,
        gpui_name: "up",
        gtk_name: "Up",
        display: "Up",
    },
    SpecialKeySpec {
        aliases: &["right"],
        qt_code: 0x0100_0014,
        gpui_name: "right",
        gtk_name: "Right",
        display: "Right",
    },
    SpecialKeySpec {
        aliases: &["down"],
        qt_code: 0x0100_0015,
        gpui_name: "down",
        gtk_name: "Down",
        display: "Down",
    },
    SpecialKeySpec {
        aliases: &["pageup", "pgup", "page_up"],
        qt_code: 0x0100_0016,
        gpui_name: "pageup",
        gtk_name: "Page_Up",
        display: "PageUp",
    },
    SpecialKeySpec {
        aliases: &["pagedown", "pgdown", "page_down"],
        qt_code: 0x0100_0017,
        gpui_name: "pagedown",
        gtk_name: "Page_Down",
        display: "PageDown",
    },
];

struct KeyToken {
    qt_code: i32,
    gpui_name: String,
    gtk_name: String,
    display: String,
    shifted_char: Option<char>,
    is_shifted_symbol: bool,
}

fn find_symbol_by_char(ch: char) -> Option<&'static SymbolSpec> {
    SYMBOLS.iter().find(|s| s.ch == ch)
}

fn split_keybinding_tokens(spec: &str) -> Vec<&str> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if let Some(before_last) = trimmed.strip_suffix('+') {
        let before_last = before_last.trim_end();
        if before_last.is_empty() {
            return vec!["+"];
        }
        if let Some(prefix) = before_last.strip_suffix('+') {
            let mut tokens: Vec<&str> = prefix
                .split('+')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            tokens.push("+");
            return tokens;
        }
    }
    trimmed
        .split('+')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect()
}

pub fn parse_keybinding(spec: &str) -> Result<ParsedKey> {
    let mut qt_mods: i32 = 0;
    let mut gpui_parts: Vec<String> = Vec::new();
    let mut gtk_mods = String::new();
    let mut display_parts: Vec<String> = Vec::new();
    let mut main_key: Option<KeyToken> = None;

    for part in split_keybinding_tokens(spec) {
        match part.to_lowercase().as_str() {
            "alt" => {
                if (qt_mods & QT_ALT) == 0 {
                    qt_mods |= QT_ALT;
                    gpui_parts.push("alt".into());
                    gtk_mods.push_str("<Alt>");
                    display_parts.push("Alt".into());
                }
            }
            "shift" => {
                if (qt_mods & QT_SHIFT) == 0 {
                    qt_mods |= QT_SHIFT;
                    gpui_parts.push("shift".into());
                    gtk_mods.push_str("<Shift>");
                    display_parts.push("Shift".into());
                }
            }
            "ctrl" | "control" => {
                if (qt_mods & QT_CTRL) == 0 {
                    qt_mods |= QT_CTRL;
                    gpui_parts.push("ctrl".into());
                    gtk_mods.push_str("<Control>");
                    display_parts.push("Ctrl".into());
                }
            }
            "meta" | "super" | "win" | "cmd" => {
                if (qt_mods & QT_META) == 0 {
                    qt_mods |= QT_META;
                    gpui_parts.push("super".into());
                    gtk_mods.push_str("<Super>");
                    display_parts.push("Super".into());
                }
            }
            key => {
                main_key = Some(parse_key_token(key)?);
            }
        }
    }

    let Some(mut key) = main_key else {
        bail!("missing main key in '{spec}'");
    };

    // On XKB/Qt/GTK/GPUI, Shift is consumed for shifted punctuation and digit symbols
    // (e.g. Shift+; -> ':', Shift+. -> '>', Shift+1 -> '!').
    if (qt_mods & QT_SHIFT) != 0 {
        if let Some(shifted_ch) = key.shifted_char
            && let Some(sym) = find_symbol_by_char(shifted_ch)
        {
            qt_mods &= !QT_SHIFT;
            gpui_parts.retain(|p| p != "shift");
            gtk_mods = gtk_mods.replace("<Shift>", "");
            key.qt_code = sym.ch as i32;
            key.gpui_name = sym.ch.to_string();
            key.gtk_name = sym.gtk_name.to_string();
        } else if key.is_shifted_symbol {
            qt_mods &= !QT_SHIFT;
            gpui_parts.retain(|p| p != "shift");
            gtk_mods = gtk_mods.replace("<Shift>", "");
        }
    }

    gpui_parts.push(key.gpui_name);
    display_parts.push(key.display);

    Ok(ParsedKey {
        qt_key: qt_mods | key.qt_code,
        gpui_key: gpui_parts.join("-"),
        gtk_accel: format!("{gtk_mods}{}", key.gtk_name),
        display: display_parts.join("+"),
    })
}

fn parse_key_token(token: &str) -> Result<KeyToken> {
    if token.len() == 1 {
        let ch = token.chars().next().unwrap();
        if ch.is_ascii_alphabetic() {
            let upper = ch.to_ascii_uppercase();
            let lower = ch.to_ascii_lowercase();
            return Ok(KeyToken {
                qt_code: upper as i32,
                gpui_name: lower.to_string(),
                gtk_name: lower.to_string(),
                display: upper.to_string(),
                shifted_char: None,
                is_shifted_symbol: false,
            });
        }
        if let Some(sym) = find_symbol_by_char(ch) {
            let s = sym.ch.to_string();
            return Ok(KeyToken {
                qt_code: sym.ch as i32,
                gpui_name: s.clone(),
                gtk_name: sym.gtk_name.to_string(),
                display: s,
                shifted_char: sym.shifted,
                is_shifted_symbol: sym.is_shifted,
            });
        }
    }

    if let Some(sym) = SYMBOLS.iter().find(|s| s.aliases.contains(&token)) {
        let s = sym.ch.to_string();
        return Ok(KeyToken {
            qt_code: sym.ch as i32,
            gpui_name: s.clone(),
            gtk_name: sym.gtk_name.to_string(),
            display: s,
            shifted_char: sym.shifted,
            is_shifted_symbol: sym.is_shifted,
        });
    }

    if let Some(special) = SPECIAL_KEYS.iter().find(|k| k.aliases.contains(&token)) {
        return Ok(KeyToken {
            qt_code: special.qt_code,
            gpui_name: special.gpui_name.to_string(),
            gtk_name: special.gtk_name.to_string(),
            display: special.display.to_string(),
            shifted_char: None,
            is_shifted_symbol: false,
        });
    }

    if let Some(rest) = token.strip_prefix('f')
        && let Ok(num) = rest.parse::<i32>()
        && (1..=24).contains(&num)
    {
        return Ok(KeyToken {
            qt_code: 0x0100_002f + num,
            gpui_name: format!("f{num}"),
            gtk_name: format!("F{num}"),
            display: format!("F{num}"),
            shifted_char: None,
            is_shifted_symbol: false,
        });
    }

    bail!("unsupported key '{token}'")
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
            gpui::Keystroke::parse(&parsed.gpui_key).unwrap_or_else(|e| {
                panic!("gpui rejected '{}' for {spec}: {e:?}", parsed.gpui_key)
            });
        }
    }

    #[test]
    fn parses_shifted_symbols_digits_plus_and_special_keys() {
        let cases = [
            (
                "Alt+;",
                QT_ALT | (';' as i32),
                "alt-;",
                "<Alt>semicolon",
                "Alt+;",
            ),
            (
                "Alt+Shift+;",
                QT_ALT | (':' as i32),
                "alt-:",
                "<Alt>colon",
                "Alt+Shift+;",
            ),
            (
                "Alt+:",
                QT_ALT | (':' as i32),
                "alt-:",
                "<Alt>colon",
                "Alt+:",
            ),
            (
                "Alt+Shift+:",
                QT_ALT | (':' as i32),
                "alt-:",
                "<Alt>colon",
                "Alt+Shift+:",
            ),
            (
                "Alt+Shift+/",
                QT_ALT | ('?' as i32),
                "alt-?",
                "<Alt>question",
                "Alt+Shift+/",
            ),
            (
                "Alt+Shift+[",
                QT_ALT | ('{' as i32),
                "alt-{",
                "<Alt>braceleft",
                "Alt+Shift+[",
            ),
            (
                "Alt+Shift+]",
                QT_ALT | ('}' as i32),
                "alt-}",
                "<Alt>braceright",
                "Alt+Shift+]",
            ),
            (
                "Alt+Shift+\\",
                QT_ALT | ('|' as i32),
                "alt-|",
                "<Alt>bar",
                "Alt+Shift+\\",
            ),
            (
                "Alt+Shift+'",
                QT_ALT | ('"' as i32),
                "alt-\"",
                "<Alt>quotedbl",
                "Alt+Shift+'",
            ),
            (
                "Alt+Shift+`",
                QT_ALT | ('~' as i32),
                "alt-~",
                "<Alt>asciitilde",
                "Alt+Shift+`",
            ),
            (
                "Alt+-",
                QT_ALT | ('-' as i32),
                "alt--",
                "<Alt>minus",
                "Alt+-",
            ),
            (
                "Alt+Shift+-",
                QT_ALT | ('_' as i32),
                "alt-_",
                "<Alt>underscore",
                "Alt+Shift+-",
            ),
            (
                "Alt+=",
                QT_ALT | ('=' as i32),
                "alt-=",
                "<Alt>equal",
                "Alt+=",
            ),
            (
                "Alt+Shift+=",
                QT_ALT | ('+' as i32),
                "alt-+",
                "<Alt>plus",
                "Alt+Shift+=",
            ),
            (
                "Alt++",
                QT_ALT | ('+' as i32),
                "alt-+",
                "<Alt>plus",
                "Alt++",
            ),
            (
                "Alt+Plus",
                QT_ALT | ('+' as i32),
                "alt-+",
                "<Alt>plus",
                "Alt++",
            ),
            (
                "Alt+Shift+1",
                QT_ALT | ('!' as i32),
                "alt-!",
                "<Alt>exclam",
                "Alt+Shift+1",
            ),
            (
                "Alt+Shift+0",
                QT_ALT | (')' as i32),
                "alt-)",
                "<Alt>parenright",
                "Alt+Shift+0",
            ),
            (
                "Ctrl+Backspace",
                QT_CTRL | 0x0100_0003,
                "ctrl-backspace",
                "<Control>BackSpace",
                "Ctrl+Backspace",
            ),
            (
                "Ctrl+PageUp",
                QT_CTRL | 0x0100_0016,
                "ctrl-pageup",
                "<Control>Page_Up",
                "Ctrl+PageUp",
            ),
            (
                "Ctrl+F24",
                QT_CTRL | (0x0100_002f + 24),
                "ctrl-f24",
                "<Control>F24",
                "Ctrl+F24",
            ),
        ];

        for (spec, qt, gpui, gtk, disp) in cases {
            let parsed =
                parse_keybinding(spec).unwrap_or_else(|e| panic!("failed to parse '{spec}': {e}"));
            assert_eq!(parsed.qt_key, qt, "qt_key for {spec}");
            assert_eq!(parsed.gpui_key, gpui, "gpui for {spec}");
            assert_eq!(parsed.gtk_accel, gtk, "gtk for {spec}");
            assert_eq!(parsed.display, disp, "display for {spec}");
            gpui::Keystroke::parse(&parsed.gpui_key).unwrap_or_else(|e| {
                panic!("gpui rejected '{}' for {spec}: {e:?}", parsed.gpui_key)
            });
        }

        // Every symbol in the table must roundtrip through parse_keybinding and GPUI.
        for sym in SYMBOLS {
            let spec = if sym.ch == '+' {
                "Alt++".to_string()
            } else {
                format!("Alt+{}", sym.ch)
            };
            let parsed = parse_keybinding(&spec).expect("symbol spec must parse");
            gpui::Keystroke::parse(&parsed.gpui_key).unwrap_or_else(|e| {
                panic!("gpui rejected '{}' for {spec}: {e:?}", parsed.gpui_key)
            });
        }
    }

    #[test]
    fn rejects_invalid_keybinding_specs() {
        assert!(parse_keybinding("").is_err());
        assert!(parse_keybinding("Alt+").is_err());
        assert!(parse_keybinding("Alt+Shift").is_err());
        assert!(parse_keybinding("Alt+NotAKey").is_err());
        assert!(parse_keybinding("Alt+F25").is_err());
    }

    #[test]
    fn builtin_themes_have_visible_border_alpha() {
        for palette in [ThemePalette::gruvbox(), ThemePalette::midnight()] {
            let alpha = (palette.border & 0xff) as u8;
            assert!(
                alpha >= 0x30,
                "expected visible border alpha (>= 0x30), got 0x{alpha:02x}"
            );
        }
    }
}
