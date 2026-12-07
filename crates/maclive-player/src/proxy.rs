use anyhow::Result;
use axum::Router;
use axum::body::Body;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use maclive_core::ProxyPolicy;
use parking_lot::RwLock;
use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::net::TcpListener;
use tracing::{info, warn};

const MAX_CACHED_SEGMENTS: usize = 4096;
const LIVE_DVR_KEEP_SEGMENTS: usize = 60;

#[derive(Default)]
struct SegmentCache {
    next_id: u64,
    id_to_url: HashMap<u64, String>,
    url_to_id: HashMap<String, u64>,
    order: VecDeque<u64>,
}

impl SegmentCache {
    fn intern(&mut self, url: String) -> u64 {
        if let Some(&existing) = self.url_to_id.get(&url) {
            return existing;
        }
        self.next_id += 1;
        let seg_id = self.next_id;
        self.url_to_id.insert(url.clone(), seg_id);
        self.id_to_url.insert(seg_id, url);
        self.order.push_back(seg_id);
        while self.order.len() > MAX_CACHED_SEGMENTS {
            if let Some(old_id) = self.order.pop_front() {
                if let Some(old_url) = self.id_to_url.remove(&old_id) {
                    self.url_to_id.remove(&old_url);
                }
            }
        }
        seg_id
    }

    fn resolve(&self, seg_id: u64) -> Option<String> {
        self.id_to_url.get(&seg_id).cloned()
    }
}

#[derive(Clone)]
struct StreamEntry {
    target_url: String,
    headers: HashMap<String, String>,
    client: reqwest::Client,
    segments: Arc<RwLock<SegmentCache>>,
}

#[derive(Clone)]
struct ProxyState {
    entries: Arc<RwLock<HashMap<u64, StreamEntry>>>,
    next_id: Arc<AtomicU64>,
}

/// Local HTTP StreamProxy that injects per-plugin headers and applies per-plugin proxy policies.
/// Allows both built-in `libmpv` and external `IINA.app` to play authenticated/referer-locked streams.
#[derive(Clone)]
pub struct StreamProxy {
    addr: SocketAddr,
    state: ProxyState,
}

#[derive(serde::Deserialize)]
struct SegmentQuery {
    u: String,
}

impl StreamProxy {
    pub async fn start() -> Result<Self> {
        let state = ProxyState {
            entries: Arc::new(RwLock::new(HashMap::new())),
            next_id: Arc::new(AtomicU64::new(1)),
        };
        let app = Router::new()
            .route("/stream/{id}", get(handle_stream))
            .route("/segment/{id}", get(handle_segment))
            .route("/seg/{id}/{seg_id}", get(handle_seg_by_id))
            .with_state(state.clone());

        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        info!(%addr, "local StreamProxy listening");

        tokio::spawn(async move {
            if let Err(e) = axum::serve(listener, app).await {
                warn!(error = %e, "StreamProxy exited");
            }
        });

        Ok(Self { addr, state })
    }

    pub fn register_stream(
        &self,
        target_url: String,
        headers: HashMap<String, String>,
        proxy_policy: &ProxyPolicy,
    ) -> Result<String> {
        let mut builder = reqwest::Client::builder()
            .connect_timeout(std::time::Duration::from_secs(10))
            .read_timeout(std::time::Duration::from_secs(20));
        match proxy_policy {
            ProxyPolicy::InheritSystem => {
                if let Some(sys_proxy) = maclive_macos::detect_system_proxy() {
                    if let Ok(p) = reqwest::Proxy::all(&sys_proxy) {
                        builder = builder.proxy(p);
                    }
                }
            }
            ProxyPolicy::Direct => {
                builder = builder.no_proxy();
            }
            ProxyPolicy::Custom(proxy_url) => {
                builder = builder.proxy(reqwest::Proxy::all(proxy_url)?);
            }
        }
        let client = builder.build()?;
        let id = self.state.next_id.fetch_add(1, Ordering::Relaxed);
        self.state.entries.write().insert(
            id,
            StreamEntry {
                target_url,
                headers,
                client,
                segments: Arc::new(RwLock::new(SegmentCache::default())),
            },
        );
        Ok(format!("http://{}/stream/{id}", self.addr))
    }
}

async fn handle_stream(
    State(state): State<ProxyState>,
    AxumPath(id): AxumPath<u64>,
    method: axum::http::Method,
    req_headers: HeaderMap,
) -> Response {
    let Some(entry) = state.entries.read().get(&id).cloned() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    proxy_upstream(id, &entry, method, &entry.target_url, &req_headers).await
}

async fn handle_segment(
    State(state): State<ProxyState>,
    AxumPath(id): AxumPath<u64>,
    method: axum::http::Method,
    Query(q): Query<SegmentQuery>,
    req_headers: HeaderMap,
) -> Response {
    let Some(entry) = state.entries.read().get(&id).cloned() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    proxy_upstream(id, &entry, method, &q.u, &req_headers).await
}

async fn handle_seg_by_id(
    State(state): State<ProxyState>,
    AxumPath((id, seg_id)): AxumPath<(u64, u64)>,
    method: axum::http::Method,
    req_headers: HeaderMap,
) -> Response {
    let Some(entry) = state.entries.read().get(&id).cloned() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Some(target_url) = entry.segments.read().resolve(seg_id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    proxy_upstream(id, &entry, method, &target_url, &req_headers).await
}

async fn proxy_upstream(
    id: u64,
    entry: &StreamEntry,
    method: axum::http::Method,
    upstream_url: &str,
    incoming_headers: &HeaderMap,
) -> Response {
    let req_method = if method == axum::http::Method::HEAD {
        reqwest::Method::HEAD
    } else {
        reqwest::Method::GET
    };
    let mut req = entry.client.request(req_method.clone(), upstream_url);
    for (k, v) in &entry.headers {
        req = req.header(k, v);
    }
    if let Some(range) = incoming_headers.get("range") {
        req = req.header("range", range);
    }

    let resp = match req.send().await {
        Ok(r) => r,
        Err(e) => {
            warn!(url = %upstream_url, error = %e, "upstream proxy request failed");
            return (StatusCode::BAD_GATEWAY, format!("upstream error: {e}")).into_response();
        }
    };

    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::OK);
    if status.is_client_error() || status.is_server_error() {
        warn!(status = %status, url = %upstream_url, "upstream proxy returned HTTP error");
    }
    let content_type = resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();

    // Rewrite HLS playlists so sub-playlists and TS/fMP4 segments also flow through StreamProxy.
    // Use `resp.url()` (post-redirect final URL) so relative init/segment URIs resolve on the edge CDN.
    // IMPORTANT: Never use `.contains(".m3u8")` because YouTube Live `.ts` segment URLs include
    // `/playlist/index.m3u8/sq/0/.../file/seg.ts` in the middle of the path!
    let final_url = resp.url().clone();
    let is_m3u8 = req_method != reqwest::Method::HEAD
        && is_hls_playlist(&content_type, upstream_url, &final_url);
    if is_m3u8 {
        if let Ok(text) = resp.text().await {
            let trimmed_text = trim_huge_live_dvr_playlist(&text, LIVE_DVR_KEEP_SEGMENTS);
            let rewritten = rewrite_m3u8(&trimmed_text, &final_url, id, &entry.segments);
            let mut out = Response::new(Body::from(rewritten));
            *out.status_mut() = status;
            out.headers_mut().insert(
                HeaderName::from_static("content-type"),
                HeaderValue::from_static("application/vnd.apple.mpegurl"),
            );
            return out;
        }
        return StatusCode::BAD_GATEWAY.into_response();
    }

    let mut out_headers = HeaderMap::new();
    for name in ["content-type", "content-length", "accept-ranges", "content-range"] {
        if let Some(val) = resp.headers().get(name) {
            if let Ok(hn) = HeaderName::from_bytes(name.as_bytes()) {
                out_headers.insert(hn, val.clone());
            }
        }
    }

    let stream = resp.bytes_stream();
    let mut response = Response::new(Body::from_stream(stream));
    *response.status_mut() = status;
    *response.headers_mut() = out_headers;
    response
}

fn is_hls_playlist(content_type: &str, upstream_url: &str, final_url: &url::Url) -> bool {
    if content_type.contains("mpegurl") {
        return true;
    }
    if content_type.contains("octet-stream")
        || content_type.contains("mp2t")
        || content_type.starts_with("video/")
        || content_type.starts_with("audio/")
    {
        return false;
    }
    let path_ends_m3u8 = |u: &url::Url| {
        let p = u.path().to_ascii_lowercase();
        p.ends_with(".m3u8") || p.ends_with(".m3u")
    };
    if path_ends_m3u8(final_url) {
        return true;
    }
    url::Url::parse(upstream_url)
        .ok()
        .map(|u| path_ends_m3u8(&u))
        .unwrap_or(false)
}

/// YouTube Live DVR playlists can contain thousands of segments (2-3+ MB every 5s refresh).
/// For open live media playlists exceeding `keep_last + 20` segments, keep the latest `keep_last`
/// segments and advance `#EXT-X-MEDIA-SEQUENCE` accordingly so playback starts instantly near live edge.
fn trim_huge_live_dvr_playlist(body: &str, keep_last: usize) -> String {
    if body.contains("#EXT-X-STREAM-INF:") || body.contains("#EXT-X-ENDLIST") {
        return body.to_string();
    }

    let mut header_lines: Vec<&str> = Vec::new();
    let mut media_seq: u64 = 0;
    let mut has_media_seq = false;
    let mut segments: Vec<Vec<&str>> = Vec::new();
    let mut current_seg: Vec<&str> = Vec::new();
    let mut in_segments = false;

    for raw in body.lines() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if !in_segments {
            if let Some(seq_str) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
                media_seq = seq_str.trim().parse::<u64>().unwrap_or(0);
                has_media_seq = true;
                continue;
            }
            if line.starts_with("#EXTINF:") || line.starts_with("#EXT-X-PROGRAM-DATE-TIME:") {
                in_segments = true;
                current_seg.push(line);
            } else if !line.starts_with('#') {
                in_segments = true;
                current_seg.push(line);
                segments.push(std::mem::take(&mut current_seg));
            } else {
                header_lines.push(line);
            }
        } else if !line.starts_with('#') {
            current_seg.push(line);
            segments.push(std::mem::take(&mut current_seg));
        } else {
            current_seg.push(line);
        }
    }

    if segments.len() <= keep_last + 20 {
        return body.to_string();
    }

    let drop_count = segments.len() - keep_last;
    let new_seq = media_seq.saturating_add(drop_count as u64);
    let mut out = String::with_capacity(keep_last * 128 + 512);
    for h in &header_lines {
        out.push_str(h);
        out.push('\n');
    }
    if has_media_seq {
        out.push_str(&format!("#EXT-X-MEDIA-SEQUENCE:{new_seq}\n"));
    }
    for seg in &segments[drop_count..] {
        for l in seg {
            out.push_str(l);
            out.push('\n');
        }
    }
    out
}

fn rewrite_m3u8(
    body: &str,
    base: &url::Url,
    id: u64,
    segments: &RwLock<SegmentCache>,
) -> String {
    let mut cache = segments.write();
    let mut out = String::with_capacity(body.len().min(32 * 1024) + 256);
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            out.push('\n');
            continue;
        }
        if trimmed.starts_with("#EXT-X-MAP:") {
            if let Some(rewritten_map) = rewrite_uri_attr(trimmed, base, id, &mut cache) {
                out.push_str(&rewritten_map);
                out.push('\n');
                continue;
            }
        }
        if trimmed.starts_with('#') {
            out.push_str(line);
            out.push('\n');
            continue;
        }
        if let Ok(abs) = base.join(trimmed) {
            let seg_id = cache.intern(abs.to_string());
            out.push_str(&format!("/seg/{id}/{seg_id}\n"));
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn rewrite_uri_attr(
    line: &str,
    base: &url::Url,
    id: u64,
    cache: &mut SegmentCache,
) -> Option<String> {
    let start = line.find("URI=\"")? + 5;
    let rest = &line[start..];
    let end = rest.find('"')?;
    let uri = &rest[..end];
    let abs = base.join(uri).ok()?;
    let seg_id = cache.intern(abs.to_string());
    Some(format!(
        "{}/seg/{id}/{seg_id}{}",
        &line[..start],
        &rest[end..]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn youtube_ts_segment_containing_m3u8_in_path_is_not_treated_as_playlist() {
        let seg_url = "https://rr1---sn-test.googlevideo.com/videoplayback/id/abc/playlist/index.m3u8/sq/42/file/seg.ts";
        let parsed = url::Url::parse(seg_url).unwrap();
        assert!(!is_hls_playlist("application/octet-stream", seg_url, &parsed));
        assert!(!is_hls_playlist("", seg_url, &parsed));

        let m3u8_url = "https://manifest.googlevideo.com/api/manifest/hls_playlist/id/abc/playlist/index.m3u8";
        let parsed_m3u8 = url::Url::parse(m3u8_url).unwrap();
        assert!(is_hls_playlist(
            "application/vnd.apple.mpegurl",
            m3u8_url,
            &parsed_m3u8
        ));
        assert!(is_hls_playlist("", m3u8_url, &parsed_m3u8));
    }

    #[test]
    fn trims_huge_live_dvr_playlist_and_advances_media_sequence() {
        let mut body = String::from("#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:5\n#EXT-X-MEDIA-SEQUENCE:10\n");
        for i in 0..100 {
            body.push_str(&format!("#EXTINF:5.0,\nhttps://cdn.example/seg_{i}.ts\n"));
        }
        let trimmed = trim_huge_live_dvr_playlist(&body, 30);
        assert!(trimmed.contains("#EXT-X-MEDIA-SEQUENCE:80"));
        assert!(!trimmed.contains("seg_0.ts"));
        assert!(trimmed.contains("seg_70.ts"));
        assert!(trimmed.contains("seg_99.ts"));
    }
}
