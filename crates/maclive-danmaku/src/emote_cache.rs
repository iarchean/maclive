use maclive_core::ProxyPolicy;
use parking_lot::RwLock;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use tracing::debug;

/// Asynchronous local disk + memory cache for 7TV/BTTV/FFZ/YouTube/Bilibili emote images.
/// Downloaded files are passed as `PathBuf` directly into GPUI's `img(path)` element.
#[derive(Clone)]
pub struct EmoteCache {
    cache_dir: PathBuf,
    client: reqwest::Client,
    resolved: Arc<RwLock<HashMap<String, PathBuf>>>,
    inflight: Arc<RwLock<HashSet<String>>>,
}

impl EmoteCache {
    pub fn new(proxy_policy: &ProxyPolicy) -> Self {
        let cache_dir = dirs::cache_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join(".cache")))
            .unwrap_or_else(|| PathBuf::from("/tmp"))
            .join("MacLive")
            .join("emotes");
        let _ = std::fs::create_dir_all(&cache_dir);

        let mut builder = reqwest::Client::builder()
            .user_agent("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36")
            .timeout(std::time::Duration::from_secs(10));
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
                if let Ok(p) = reqwest::Proxy::all(u) {
                    builder = builder.proxy(p);
                }
            }
        }

        let client = builder.build().unwrap_or_else(|_| reqwest::Client::new());
        Self {
            cache_dir,
            client,
            resolved: Arc::new(RwLock::new(HashMap::new())),
            inflight: Arc::new(RwLock::new(HashSet::new())),
        }
    }

    /// Returns cached local file path if ready; otherwise spawns background download on `rt`.
    pub fn get_or_fetch(&self, url: &str, rt: &tokio::runtime::Runtime) -> Option<PathBuf> {
        if url.is_empty() {
            return None;
        }
        if let Some(path) = self.resolved.read().get(url) {
            return Some(path.clone());
        }

        let disk_path = self.path_for_url(url);
        if disk_path.is_file() {
            self.resolved
                .write()
                .insert(url.to_string(), disk_path.clone());
            return Some(disk_path);
        }

        {
            let mut inflight = self.inflight.write();
            if !inflight.insert(url.to_string()) {
                return None;
            }
        }

        let cache = self.clone();
        let url_owned = url.to_string();
        rt.spawn(async move {
            match cache.client.get(&url_owned).send().await {
                Ok(resp) if resp.status().is_success() => {
                    if let Ok(bytes) = resp.bytes().await {
                        if !bytes.is_empty() && std::fs::write(&disk_path, &bytes).is_ok() {
                            cache
                                .resolved
                                .write()
                                .insert(url_owned.clone(), disk_path);
                        }
                    }
                }
                Ok(resp) => {
                    debug!(url = %url_owned, status = %resp.status(), "emote download non-200");
                }
                Err(e) => {
                    debug!(url = %url_owned, error = %e, "emote download failed");
                }
            }
            cache.inflight.write().remove(&url_owned);
        });

        None
    }

    fn path_for_url(&self, url: &str) -> PathBuf {
        let mut hasher = Sha256::new();
        hasher.update(url.as_bytes());
        let hash = hex::encode(hasher.finalize());
        let lower = url.to_ascii_lowercase();
        let ext = if lower.contains(".gif") {
            "gif"
        } else if lower.contains(".png") {
            "png"
        } else if lower.contains(".jpg") || lower.contains(".jpeg") {
            "jpg"
        } else {
            "webp"
        };
        self.cache_dir.join(format!("{hash}.{ext}"))
    }
}
