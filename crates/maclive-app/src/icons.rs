use gpui::{AssetSource, Result, SharedString, Styled, Svg, px, svg};
use std::borrow::Cow;

/// Embedded SF-Symbols-inspired vector icons for MacLive.
///
/// GPUI's `SvgRenderer` extracts the rasterized alpha mask at 2x scale and tints
/// it with the element's `text_color(...)`, so every icon uses pure `#000000`
/// strokes/fills on a crisp 24x24 viewBox with zero external asset files needed.
pub struct MacLiveAssets;

pub const ICON_SIDEBAR: &str = "icons/sidebar.svg";
pub const ICON_CHAT: &str = "icons/chat.svg";
pub const ICON_PLAY: &str = "icons/play.svg";
pub const ICON_PAUSE: &str = "icons/pause.svg";
pub const ICON_VOLUME_HIGH: &str = "icons/volume-high.svg";
pub const ICON_VOLUME_LOW: &str = "icons/volume-low.svg";
pub const ICON_VOLUME_MUTE: &str = "icons/volume-mute.svg";
pub const ICON_DANMAKU: &str = "icons/danmaku.svg";
pub const ICON_STAR: &str = "icons/star.svg";
pub const ICON_STAR_FILL: &str = "icons/star-fill.svg";
pub const ICON_MORE: &str = "icons/more.svg";
pub const ICON_SEARCH: &str = "icons/search.svg";
pub const ICON_SETTINGS: &str = "icons/settings.svg";
pub const ICON_REFRESH: &str = "icons/refresh.svg";
pub const ICON_SPINNER: &str = "icons/spinner.svg";
pub const ICON_CHEVRON_DOWN: &str = "icons/chevron-down.svg";
pub const ICON_CHECK: &str = "icons/check.svg";
pub const ICON_PIN: &str = "icons/pin.svg";
pub const ICON_THUMB_PIN: &str = "icons/thumb-pin.svg";
pub const ICON_THUMB_PIN_OUTLINE: &str = "icons/thumb-pin-outline.svg";
pub const ICON_RECORD: &str = "icons/record.svg";
pub const ICON_GRID: &str = "icons/grid.svg";
pub const ICON_POPOUT: &str = "icons/popout.svg";
pub const ICON_EXTERNAL: &str = "icons/external.svg";
pub const ICON_CLOSE: &str = "icons/close.svg";
pub const ICON_REWIND_5: &str = "icons/rewind-5.svg";
pub const ICON_FORWARD_5: &str = "icons/forward-5.svg";
pub const ICON_FULLSCREEN: &str = "icons/fullscreen.svg";
pub const ICON_SPARKLES: &str = "icons/sparkles.svg";
pub const ICON_APP_LOGO: &str = "icons/app-logo.svg";

pub fn icon(path: &'static str, size_px: f32) -> Svg {
    svg().path(path).size(px(size_px)).flex_shrink_0()
}

const ICONS: &[(&str, &str)] = &[
    (
        ICON_SIDEBAR,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="16" rx="3"/><line x1="9" y1="4" x2="9" y2="20"/><line x1="5.7" y1="8.5" x2="6.3" y2="8.5"/><line x1="5.7" y1="12" x2="6.3" y2="12"/></svg>"##,
    ),
    (
        ICON_CHAT,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M21 11.5a8.38 8.38 0 0 1-.9 3.8 8.5 8.5 0 0 1-7.6 4.7 8.38 8.38 0 0 1-3.8-.9L3 21l1.9-5.7a8.38 8.38 0 0 1-.9-3.8 8.5 8.5 0 0 1 4.7-7.6 8.38 8.38 0 0 1 3.8-.9h.5a8.48 8.48 0 0 1 8 8v.5z"/></svg>"##,
    ),
    (
        ICON_PLAY,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000"><path d="M7.5 5.65c0-1.15 1.24-1.87 2.24-1.3l10.2 5.85c1 .57 1 2.03 0 2.6l-10.2 5.85c-1 .57-2.24-.15-2.24-1.3V5.65z"/></svg>"##,
    ),
    (
        ICON_PAUSE,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000"><rect x="6" y="4.5" width="4.2" height="15" rx="1.6"/><rect x="13.8" y="4.5" width="4.2" height="15" rx="1.6"/></svg>"##,
    ),
    (
        ICON_VOLUME_HIGH,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><polygon points="11 5.5 6.2 9.2 3 9.2 3 14.8 6.2 14.8 11 18.5 11 5.5" fill="#000000" stroke="none"/><path d="M15.2 8.8a4.6 4.6 0 0 1 0 6.4"/><path d="M18.4 5.8a8.8 8.8 0 0 1 0 12.4"/></svg>"##,
    ),
    (
        ICON_VOLUME_LOW,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><polygon points="11 5.5 6.2 9.2 3 9.2 3 14.8 6.2 14.8 11 18.5 11 5.5" fill="#000000" stroke="none"/><path d="M15.2 8.8a4.6 4.6 0 0 1 0 6.4"/></svg>"##,
    ),
    (
        ICON_VOLUME_MUTE,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.85" stroke-linecap="round" stroke-linejoin="round"><polygon points="11 5.5 6.2 9.2 3 9.2 3 14.8 6.2 14.8 11 18.5 11 5.5" fill="#000000" stroke="none"/><line x1="21" y1="9" x2="15" y2="15"/><line x1="15" y1="9" x2="21" y2="15"/></svg>"##,
    ),
    (
        ICON_DANMAKU,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="2.5" y="4.5" width="19" height="15" rx="3"/><line x1="6.5" y1="9.5" x2="12.5" y2="9.5"/><line x1="15.5" y1="9.5" x2="17.5" y2="9.5"/><line x1="6.5" y1="14.5" x2="8.5" y2="14.5"/><line x1="11.5" y1="14.5" x2="17.5" y2="14.5"/></svg>"##,
    ),
    (
        ICON_STAR,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><polygon points="12 3.2 14.78 8.84 21 9.75 16.5 14.13 17.56 20.32 12 17.4 6.44 20.32 7.5 14.13 3 9.75 9.22 8.84 12 3.2"/></svg>"##,
    ),
    (
        ICON_STAR_FILL,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000"><polygon points="12 2.8 14.9 8.68 21.4 9.62 16.7 14.2 17.81 20.68 12 17.62 6.19 20.68 7.3 14.2 2.6 9.62 9.1 8.68 12 2.8"/></svg>"##,
    ),
    (
        ICON_MORE,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000"><circle cx="5.5" cy="12" r="1.75"/><circle cx="12" cy="12" r="1.75"/><circle cx="18.5" cy="12" r="1.75"/></svg>"##,
    ),
    (
        ICON_SEARCH,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><circle cx="10.8" cy="10.8" r="6.8"/><line x1="20" y1="20" x2="15.8" y2="15.8"/></svg>"##,
    ),
    (
        ICON_SETTINGS,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><line x1="4" y1="7" x2="20" y2="7"/><circle cx="9" cy="7" r="2.2" fill="#000000"/><line x1="4" y1="12" x2="20" y2="12"/><circle cx="15.5" cy="12" r="2.2" fill="#000000"/><line x1="4" y1="17" x2="20" y2="17"/><circle cx="11" cy="17" r="2.2" fill="#000000"/></svg>"##,
    ),
    (
        ICON_REFRESH,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M20 11a8.1 8.1 0 0 0-15.5-2M4 5v4h4"/><path d="M4 13a8.1 8.1 0 0 0 15.5 2M20 19v-4h-4"/></svg>"##,
    ),
    (
        ICON_SPINNER,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="2.1" stroke-linecap="round"><path d="M21 12a9 9 0 1 1-6.219-8.56"/></svg>"##,
    ),
    (
        ICON_CHEVRON_DOWN,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"><polyline points="6.5 9.5 12 15 17.5 9.5"/></svg>"##,
    ),
    (
        ICON_CHECK,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="2.3" stroke-linecap="round" stroke-linejoin="round"><polyline points="5 12.5 9.8 17.3 19.2 7.5"/></svg>"##,
    ),
    (
        ICON_PIN,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4.5" width="18" height="15" rx="2.8"/><rect x="11.5" y="11" width="7" height="5.5" rx="1.2" fill="#000000" stroke="none"/></svg>"##,
    ),
    (
        ICON_THUMB_PIN,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000" stroke="#000000" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M15.2 3.8l5 5-1.5 1.5-1.6-.4-3.7 3.7.7 3.2-1.4 1.4-3.2-3.2-5 5-.7-.7 5-5-3.2-3.2 1.4-1.4 3.2.7 3.7-3.7-.4-1.6 1.7-1.3z"/></svg>"##,
    ),
    (
        ICON_THUMB_PIN_OUTLINE,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M15.2 3.8l5 5-1.5 1.5-1.6-.4-3.7 3.7.7 3.2-1.4 1.4-3.2-3.2-5 5"/><path d="M9.5 14.5L6.3 11.3l1.4-1.4 3.2.7 3.7-3.7-.4-1.6 1.5-1.5"/></svg>"##,
    ),
    (
        ICON_RECORD,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.8"><circle cx="12" cy="12" r="8.5"/><circle cx="12" cy="12" r="4.2" fill="#000000" stroke="none"/></svg>"##,
    ),
    (
        ICON_GRID,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3.5" y="3.5" width="7" height="7" rx="1.8"/><rect x="13.5" y="3.5" width="7" height="7" rx="1.8"/><rect x="3.5" y="13.5" width="7" height="7" rx="1.8"/><rect x="13.5" y="13.5" width="7" height="7" rx="1.8"/></svg>"##,
    ),
    (
        ICON_POPOUT,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M18 13.5v4.7a2.3 2.3 0 0 1-2.3 2.3H5.8a2.3 2.3 0 0 1-2.3-2.3V8.3A2.3 2.3 0 0 1 5.8 6h4.7"/><polyline points="14.5 3.5 20.5 3.5 20.5 9.5"/><line x1="10.5" y1="13.5" x2="20.2" y2="3.8"/></svg>"##,
    ),
    (
        ICON_EXTERNAL,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><polygon points="10.2 8.4 16.2 12 10.2 15.6 10.2 8.4" fill="#000000" stroke="none"/></svg>"##,
    ),
    (
        ICON_CLOSE,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="2" stroke-linecap="round"><line x1="6.5" y1="6.5" x2="17.5" y2="17.5"/><line x1="17.5" y1="6.5" x2="6.5" y2="17.5"/></svg>"##,
    ),
    (
        ICON_REWIND_5,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M12 5a7.5 7.5 0 1 1-6.5 3.8"/><polyline points="12 2.2 8.8 5 12 7.8"/><path d="M14.2 10.2h-3.6l-.4 2.8a2.3 2.3 0 0 1 1.6-.6c1.3 0 2.3.9 2.3 2.1s-1 2.2-2.4 2.2c-1 0-1.9-.5-2.2-1.3" stroke-width="1.65"/></svg>"##,
    ),
    (
        ICON_FORWARD_5,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round"><path d="M12 5a7.5 7.5 0 1 0 6.5 3.8"/><polyline points="12 2.2 15.2 5 12 7.8"/><path d="M14.2 10.2h-3.6l-.4 2.8a2.3 2.3 0 0 1 1.6-.6c1.3 0 2.3.9 2.3 2.1s-1 2.2-2.4 2.2c-1 0-1.9-.5-2.2-1.3" stroke-width="1.65"/></svg>"##,
    ),
    (
        ICON_FULLSCREEN,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="1.85" stroke-linecap="round" stroke-linejoin="round"><polyline points="14.5 4.5 19.5 4.5 19.5 9.5"/><line x1="13.8" y1="10.2" x2="19.3" y2="4.7"/><polyline points="9.5 19.5 4.5 19.5 4.5 14.5"/><line x1="10.2" y1="13.8" x2="4.7" y2="19.3"/></svg>"##,
    ),
    (
        ICON_SPARKLES,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000"><path d="M12 2.6l1.85 5.55L19.4 10l-5.55 1.85L12 17.4l-1.85-5.55L4.6 10l5.55-1.85L12 2.6z"/><path d="M18.6 14.4l.85 2.25 2.25.85-2.25.85-.85 2.25-.85-2.25-2.25-.85 2.25-.85.85-2.25z"/></svg>"##,
    ),
    (
        ICON_APP_LOGO,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="#000000"><path d="M6.2 4.6c0-1.05 1.15-1.7 2.06-1.15l11.2 6.8c.88.53.88 1.82 0 2.35l-11.2 6.8c-.91.55-2.06-.1-2.06-1.15V4.6z" opacity="0.95"/><path d="M3.2 8.2a.9.9 0 0 1 .9.9v5.8a.9.9 0 1 1-1.8 0V9.1a.9.9 0 0 1 .9-.9z" opacity="0.65"/></svg>"##,
    ),
];

impl AssetSource for MacLiveAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        for &(key, data) in ICONS {
            if key == path {
                return Ok(Some(Cow::Borrowed(data.as_bytes())));
            }
        }
        Ok(None)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .filter(|(k, _)| k.starts_with(path))
            .map(|(k, _)| SharedString::from(*k))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_embedded_svg_icons_load_cleanly() {
        let assets = MacLiveAssets;
        let listed = assets.list("icons/").expect("list failed");
        assert_eq!(listed.len(), ICONS.len());

        for &(path, _) in ICONS {
            let bytes = assets
                .load(path)
                .expect("asset load failed")
                .expect("missing icon");
            let text = std::str::from_utf8(&bytes).expect("icon must be utf8");
            assert!(
                text.starts_with("<svg ") && text.ends_with("</svg>"),
                "malformed SVG wrapper for {path}"
            );
            assert!(
                text.contains("#000000"),
                "SVG {path} must use opaque #000000 for GPUI alpha-mask tinting"
            );
        }
    }
}
