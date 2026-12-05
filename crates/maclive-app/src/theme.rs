use gpui::{
    Background, BoxShadow, Rgba, linear_color_stop, linear_gradient, point, px, rgb, rgba,
};

/// Crisp opaque macOS dark cinema design tokens (zero wallpaper bleed-through).
pub const BG_CINEMA: fn() -> Rgba = || rgb(0x000000);
pub const BG_LAUNCHER_LEFT: fn() -> Rgba = || rgb(0x18191f);
pub const BG_LAUNCHER_RIGHT: fn() -> Rgba = || rgb(0x111216);
pub const BG_POPOVER: fn() -> Rgba = || rgb(0x1c1d23);
pub const BG_MODAL: fn() -> Rgba = || rgb(0x17181d);
pub const BG_INPUT: fn() -> Rgba = || rgb(0x23242b);

pub const BORDER_HAIRLINE: fn() -> Rgba = || rgb(0x25272f);
pub const BORDER_ELEVATED: fn() -> Rgba = || rgb(0x333642);
pub const BORDER_FOCUS: fn() -> Rgba = || rgb(0x3ea6ff);

pub const SURFACE_HOVER: fn() -> Rgba = || rgb(0x23252d);
pub const SURFACE_ACTIVE: fn() -> Rgba = || rgb(0x2d303a);
pub const SLIDER_TRACK: fn() -> Rgba = || rgb(0x4b4e59);
pub const SLIDER_FILL: fn() -> Rgba = || rgb(0xffffff);

pub const TEXT_PRIMARY: fn() -> Rgba = || rgba(0xfffffff2);
pub const TEXT_SECONDARY: fn() -> Rgba = || rgba(0xffffff96);
pub const TEXT_TERTIARY: fn() -> Rgba = || rgba(0xffffff5c);

pub const ACCENT_BLUE: fn() -> Rgba = || rgb(0x3ea6ff);
pub const LIVE_GREEN: fn() -> Rgba = || rgb(0x30d158);
pub const OFFLINE_DOT: fn() -> Rgba = || rgb(0x525560);
pub const REC_RED: fn() -> Rgba = || rgb(0xff453a);

/// Deep cinema bottom-to-top vignette behind timeline + controls.
pub fn bottom_vignette() -> Background {
    linear_gradient(
        0.0,
        linear_color_stop(rgba(0x000000d9), 0.0),
        linear_color_stop(rgba(0x00000000), 1.0),
    )
}

/// Luminous horizontal timeline fill gradient.
pub fn timeline_fill() -> Background {
    linear_gradient(
        90.0,
        linear_color_stop(rgba(0x64b5f6f0), 0.0),
        linear_color_stop(rgba(0xffffffe8), 1.0),
    )
}

/// Glossy deep-indigo squircle gradient for the MacLive Launcher hero icon.
pub fn app_icon_bg() -> Background {
    linear_gradient(
        145.0,
        linear_color_stop(rgb(0x1a2c5b), 0.0),
        linear_color_stop(rgb(0x090e1f), 1.0),
    )
}

/// Feathered left half of Khua-style luminous indeterminate loading bar.
pub fn loading_sweep_left() -> Background {
    linear_gradient(
        90.0,
        linear_color_stop(rgba(0xffffff00), 0.0),
        linear_color_stop(rgba(0xfffffff8), 1.0),
    )
}

/// Feathered right half of Khua-style luminous indeterminate loading bar.
pub fn loading_sweep_right() -> Background {
    linear_gradient(
        90.0,
        linear_color_stop(rgba(0xfffffff8), 0.0),
        linear_color_stop(rgba(0xffffff00), 1.0),
    )
}

/// Clean elevation shadow for opaque popovers & modals.
pub fn shadow_popover() -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: rgba(0x00000088).into(),
            offset: point(px(0.0), px(12.0)),
            blur_radius: px(28.0),
            spread_radius: px(-2.0),
        },
        BoxShadow {
            color: rgba(0x00000044).into(),
            offset: point(px(0.0), px(2.0)),
            blur_radius: px(6.0),
            spread_radius: px(0.0),
        },
    ]
}

/// Smooth exponential ease toward a target value (`speed` in 1/s).
pub fn ease_toward(current: f32, target: f32, dt: f32, speed: f32) -> f32 {
    let diff = target - current;
    if diff.abs() < 0.004 {
        return target;
    }
    let alpha = 1.0 - (-dt.clamp(0.0, 0.05) * speed).exp();
    (current + diff * alpha).clamp(0.0, 1.0)
}

pub fn short_stream_label(full_label: &str) -> String {
    let trimmed = full_label.trim();
    if let Some((head, _)) = trimmed.split_once('·') {
        let h = head.trim();
        if !h.is_empty() {
            return h.to_string();
        }
    }
    if let Some((head, _)) = trimmed.split_once('(') {
        let h = head.trim();
        if !h.is_empty() {
            return h.to_string();
        }
    }
    trimmed.chars().take(12).collect()
}

pub fn format_duration(secs: f64) -> String {
    let total = secs.max(0.0).floor() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}
