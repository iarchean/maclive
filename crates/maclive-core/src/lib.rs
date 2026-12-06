pub mod input;
pub mod storage;

pub use input::{extract_url_from_text, normalize_room_input};

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginQrSession {
    pub session_id: String,
    pub qr_url: String,
    #[serde(default)]
    pub hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginPollResult {
    /// "pending" | "scanned" | "confirmed" | "expired" | "error"
    pub state: String,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub domain: Option<String>,
    #[serde(default)]
    pub cookie: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LiveStatus {
    Live,
    Offline,
    Replay,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoomInfo {
    pub platform: String,
    pub room_id: String,
    pub title: String,
    pub anchor_name: String,
    #[serde(default)]
    pub anchor_avatar: Option<String>,
    #[serde(default)]
    pub cover_url: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    pub status: LiveStatus,
    #[serde(default)]
    pub viewer_count: Option<u64>,
    pub url: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamOptions {
    #[serde(default)]
    pub preferred_quality: Option<String>,
    #[serde(default)]
    pub preferred_protocol: Option<String>,
    #[serde(default)]
    pub preferred_codec: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StreamProtocol {
    Hls,
    Flv,
    Dash,
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamSource {
    pub id: String,
    pub label: String,
    pub quality: u32,
    #[serde(default)]
    pub line_name: Option<String>,
    pub protocol: StreamProtocol,
    #[serde(default)]
    pub codec: Option<String>,
    pub url: String,
    #[serde(default)]
    pub audio_url: Option<String>,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default)]
    pub requires_login: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DanmakuKind {
    Scroll,
    Top,
    Bottom,
    Superchat,
    Gift,
    System,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum MessageSegment {
    Text {
        text: String,
    },
    Emote {
        id: String,
        name: String,
        url: String,
        #[serde(default)]
        animated: bool,
        #[serde(default)]
        width: Option<u32>,
        #[serde(default)]
        height: Option<u32>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DanmakuEvent {
    #[serde(default)]
    pub id: Option<String>,
    pub kind: DanmakuKind,
    #[serde(default)]
    pub sender: Option<String>,
    #[serde(default)]
    pub sender_color: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
    pub segments: Vec<MessageSegment>,
    #[serde(default)]
    pub price_label: Option<String>,
    #[serde(default)]
    pub timestamp_ms: u64,
}

impl DanmakuEvent {
    pub fn plain_text(&self) -> String {
        let mut out = String::new();
        for seg in &self.segments {
            match seg {
                MessageSegment::Text { text } => out.push_str(text),
                MessageSegment::Emote { name, .. } => {
                    out.push('[');
                    out.push_str(name);
                    out.push(']');
                }
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(tag = "mode", content = "url", rename_all = "snake_case")]
pub enum ProxyPolicy {
    #[default]
    InheritSystem,
    Direct,
    Custom(String),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginPermissions {
    #[serde(default)]
    pub network: Vec<String>,
    #[serde(default)]
    pub cookies: Vec<String>,
    #[serde(default)]
    pub websocket: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginSettingOption {
    pub value: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginSettingField {
    pub key: String,
    pub label: String,
    #[serde(default = "default_setting_kind")]
    pub kind: String, // "toggle" | "text" | "select"
    #[serde(default)]
    pub default_value: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub options: Vec<PluginSettingOption>,
}

fn default_setting_kind() -> String {
    "text".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub api_version: u32,
    pub entry: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub domains: Vec<String>,
    #[serde(default)]
    pub url_patterns: Vec<String>,
    #[serde(default)]
    pub permissions: PluginPermissions,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub settings_schema: Vec<PluginSettingField>,
}

impl PluginPermissions {
    pub fn allows_host(&self, list: &[String], host: &str) -> bool {
        let host = host.to_ascii_lowercase();
        list.iter().any(|pattern| {
            let p = pattern.to_ascii_lowercase();
            if p == "*" {
                true
            } else if let Some(suffix) = p.strip_prefix("*.") {
                host == suffix || host.ends_with(&format!(".{suffix}"))
            } else {
                host == p
            }
        })
    }

    pub fn allows_http_url(&self, raw_url: &str) -> bool {
        url::Url::parse(raw_url)
            .ok()
            .and_then(|u| u.host_str().map(|h| self.allows_host(&self.network, h)))
            .unwrap_or(false)
    }

    pub fn allows_ws_url(&self, raw_url: &str) -> bool {
        url::Url::parse(raw_url)
            .ok()
            .and_then(|u| u.host_str().map(|h| self.allows_host(&self.websocket, h)))
            .unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_permission_wildcard_matching() {
        let perms = PluginPermissions {
            network: vec!["*.bilibili.com".into(), "live.twitch.tv".into()],
            cookies: vec!["bilibili.com".into()],
            websocket: vec!["*.chat.bilibili.com".into()],
        };
        assert!(perms.allows_http_url("https://api.live.bilibili.com/room/v1/Room/get_info"));
        assert!(perms.allows_http_url("https://bilibili.com/"));
        assert!(!perms.allows_http_url("https://evil-bilibili.com/steal"));
        assert!(perms.allows_ws_url("wss://broadcastlv.chat.bilibili.com/sub"));
        assert!(!perms.allows_ws_url("wss://example.com/ws"));
    }
}
