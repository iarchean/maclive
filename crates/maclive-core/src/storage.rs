use crate::{LiveStatus, ProxyPolicy, RoomInfo};
use anyhow::{Context, Result};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FollowedRoom {
    pub platform: String,
    pub room_id: String,
    pub url: String,
    pub group_name: String,
    pub title: String,
    pub anchor_name: String,
    pub category: Option<String>,
    pub status: LiveStatus,
    pub viewer_count: Option<u64>,
    pub pinned: bool,
    pub last_checked_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentRoom {
    pub platform: String,
    pub room_id: String,
    pub url: String,
    pub title: String,
    pub anchor_name: String,
    pub watched_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    #[serde(default)]
    pub plugin_proxies: HashMap<String, ProxyPolicy>,
    #[serde(default = "default_volume")]
    pub volume: u32,
    #[serde(default = "default_true")]
    pub danmaku_enabled: bool,
    #[serde(default = "default_font_size")]
    pub danmaku_font_size: f32,
    #[serde(default = "default_opacity")]
    pub danmaku_opacity: f32,
    #[serde(default = "default_area_ratio")]
    pub danmaku_area_ratio: f32,
    #[serde(default)]
    pub blocked_keywords: Vec<String>,
    #[serde(default)]
    pub blocked_regexes: Vec<String>,
    #[serde(default)]
    pub blocked_users: Vec<String>,
    #[serde(default = "default_registries")]
    pub plugin_registries: Vec<String>,
    #[serde(default = "default_true")]
    pub notifications_enabled: bool,
    #[serde(default)]
    pub recording_dir: Option<String>,
    #[serde(default = "default_dvr_cache_mb")]
    pub dvr_cache_mb: u32,
    #[serde(default)]
    pub disabled_plugins: Vec<String>,
    #[serde(default)]
    pub uninstalled_plugins: Vec<String>,
    #[serde(default)]
    pub pinned_rooms: Vec<String>,
    #[serde(default)]
    pub plugin_configs: HashMap<String, HashMap<String, String>>,
}

fn default_registries() -> Vec<String> {
    vec!["https://maclive.archeanz.com/registry.json".into()]
}

fn default_volume() -> u32 {
    80
}
fn default_true() -> bool {
    true
}
fn default_font_size() -> f32 {
    20.0
}
fn default_opacity() -> f32 {
    0.92
}
fn default_area_ratio() -> f32 {
    0.50
}
fn default_dvr_cache_mb() -> u32 {
    512
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            plugin_proxies: HashMap::new(),
            volume: default_volume(),
            danmaku_enabled: true,
            danmaku_font_size: default_font_size(),
            danmaku_opacity: default_opacity(),
            danmaku_area_ratio: default_area_ratio(),
            blocked_keywords: Vec::new(),
            blocked_regexes: Vec::new(),
            blocked_users: Vec::new(),
            plugin_registries: default_registries(),
            notifications_enabled: true,
            recording_dir: None,
            dvr_cache_mb: default_dvr_cache_mb(),
            disabled_plugins: Vec::new(),
            uninstalled_plugins: Vec::new(),
            pinned_rooms: Vec::new(),
            plugin_configs: HashMap::new(),
        }
    }
}

impl AppSettings {
    pub fn proxy_for_plugin(&self, _plugin_id: &str) -> ProxyPolicy {
        // Always inherit macOS system proxy automatically (direct when no system proxy is active).
        ProxyPolicy::InheritSystem
    }

    pub fn is_plugin_disabled(&self, plugin_id: &str) -> bool {
        self.disabled_plugins.iter().any(|id| id == plugin_id)
    }

    pub fn is_plugin_uninstalled(&self, plugin_id: &str) -> bool {
        self.uninstalled_plugins.iter().any(|id| id == plugin_id)
    }

    pub fn pin_key(platform: &str, room_id: &str) -> String {
        format!("{platform}:{room_id}")
    }

    pub fn is_room_pinned(&self, platform: &str, room_id: &str) -> bool {
        let key = Self::pin_key(platform, room_id);
        self.pinned_rooms.iter().any(|k| k == &key)
    }

    pub fn toggle_pin_room(&mut self, platform: &str, room_id: &str) -> bool {
        let key = Self::pin_key(platform, room_id);
        if let Some(pos) = self.pinned_rooms.iter().position(|k| k == &key) {
            self.pinned_rooms.remove(pos);
            false
        } else {
            self.pinned_rooms.push(key);
            true
        }
    }

    pub fn config_for_plugin(&self, plugin_id: &str) -> HashMap<String, String> {
        self.plugin_configs
            .get(plugin_id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn recordings_path(&self) -> PathBuf {
        if let Some(custom) = &self.recording_dir {
            if !custom.trim().is_empty() {
                return PathBuf::from(custom);
            }
        }
        dirs::video_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join("Movies")))
            .unwrap_or_else(|| PathBuf::from("/tmp"))
            .join("MacLive")
    }
}

pub struct AppStore {
    conn: Connection,
}

impl AppStore {
    pub fn open_default() -> Result<Self> {
        let base = dirs::data_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join(".maclive")))
            .unwrap_or_else(|| PathBuf::from("/tmp/maclive"));
        let dir = base.join("MacLive");
        std::fs::create_dir_all(&dir)?;
        Self::open(dir.join("maclive.db"))
    }

    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let conn = Connection::open(path.as_ref())
            .with_context(|| format!("failed to open sqlite db at {}", path.as_ref().display()))?;
        let store = Self { conn };
        store.migrate()?;
        Ok(store)
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let store = Self { conn };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&self) -> Result<()> {
        self.conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS followed_rooms (
                platform TEXT NOT NULL,
                room_id TEXT NOT NULL,
                url TEXT NOT NULL,
                group_name TEXT NOT NULL DEFAULT '默认分组',
                title TEXT NOT NULL DEFAULT '',
                anchor_name TEXT NOT NULL DEFAULT '',
                category TEXT,
                status TEXT NOT NULL DEFAULT 'unknown',
                viewer_count INTEGER,
                pinned INTEGER NOT NULL DEFAULT 0,
                last_checked_at INTEGER NOT NULL DEFAULT 0,
                created_at INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (platform, room_id)
            );

            CREATE TABLE IF NOT EXISTS recent_rooms (
                platform TEXT NOT NULL,
                room_id TEXT NOT NULL,
                url TEXT NOT NULL,
                title TEXT NOT NULL DEFAULT '',
                anchor_name TEXT NOT NULL DEFAULT '',
                watched_at INTEGER NOT NULL DEFAULT 0,
                PRIMARY KEY (platform, room_id)
            );

            CREATE TABLE IF NOT EXISTS kv_settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            "#,
        )?;
        Ok(())
    }

    pub fn upsert_follow(&self, room: &RoomInfo, group_name: Option<&str>) -> Result<()> {
        let now = now_unix();
        let group = group_name.unwrap_or("默认分组");
        let status_str = status_to_str(room.status);
        self.conn.execute(
            r#"
            INSERT INTO followed_rooms
                (platform, room_id, url, group_name, title, anchor_name, category, status, viewer_count, last_checked_at, created_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)
            ON CONFLICT(platform, room_id) DO UPDATE SET
                url = excluded.url,
                title = excluded.title,
                anchor_name = excluded.anchor_name,
                category = excluded.category,
                status = excluded.status,
                viewer_count = excluded.viewer_count,
                last_checked_at = excluded.last_checked_at
            "#,
            params![
                room.platform,
                room.room_id,
                room.url,
                group,
                room.title,
                room.anchor_name,
                room.category,
                status_str,
                room.viewer_count.map(|v| v as i64),
                now as i64,
            ],
        )?;
        Ok(())
    }

    pub fn remove_follow(&self, platform: &str, room_id: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM followed_rooms WHERE platform = ?1 AND room_id = ?2",
            params![platform, room_id],
        )?;
        Ok(())
    }

    pub fn is_followed(&self, platform: &str, room_id: &str) -> Result<bool> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(1) FROM followed_rooms WHERE platform = ?1 AND room_id = ?2",
            params![platform, room_id],
            |row| row.get(0),
        )?;
        Ok(count > 0)
    }

    pub fn update_follow_status(
        &self,
        platform: &str,
        room_id: &str,
        status: LiveStatus,
        title: Option<&str>,
        viewer_count: Option<u64>,
    ) -> Result<()> {
        let now = now_unix() as i64;
        let status_str = status_to_str(status);
        if let Some(t) = title {
            self.conn.execute(
                "UPDATE followed_rooms SET status = ?1, title = ?2, viewer_count = COALESCE(?3, viewer_count), last_checked_at = ?4 WHERE platform = ?5 AND room_id = ?6",
                params![status_str, t, viewer_count.map(|v| v as i64), now, platform, room_id],
            )?;
        } else {
            self.conn.execute(
                "UPDATE followed_rooms SET status = ?1, viewer_count = COALESCE(?2, viewer_count), last_checked_at = ?3 WHERE platform = ?4 AND room_id = ?5",
                params![status_str, viewer_count.map(|v| v as i64), now, platform, room_id],
            )?;
        }
        Ok(())
    }

    pub fn list_follows(&self) -> Result<Vec<FollowedRoom>> {
        let mut stmt = self.conn.prepare(
            r#"
            SELECT platform, room_id, url, group_name, title, anchor_name, category, status, viewer_count, pinned, last_checked_at
            FROM followed_rooms
            ORDER BY
                CASE status WHEN 'live' THEN 0 WHEN 'replay' THEN 1 ELSE 2 END,
                pinned DESC,
                COALESCE(viewer_count, 0) DESC,
                created_at DESC
            "#,
        )?;
        let rows = stmt.query_map([], |row| {
            let status_raw: String = row.get(7)?;
            let viewers: Option<i64> = row.get(8)?;
            let pinned_int: i64 = row.get(9)?;
            let checked: i64 = row.get(10)?;
            Ok(FollowedRoom {
                platform: row.get(0)?,
                room_id: row.get(1)?,
                url: row.get(2)?,
                group_name: row.get(3)?,
                title: row.get(4)?,
                anchor_name: row.get(5)?,
                category: row.get(6)?,
                status: str_to_status(&status_raw),
                viewer_count: viewers.map(|v| v.max(0) as u64),
                pinned: pinned_int != 0,
                last_checked_at: checked.max(0) as u64,
            })
        })?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    pub fn record_recent(&self, room: &RoomInfo) -> Result<()> {
        let now = now_unix() as i64;
        self.conn.execute(
            r#"
            INSERT INTO recent_rooms (platform, room_id, url, title, anchor_name, watched_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(platform, room_id) DO UPDATE SET
                url = excluded.url,
                title = excluded.title,
                anchor_name = excluded.anchor_name,
                watched_at = excluded.watched_at
            "#,
            params![
                room.platform,
                room.room_id,
                room.url,
                room.title,
                room.anchor_name,
                now,
            ],
        )?;
        Ok(())
    }

    pub fn list_recent(&self, limit: usize) -> Result<Vec<RecentRoom>> {
        let mut stmt = self.conn.prepare(
            "SELECT platform, room_id, url, title, anchor_name, watched_at FROM recent_rooms ORDER BY watched_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map([limit as i64], |row| {
            let ts: i64 = row.get(5)?;
            Ok(RecentRoom {
                platform: row.get(0)?,
                room_id: row.get(1)?,
                url: row.get(2)?,
                title: row.get(3)?,
                anchor_name: row.get(4)?,
                watched_at: ts.max(0) as u64,
            })
        })?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        Ok(out)
    }

    pub fn clear_recent(&self) -> Result<()> {
        self.conn.execute("DELETE FROM recent_rooms", [])?;
        Ok(())
    }

    /// Clears all recent history entries except those whose `platform:room_id` key is in `keep_keys`.
    pub fn clear_recent_unpinned(&self, keep_keys: &[String]) -> Result<()> {
        if keep_keys.is_empty() {
            return self.clear_recent();
        }
        let all = self.list_recent(500)?;
        for r in all {
            let key = AppSettings::pin_key(&r.platform, &r.room_id);
            if !keep_keys.iter().any(|k| k == &key) {
                self.conn.execute(
                    "DELETE FROM recent_rooms WHERE platform = ?1 AND room_id = ?2",
                    params![r.platform, r.room_id],
                )?;
            }
        }
        Ok(())
    }

    pub fn load_settings(&self) -> Result<AppSettings> {
        let mut stmt = self
            .conn
            .prepare("SELECT value FROM kv_settings WHERE key = 'app_settings'")?;
        let mut rows = stmt.query([])?;
        if let Some(row) = rows.next()? {
            let raw: String = row.get(0)?;
            Ok(serde_json::from_str(&raw).unwrap_or_default())
        } else {
            Ok(AppSettings::default())
        }
    }

    pub fn save_settings(&self, settings: &AppSettings) -> Result<()> {
        let raw = serde_json::to_string(settings)?;
        self.conn.execute(
            "INSERT INTO kv_settings (key, value) VALUES ('app_settings', ?1) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![raw],
        )?;
        Ok(())
    }

    /// Exports all followed rooms to a portable JSON document.
    pub fn export_follows_json(&self) -> Result<String> {
        let follows = self.list_follows()?;
        let payload = serde_json::json!({
            "format": "maclive-follows-v1",
            "follows": follows,
        });
        Ok(serde_json::to_string_pretty(&payload)?)
    }

    /// Imports followed rooms from either MacLive JSON export or IINA+ bookmark JSON.
    pub fn import_follows_json(&self, raw: &str) -> Result<usize> {
        let value: serde_json::Value = serde_json::from_str(raw)?;
        let mut imported = 0usize;

        // Format 1: MacLive { "follows": [FollowedRoom...] }
        if let Some(arr) = value.get("follows").and_then(|v| v.as_array()) {
            for item in arr {
                if let Ok(f) = serde_json::from_value::<FollowedRoom>(item.clone()) {
                    let info = RoomInfo {
                        platform: f.platform,
                        room_id: f.room_id,
                        title: f.title,
                        anchor_name: f.anchor_name,
                        anchor_avatar: None,
                        cover_url: None,
                        category: f.category,
                        status: f.status,
                        viewer_count: f.viewer_count,
                        url: f.url,
                    };
                    self.upsert_follow(&info, Some(&f.group_name))?;
                    imported += 1;
                }
            }
            return Ok(imported);
        }

        // Format 2: Raw array (MacLive FollowedRoom[] or IINA+ Bookmark[] with { url, remark/title })
        if let Some(arr) = value.as_array() {
            for item in arr {
                if let Ok(f) = serde_json::from_value::<FollowedRoom>(item.clone()) {
                    let info = RoomInfo {
                        platform: f.platform,
                        room_id: f.room_id,
                        title: f.title,
                        anchor_name: f.anchor_name,
                        anchor_avatar: None,
                        cover_url: None,
                        category: f.category,
                        status: f.status,
                        viewer_count: f.viewer_count,
                        url: f.url,
                    };
                    self.upsert_follow(&info, Some(&f.group_name))?;
                    imported += 1;
                    continue;
                }
                if let Some(url) = item.get("url").and_then(|u| u.as_str()) {
                    if let Some((platform, room_id)) = infer_platform_and_room(url) {
                        let remark = item
                            .get("remark")
                            .or_else(|| item.get("title"))
                            .and_then(|v| v.as_str())
                            .unwrap_or(&room_id);
                        let info = RoomInfo {
                            platform,
                            room_id: room_id.clone(),
                            title: remark.to_string(),
                            anchor_name: remark.to_string(),
                            anchor_avatar: None,
                            cover_url: item
                                .get("cover")
                                .and_then(|v| v.as_str())
                                .map(String::from),
                            category: None,
                            status: LiveStatus::Unknown,
                            viewer_count: None,
                            url: url.to_string(),
                        };
                        self.upsert_follow(&info, Some("IINA+ 导入"))?;
                        imported += 1;
                    }
                }
            }
        }
        Ok(imported)
    }
}

fn infer_platform_and_room(raw_url: &str) -> Option<(String, String)> {
    let u = url::Url::parse(raw_url).ok()?;
    let host = u.host_str()?.to_ascii_lowercase();
    let segs: Vec<&str> = u.path().split('/').filter(|s| !s.is_empty()).collect();
    if host.contains("bilibili.com") {
        let rid = segs.last()?.to_string();
        return Some(("bilibili".into(), rid));
    }
    if host.contains("twitch.tv") {
        let login = segs.first()?.to_ascii_lowercase();
        return Some(("twitch".into(), login));
    }
    if host.contains("douyu.com") {
        if let Some((_, rid)) = u.query_pairs().find(|(k, _)| k == "rid") {
            return Some(("douyu".into(), rid.into_owned()));
        }
        let rid = segs.last()?.to_string();
        return Some(("douyu".into(), rid));
    }
    if host.contains("huya.com") {
        let rid = segs.first()?.to_string();
        return Some(("huya".into(), rid));
    }
    if host.contains("douyin.com") {
        if let Some(rid) = segs.last() {
            if !rid.is_empty() && rid.chars().all(|c| c.is_ascii_digit()) {
                return Some(("douyin".into(), (*rid).to_string()));
            }
        }
    }
    if host.contains("tiktok.com") {
        if let Some(first) = segs.first() {
            if let Some(user) = first.strip_prefix('@') {
                return Some(("tiktok".into(), user.to_string()));
            }
        }
    }
    if host.contains("youtube.com") || host.contains("youtu.be") {
        if let Some((_, vid)) = u.query_pairs().find(|(k, _)| k == "v") {
            return Some(("youtube".into(), vid.into_owned()));
        }
        if let Some(first) = segs.first() {
            return Some(("youtube".into(), (*first).to_string()));
        }
    }
    None
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn status_to_str(status: LiveStatus) -> &'static str {
    match status {
        LiveStatus::Live => "live",
        LiveStatus::Offline => "offline",
        LiveStatus::Replay => "replay",
        LiveStatus::Unknown => "unknown",
    }
}

fn str_to_status(s: &str) -> LiveStatus {
    match s {
        "live" => LiveStatus::Live,
        "offline" => LiveStatus::Offline,
        "replay" => LiveStatus::Replay,
        _ => LiveStatus::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqlite_follow_recent_and_settings_roundtrip() {
        let store = AppStore::open_in_memory().unwrap();
        let room = RoomInfo {
            platform: "bilibili".into(),
            room_id: "24158116".into(),
            title: "DOTA2 Live".into(),
            anchor_name: "XG".into(),
            anchor_avatar: None,
            cover_url: None,
            category: Some("DOTA2".into()),
            status: LiveStatus::Live,
            viewer_count: Some(12345),
            url: "https://live.bilibili.com/24158116".into(),
        };
        store.upsert_follow(&room, Some("电竞")).unwrap();
        assert!(store.is_followed("bilibili", "24158116").unwrap());

        let follows = store.list_follows().unwrap();
        assert_eq!(follows.len(), 1);
        assert_eq!(follows[0].group_name, "电竞");
        assert_eq!(follows[0].status, LiveStatus::Live);

        store.record_recent(&room).unwrap();
        assert_eq!(store.list_recent(10).unwrap().len(), 1);

        let mut settings = AppSettings::default();
        settings.dvr_cache_mb = 1024;
        settings
            .disabled_plugins
            .push("com.maclive.plugin.douyu".into());
        store.save_settings(&settings).unwrap();
        let loaded = store.load_settings().unwrap();
        assert_eq!(
            loaded.proxy_for_plugin("com.maclive.plugin.twitch"),
            ProxyPolicy::InheritSystem
        );
        assert_eq!(loaded.dvr_cache_mb, 1024);
        assert!(loaded.is_plugin_disabled("com.maclive.plugin.douyu"));

        // Export & re-import MacLive JSON + IINA+ bookmark format
        let exported = store.export_follows_json().unwrap();
        let store2 = AppStore::open_in_memory().unwrap();
        assert_eq!(store2.import_follows_json(&exported).unwrap(), 1);

        let iinaplus_sample = r#"[
            {"url": "https://live.bilibili.com/6", "remark": "LPL官方"},
            {"url": "https://www.twitch.tv/esl_dota2", "title": "ESL Dota2"},
            {"url": "https://www.douyu.com/9999", "remark": "YYF"},
            {"url": "https://www.youtube.com/watch?v=jfKfPfyJRdk", "remark": "Lofi Girl"}
        ]"#;
        assert_eq!(store2.import_follows_json(iinaplus_sample).unwrap(), 4);
        assert_eq!(store2.list_follows().unwrap().len(), 5);
    }
}
