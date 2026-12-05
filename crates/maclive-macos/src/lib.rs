use anyhow::{Result, anyhow};
use core_foundation::base::TCFType;
use core_foundation::boolean::CFBoolean;
use core_foundation::dictionary::CFMutableDictionary;
use core_foundation::string::CFString;
use core_video::pixel_buffer::{
    CVPixelBuffer, CVPixelBufferRef, kCVPixelBufferIOSurfacePropertiesKey,
    kCVPixelBufferMetalCompatibilityKey, kCVPixelFormatType_32BGRA,
    kCVPixelFormatType_420YpCbCr8BiPlanarFullRange,
};
use std::ffi::c_void;

#[link(name = "CoreVideo", kind = "framework")]
unsafe extern "C" {
    fn CVPixelBufferGetIOSurface(pixel_buffer: CVPixelBufferRef) -> *mut c_void;
}

/// Returns the backing `IOSurfaceRef` for an IOSurface-backed `CVPixelBuffer`.
pub fn pixel_buffer_iosurface(pb: &CVPixelBuffer) -> *mut c_void {
    unsafe { CVPixelBufferGetIOSurface(pb.as_concrete_TypeRef()) }
}
use objc2::rc::Retained;
use objc2_app_kit::{
    NSApplication, NSFloatingWindowLevel, NSMenu, NSMenuItem, NSNormalWindowLevel, NSStatusBar,
    NSStatusItem, NSVariableStatusItemLength, NSWindowCollectionBehavior, NSWindowTitleVisibility,
};
use objc2_foundation::{MainThreadMarker, NSSize, NSString};
use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;
use tracing::{debug, warn};

fn credentials_file_path() -> PathBuf {
    dirs::data_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join(".maclive")))
        .unwrap_or_else(|| PathBuf::from("/tmp/maclive"))
        .join("MacLive")
        .join("credentials.json")
}

fn read_credentials_map() -> HashMap<String, String> {
    let path = credentials_file_path();
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return HashMap::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn write_credentials_map(map: &HashMap<String, String>) -> Result<()> {
    let path = credentials_file_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let raw = serde_json::to_string_pretty(map)?;
    std::fs::write(&path, raw)?;
    // Restrict permissions to owner read/write only (0600)
    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    Ok(())
}

/// Allocates an IOSurface-backed BGRA CVPixelBuffer.
pub fn create_bgra_pixel_buffer(width: usize, height: usize) -> Result<CVPixelBuffer> {
    create_iosurface_pixel_buffer(kCVPixelFormatType_32BGRA, width, height)
}

/// Allocates an IOSurface-backed NV12 full-range (`420f`) CVPixelBuffer,
/// which is the exact format expected by GPUI's macOS Metal `surface()` compositor.
pub fn create_nv12_full_range_pixel_buffer(width: usize, height: usize) -> Result<CVPixelBuffer> {
    let w = (width & !1).max(2);
    let h = (height & !1).max(2);
    create_iosurface_pixel_buffer(kCVPixelFormatType_420YpCbCr8BiPlanarFullRange, w, h)
}

fn create_iosurface_pixel_buffer(
    pixel_format: u32,
    width: usize,
    height: usize,
) -> Result<CVPixelBuffer> {
    let mut attrs = CFMutableDictionary::new();
    let io_surface_props = CFMutableDictionary::<CFString, CFBoolean>::new();
    unsafe {
        attrs.set(
            CFString::wrap_under_get_rule(kCVPixelBufferIOSurfacePropertiesKey),
            io_surface_props.as_CFType(),
        );
        attrs.set(
            CFString::wrap_under_get_rule(kCVPixelBufferMetalCompatibilityKey),
            CFBoolean::true_value().as_CFType(),
        );
    }

    CVPixelBuffer::new(pixel_format, width, height, Some(&attrs.to_immutable()))
        .map_err(|status| anyhow!("CVPixelBufferCreate failed with OSStatus {status}"))
}

/// Locks the active key window's resize behavior strictly to the given aspect ratio (e.g. 16:9).
pub fn lock_key_window_aspect_ratio(width: f64, height: f64) {
    let Some(mtm) = MainThreadMarker::new() else {
        warn!("lock_key_window_aspect_ratio must be called on the main thread");
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let Some(win) = app.keyWindow() else {
        return;
    };
    if width > 0.0 && height > 0.0 {
        win.setContentAspectRatio(NSSize::new(width, height));
    }
}

/// Syncs the native macOS `NSWindow` title & title visibility for fullscreen mode.
/// - In native Fullscreen: sets `NSWindowTitleVisibility::Visible` so macOS displays
///   the room title right next to the traffic lights in the top-edge hover titlebar.
/// - In Windowed mode: keeps `NSWindowTitleVisibility::Hidden` so the custom
///   semi-transparent in-canvas header renders cleanly without duplication.
pub fn configure_key_window_title_for_fullscreen(is_fullscreen: bool, title: &str) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let Some(win) = app.keyWindow() else {
        return;
    };
    win.setTitle(&NSString::from_str(title));
    if is_fullscreen {
        win.setTitlebarAppearsTransparent(false);
        win.setTitleVisibility(NSWindowTitleVisibility::Visible);
    } else {
        win.setTitlebarAppearsTransparent(true);
        win.setTitleVisibility(NSWindowTitleVisibility::Hidden);
    }
}

/// Toggles macOS Always-on-Top + Cross-Space Floating PiP behavior on the active key window.
/// When `lock_aspect_16_9` is true, window resize smoothly locks to 16:9 aspect ratio.
pub fn set_key_window_floating(floating: bool, lock_aspect_16_9: bool) {
    let Some(mtm) = MainThreadMarker::new() else {
        warn!("set_key_window_floating must be called on the main thread");
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let Some(win) = app.keyWindow() else {
        return;
    };

    if floating {
        win.setLevel(NSFloatingWindowLevel);
        win.setCollectionBehavior(
            NSWindowCollectionBehavior::CanJoinAllSpaces
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        if lock_aspect_16_9 {
            win.setContentAspectRatio(NSSize::new(16.0, 9.0));
        }
    } else {
        win.setLevel(NSNormalWindowLevel);
        win.setCollectionBehavior(NSWindowCollectionBehavior::Default);
        win.setContentAspectRatio(NSSize::new(0.0, 0.0));
    }
}

/// Native macOS Menu Bar status item (`NSStatusItem`) showing live count and dropdown summary.
pub struct MenuBarController {
    item: Retained<NSStatusItem>,
}

impl MenuBarController {
    pub fn new() -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let bar = NSStatusBar::systemStatusBar();
        let item = bar.statusItemWithLength(NSVariableStatusItemLength);
        if let Some(btn) = item.button(mtm) {
            btn.setTitle(&NSString::from_str("MacLive"));
        }
        Some(Self { item })
    }

    pub fn update_live_summary(&self, live_entries: &[(String, String)]) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        if let Some(btn) = self.item.button(mtm) {
            let title = if live_entries.is_empty() {
                "MacLive".to_string()
            } else {
                format!("● MacLive ({})", live_entries.len())
            };
            btn.setTitle(&NSString::from_str(&title));
        }

        let menu = NSMenu::new(mtm);
        let header_title = if live_entries.is_empty() {
            "暂无正在直播的关注主播".to_string()
        } else {
            format!("正在直播 ({})", live_entries.len())
        };
        unsafe {
            let header = NSMenuItem::initWithTitle_action_keyEquivalent(
                mtm.alloc(),
                &NSString::from_str(&header_title),
                None,
                &NSString::from_str(""),
            );
            header.setEnabled(false);
            menu.addItem(&header);
            menu.addItem(&NSMenuItem::separatorItem(mtm));

            for (anchor, title) in live_entries.iter().take(12) {
                let label = format!("● {anchor} — {title}");
                let entry = NSMenuItem::initWithTitle_action_keyEquivalent(
                    mtm.alloc(),
                    &NSString::from_str(&label),
                    None,
                    &NSString::from_str(""),
                );
                menu.addItem(&entry);
            }
        }
        self.item.setMenu(Some(&menu));
    }
}

/// Sends a native macOS Notification Center banner (works in both dev runs and `.app` bundles).
pub fn send_live_notification(title: &str, subtitle: &str, body: &str) {
    let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', " ");
    let script = format!(
        "display notification \"{}\" with title \"{}\" subtitle \"{}\"",
        esc(body),
        esc(title),
        esc(subtitle)
    );
    let _ = Command::new("/usr/bin/osascript")
        .arg("-e")
        .arg(script)
        .spawn();
}

/// Saves a domain cookie in an owner-only (0600) local credentials file.
/// Avoids macOS Login Keychain password prompts on ad-hoc / dev rebuilds.
pub fn save_cookie(domain: &str, cookie: &str) -> Result<()> {
    let mut map = read_credentials_map();
    map.insert(domain.to_string(), cookie.to_string());
    write_credentials_map(&map)
}

/// Loads a domain cookie from the local credentials store (zero OS prompts).
pub fn load_cookie(domain: &str) -> Option<String> {
    read_credentials_map()
        .get(domain)
        .cloned()
        .filter(|s| !s.trim().is_empty())
}

/// Deletes a stored domain cookie from the local credentials store.
pub fn delete_cookie(domain: &str) -> Result<()> {
    let mut map = read_credentials_map();
    if map.remove(domain).is_some() {
        write_credentials_map(&map)?;
    }
    Ok(())
}

/// Detects the active macOS system proxy (HTTP/HTTPS/SOCKS5) via `scutil --proxy`.
pub fn detect_system_proxy() -> Option<String> {
    for env_key in [
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "HTTP_PROXY",
        "http_proxy",
    ] {
        if let Ok(val) = std::env::var(env_key) {
            if !val.trim().is_empty() {
                return Some(val);
            }
        }
    }

    let output = match Command::new("/usr/sbin/scutil").arg("--proxy").output() {
        Ok(o) if o.status.success() => o,
        Ok(_) => return None,
        Err(e) => {
            warn!(error = %e, "scutil --proxy failed");
            return None;
        }
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_scutil_proxy(&stdout)
}

fn normalize_proxy_host(host: &str) -> &str {
    match host.trim() {
        "0.0.0.0" | "::" | "[::]" => "127.0.0.1",
        other => other,
    }
}

/// Reveals a file or directory in macOS Finder (creating the directory first if requested).
pub fn open_folder_in_finder(path: &std::path::Path) -> Result<()> {
    let _ = std::fs::create_dir_all(path);
    Command::new("/usr/bin/open").arg(path).spawn()?;
    Ok(())
}

fn parse_scutil_proxy(text: &str) -> Option<String> {
    let mut http_enable = false;
    let mut http_host = String::new();
    let mut http_port = String::new();
    let mut https_enable = false;
    let mut https_host = String::new();
    let mut https_port = String::new();
    let mut socks_enable = false;
    let mut socks_host = String::new();
    let mut socks_port = String::new();

    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        match key {
            "HTTPEnable" => http_enable = val == "1",
            "HTTPProxy" => http_host = val.to_string(),
            "HTTPPort" => http_port = val.to_string(),
            "HTTPSEnable" => https_enable = val == "1",
            "HTTPSProxy" => https_host = val.to_string(),
            "HTTPSPort" => https_port = val.to_string(),
            "SOCKSEnable" => socks_enable = val == "1",
            "SOCKSProxy" => socks_host = val.to_string(),
            "SOCKSPort" => socks_port = val.to_string(),
            _ => {}
        }
    }

    let picked = if https_enable && !https_host.is_empty() && !https_port.is_empty() {
        Some(format!("http://{}:{https_port}", normalize_proxy_host(&https_host)))
    } else if http_enable && !http_host.is_empty() && !http_port.is_empty() {
        Some(format!("http://{}:{http_port}", normalize_proxy_host(&http_host)))
    } else if socks_enable && !socks_host.is_empty() && !socks_port.is_empty() {
        Some(format!(
            "socks5h://{}:{socks_port}",
            normalize_proxy_host(&socks_host)
        ))
    } else {
        None
    };

    if let Some(ref p) = picked {
        debug!(proxy = %p, "detected macOS system proxy");
    }
    picked
}

/// Escape hatch: launch a stream URL (typically local StreamProxy URL) in external IINA.app.
pub fn open_in_iina(url: &str) -> Result<()> {
    let status = Command::new("open")
        .arg("-a")
        .arg("IINA")
        .arg(url)
        .status()?;
    if !status.success() {
        return Err(anyhow!("failed to launch IINA (exit: {status})"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_scutil_http_and_socks_proxies() {
        let sample = r#"
<dictionary> {
  HTTPEnable : 1
  HTTPPort : 6152
  HTTPProxy : 127.0.0.1
  HTTPSEnable : 1
  HTTPSPort : 6152
  HTTPSProxy : 127.0.0.1
  SOCKSEnable : 1
  SOCKSPort : 6153
  SOCKSProxy : 127.0.0.1
}
"#;
        assert_eq!(
            parse_scutil_proxy(sample),
            Some("http://127.0.0.1:6152".into())
        );

        let socks_only = "SOCKSEnable : 1\nSOCKSProxy : 127.0.0.1\nSOCKSPort : 1080\n";
        assert_eq!(
            parse_scutil_proxy(socks_only),
            Some("socks5h://127.0.0.1:1080".into())
        );

        let wildcard_host = "HTTPEnable : 1\nHTTPProxy : 0.0.0.0\nHTTPPort : 6152\n";
        assert_eq!(
            parse_scutil_proxy(wildcard_host),
            Some("http://127.0.0.1:6152".into())
        );
    }
}
