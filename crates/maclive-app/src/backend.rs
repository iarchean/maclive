use anyhow::Result;
use maclive_core::storage::{AppSettings, AppStore, FollowedRoom, RecentRoom};
use maclive_core::{
    DanmakuEvent, LiveStatus, LoginPollResult, LoginQrSession, PluginManifest, ProxyPolicy,
    RoomInfo, StreamOptions, StreamSource,
};
use maclive_danmaku::emote_cache::EmoteCache;
use maclive_player::proxy::StreamProxy;
use maclive_plugin::fallback::resolve_universal_fallback;
use maclive_plugin::manager::{PluginService, ResolvedRoom};
use maclive_plugin::registry::{
    PluginRegistryIndex, RegistryPluginEntry, fetch_registry_index, install_registry_plugin,
    load_bundled_registry_index, uninstall_user_plugin,
};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use tokio::sync::mpsc;

#[derive(Debug, Clone)]
pub enum ResolveOutcome {
    Resolved(ResolvedRoom),
    SuggestPlugin {
        entry: RegistryPluginEntry,
        already_installed_disabled: bool,
        original_input: String,
    },
}

#[derive(Clone)]
pub struct AppBackend {
    pub rt: Arc<tokio::runtime::Runtime>,
    pub plugins: PluginService,
    pub proxy: StreamProxy,
    pub emotes: EmoteCache,
    pub store: Arc<Mutex<AppStore>>,
    pub settings: Arc<Mutex<AppSettings>>,
    pub cached_registry: Arc<Mutex<Option<PluginRegistryIndex>>>,
    next_window_id: Arc<AtomicU64>,
    plugin_generation: Arc<AtomicU64>,
    open_player_windows: Arc<AtomicUsize>,
    open_launcher_windows: Arc<AtomicUsize>,
    is_quitting: Arc<AtomicBool>,
}

impl AppBackend {
    pub fn init() -> Result<Self> {
        let store = AppStore::open_default()?;
        let settings = store.load_settings().unwrap_or_default();
        let plugins = PluginService::start(settings.clone())?;
        let rt = Arc::new(tokio::runtime::Runtime::new()?);
        let proxy = rt.block_on(StreamProxy::start())?;
        let emotes = EmoteCache::new(&ProxyPolicy::InheritSystem);
        let bundled_reg = load_bundled_registry_index();
        let cached_registry = Arc::new(Mutex::new(bundled_reg));

        // Silently sync remote registry in the background so Tier-2 URL discovery stays fresh.
        if let Some(reg_url) = settings.plugin_registries.first().cloned() {
            let rt_bg = rt.clone();
            let reg_slot = cached_registry.clone();
            std::thread::spawn(move || {
                if let Ok(index) =
                    rt_bg.block_on(fetch_registry_index(&reg_url, &ProxyPolicy::InheritSystem))
                {
                    *reg_slot.lock() = Some(index);
                }
            });
        }

        Ok(Self {
            rt,
            plugins,
            proxy,
            emotes,
            store: Arc::new(Mutex::new(store)),
            settings: Arc::new(Mutex::new(settings)),
            cached_registry,
            next_window_id: Arc::new(AtomicU64::new(1)),
            plugin_generation: Arc::new(AtomicU64::new(0)),
            open_player_windows: Arc::new(AtomicUsize::new(0)),
            open_launcher_windows: Arc::new(AtomicUsize::new(0)),
            is_quitting: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn inc_player_windows(&self) {
        self.open_player_windows.fetch_add(1, Ordering::AcqRel);
    }

    pub fn dec_player_windows(&self) -> usize {
        self.open_player_windows
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| Some(n.saturating_sub(1)))
            .map(|prev| prev.saturating_sub(1))
            .unwrap_or(0)
    }

    pub fn player_window_count(&self) -> usize {
        self.open_player_windows.load(Ordering::Acquire)
    }

    pub fn inc_launcher_windows(&self) {
        self.open_launcher_windows.fetch_add(1, Ordering::AcqRel);
    }

    pub fn dec_launcher_windows(&self) -> usize {
        self.open_launcher_windows
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| Some(n.saturating_sub(1)))
            .map(|prev| prev.saturating_sub(1))
            .unwrap_or(0)
    }

    pub fn launcher_window_count(&self) -> usize {
        self.open_launcher_windows.load(Ordering::Acquire)
    }

    pub fn mark_quitting(&self) {
        self.is_quitting.store(true, Ordering::Release);
    }

    pub fn is_quitting(&self) -> bool {
        self.is_quitting.load(Ordering::Acquire)
    }

    pub fn plugin_generation(&self) -> u64 {
        self.plugin_generation.load(Ordering::Acquire)
    }

    pub fn next_popout_session_key(&self) -> String {
        let id = self.next_window_id.fetch_add(1, Ordering::Relaxed);
        format!("popout-{id}")
    }

    pub fn list_follows(&self) -> Vec<FollowedRoom> {
        self.store.lock().list_follows().unwrap_or_default()
    }

    pub fn list_recent(&self, limit: usize) -> Vec<RecentRoom> {
        self.store.lock().list_recent(limit).unwrap_or_default()
    }

    pub fn is_followed(&self, platform: &str, room_id: &str) -> bool {
        self.store
            .lock()
            .is_followed(platform, room_id)
            .unwrap_or(false)
    }

    pub fn toggle_follow(&self, room: &RoomInfo) -> bool {
        let store = self.store.lock();
        if store
            .is_followed(&room.platform, &room.room_id)
            .unwrap_or(false)
        {
            let _ = store.remove_follow(&room.platform, &room.room_id);
            false
        } else {
            let _ = store.upsert_follow(room, None);
            true
        }
    }

    #[allow(dead_code)]
    pub fn remove_follow(&self, platform: &str, room_id: &str) {
        let _ = self.store.lock().remove_follow(platform, room_id);
    }

    pub fn record_recent(&self, room: &RoomInfo) {
        let _ = self.store.lock().record_recent(room);
    }

    pub fn clear_recent(&self) {
        let pinned = self.settings_snapshot().pinned_rooms;
        let _ = self.store.lock().clear_recent_unpinned(&pinned);
    }

    pub fn toggle_pin_room(&self, platform: &str, room_id: &str) -> bool {
        let mut pinned_now = false;
        self.update_settings(|s| {
            pinned_now = s.toggle_pin_room(platform, room_id);
        });
        pinned_now
    }

    pub fn export_follows_to_downloads(&self) -> Result<PathBuf> {
        let json = self.store.lock().export_follows_json()?;
        let target = dirs::download_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("/tmp"))
            .join("maclive-follows.json");
        std::fs::write(&target, json)?;
        Ok(target)
    }

    pub fn import_follows_json(&self, raw: &str) -> Result<usize> {
        self.store.lock().import_follows_json(raw)
    }

    pub fn settings_snapshot(&self) -> AppSettings {
        self.settings.lock().clone()
    }

    pub fn update_settings<F: FnOnce(&mut AppSettings)>(&self, f: F) -> AppSettings {
        let mut guard = self.settings.lock();
        f(&mut guard);
        let snapshot = guard.clone();
        let _ = self.store.lock().save_settings(&snapshot);
        snapshot
    }

    pub fn register_proxied_stream(
        &self,
        source: &StreamSource,
        proxy_policy: &ProxyPolicy,
    ) -> Result<String> {
        self.proxy
            .register_stream(source.url.clone(), source.headers.clone(), proxy_policy)
    }

    pub fn register_proxied_media(
        &self,
        source: &StreamSource,
        proxy_policy: &ProxyPolicy,
    ) -> Result<(String, Option<String>)> {
        let video = self.proxy.register_stream(
            source.url.clone(),
            source.headers.clone(),
            proxy_policy,
        )?;
        let audio = match source.audio_url.as_ref().filter(|u| !u.trim().is_empty()) {
            Some(audio_url) => Some(self.proxy.register_stream(
                audio_url.clone(),
                source.headers.clone(),
                proxy_policy,
            )?),
            None => None,
        };
        Ok((video, audio))
    }

    pub fn register_direct_url(&self, url: &str) -> Result<String> {
        self.proxy.register_stream(
            url.to_string(),
            HashMap::new(),
            &ProxyPolicy::InheritSystem,
        )
    }

    /// 3-tier URL resolution:
    /// 1. Enabled installed plugins.
    /// 2. Remote/bundled Registry `urlPatterns` discovery (returns `SuggestPlugin` for hot-install).
    /// 3. Built-in universal fallback sniffer (direct media URLs + HTML `.m3u8`/`.flv` sniffing).
    pub fn resolve_room_three_tier_blocking(
        &self,
        raw_input: String,
        allow_registry_suggest: bool,
    ) -> Result<ResolveOutcome> {
        let input = maclive_core::normalize_room_input(&raw_input);
        // Tier 1: Installed & enabled plugins
        if let Ok(resolved) = self
            .rt
            .block_on(self.plugins.resolve_room(input.clone(), StreamOptions::default()))
        {
            return Ok(ResolveOutcome::Resolved(resolved));
        }

        // Tier 2: Registry URL discovery (prompt user to hot-install or re-enable)
        if allow_registry_suggest {
            let maybe_entry = self
                .cached_registry
                .lock()
                .as_ref()
                .and_then(|idx| idx.find_matching_plugin(&input).cloned());
            if let Some(entry) = maybe_entry {
                let installed = self
                    .list_plugins_blocking()
                    .iter()
                    .any(|p| p.id == entry.id);
                let disabled = self.settings_snapshot().is_plugin_disabled(&entry.id);
                if !installed || disabled {
                    return Ok(ResolveOutcome::SuggestPlugin {
                        entry,
                        already_installed_disabled: installed && disabled,
                        original_input: input,
                    });
                }
            }
        }

        // Tier 3: Universal fallback parser
        let resolved = self
            .rt
            .block_on(resolve_universal_fallback(&input, &ProxyPolicy::InheritSystem))?;
        Ok(ResolveOutcome::Resolved(resolved))
    }

    pub fn cached_registry_snapshot(&self) -> Option<PluginRegistryIndex> {
        self.cached_registry.lock().clone()
    }

    pub fn uninstall_plugin_blocking(&self, plugin_id: &str) -> Result<Vec<PluginManifest>> {
        let _ = uninstall_user_plugin(plugin_id);
        let pid = plugin_id.to_string();
        self.update_settings(|s| {
            s.disabled_plugins.retain(|id| id != &pid);
            if !s.uninstalled_plugins.iter().any(|id| id == &pid) {
                s.uninstalled_plugins.push(pid);
            }
        });
        self.reload_plugins_blocking()
    }

    pub fn set_plugin_enabled_blocking(
        &self,
        plugin_id: &str,
        enabled: bool,
    ) -> Result<Vec<PluginManifest>> {
        let pid = plugin_id.to_string();
        self.update_settings(|s| {
            s.disabled_plugins.retain(|id| id != &pid);
            if !enabled {
                s.disabled_plugins.push(pid);
            }
        });
        self.reload_plugins_blocking()
    }

    pub fn set_plugin_config_blocking(
        &self,
        plugin_id: &str,
        key: String,
        val: String,
    ) -> Result<Vec<PluginManifest>> {
        let pid = plugin_id.to_string();
        self.update_settings(|s| {
            s.plugin_configs
                .entry(pid)
                .or_default()
                .insert(key, val);
        });
        self.reload_plugins_blocking()
    }

    pub fn start_danmaku_blocking(
        &self,
        session_key: String,
        plugin_id: String,
        room_id: String,
    ) -> Result<mpsc::UnboundedReceiver<DanmakuEvent>> {
        self.rt
            .block_on(self.plugins.start_danmaku(session_key, plugin_id, room_id))
    }

    pub fn stop_danmaku(&self, session_key: String) {
        self.plugins.stop_danmaku(session_key);
    }

    pub fn send_message_blocking(
        &self,
        plugin_id: String,
        room_id: String,
        content: String,
    ) -> Result<()> {
        self.rt
            .block_on(self.plugins.send_message(plugin_id, room_id, content))
    }

    pub fn list_plugins_blocking(&self) -> Vec<PluginManifest> {
        self.rt.block_on(self.plugins.list_plugins())
    }

    /// Polls followed rooms, updates SQLite, and fires macOS Notification Center alerts
    /// for streamers that transitioned from offline -> live.
    pub fn poll_all_follows_blocking(&self) -> Vec<FollowedRoom> {
        let prev = self.list_follows();
        let prev_status: HashMap<(String, String), LiveStatus> = prev
            .iter()
            .map(|f| ((f.platform.clone(), f.room_id.clone()), f.status))
            .collect();
        let items: Vec<(String, String)> = prev
            .iter()
            .map(|f| (f.platform.clone(), f.room_id.clone()))
            .collect();
        let updated = self.rt.block_on(self.plugins.poll_follows(items));
        let notify_enabled = self.settings_snapshot().notifications_enabled;

        {
            let store = self.store.lock();
            for room in &updated {
                let was = prev_status
                    .get(&(room.platform.clone(), room.room_id.clone()))
                    .copied()
                    .unwrap_or(LiveStatus::Unknown);
                if notify_enabled && was == LiveStatus::Offline && room.status == LiveStatus::Live {
                    maclive_macos::send_live_notification(
                        "MacLive 开播提醒",
                        &format!("[{}] {} 开播了", room.platform.to_uppercase(), room.anchor_name),
                        &room.title,
                    );
                }
                let _ = store.update_follow_status(
                    &room.platform,
                    &room.room_id,
                    room.status,
                    Some(&room.title),
                    room.viewer_count,
                );
            }
        }
        self.list_follows()
    }

    /// Streams live status and latest titles for recent watched rooms concurrently,
    /// emitting each room the moment its status resolves instead of blocking on all rooms.
    pub fn poll_recent_status_stream(
        &self,
    ) -> mpsc::UnboundedReceiver<((String, String), RoomInfo)> {
        let items: Vec<(String, String)> = self
            .list_recent(20)
            .into_iter()
            .filter(|r| r.platform != "direct")
            .map(|r| (r.platform, r.room_id))
            .collect();
        if items.is_empty() {
            let (_tx, rx) = mpsc::unbounded_channel();
            return rx;
        }
        self.plugins.poll_follows_stream(items)
    }

    pub fn reload_plugins_blocking(&self) -> Result<Vec<PluginManifest>> {
        let s = self.settings_snapshot();
        let res = self.rt.block_on(self.plugins.reload(s))?;
        self.plugin_generation.fetch_add(1, Ordering::AcqRel);
        Ok(res)
    }

    pub fn start_qr_login_blocking(&self, plugin_id: String) -> Result<LoginQrSession> {
        self.rt.block_on(self.plugins.start_qr_login(plugin_id))
    }

    pub fn get_hot_rooms_blocking(&self, plugin_id: String, limit: usize) -> Result<Vec<RoomInfo>> {
        self.rt
            .block_on(self.plugins.get_hot_rooms(plugin_id, limit))
    }

    pub fn poll_qr_login_blocking(
        &self,
        plugin_id: String,
        session_id: String,
    ) -> Result<LoginPollResult> {
        self.rt
            .block_on(self.plugins.poll_qr_login(plugin_id, session_id))
    }

    pub fn fetch_registry_blocking(&self, url: &str) -> Result<PluginRegistryIndex> {
        let index = self
            .rt
            .block_on(fetch_registry_index(url, &ProxyPolicy::InheritSystem))?;
        *self.cached_registry.lock() = Some(index.clone());
        Ok(index)
    }

    pub fn install_registry_plugin_blocking(
        &self,
        entry: &RegistryPluginEntry,
    ) -> Result<PluginManifest> {
        // First clear any uninstalled/disabled tombstone so built-in plugins can also be restored offline
        let entry_id = entry.id.clone();
        let was_uninstalled = self.settings_snapshot().is_plugin_uninstalled(&entry_id);
        self.update_settings(|s| {
            s.disabled_plugins.retain(|id| id != &entry_id);
            s.uninstalled_plugins.retain(|id| id != &entry_id);
        });

        match self
            .rt
            .block_on(install_registry_plugin(entry, &ProxyPolicy::InheritSystem))
        {
            Ok(installed) => {
                let _ = self.reload_plugins_blocking();
                Ok(installed)
            }
            Err(download_err) => {
                // If this was a built-in plugin that had been uninstalled, reloading restores it cleanly
                if was_uninstalled {
                    if let Ok(reloaded) = self.reload_plugins_blocking() {
                        if let Some(restored) = reloaded.into_iter().find(|p| p.id == entry_id) {
                            return Ok(restored);
                        }
                    }
                }
                Err(download_err)
            }
        }
    }

    pub fn get_emote_path(&self, url: &str) -> Option<PathBuf> {
        self.emotes.get_or_fetch(url, &self.rt)
    }
}

pub fn format_viewers(count: Option<u64>) -> String {
    match count {
        Some(n) if n >= 10_000 => format!("{:.1}万", (n as f64) / 10_000.0),
        Some(n) if n >= 1_000 => format!("{:.1}k", (n as f64) / 1_000.0),
        Some(n) => format!("{n}"),
        None => String::new(),
    }
}

fn sanitize_filename_segment(raw: &str, max_chars: usize) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\n' | '\r' | '\t' => ' ',
            c if c.is_control() => ' ',
            other => other,
        })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let truncated: String = collapsed.chars().take(max_chars).collect();
    let final_seg = truncated.trim().to_string();
    if final_seg.is_empty() {
        "live".to_string()
    } else {
        final_seg
    }
}

pub fn local_timestamp_ymd_hms() -> (String, String) {
    let out = std::process::Command::new("/bin/date")
        .arg("+%Y%m%d %H%M%S")
        .output();
    if let Ok(o) = out {
        if o.status.success() {
            let s = String::from_utf8_lossy(&o.stdout);
            let mut parts = s.trim().split_whitespace();
            if let (Some(d), Some(t)) = (parts.next(), parts.next()) {
                return (d.to_string(), t.to_string());
            }
        }
    }
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    ("rec".into(), ts.to_string())
}

pub fn make_recording_start_path(
    base_dir: &std::path::Path,
    anchor_name: &str,
    room_title: &str,
    start_ymd: &str,
    start_hms: &str,
) -> PathBuf {
    let _ = std::fs::create_dir_all(base_dir);
    let anchor = sanitize_filename_segment(anchor_name, 24);
    let title = sanitize_filename_segment(room_title, 40);
    base_dir.join(format!("{anchor}-{title}-{start_ymd}_{start_hms}.ts"))
}

pub fn make_recording_final_path(
    base_dir: &std::path::Path,
    anchor_name: &str,
    room_title: &str,
    start_ymd: &str,
    start_hms: &str,
    end_ymd: &str,
    end_hms: &str,
) -> PathBuf {
    let anchor = sanitize_filename_segment(anchor_name, 24);
    let title = sanitize_filename_segment(room_title, 40);
    let range = if start_ymd == end_ymd {
        format!("{start_ymd}_{start_hms}-{end_hms}")
    } else {
        format!("{start_ymd}_{start_hms}-{end_ymd}_{end_hms}")
    };
    base_dir.join(format!("{anchor}-{title}-{range}.ts"))
}

pub fn make_highlight_output_path(
    base_dir: &std::path::Path,
    anchor_name: &str,
    room_title: &str,
    tag: &str,
) -> PathBuf {
    let _ = std::fs::create_dir_all(base_dir);
    let anchor = sanitize_filename_segment(anchor_name, 24);
    let title = sanitize_filename_segment(room_title, 36);
    let (ymd, hms) = local_timestamp_ymd_hms();
    base_dir.join(format!("{anchor}-{title}-{tag}-{ymd}_{hms}.mp4"))
}
