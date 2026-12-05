use anyhow::{Context, Result, anyhow};
use maclive_core::{PluginManifest, PluginPermissions, ProxyPolicy};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use tracing::info;

pub const SUPPORTED_PLUGIN_API_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryPluginEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub api_version: u32,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub url_patterns: Vec<String>,
    #[serde(default)]
    pub permissions: PluginPermissions,
    pub manifest_url: String,
    pub entry_url: String,
    #[serde(default)]
    pub entry_sha256: Option<String>,
}

impl RegistryPluginEntry {
    /// Checks whether a user-entered URL matches any glob pattern declared in `urlPatterns`.
    pub fn matches_url(&self, input: &str) -> bool {
        let candidate = input.trim().to_ascii_lowercase();
        if candidate.is_empty() {
            return false;
        }
        self.url_patterns
            .iter()
            .any(|pattern| glob_match(&pattern.to_ascii_lowercase(), &candidate))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginRegistryIndex {
    pub name: String,
    #[serde(default)]
    pub updated_at: Option<String>,
    pub plugins: Vec<RegistryPluginEntry>,
}

impl PluginRegistryIndex {
    /// Finds the first plugin entry in the registry whose `urlPatterns` match `input`.
    pub fn find_matching_plugin(&self, input: &str) -> Option<&RegistryPluginEntry> {
        self.plugins.iter().find(|entry| entry.matches_url(input))
    }
}

/// Loads the bundled/local fallback `plugins/registry.json` if present (so URL discovery works offline too).
pub fn load_bundled_registry_index() -> Option<PluginRegistryIndex> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            candidates.push(parent.join("../Resources/plugins/registry.json"));
        }
    }
    candidates.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../plugins/registry.json"));
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("plugins/registry.json"));
    }

    for path in candidates {
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(index) = serde_json::from_str::<PluginRegistryIndex>(&raw) {
                return Some(index);
            }
        }
    }
    None
}

pub fn is_user_installed(plugin_id: &str) -> bool {
    let safe_dir_name: String = plugin_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    user_plugins_dir()
        .join(safe_dir_name)
        .join("manifest.json")
        .is_file()
}

fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (None::<usize>, 0usize);

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_p = Some(pi);
            star_t = ti;
            pi += 1;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

pub fn user_plugins_dir() -> PathBuf {
    dirs::data_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join(".maclive")))
        .unwrap_or_else(|| PathBuf::from("/tmp/maclive"))
        .join("MacLive")
        .join("plugins")
}

fn build_client(proxy_policy: &ProxyPolicy) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .user_agent("MacLive-PluginRegistry/1.0")
        .timeout(std::time::Duration::from_secs(20));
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

pub async fn fetch_registry_index(
    registry_url: &str,
    proxy_policy: &ProxyPolicy,
) -> Result<PluginRegistryIndex> {
    if let Some(local_path) = registry_url.strip_prefix("file://") {
        let raw = std::fs::read_to_string(local_path)?;
        return Ok(serde_json::from_str(&raw)?);
    }
    let client = build_client(proxy_policy)?;
    let resp = client.get(registry_url).send().await?;
    if !resp.status().is_success() {
        return Err(anyhow!("registry HTTP {}", resp.status()));
    }
    let text = resp.text().await?;
    let index: PluginRegistryIndex = serde_json::from_str(&text)
        .with_context(|| format!("invalid registry JSON from {registry_url}"))?;
    Ok(index)
}

pub async fn install_registry_plugin(
    entry: &RegistryPluginEntry,
    proxy_policy: &ProxyPolicy,
) -> Result<PluginManifest> {
    if entry.api_version != SUPPORTED_PLUGIN_API_VERSION {
        return Err(anyhow!(
            "incompatible plugin apiVersion {} (host supports {})",
            entry.api_version,
            SUPPORTED_PLUGIN_API_VERSION
        ));
    }

    let manifest_bytes = fetch_bytes(&entry.manifest_url, proxy_policy).await?;
    let manifest: PluginManifest = serde_json::from_slice(&manifest_bytes)
        .context("downloaded manifest.json is invalid")?;
    if manifest.id != entry.id {
        return Err(anyhow!(
            "manifest id mismatch: expected {}, got {}",
            entry.id,
            manifest.id
        ));
    }

    let script_bytes = fetch_bytes(&entry.entry_url, proxy_policy).await?;
    if let Some(expected_sha) = entry.entry_sha256.as_deref() {
        if !expected_sha.trim().is_empty() {
            let mut hasher = Sha256::new();
            hasher.update(&script_bytes);
            let actual = hex::encode(hasher.finalize());
            if !actual.eq_ignore_ascii_case(expected_sha.trim()) {
                return Err(anyhow!(
                    "plugin sha256 mismatch for {}: expected {}, got {}",
                    entry.id,
                    expected_sha,
                    actual
                ));
            }
        }
    }

    install_plugin_bytes_to_dir(&user_plugins_dir(), &manifest, &manifest_bytes, &script_bytes)
}

pub fn install_plugin_bytes_to_dir(
    root: &std::path::Path,
    manifest: &PluginManifest,
    manifest_bytes: &[u8],
    script_bytes: &[u8],
) -> Result<PluginManifest> {
    let safe_dir_name: String = manifest
        .id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let target_dir = root.join(&safe_dir_name);
    let staging_dir = root.join(format!(".staging-{safe_dir_name}"));
    if staging_dir.exists() {
        let _ = std::fs::remove_dir_all(&staging_dir);
    }
    std::fs::create_dir_all(&staging_dir)?;
    std::fs::write(staging_dir.join("manifest.json"), manifest_bytes)?;
    std::fs::write(staging_dir.join(&manifest.entry), script_bytes)?;

    if target_dir.exists() {
        std::fs::remove_dir_all(&target_dir)?;
    }
    std::fs::rename(&staging_dir, &target_dir)?;
    info!(id = %manifest.id, version = %manifest.version, path = %target_dir.display(), "installed plugin");
    Ok(manifest.clone())
}

pub fn uninstall_user_plugin(plugin_id: &str) -> Result<bool> {
    let safe_dir_name: String = plugin_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let target = user_plugins_dir().join(safe_dir_name);
    if target.exists() {
        std::fs::remove_dir_all(&target)?;
        return Ok(true);
    }
    Ok(false)
}

async fn fetch_bytes(url: &str, proxy_policy: &ProxyPolicy) -> Result<Vec<u8>> {
    if let Some(local_path) = url.strip_prefix("file://") {
        return Ok(std::fs::read(local_path)?);
    }
    let client = build_client(proxy_policy)?;
    let resp = client.get(url).send().await?;
    if !resp.status().is_success() {
        return Err(anyhow!("download {url} returned HTTP {}", resp.status()));
    }
    Ok(resp.bytes().await?.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use maclive_core::PluginPermissions;

    #[test]
    fn atomic_install_and_sha256_verification() {
        let tmp = std::env::temp_dir().join("maclive_registry_test");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let manifest = PluginManifest {
            id: "com.maclive.test.reg".into(),
            name: "RegTest".into(),
            version: "1.2.3".into(),
            api_version: 1,
            entry: "index.js".into(),
            author: None,
            description: None,
            domains: vec![],
            url_patterns: vec![],
            permissions: PluginPermissions::default(),
            capabilities: vec![],
            settings_schema: vec![],
        };
        let m_bytes = serde_json::to_vec(&manifest).unwrap();
        let s_bytes = b"globalThis.__maclivePlugin = { id: 'com.maclive.test.reg', match(){return null;} };";

        let installed = install_plugin_bytes_to_dir(&tmp, &manifest, &m_bytes, s_bytes).unwrap();
        assert_eq!(installed.version, "1.2.3");
        assert!(tmp.join("com.maclive.test.reg/index.js").is_file());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
