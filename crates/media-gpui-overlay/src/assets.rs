use std::borrow::Cow;

use gpui::{AssetSource, Result, SharedString};

pub const ICON_APP: &str = "icons/media-overlay.svg";
pub const ICON_PLAY: &str = "icons/play.svg";
pub const ICON_PAUSE: &str = "icons/pause.svg";
pub const ICON_STOP: &str = "icons/stop.svg";
pub const ICON_ACTIVE: &str = "icons/active.svg";

pub const APP_ICON_SVG: &[u8] = include_bytes!("../../../assets/media-overlay.svg");
pub const TRAY_ICON_SVG: &[u8] = include_bytes!("../../../assets/media-overlay-symbolic.svg");
const PLAY_ICON_SVG: &[u8] = include_bytes!("../../../assets/icons/play.svg");
const PAUSE_ICON_SVG: &[u8] = include_bytes!("../../../assets/icons/pause.svg");
const STOP_ICON_SVG: &[u8] = include_bytes!("../../../assets/icons/stop.svg");
const ACTIVE_ICON_SVG: &[u8] = include_bytes!("../../../assets/icons/active.svg");

const ALL_ASSETS: &[(&str, &[u8])] = &[
    (ICON_APP, APP_ICON_SVG),
    (ICON_PLAY, PLAY_ICON_SVG),
    (ICON_PAUSE, PAUSE_ICON_SVG),
    (ICON_STOP, STOP_ICON_SVG),
    (ICON_ACTIVE, ACTIVE_ICON_SVG),
];

pub struct EmbeddedAssets;

impl AssetSource for EmbeddedAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(ALL_ASSETS
            .iter()
            .find(|(p, _)| *p == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(ALL_ASSETS
            .iter()
            .filter(|(p, _)| p.starts_with(path))
            .map(|(p, _)| SharedString::from(*p))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_svg_assets_load_and_are_valid_svg() {
        let assets = EmbeddedAssets;
        for path in [ICON_APP, ICON_PLAY, ICON_PAUSE, ICON_STOP, ICON_ACTIVE] {
            let bytes = assets
                .load(path)
                .expect("asset load should succeed")
                .unwrap_or_else(|| panic!("missing embedded asset: {path}"));
            let text = std::str::from_utf8(&bytes).expect("SVG must be valid UTF-8");
            assert!(text.contains("<svg"), "{path} must contain <svg");
            assert!(text.contains("</svg>"), "{path} must contain </svg>");
        }
        assert!(assets.load("icons/nonexistent.svg").unwrap().is_none());
        assert_eq!(assets.list("icons/").unwrap().len(), 5);
    }
}
