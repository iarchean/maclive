use crate::manager::ResolvedRoom;
use anyhow::{Result, anyhow};
use maclive_core::{LiveStatus, ProxyPolicy, RoomInfo, StreamProtocol, StreamSource};
use regex::Regex;
use std::collections::{HashMap, HashSet};
use tracing::info;

const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// Tier-3 universal fallback parser:
/// 1. Direct stream URLs (`.m3u8`, `.flv`, `.mp4`, `.ts`, `.webm`) or media `Content-Type`.
/// 2. Best-effort HTML page sniffer for embedded `.m3u8` / `.flv` stream URLs + `<title>`.
pub async fn resolve_universal_fallback(
    raw_input: &str,
    proxy_policy: &ProxyPolicy,
) -> Result<ResolvedRoom> {
    let input = raw_input.trim();
    if !input.starts_with("http://") && !input.starts_with("https://") {
        return Err(anyhow!(
            "无法识别该地址：{input}（请输入完整的 http/https 直播链接，或安装对应平台插件）"
        ));
    }

    let parsed = url::Url::parse(input).map_err(|e| anyhow!("无效的 URL：{e}"))?;
    let host = parsed.host_str().unwrap_or("stream").to_string();

    if is_direct_media_url(input) {
        return Ok(build_direct_resolved(input, &host, None, vec![(input.to_string(), detect_protocol(input))]));
    }

    let client = build_http_client(proxy_policy)?;
    let resp = client
        .get(input)
        .header("Referer", input)
        .send()
        .await
        .map_err(|e| anyhow!("通用解析请求失败：{e}"))?;

    if !resp.status().is_success() {
        return Err(anyhow!("通用解析无法访问页面（HTTP {}）", resp.status()));
    }

    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();

    // Direct media response even without file extension
    if content_type.contains("mpegurl")
        || content_type.contains("video/")
        || content_type.contains("octet-stream")
        || content_type.contains("x-flv")
    {
        let proto = if content_type.contains("mpegurl") {
            StreamProtocol::Hls
        } else if content_type.contains("flv") {
            StreamProtocol::Flv
        } else {
            StreamProtocol::Other
        };
        return Ok(build_direct_resolved(input, &host, None, vec![(input.to_string(), proto)]));
    }

    let html = resp
        .text()
        .await
        .map_err(|e| anyhow!("读取页面内容失败：{e}"))?;
    let title = extract_html_title(&html);
    let sniffed = sniff_streams_from_html(&html, input);

    if sniffed.is_empty() {
        return Err(anyhow!(
            "未能从该页面解析到可播放的直播流（该站点可能需要专用插件，可在「偏好设置 → 插件」查看或自行编写插件）"
        ));
    }

    info!(url = %input, found = sniffed.len(), "universal fallback sniffed streams");
    Ok(build_direct_resolved(input, &host, title, sniffed))
}

fn build_http_client(proxy_policy: &ProxyPolicy) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .timeout(std::time::Duration::from_secs(12))
        .redirect(reqwest::redirect::Policy::limited(5));

    match proxy_policy {
        ProxyPolicy::InheritSystem => {
            if let Some(sys) = maclive_macos::detect_system_proxy() {
                if let Ok(p) = reqwest::Proxy::all(&sys) {
                    builder = builder.proxy(p);
                }
            }
        }
        ProxyPolicy::Direct => {
            builder = builder.no_proxy();
        }
        ProxyPolicy::Custom(u) => {
            builder = builder.proxy(reqwest::Proxy::all(u)?);
        }
    }
    Ok(builder.build()?)
}

pub fn is_direct_media_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let path_only = lower.split('?').next().unwrap_or(&lower);
    path_only.ends_with(".m3u8")
        || path_only.ends_with(".flv")
        || path_only.ends_with(".mp4")
        || path_only.ends_with(".ts")
        || path_only.ends_with(".webm")
}

fn detect_protocol(url: &str) -> StreamProtocol {
    let lower = url.to_ascii_lowercase();
    if lower.contains(".m3u8") {
        StreamProtocol::Hls
    } else if lower.contains(".flv") {
        StreamProtocol::Flv
    } else if lower.contains(".mpd") {
        StreamProtocol::Dash
    } else {
        StreamProtocol::Other
    }
}

fn build_direct_resolved(
    page_url: &str,
    host: &str,
    title: Option<String>,
    urls: Vec<(String, StreamProtocol)>,
) -> ResolvedRoom {
    let mut headers = HashMap::new();
    headers.insert("Referer".into(), page_url.to_string());
    headers.insert("User-Agent".into(), USER_AGENT.to_string());

    let streams: Vec<StreamSource> = urls
        .into_iter()
        .enumerate()
        .map(|(i, (u, proto))| {
            let label = if i == 0 {
                "原画".to_string()
            } else {
                format!("线路 {}", i + 1)
            };
            StreamSource {
                id: format!("fallback-{}", i + 1),
                label,
                quality: 10000u32.saturating_sub(i as u32 * 100),
                line_name: None,
                protocol: proto,
                codec: None,
                url: u,
                audio_url: None,
                headers: headers.clone(),
                requires_login: false,
            }
        })
        .collect();

    let clean_title = title
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| page_url.to_string());

    ResolvedRoom {
        plugin_id: "__fallback__".into(),
        room: RoomInfo {
            platform: "direct".into(),
            room_id: page_url.to_string(),
            title: clean_title,
            anchor_name: host.to_string(),
            anchor_avatar: None,
            cover_url: None,
            category: Some("通用解析".into()),
            status: LiveStatus::Live,
            viewer_count: None,
            url: page_url.to_string(),
        },
        streams,
        proxy_policy: ProxyPolicy::InheritSystem,
    }
}

pub fn extract_html_title(html: &str) -> Option<String> {
    let re = Regex::new(r"(?is)<title[^>]*>(.*?)</title>").ok()?;
    let cap = re.captures(html)?;
    let raw = cap.get(1)?.as_str().trim();
    if raw.is_empty() {
        return None;
    }
    let decoded = raw
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ");
    let collapsed = decoded.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        None
    } else {
        Some(collapsed)
    }
}

/// Scans raw HTML & embedded JSON payloads for `.m3u8` / `.flv` stream URLs.
pub fn sniff_streams_from_html(html: &str, base_url: &str) -> Vec<(String, StreamProtocol)> {
    // Unescape common JSON-escaped slashes & unicode ampersands
    let normalized = html
        .replace("\\/", "/")
        .replace("\\u0026", "&")
        .replace("\\u002F", "/")
        .replace("\\u002f", "/")
        .replace("&amp;", "&");

    let re = Regex::new(r#"https?://[^\s"'<>\\`]+?\.(?:m3u8|flv)(?:\?[^\s"'<>\\`]*)?"#)
        .expect("valid fallback regex");

    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for m in re.find_iter(&normalized) {
        let candidate = m
            .as_str()
            .trim_end_matches(|c: char| matches!(c, ',' | ';' | ')' | ']' | '}'));
        let lower = candidate.to_ascii_lowercase();
        // Skip obvious tracking/ad/poster placeholders
        if lower.contains("doubleclick") || lower.contains("googlesyndication") {
            continue;
        }
        if seen.insert(candidate.to_string()) {
            found.push((candidate.to_string(), detect_protocol(candidate)));
            if found.len() >= 4 {
                break;
            }
        }
    }

    // Also check relative `<video src="...m3u8">` or `og:video` if no absolute URL found
    if found.is_empty() {
        if let Ok(base) = url::Url::parse(base_url) {
            if let Ok(rel_re) = Regex::new(r#"(?i)src=["']([^"']+\.(?:m3u8|flv)(?:\?[^"']*)?)["']"#)
            {
                for cap in rel_re.captures_iter(&normalized) {
                    if let Some(m) = cap.get(1) {
                        if let Ok(joined) = base.join(m.as_str()) {
                            let s = joined.to_string();
                            if seen.insert(s.clone()) {
                                let proto = detect_protocol(&s);
                                found.push((s, proto));
                                if found.len() >= 4 {
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffs_escaped_m3u8_and_flv_and_title_from_html() {
        let html = r#"
        <html><head><title>  Demo Live &amp; Stream </title></head>
        <body>
          <script>
            window.__PLAY__ = {"hls":"https:\/\/cdn.example.com\/live\/room1.m3u8?token=abc\u0026exp=99",
                               "flv":"https://cdn.example.com/live/room1.flv"};
          </script>
        </body></html>"#;

        assert_eq!(extract_html_title(html).as_deref(), Some("Demo Live & Stream"));
        let streams = sniff_streams_from_html(html, "https://example.com/room1");
        assert_eq!(streams.len(), 2);
        assert_eq!(
            streams[0].0,
            "https://cdn.example.com/live/room1.m3u8?token=abc&exp=99"
        );
        assert_eq!(streams[0].1, StreamProtocol::Hls);
        assert_eq!(streams[1].0, "https://cdn.example.com/live/room1.flv");
        assert_eq!(streams[1].1, StreamProtocol::Flv);
    }
}
