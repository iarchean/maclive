use crate::LoadedPlugin;
use anyhow::{Result, anyhow};
use maclive_core::storage::AppSettings;
use maclive_core::{
    DanmakuEvent, LoginPollResult, LoginQrSession, PluginManifest, ProxyPolicy, RoomInfo,
    StreamOptions, StreamSource,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{mpsc, oneshot};
use tracing::{info, warn};

#[derive(Debug, Clone)]
pub struct ResolvedRoom {
    pub plugin_id: String,
    pub room: RoomInfo,
    pub streams: Vec<StreamSource>,
    pub proxy_policy: ProxyPolicy,
}

enum ServiceCmd {
    ListPlugins {
        reply: oneshot::Sender<Vec<PluginManifest>>,
    },
    ResolveRoom {
        input: String,
        opts: StreamOptions,
        reply: oneshot::Sender<Result<ResolvedRoom>>,
    },
    StartDanmaku {
        session_key: String,
        plugin_id: String,
        room_id: String,
        reply: oneshot::Sender<Result<mpsc::UnboundedReceiver<DanmakuEvent>>>,
    },
    StopDanmaku {
        session_key: String,
    },
    PollFollows {
        /// (platform_or_url, room_id)
        items: Vec<(String, String)>,
        reply: oneshot::Sender<Vec<RoomInfo>>,
    },
    PollFollowsStream {
        items: Vec<(String, String)>,
        tx: mpsc::UnboundedSender<((String, String), RoomInfo)>,
    },
    GetHotRooms {
        plugin_id: String,
        limit: usize,
        reply: oneshot::Sender<Result<Vec<RoomInfo>>>,
    },
    StartQrLogin {
        plugin_id: String,
        reply: oneshot::Sender<Result<LoginQrSession>>,
    },
    PollQrLogin {
        plugin_id: String,
        session_id: String,
        reply: oneshot::Sender<Result<LoginPollResult>>,
    },
    SendMessage {
        plugin_id: String,
        room_id: String,
        content: String,
        reply: oneshot::Sender<Result<()>>,
    },
    Reload {
        settings: AppSettings,
        reply: oneshot::Sender<Result<Vec<PluginManifest>>>,
    },
}

/// Thread-safe handle to a background QuickJS plugin host running on a dedicated `LocalSet` thread.
#[derive(Clone)]
pub struct PluginService {
    tx: mpsc::UnboundedSender<ServiceCmd>,
}

impl PluginService {
    pub fn start(initial_settings: AppSettings) -> Result<Self> {
        let (tx, mut rx) = mpsc::unbounded_channel::<ServiceCmd>();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<()>>();

        std::thread::Builder::new()
            .name("maclive-plugin-service".into())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("failed to build plugin runtime");
                let local = tokio::task::LocalSet::new();

                local.block_on(&rt, async move {
                    let mut settings = initial_settings;
                    let mut plugins: HashMap<String, Arc<LoadedPlugin>> = HashMap::new();
                    let mut active_sessions: HashMap<String, String> = HashMap::new(); // session_key -> plugin_id

                    if let Err(e) = load_all_plugins(&mut plugins, &settings).await {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                    let _ = ready_tx.send(Ok(()));

                    // Tick periodically so QuickJS async background loops (WS recv/heartbeat) make steady progress
                    let mut ticker = tokio::time::interval(std::time::Duration::from_millis(16));

                    loop {
                        tokio::select! {
                            _ = ticker.tick() => {
                                // Poll active danmaku plugins so awaited Tokio WS futures resolve inside QuickJS
                                let active_pids: std::collections::HashSet<&String> =
                                    active_sessions.values().collect();
                                for pid in active_pids {
                                    if let Some(plugin) = plugins.get(pid) {
                                        let _ = tokio::time::timeout(
                                            std::time::Duration::from_millis(4),
                                            plugin.pump_pending_jobs(),
                                        ).await;
                                    }
                                }
                            }
                            maybe_cmd = rx.recv() => {
                                let Some(cmd) = maybe_cmd else {
                                    break;
                                };
                                match cmd {
                                    ServiceCmd::ListPlugins { reply } => {
                                        let mut list: Vec<PluginManifest> =
                                            plugins.values().map(|p| p.manifest.clone()).collect();
                                        list.sort_by(|a, b| a.id.cmp(&b.id));
                                        let _ = reply.send(list);
                                    }
                                    ServiceCmd::ResolveRoom { input, opts, reply } => {
                                        let res = resolve_across_plugins(&plugins, &settings, &input, &opts).await;
                                        let _ = reply.send(res);
                                    }
                                    ServiceCmd::StartDanmaku { session_key, plugin_id, room_id, reply } => {
                                        // Stop any previous danmaku bound to this session_key
                                        if let Some(prev_pid) = active_sessions.remove(&session_key) {
                                            if let Some(prev_plugin) = plugins.get(&prev_pid) {
                                                let _ = prev_plugin.stop_danmaku_session(&session_key).await;
                                            }
                                        }
                                        let res = match plugins.get(&plugin_id) {
                                            Some(plugin) => {
                                                let r = plugin.start_danmaku_session(&session_key, &room_id).await;
                                                if r.is_ok() {
                                                    active_sessions.insert(session_key, plugin_id);
                                                }
                                                r
                                            }
                                            None => Err(anyhow!("plugin not found: {plugin_id}")),
                                        };
                                        let _ = reply.send(res);
                                    }
                                    ServiceCmd::StopDanmaku { session_key } => {
                                        if let Some(prev_pid) = active_sessions.remove(&session_key) {
                                            if let Some(prev_plugin) = plugins.get(&prev_pid) {
                                                let _ = prev_plugin.stop_danmaku_session(&session_key).await;
                                            }
                                        }
                                    }
                                    ServiceCmd::PollFollows { items, reply } => {
                                        let mut results = Vec::new();
                                        for (url_or_platform, room_id) in items {
                                            if let Some(plugin) = find_plugin_for_platform_or_url(&plugins, &url_or_platform).await {
                                                if let Ok(info) = plugin.get_room_info(&room_id).await {
                                                    results.push(info);
                                                }
                                            }
                                        }
                                        let _ = reply.send(results);
                                    }
                                    ServiceCmd::PollFollowsStream { items, tx } => {
                                        // Group rooms by plugin so different platforms run concurrently
                                        // while rooms on the same QuickJS AsyncContext run sequentially
                                        // without context contention, streaming each room as soon as it resolves.
                                        let mut by_plugin: HashMap<
                                            String,
                                            (Arc<LoadedPlugin>, Vec<(String, String)>),
                                        > = HashMap::new();
                                        for (platform, room_id) in items {
                                            if let Some(plugin) =
                                                find_plugin_for_platform_or_url(&plugins, &platform)
                                                    .await
                                            {
                                                by_plugin
                                                    .entry(plugin.manifest.id.clone())
                                                    .or_insert_with(|| (plugin, Vec::new()))
                                                    .1
                                                    .push((platform, room_id));
                                            }
                                        }
                                        for (_pid, (plugin, group)) in by_plugin {
                                            let tx_group = tx.clone();
                                            tokio::task::spawn_local(async move {
                                                for (platform, room_id) in group {
                                                    match plugin.get_room_info(&room_id).await {
                                                        Ok(info) => {
                                                            let _ = tx_group
                                                                .send(((platform, room_id), info));
                                                        }
                                                        Err(e) => {
                                                            warn!(
                                                                platform = %platform,
                                                                room_id = %room_id,
                                                                error = %e,
                                                                "failed to poll room live status"
                                                            );
                                                        }
                                                    }
                                                }
                                            });
                                        }
                                        drop(tx);
                                    }
                                    ServiceCmd::StartQrLogin { plugin_id, reply } => {
                                        let res = match plugins.get(&plugin_id) {
                                            Some(p) => p.start_qr_login().await,
                                            None => Err(anyhow!("plugin not found: {plugin_id}")),
                                        };
                                        let _ = reply.send(res);
                                    }
                                    ServiceCmd::GetHotRooms { plugin_id, limit, reply } => {
                                        let res = match plugins.get(&plugin_id) {
                                            Some(p) => p.get_hot_rooms(limit).await,
                                            None => Err(anyhow!("plugin not found: {plugin_id}")),
                                        };
                                        let _ = reply.send(res);
                                    }
                                    ServiceCmd::PollQrLogin { plugin_id, session_id, reply } => {
                                        let res = match plugins.get(&plugin_id) {
                                            Some(p) => p.poll_qr_login(&session_id).await,
                                            None => Err(anyhow!("plugin not found: {plugin_id}")),
                                        };
                                        let _ = reply.send(res);
                                    }
                                    ServiceCmd::SendMessage { plugin_id, room_id, content, reply } => {
                                        let res = match plugins.get(&plugin_id) {
                                            Some(p) => p.send_message(&room_id, &content).await,
                                            None => Err(anyhow!("plugin not found: {plugin_id}")),
                                        };
                                        let _ = reply.send(res);
                                    }
                                    ServiceCmd::Reload { settings: new_settings, reply } => {
                                        for (skey, pid) in active_sessions.drain() {
                                            if let Some(p) = plugins.get(&pid) {
                                                let _ = p.stop_danmaku_session(&skey).await;
                                            }
                                        }
                                        settings = new_settings;
                                        plugins.clear();
                                        let res = load_all_plugins(&mut plugins, &settings).await.map(|()| {
                                            let mut list: Vec<PluginManifest> =
                                                plugins.values().map(|p| p.manifest.clone()).collect();
                                            list.sort_by(|a, b| a.id.cmp(&b.id));
                                            list
                                        });
                                        let _ = reply.send(res);
                                    }
                                }
                            }
                        }
                    }
                });
            })?;

        ready_rx.recv()??;
        Ok(Self { tx })
    }

    pub async fn list_plugins(&self) -> Vec<PluginManifest> {
        let (reply, rx) = oneshot::channel();
        let _ = self.tx.send(ServiceCmd::ListPlugins { reply });
        rx.await.unwrap_or_default()
    }

    pub async fn resolve_room(&self, input: String, opts: StreamOptions) -> Result<ResolvedRoom> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(ServiceCmd::ResolveRoom { input, opts, reply })
            .map_err(|_| anyhow!("plugin service stopped"))?;
        rx.await.map_err(|_| anyhow!("plugin service dropped reply"))?
    }

    pub async fn start_danmaku(
        &self,
        session_key: String,
        plugin_id: String,
        room_id: String,
    ) -> Result<mpsc::UnboundedReceiver<DanmakuEvent>> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(ServiceCmd::StartDanmaku {
                session_key,
                plugin_id,
                room_id,
                reply,
            })
            .map_err(|_| anyhow!("plugin service stopped"))?;
        rx.await.map_err(|_| anyhow!("plugin service dropped reply"))?
    }

    pub fn stop_danmaku(&self, session_key: String) {
        let _ = self.tx.send(ServiceCmd::StopDanmaku { session_key });
    }

    pub async fn poll_follows(&self, items: Vec<(String, String)>) -> Vec<RoomInfo> {
        let (reply, rx) = oneshot::channel();
        if self.tx.send(ServiceCmd::PollFollows { items, reply }).is_err() {
            return Vec::new();
        }
        rx.await.unwrap_or_default()
    }

    pub fn poll_follows_stream(
        &self,
        items: Vec<(String, String)>,
    ) -> mpsc::UnboundedReceiver<((String, String), RoomInfo)> {
        let (tx, rx) = mpsc::unbounded_channel();
        let _ = self.tx.send(ServiceCmd::PollFollowsStream { items, tx });
        rx
    }

    pub async fn start_qr_login(&self, plugin_id: String) -> Result<LoginQrSession> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(ServiceCmd::StartQrLogin { plugin_id, reply })
            .map_err(|_| anyhow!("plugin service stopped"))?;
        rx.await.map_err(|_| anyhow!("plugin service dropped reply"))?
    }

    pub async fn get_hot_rooms(&self, plugin_id: String, limit: usize) -> Result<Vec<RoomInfo>> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(ServiceCmd::GetHotRooms {
                plugin_id,
                limit,
                reply,
            })
            .map_err(|_| anyhow!("plugin service stopped"))?;
        rx.await.map_err(|_| anyhow!("plugin service dropped reply"))?
    }

    pub async fn poll_qr_login(
        &self,
        plugin_id: String,
        session_id: String,
    ) -> Result<LoginPollResult> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(ServiceCmd::PollQrLogin {
                plugin_id,
                session_id,
                reply,
            })
            .map_err(|_| anyhow!("plugin service stopped"))?;
        rx.await.map_err(|_| anyhow!("plugin service dropped reply"))?
    }

    pub async fn send_message(
        &self,
        plugin_id: String,
        room_id: String,
        content: String,
    ) -> Result<()> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(ServiceCmd::SendMessage {
                plugin_id,
                room_id,
                content,
                reply,
            })
            .map_err(|_| anyhow!("plugin service stopped"))?;
        rx.await.map_err(|_| anyhow!("plugin service dropped reply"))?
    }

    pub async fn reload(&self, settings: AppSettings) -> Result<Vec<PluginManifest>> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .send(ServiceCmd::Reload { settings, reply })
            .map_err(|_| anyhow!("plugin service stopped"))?;
        rx.await.map_err(|_| anyhow!("plugin service dropped reply"))?
    }
}

fn discover_plugin_roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut push_unique = |p: PathBuf| {
        if let Ok(canon) = p.canonicalize() {
            if canon.is_dir() && !roots.contains(&canon) {
                roots.push(canon);
            }
        }
    };

    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            push_unique(parent.join("../Resources/plugins"));
        }
    }

    push_unique(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../plugins"));

    if let Ok(cwd) = std::env::current_dir() {
        push_unique(cwd.join("plugins"));
    }

    // User override plugins directory (loaded last so it overrides built-in plugins)
    if let Some(data_dir) = dirs::data_dir() {
        push_unique(data_dir.join("MacLive").join("plugins"));
    }

    roots
}

fn load_cookies_for_manifest(manifest: &PluginManifest) -> HashMap<String, String> {
    let mut cookies = HashMap::new();
    for domain in &manifest.permissions.cookies {
        if let Some(val) = maclive_macos::load_cookie(domain) {
            cookies.insert(domain.clone(), val);
            continue;
        }
        // Env fallback for convenient CLI testing
        if domain.contains("bilibili") {
            if let Ok(val) = std::env::var("BILI_COOKIE") {
                cookies.insert(domain.clone(), val);
            }
        } else if domain.contains("twitch") {
            if let Ok(val) = std::env::var("TWITCH_COOKIE") {
                cookies.insert(domain.clone(), val);
            }
        }
    }
    cookies
}

async fn load_all_plugins(
    target: &mut HashMap<String, Arc<LoadedPlugin>>,
    settings: &AppSettings,
) -> Result<()> {
    for root in discover_plugin_roots() {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let dir = entry.path();
            let manifest_path = dir.join("manifest.json");
            if !dir.is_dir() || !manifest_path.is_file() {
                continue;
            }
            let Ok(raw) = std::fs::read_to_string(&manifest_path) else {
                continue;
            };
            let Ok(manifest) = serde_json::from_str::<PluginManifest>(&raw) else {
                warn!(path = %manifest_path.display(), "skipping invalid plugin manifest");
                continue;
            };
            if settings.is_plugin_uninstalled(&manifest.id) {
                continue;
            }
            let proxy = settings.proxy_for_plugin(&manifest.id);
            let cookies = load_cookies_for_manifest(&manifest);
            let config = settings.config_for_plugin(&manifest.id);
            match LoadedPlugin::load_from_dir_with_config(&dir, &proxy, cookies, config).await {
                Ok(plugin) => {
                    info!(
                        id = %plugin.manifest.id,
                        version = %plugin.manifest.version,
                        proxy = ?proxy,
                        "loaded plugin"
                    );
                    target.insert(plugin.manifest.id.clone(), Arc::new(plugin));
                }
                Err(e) => {
                    warn!(path = %dir.display(), error = %e, "failed to load plugin");
                }
            }
        }
    }
    Ok(())
}

async fn resolve_across_plugins(
    plugins: &HashMap<String, Arc<LoadedPlugin>>,
    settings: &AppSettings,
    raw_input: &str,
    opts: &StreamOptions,
) -> Result<ResolvedRoom> {
    let normalized = maclive_core::normalize_room_input(raw_input);
    let input = normalized.as_str();
    let mut keys: Vec<&String> = plugins.keys().collect();
    keys.sort();

    for key in keys {
        if settings.is_plugin_disabled(key) {
            continue;
        }
        let plugin = &plugins[key];
        if let Ok(Some(room_id)) = plugin.match_input(input).await {
            let proxy_policy = settings.proxy_for_plugin(&plugin.manifest.id);
            if let Some((room, streams)) = plugin.resolve_v2(&room_id, opts).await? {
                return Ok(ResolvedRoom {
                    plugin_id: plugin.manifest.id.clone(),
                    room,
                    streams,
                    proxy_policy,
                });
            }
            let room = plugin.get_room_info(&room_id).await?;
            let streams = plugin.get_streams(&room.room_id, opts).await?;
            return Ok(ResolvedRoom {
                plugin_id: plugin.manifest.id.clone(),
                room,
                streams,
                proxy_policy,
            });
        }
    }

    Err(anyhow!(
        "没有已启用插件可识别该地址：{input}"
    ))
}

async fn find_plugin_for_platform_or_url(
    plugins: &HashMap<String, Arc<LoadedPlugin>>,
    platform_or_url: &str,
) -> Option<Arc<LoadedPlugin>> {
    let lower = platform_or_url.to_ascii_lowercase();
    for plugin in plugins.values() {
        if plugin.manifest.id.to_ascii_lowercase().contains(&lower) {
            return Some(plugin.clone());
        }
        if let Ok(Some(_)) = plugin.match_input(platform_or_url).await {
            return Some(plugin.clone());
        }
    }
    None
}
