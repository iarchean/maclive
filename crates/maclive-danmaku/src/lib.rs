pub mod emote_cache;

use maclive_core::{DanmakuEvent, DanmakuKind, MessageSegment};
use regex::Regex;
use std::collections::{HashMap, VecDeque};

#[derive(Debug, Clone)]
pub struct DanmakuConfig {
    pub enabled: bool,
    pub font_size: f32,
    pub line_height: f32,
    pub max_area_ratio: f32,
    pub scroll_duration_secs: f32,
    pub opacity: f32,
    pub dedup_window_secs: f32,
    pub blocked_keywords: Vec<String>,
    pub blocked_regexes: Vec<String>,
    pub blocked_users: Vec<String>,
    pub show_top_bottom: bool,
}

impl Default for DanmakuConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            font_size: 20.0,
            line_height: 28.0,
            max_area_ratio: 0.55,
            scroll_duration_secs: 9.0,
            opacity: 0.92,
            dedup_window_secs: 3.0,
            blocked_keywords: Vec::new(),
            blocked_regexes: Vec::new(),
            blocked_users: Vec::new(),
            show_top_bottom: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ActiveDanmaku {
    pub id: u64,
    pub kind: DanmakuKind,
    pub text: String,
    pub segments: Vec<MessageSegment>,
    pub color: u32,
    pub track: usize,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub speed_px_per_sec: f32,
    pub repeat_count: u32,
    pub spawned_at: f32,
    pub ttl_secs: f32,
}

impl ActiveDanmaku {
    pub fn display_text(&self) -> String {
        if self.repeat_count > 1 {
            format!("{} ×{}", self.text, self.repeat_count)
        } else {
            self.text.clone()
        }
    }
}

pub struct DanmakuEngine {
    pub config: DanmakuConfig,
    compiled_regexes: Vec<Regex>,
    next_id: u64,
    elapsed_secs: f32,
    viewport_width: f32,
    viewport_height: f32,
    active: Vec<ActiveDanmaku>,
    chat_history: VecDeque<DanmakuEvent>,
    max_chat_history: usize,
    recent_text_map: HashMap<String, u64>,
}

impl DanmakuEngine {
    pub fn new(config: DanmakuConfig) -> Self {
        let compiled_regexes = compile_regex_list(&config.blocked_regexes);
        Self {
            config,
            compiled_regexes,
            next_id: 1,
            elapsed_secs: 0.0,
            viewport_width: 1280.0,
            viewport_height: 720.0,
            active: Vec::new(),
            chat_history: VecDeque::with_capacity(256),
            max_chat_history: 300,
            recent_text_map: HashMap::new(),
        }
    }

    pub fn update_filters(
        &mut self,
        keywords: Vec<String>,
        regexes: Vec<String>,
        users: Vec<String>,
    ) {
        self.config.blocked_keywords = keywords;
        self.compiled_regexes = compile_regex_list(&regexes);
        self.config.blocked_regexes = regexes;
        self.config.blocked_users = users;
    }

    pub fn set_viewport(&mut self, width: f32, height: f32) {
        self.viewport_width = width.max(320.0);
        self.viewport_height = height.max(180.0);
    }

    pub fn push(&mut self, event: DanmakuEvent) {
        let text = event.plain_text();
        let trimmed = text.trim();
        if trimmed.is_empty() && event.segments.is_empty() {
            return;
        }
        if self.is_blocked(event.sender.as_deref(), trimmed) {
            return;
        }

        if self.chat_history.len() >= self.max_chat_history {
            self.chat_history.pop_front();
        }
        self.chat_history.push_back(event.clone());

        if !self.config.enabled {
            return;
        }

        let is_fixed = matches!(event.kind, DanmakuKind::Top | DanmakuKind::Bottom);
        if is_fixed && !self.config.show_top_bottom {
            return;
        }
        if !matches!(
            event.kind,
            DanmakuKind::Scroll | DanmakuKind::Top | DanmakuKind::Bottom
        ) {
            return;
        }

        // Anti-spam dedup aggregation within dedup_window_secs
        let key = trimmed.to_lowercase();
        if !key.is_empty() {
            if let Some(&existing_id) = self.recent_text_map.get(&key) {
                if let Some(item) = self.active.iter_mut().find(|d| d.id == existing_id) {
                    if self.elapsed_secs - item.spawned_at <= self.config.dedup_window_secs {
                        item.repeat_count += 1;
                        item.width =
                            estimate_segments_width(&item.segments, self.config.font_size) + 40.0;
                        return;
                    }
                }
            }
        }

        let track_count = ((self.viewport_height * self.config.max_area_ratio)
            / self.config.line_height)
            .floor()
            .max(1.0) as usize;

        let width = estimate_segments_width(&event.segments, self.config.font_size);
        let color = parse_hex_color(event.color.as_deref()).unwrap_or(0xFFFFFF);

        if is_fixed {
            let track = (self.next_id as usize) % track_count.min(4).max(1);
            let y = if event.kind == DanmakuKind::Top {
                56.0 + (track as f32) * self.config.line_height
            } else {
                (self.viewport_height - 96.0 - (track as f32) * self.config.line_height).max(80.0)
            };
            let id = self.next_id;
            self.next_id += 1;
            self.active.push(ActiveDanmaku {
                id,
                kind: event.kind,
                text: trimmed.to_string(),
                segments: event.segments,
                color,
                track,
                x: ((self.viewport_width - width) * 0.5).max(12.0),
                y,
                width,
                speed_px_per_sec: 0.0,
                repeat_count: 1,
                spawned_at: self.elapsed_secs,
                ttl_secs: 4.5,
            });
            return;
        }

        let speed = (self.viewport_width + width) / self.config.scroll_duration_secs.max(2.0);
        let Some(track) = self.pick_track(track_count, width, speed) else {
            return;
        };

        let id = self.next_id;
        self.next_id += 1;
        if !key.is_empty() {
            self.recent_text_map.insert(key, id);
        }
        self.active.push(ActiveDanmaku {
            id,
            kind: DanmakuKind::Scroll,
            text: trimmed.to_string(),
            segments: event.segments,
            color,
            track,
            x: self.viewport_width + 12.0,
            y: 52.0 + (track as f32) * self.config.line_height,
            width,
            speed_px_per_sec: speed,
            repeat_count: 1,
            spawned_at: self.elapsed_secs,
            ttl_secs: 30.0,
        });
    }

    pub fn tick(&mut self, dt_secs: f32) {
        let dt = dt_secs.clamp(0.0, 0.1);
        self.elapsed_secs += dt;
        for item in &mut self.active {
            if item.kind == DanmakuKind::Scroll {
                item.x -= item.speed_px_per_sec * dt;
            }
        }
        let now = self.elapsed_secs;
        self.active.retain(|item| match item.kind {
            DanmakuKind::Scroll => item.x + item.width > -24.0,
            _ => now - item.spawned_at < item.ttl_secs,
        });
        let active_ids: Vec<u64> = self.active.iter().map(|d| d.id).collect();
        self.recent_text_map.retain(|_, id| active_ids.contains(id));
    }

    pub fn active_items(&self) -> &[ActiveDanmaku] {
        &self.active
    }

    pub fn chat_history(&self) -> &VecDeque<DanmakuEvent> {
        &self.chat_history
    }

    fn is_blocked(&self, sender: Option<&str>, text: &str) -> bool {
        if let Some(user) = sender {
            if self
                .config
                .blocked_users
                .iter()
                .any(|u| !u.is_empty() && u.eq_ignore_ascii_case(user))
            {
                return true;
            }
        }
        let lower = text.to_lowercase();
        if self
            .config
            .blocked_keywords
            .iter()
            .any(|kw| !kw.is_empty() && lower.contains(&kw.to_lowercase()))
        {
            return true;
        }
        self.compiled_regexes.iter().any(|re| re.is_match(text))
    }

    fn pick_track(&self, track_count: usize, _width: f32, new_speed: f32) -> Option<usize> {
        let margin = 28.0;
        for track in 0..track_count {
            let mut occupied = false;
            for item in self
                .active
                .iter()
                .filter(|d| d.kind == DanmakuKind::Scroll && d.track == track)
            {
                let tail_x = item.x + item.width;
                if tail_x + margin > self.viewport_width {
                    occupied = true;
                    break;
                }
                if new_speed > item.speed_px_per_sec {
                    let old_time_left = (tail_x.max(0.0)) / item.speed_px_per_sec;
                    let gap = self.viewport_width - tail_x - margin;
                    if (new_speed - item.speed_px_per_sec) * old_time_left > gap {
                        occupied = true;
                        break;
                    }
                }
            }
            if !occupied {
                return Some(track);
            }
        }
        None
    }
}

fn compile_regex_list(patterns: &[String]) -> Vec<Regex> {
    patterns
        .iter()
        .filter(|p| !p.trim().is_empty())
        .filter_map(|p| Regex::new(p).ok())
        .collect()
}

fn estimate_segments_width(segments: &[MessageSegment], font_size: f32) -> f32 {
    let mut total = 0.0f32;
    for seg in segments {
        match seg {
            MessageSegment::Text { text } => {
                let units: f32 = text
                    .chars()
                    .map(|c| if c.is_ascii() { 0.58 } else { 1.02 })
                    .sum();
                total += units * font_size;
            }
            MessageSegment::Emote { width, .. } => {
                total += width.map(|w| w as f32).unwrap_or(font_size * 1.2) + 4.0;
            }
        }
    }
    total.max(font_size)
}

fn parse_hex_color(input: Option<&str>) -> Option<u32> {
    let s = input?.trim().trim_start_matches('#');
    u32::from_str_radix(s, 16).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_event(text: &str, sender: &str) -> DanmakuEvent {
        DanmakuEvent {
            id: None,
            kind: DanmakuKind::Scroll,
            sender: Some(sender.into()),
            sender_color: None,
            color: Some("#66CCFF".into()),
            segments: vec![MessageSegment::Text { text: text.into() }],
            price_label: None,
            timestamp_ms: 0,
        }
    }

    #[test]
    fn dedup_regex_and_user_filter_work() {
        let mut cfg = DanmakuConfig::default();
        cfg.blocked_keywords = vec!["广告".into()];
        cfg.blocked_regexes = vec![r"^\d{6,}$".into()];
        cfg.blocked_users = vec!["SpamBot".into()];

        let mut engine = DanmakuEngine::new(cfg);
        engine.set_viewport(1280.0, 720.0);

        engine.push(make_event("买广告加V", "u1"));
        engine.push(make_event("12345678", "u2"));
        engine.push(make_event("hello", "spambot"));
        assert_eq!(engine.active_items().len(), 0);

        engine.push(make_event("666", "u3"));
        engine.push(make_event("666", "u4"));
        assert_eq!(engine.active_items().len(), 1);
        assert_eq!(engine.active_items()[0].repeat_count, 2);

        engine.push(make_event("换一条弹幕", "u5"));
        assert_eq!(engine.active_items().len(), 2);
        assert_ne!(
            engine.active_items()[0].track,
            engine.active_items()[1].track
        );
    }
}
