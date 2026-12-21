pub mod assets;
pub mod config;
pub mod hooks;
mod platform_window;
pub mod view;

pub use config::{
    AppConfig, ParsedKey, ResolvedKeybindings, ThemePalette, config_path, load_config,
    load_config_with_warnings, parse_keybinding,
};
pub use hooks::{OverlayCommand, OverlayController};
pub use view::{run_prewarmed_overlay_daemon, run_standalone_overlay};
