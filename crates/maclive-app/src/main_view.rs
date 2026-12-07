use crate::backend::{
    AppBackend, ResolveOutcome, format_viewers, local_timestamp_ymd_hms, make_highlight_output_path,
    make_recording_final_path, make_recording_start_path,
};
use crate::icons::{self, icon};
use crate::theme::{self, short_stream_label};
use gpui::prelude::*;
use gpui::{
    Bounds, Context, FocusHandle, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Transformation, Window, canvas, div, img, px, radians,
    rgb, rgba, surface,
};
use maclive_core::storage::RecentRoom;
use maclive_core::{
    DanmakuEvent, DanmakuKind, LiveStatus, LoginQrSession, MessageSegment, PluginManifest,
    ProxyPolicy, RoomInfo, StreamSource,
};
use maclive_danmaku::{DanmakuConfig, DanmakuEngine};
use maclive_player::highlight::{
    DanmakuExcitementTracker, HighlightAnalysis, RollingReplayBuffer, analyze_highlights,
    export_highlight_compilation, export_instant_replay,
};
use maclive_player::{MpvPlayer, PlaybackTimeline};
use maclive_plugin::registry::{
    PluginRegistryIndex, RegistryPluginEntry, user_plugins_dir,
};
use qrcode::{Color as QrColor, QrCode};
use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tracing::{info, warn};

const HUD_IDLE_HIDE_SECS: f32 = 2.6;
const TOAST_LIFETIME_SECS: f32 = 2.4;
const VOLUME_SLIDER_WIDTH: f32 = 82.0;
const DM_SLIDER_WIDTH: f32 = 128.0;
const DM_HOVER_CLOSE_GRACE_SECS: f32 = 0.24;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WindowMode {
    Launcher,
    Player,
    Settings,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    General,
    Plugins,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PluginsSubTab {
    Installed,
    Market,
}

#[derive(Clone, PartialEq, Eq)]
enum TextTarget {
    None,
    QuickOpen,
    RecordingDir,
    FilterKeyword,
    FilterRegex,
    FilterUser,
    RegistryUrl,
    ManualCookieDomain(String),
    PluginSetting(String, String),
}

#[derive(Clone)]
struct PendingPluginInstall {
    entry: RegistryPluginEntry,
    already_installed_disabled: bool,
    original_input: String,
    installing: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DragControl {
    None,
    Volume,
    Timeline,
    DanmakuOpacity,
    DanmakuFontSize,
}

struct RecordingSession {
    start_path: PathBuf,
    base_dir: PathBuf,
    anchor_name: String,
    room_title: String,
    start_ymd: String,
    start_hms: String,
    start_unix_ms: u64,
}

#[derive(Clone)]
enum HighlightModalState {
    Hidden,
    Analyzing,
    Review(HighlightAnalysis),
    Exporting(String),
    Exported { path: PathBuf, clip_count: usize },
    Error(String),
}

enum AsyncActionResult {
    RoomLoaded {
        plugin_id: String,
        room: RoomInfo,
        streams: Vec<StreamSource>,
        proxy_policy: ProxyPolicy,
        danmaku_rx: Option<mpsc::UnboundedReceiver<DanmakuEvent>>,
    },
    StreamsRefreshed {
        plugin_id: String,
        room: RoomInfo,
        streams: Vec<StreamSource>,
        proxy_policy: ProxyPolicy,
        danmaku_rx: Option<mpsc::UnboundedReceiver<DanmakuEvent>>,
        auto_reload_player: bool,
    },
    StreamsRefreshError(String),
    PluginSuggested {
        entry: RegistryPluginEntry,
        already_installed_disabled: bool,
        original_input: String,
    },
    HotPluginReady {
        plugin_name: String,
        original_input: String,
    },
    RoomLoadError(String),
    RecentItemUpdated {
        key: (String, String),
        info: RoomInfo,
    },
    RecentRefreshFinished,
    QrStarted {
        plugin_id: String,
        session: LoginQrSession,
    },
    QrError(String),
    QrPolled {
        state: String,
        message: String,
        confirmed: bool,
    },
    PluginsReloaded(Vec<PluginManifest>),
    RegistryLoaded(PluginRegistryIndex),
    RegistryError(String),
    PluginInstalled(String),
    HotRoomsLoaded {
        plugin_id: String,
        rooms: Vec<RoomInfo>,
    },
    HotRoomsError {
        plugin_id: String,
        error: String,
    },
    HighlightAnalyzed(Result<HighlightAnalysis, String>),
    HighlightExported(Result<(PathBuf, usize), String>),
}

pub struct MainAppView {
    mode: WindowMode,
    backend: AppBackend,
    focus_handle: FocusHandle,
    danmaku_session_key: String,
    player: Option<Arc<MpvPlayer>>,
    danmaku: DanmakuEngine,
    danmaku_rx: Option<mpsc::UnboundedReceiver<DanmakuEvent>>,
    async_tx: mpsc::UnboundedSender<AsyncActionResult>,
    async_rx: mpsc::UnboundedReceiver<AsyncActionResult>,

    // Launcher recent rooms + live status polling + marquee animation
    recent: Vec<RecentRoom>,
    recent_live_status: HashMap<(String, String), RoomInfo>,
    is_refreshing_recent: bool,
    marquee_elapsed: f32,
    hovered_recent_key: Option<String>,

    // Player HUD & interactive controls state
    mouse_in_stage: bool,
    mouse_left_stage_at: Option<Instant>,
    hud_last_active: Instant,
    hud_alpha: f32,
    header_alpha: f32,
    play_pause_t: f32,
    play_pause_vel: f32,
    play_btn_pressed: bool,
    play_btn_scale: f32,
    rec_blink_elapsed: f32,
    loading_elapsed: f32,
    switching_stream_until: Option<Instant>,
    drag_control: DragControl,
    volume_track_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    timeline_track_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    dm_opacity_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    dm_font_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    timeline: PlaybackTimeline,
    last_timeline_poll: Instant,
    locked_aspect: Option<(u32, u32)>,
    last_applied_fullscreen_title: Option<(bool, String)>,

    // Popovers (both hover-driven with smooth close grace)
    quality_btn_hovered: bool,
    quality_popover_hovered: bool,
    quality_hover_last_active: Option<Instant>,
    dm_btn_hovered: bool,
    dm_popover_hovered: bool,
    dm_hover_last_active: Option<Instant>,
    hl_btn_hovered: bool,
    hl_popover_hovered: bool,
    hl_hover_last_active: Option<Instant>,

    // ShadowPlay rolling replay buffer + Apple Silicon AI Highlight state
    replay_buffer: Option<RollingReplayBuffer>,
    danmaku_tracker: DanmakuExcitementTracker,
    highlight_modal: HighlightModalState,

    // Active playback state
    current_plugin_id: Option<String>,
    current_room: Option<RoomInfo>,
    current_streams: Vec<StreamSource>,
    active_stream_idx: usize,
    current_proxy_policy: ProxyPolicy,
    loading_message: Option<String>,
    error_banner: Option<String>,
    toast: Option<(String, Instant)>,

    // Playback controls
    paused: bool,
    volume: u32,
    muted: bool,
    recording: bool,
    recording_session: Option<RecordingSession>,
    danmaku_enabled: bool,

    // Modals & settings state
    show_quick_open: bool,
    show_clear_recent_confirm: bool,
    pending_uninstall_plugin: Option<(String, String)>,
    pending_plugin_install: Option<PendingPluginInstall>,
    settings_tab: SettingsTab,
    plugins_sub_tab: PluginsSubTab,
    selected_plugin_id: Option<String>,
    text_target: TextTarget,
    quick_open_input: String,
    text_draft: String,
    plugins: Vec<PluginManifest>,
    registry_url_input: String,
    registry_index: Option<PluginRegistryIndex>,
    registry_status: Option<String>,
    qr_plugin_id: Option<String>,
    qr_session: Option<LoginQrSession>,
    qr_matrix: Option<(usize, Vec<bool>)>,
    qr_status_text: Option<String>,
    hot_rooms_plugin_id: Option<String>,
    hot_rooms: Vec<RoomInfo>,
    hot_rooms_loading: bool,
    hot_rooms_error: Option<String>,

    // Timers & cross-window plugin sync
    last_tick: Instant,
    last_qr_poll: Instant,
    last_health_poll: Instant,
    last_health_frame_count: u64,
    stall_started_at: Option<Instant>,
    auto_recover_attempts: u32,
    last_auto_recover_at: Option<Instant>,
    seen_plugin_generation: u64,
    refreshing_streams: bool,
}

impl Drop for MainAppView {
    fn drop(&mut self) {
        if self.mode == WindowMode::Player {
            self.backend.stop_danmaku(self.danmaku_session_key.clone());
        }
    }
}

impl MainAppView {
    pub fn new_launcher(
        backend: AppBackend,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_mode(WindowMode::Launcher, backend, None, None, window, cx)
    }

    pub fn new_player(
        backend: AppBackend,
        target: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_mode(WindowMode::Player, backend, Some(target), None, window, cx)
    }

    pub fn new_settings(
        backend: AppBackend,
        initial_plugin_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_mode(
            WindowMode::Settings,
            backend,
            None,
            initial_plugin_id,
            window,
            cx,
        )
    }

    fn new_with_mode(
        mode: WindowMode,
        backend: AppBackend,
        initial_target: Option<String>,
        initial_plugin_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window);

        match mode {
            WindowMode::Player => backend.inc_player_windows(),
            WindowMode::Launcher => backend.inc_launcher_windows(),
            WindowMode::Settings => {}
        }

        cx.on_release(|this: &mut Self, cx: &mut gpui::App| match this.mode {
            WindowMode::Player => {
                let remaining = this.backend.dec_player_windows();
                if remaining == 0
                    && this.backend.launcher_window_count() == 0
                    && !this.backend.is_quitting()
                {
                    let b = this.backend.clone();
                    cx.defer(move |cx| {
                        if !b.is_quitting()
                            && b.player_window_count() == 0
                            && b.launcher_window_count() == 0
                        {
                            crate::open_launcher_window(b, cx);
                        }
                    });
                }
            }
            WindowMode::Launcher => {
                this.backend.dec_launcher_windows();
            }
            WindowMode::Settings => {}
        })
        .detach();

        let settings = backend.settings_snapshot();
        let danmaku_session_key = backend.next_popout_session_key();
        let player = if mode == WindowMode::Player {
            let p = Arc::new(
                MpvPlayer::new_with_cache(1280, 720, settings.dvr_cache_mb)
                    .expect("failed to initialize libmpv"),
            );
            let _ = p.set_volume(settings.volume.min(100));
            Some(p)
        } else {
            None
        };

        let (async_tx, async_rx) = mpsc::unbounded_channel();

        let recent = backend.list_recent(20);
        let plugins = backend.list_plugins_blocking();
        let registry_index = backend.cached_registry_snapshot();
        let registry_url_input = settings
            .plugin_registries
            .first()
            .cloned()
            .unwrap_or_else(|| "https://maclive.archeanz.com/registry.json".into());

        let mut dm_cfg = DanmakuConfig::default();
        dm_cfg.enabled = settings.danmaku_enabled;
        dm_cfg.font_size = settings.danmaku_font_size.clamp(14.0, 32.0);
        dm_cfg.line_height = (dm_cfg.font_size * 1.4).max(22.0);
        dm_cfg.opacity = settings.danmaku_opacity.clamp(0.2, 1.0);
        dm_cfg.max_area_ratio = settings.danmaku_area_ratio.clamp(0.25, 1.0);
        dm_cfg.blocked_keywords = settings.blocked_keywords.clone();
        dm_cfg.blocked_regexes = settings.blocked_regexes.clone();
        dm_cfg.blocked_users = settings.blocked_users.clone();

        // 16ms smooth tick for Player/Launcher, 32ms for Settings (smooth refresh spinner)
        let tick_ms = if mode == WindowMode::Settings { 32 } else { 16 };
        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(tick_ms))
                .await;
            let alive = this
                .update(cx, |view, cx| {
                    view.on_frame_tick();
                    cx.notify();
                })
                .is_ok();
            if !alive {
                break;
            }
        })
        .detach();

        let seen_plugin_generation = backend.plugin_generation();

        let mut view = Self {
            mode,
            backend,
            focus_handle,
            danmaku_session_key,
            player,
            danmaku: DanmakuEngine::new(dm_cfg),
            danmaku_rx: None,
            async_tx,
            async_rx,
            recent,
            recent_live_status: HashMap::new(),
            is_refreshing_recent: false,
            marquee_elapsed: 0.0,
            hovered_recent_key: None,
            mouse_in_stage: true,
            mouse_left_stage_at: None,
            hud_last_active: Instant::now(),
            hud_alpha: 1.0,
            header_alpha: 0.72,
            play_pause_t: 0.0,
            play_pause_vel: 0.0,
            play_btn_pressed: false,
            play_btn_scale: 1.0,
            rec_blink_elapsed: 0.0,
            loading_elapsed: 0.0,
            switching_stream_until: None,
            drag_control: DragControl::None,
            volume_track_bounds: Rc::new(Cell::new(None)),
            timeline_track_bounds: Rc::new(Cell::new(None)),
            dm_opacity_bounds: Rc::new(Cell::new(None)),
            dm_font_bounds: Rc::new(Cell::new(None)),
            timeline: PlaybackTimeline::default(),
            last_timeline_poll: Instant::now(),
            locked_aspect: None,
            last_applied_fullscreen_title: None,
            quality_btn_hovered: false,
            quality_popover_hovered: false,
            quality_hover_last_active: None,
            dm_btn_hovered: false,
            dm_popover_hovered: false,
            dm_hover_last_active: None,
            hl_btn_hovered: false,
            hl_popover_hovered: false,
            hl_hover_last_active: None,
            replay_buffer: if mode == WindowMode::Player {
                RollingReplayBuffer::new().ok()
            } else {
                None
            },
            danmaku_tracker: DanmakuExcitementTracker::default(),
            highlight_modal: HighlightModalState::Hidden,
            current_plugin_id: None,
            current_room: None,
            current_streams: Vec::new(),
            active_stream_idx: 0,
            current_proxy_policy: ProxyPolicy::InheritSystem,
            loading_message: None,
            error_banner: None,
            toast: None,
            paused: false,
            volume: settings.volume.min(100),
            muted: settings.volume == 0,
            recording: false,
            recording_session: None,
            danmaku_enabled: settings.danmaku_enabled,
            show_quick_open: false,
            show_clear_recent_confirm: false,
            pending_uninstall_plugin: None,
            pending_plugin_install: None,
            settings_tab: if initial_plugin_id.is_some() {
                SettingsTab::Plugins
            } else {
                SettingsTab::General
            },
            plugins_sub_tab: PluginsSubTab::Installed,
            selected_plugin_id: initial_plugin_id,
            text_target: TextTarget::None,
            quick_open_input: String::new(),
            text_draft: String::new(),
            plugins,
            registry_url_input,
            registry_index,
            registry_status: None,
            qr_plugin_id: None,
            qr_session: None,
            qr_matrix: None,
            qr_status_text: None,
            hot_rooms_plugin_id: None,
            hot_rooms: Vec::new(),
            hot_rooms_loading: false,
            hot_rooms_error: None,
            last_tick: Instant::now(),
            last_qr_poll: Instant::now(),
            last_health_poll: Instant::now(),
            last_health_frame_count: 0,
            stall_started_at: None,
            auto_recover_attempts: 0,
            last_auto_recover_at: None,
            seen_plugin_generation,
            refreshing_streams: false,
        };

        if let Some(target) = initial_target {
            view.open_input(target);
        } else if mode == WindowMode::Launcher && !view.recent.is_empty() {
            view.refresh_recent_status();
        } else if mode == WindowMode::Settings {
            if let Some(pid) = view.selected_plugin_id.clone() {
                view.load_hot_rooms(pid);
            }
        }

        view
    }

    fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    fn touch_hud(&mut self) {
        self.hud_last_active = Instant::now();
    }

    fn quality_popover_visible(&self) -> bool {
        if self.current_streams.is_empty() {
            return false;
        }
        if self.quality_btn_hovered || self.quality_popover_hovered {
            return true;
        }
        if let Some(last) = self.quality_hover_last_active {
            if last.elapsed().as_secs_f32() < DM_HOVER_CLOSE_GRACE_SECS {
                return true;
            }
        }
        false
    }

    fn dm_popover_visible(&self) -> bool {
        if self.dm_btn_hovered
            || self.dm_popover_hovered
            || matches!(
                self.drag_control,
                DragControl::DanmakuOpacity | DragControl::DanmakuFontSize
            )
        {
            return true;
        }
        if let Some(last) = self.dm_hover_last_active {
            if last.elapsed().as_secs_f32() < DM_HOVER_CLOSE_GRACE_SECS {
                return true;
            }
        }
        false
    }

    fn hl_popover_visible(&self) -> bool {
        if self.current_room.is_none() {
            return false;
        }
        if self.hl_btn_hovered || self.hl_popover_hovered {
            return true;
        }
        if let Some(last) = self.hl_hover_last_active {
            if last.elapsed().as_secs_f32() < DM_HOVER_CLOSE_GRACE_SECS {
                return true;
            }
        }
        false
    }

    fn header_should_be_visible(&self) -> bool {
        if self.drag_control != DragControl::None
            || self.current_room.is_none()
            || self.paused
            || self.quality_popover_visible()
            || self.dm_popover_visible()
            || self.hl_popover_visible()
            || !matches!(self.highlight_modal, HighlightModalState::Hidden)
        {
            return true;
        }
        if self.mouse_in_stage {
            self.hud_last_active.elapsed().as_secs_f32() < 4.5
        } else {
            self.mouse_left_stage_at
                .map(|t| t.elapsed().as_secs_f32() < 1.2)
                .unwrap_or(false)
        }
    }

    /// Bottom controls fade out immediately when mouse leaves the player window,
    /// or after idle timeout when motionless inside.
    fn bottom_hud_should_be_visible(&self) -> bool {
        if self.drag_control != DragControl::None {
            return true;
        }
        if !self.mouse_in_stage
            && !self.dm_popover_visible()
            && !self.quality_popover_visible()
            && !self.hl_popover_visible()
        {
            return false;
        }
        self.current_room.is_none()
            || self.paused
            || self.quality_popover_visible()
            || self.dm_popover_visible()
            || self.hl_popover_visible()
            || self.hud_last_active.elapsed().as_secs_f32() < HUD_IDLE_HIDE_SECS
    }

    fn launch_stream(
        &mut self,
        raw_input: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = maclive_core::normalize_room_input(&raw_input);
        if input.is_empty() {
            return;
        }
        if self.mode == WindowMode::Launcher {
            crate::open_player_window(self.backend.clone(), input, cx);
            window.remove_window();
        } else {
            self.open_input(input);
        }
    }

    fn set_volume_from_x(&mut self, pointer_x: Pixels, persist: bool) {
        let Some(bounds) = self.volume_track_bounds.get() else {
            return;
        };
        let ratio = pointer_ratio(pointer_x, bounds);
        let next = (ratio * 100.0).round() as u32;
        self.volume = next;
        self.muted = next == 0;
        if let Some(p) = &self.player {
            let _ = p.set_volume(next);
        }
        if persist {
            self.backend.update_settings(|s| s.volume = next);
        }
        self.touch_hud();
    }

    fn is_vod_mode(&self) -> bool {
        if let Some(room) = &self.current_room {
            if room.status == LiveStatus::Replay {
                return true;
            }
            if room.status == LiveStatus::Live {
                return false;
            }
        }
        self.timeline.duration_secs.map(|d| d > 0.5).unwrap_or(false)
    }

    fn seek_timeline_from_x(&mut self, pointer_x: Pixels) {
        let Some(bounds) = self.timeline_track_bounds.get() else {
            return;
        };
        let ratio = pointer_ratio(pointer_x, bounds) as f64;
        let target_secs = if self.is_vod_mode() {
            let Some(dur) = self.timeline.duration_secs.filter(|d| *d > 0.5) else {
                return;
            };
            dur * ratio
        } else {
            let span = self.timeline.buffered_span();
            if span < 1.0 {
                return;
            }
            self.timeline.cache_start_secs + span * ratio
        };
        if let Some(p) = &self.player {
            let _ = p.seek_absolute(target_secs);
            self.timeline.current_secs = target_secs;
        }
        self.touch_hud();
    }

    fn set_dm_opacity_from_x(&mut self, pointer_x: Pixels, persist: bool) {
        let Some(bounds) = self.dm_opacity_bounds.get() else {
            return;
        };
        let ratio = pointer_ratio(pointer_x, bounds);
        let opacity = (0.20 + ratio * 0.80).clamp(0.20, 1.0);
        self.danmaku.config.opacity = opacity;
        if persist {
            self.backend
                .update_settings(|s| s.danmaku_opacity = opacity);
        }
        self.touch_hud();
    }

    fn set_dm_font_size_from_x(&mut self, pointer_x: Pixels, persist: bool) {
        let Some(bounds) = self.dm_font_bounds.get() else {
            return;
        };
        let ratio = pointer_ratio(pointer_x, bounds);
        let font_size = (14.0 + ratio * 18.0).round().clamp(14.0, 32.0);
        self.danmaku.config.font_size = font_size;
        self.danmaku.config.line_height = (font_size * 1.4).max(22.0);
        if persist {
            self.backend
                .update_settings(|s| s.danmaku_font_size = font_size);
        }
        self.touch_hud();
    }

    fn set_dm_area_ratio(&mut self, ratio: f32) {
        let clamped = ratio.clamp(0.25, 1.0);
        self.danmaku.config.max_area_ratio = clamped;
        self.backend
            .update_settings(|s| s.danmaku_area_ratio = clamped);
        self.touch_hud();
    }

    fn seek_relative(&mut self, delta_secs: f64) {
        if let Some(p) = &self.player {
            let _ = p.seek_relative(delta_secs);
            self.timeline = p.playback_timeline();
        }
        self.touch_hud();
    }

    fn on_frame_tick(&mut self) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f32().min(0.1);
        self.last_tick = now;

        if self.mode == WindowMode::Launcher || self.mode == WindowMode::Settings {
            self.marquee_elapsed += dt;
        }

        if self.mode == WindowMode::Player {
            self.loading_elapsed += dt;
            if let Some(until) = self.switching_stream_until {
                if now >= until {
                    self.switching_stream_until = None;
                }
            }
            if self.recording {
                self.rec_blink_elapsed += dt;
            }
            let hud_target = if self.bottom_hud_should_be_visible() {
                1.0
            } else {
                0.0
            };
            let hud_speed = if hud_target > self.hud_alpha {
                20.0
            } else if !self.mouse_in_stage {
                18.0 // Immediate brisk fade-out on mouse leave
            } else {
                8.5
            };
            self.hud_alpha = theme::ease_toward(self.hud_alpha, hud_target, dt, hud_speed);

            // Top header title fades out slowly and gracefully in windowed mode
            let header_target = if self.header_should_be_visible() {
                0.72
            } else {
                0.0
            };
            let header_speed = if header_target > self.header_alpha {
                10.0
            } else {
                1.8 // Gentle slow cinema fade-out
            };
            self.header_alpha =
                theme::ease_toward(self.header_alpha, header_target, dt, header_speed);

            // Khua-style interruptible spring morph for Play <-> Pause button
            let pp_target = if self.paused { 1.0_f32 } else { 0.0_f32 };
            let sub_dt = dt.min(0.033);
            let omega = 24.0_f32;
            let zeta = 0.82_f32;
            let accel = omega * omega * (pp_target - self.play_pause_t)
                - 2.0 * zeta * omega * self.play_pause_vel;
            self.play_pause_vel += accel * sub_dt;
            self.play_pause_t += self.play_pause_vel * sub_dt;
            if (pp_target - self.play_pause_t).abs() < 0.001 && self.play_pause_vel.abs() < 0.001 {
                self.play_pause_t = pp_target;
                self.play_pause_vel = 0.0;
            }
            let press_target = if self.play_btn_pressed { 0.86 } else { 1.0 };
            self.play_btn_scale = theme::ease_toward(self.play_btn_scale, press_target, dt, 26.0);

            if self.drag_control != DragControl::Timeline
                && now.duration_since(self.last_timeline_poll) >= Duration::from_millis(200)
            {
                self.last_timeline_poll = now;
                if let Some(p) = &self.player {
                    self.timeline = p.playback_timeline();
                }
            }

            if let Some(rx) = self.danmaku_rx.as_mut() {
                while let Ok(ev) = rx.try_recv() {
                    let is_gift_or_sc =
                        matches!(ev.kind, DanmakuKind::Gift | DanmakuKind::Superchat);
                    let plain = ev.plain_text();
                    self.danmaku_tracker
                        .record(&plain, is_gift_or_sc, ev.timestamp_ms);
                    self.danmaku.push(ev);
                }
            }
            self.danmaku.tick(dt);

            // Rotate ShadowPlay rolling highlight buffer every 45s while playing (zero stutter)
            if !self.recording && self.current_room.is_some() {
                if let Some(buf) = self.replay_buffer.as_mut() {
                    if buf.should_rotate() {
                        let next_chunk = buf.rotate_chunk();
                        if let Some(p) = &self.player {
                            let _ = p.set_stream_record(Some(&next_chunk));
                        }
                    }
                }
            }

            // Detect plugin reloads (e.g. user logged in via Settings window) and
            // seamlessly refresh available quality tiers + reconnect danmaku.
            let cur_gen = self.backend.plugin_generation();
            if cur_gen != self.seen_plugin_generation {
                self.seen_plugin_generation = cur_gen;
                self.refresh_current_room_streams(false);
            }

            // Live stream stall / EOF watchdog: automatically re-resolve fresh signed URLs
            // if a live broadcast hits EOF or stalls in `paused-for-cache` (e.g., CDN token
            // expiry or proxy egress IP switch).
            if now.duration_since(self.last_health_poll) >= Duration::from_secs(1) {
                self.last_health_poll = now;
                let is_playing_live = !self.paused
                    && !self.refreshing_streams
                    && self.loading_message.is_none()
                    && self
                        .current_room
                        .as_ref()
                        .is_some_and(|r| r.status == LiveStatus::Live);
                if is_playing_live {
                    if let Some(p) = &self.player {
                        let fc = p.frame_count();
                        if fc != self.last_health_frame_count {
                            self.last_health_frame_count = fc;
                            self.stall_started_at = None;
                            self.auto_recover_attempts = 0;
                        } else if fc > 0 {
                            let health = p.playback_health();
                            if health.eof_reached || health.paused_for_cache || health.core_idle {
                                let started = *self.stall_started_at.get_or_insert(now);
                                let threshold = if health.eof_reached || (health.core_idle && !health.paused_for_cache) {
                                    Duration::from_secs(4)
                                } else {
                                    Duration::from_secs(15)
                                };
                                let cooldown = Duration::from_secs(
                                    (15u64 * (1u64 << self.auto_recover_attempts.min(3))).min(60),
                                );
                                let cooldown_ok = self
                                    .last_auto_recover_at
                                    .map(|t| now.duration_since(t) >= cooldown)
                                    .unwrap_or(true);
                                if now.duration_since(started) >= threshold
                                    && cooldown_ok
                                    && self.auto_recover_attempts < 5
                                {
                                    self.auto_recover_attempts += 1;
                                    self.last_auto_recover_at = Some(now);
                                    self.stall_started_at = None;
                                    warn!(
                                        attempt = self.auto_recover_attempts,
                                        eof = health.eof_reached,
                                        paused_for_cache = health.paused_for_cache,
                                        "live stream stalled; re-resolving fresh stream URL"
                                    );
                                    self.show_toast("检测到断流，正在自动重连…");
                                    self.refresh_current_room_streams(true);
                                }
                            } else {
                                self.stall_started_at = None;
                            }
                        }
                    }
                } else {
                    self.stall_started_at = None;
                }
            }
        }

        if let Some((_, shown_at)) = &self.toast {
            if now.duration_since(*shown_at).as_secs_f32() >= TOAST_LIFETIME_SECS {
                self.toast = None;
            }
        }

        while let Ok(res) = self.async_rx.try_recv() {
            match res {
                AsyncActionResult::RoomLoaded {
                    plugin_id,
                    room,
                    streams,
                    proxy_policy,
                    danmaku_rx,
                } => {
                    self.loading_message = None;
                    self.error_banner = None;
                    self.quality_btn_hovered = false;
                    self.quality_popover_hovered = false;
                    self.quality_hover_last_active = None;
                    self.touch_hud();
                    self.backend.record_recent(&room);
                    self.recent = self.backend.list_recent(20);

                    let first_playable = streams
                        .iter()
                        .position(|s| !s.requires_login && !s.url.is_empty());

                    let is_vod_room = room.status == LiveStatus::Replay;
                    if let Some(idx) = first_playable {
                        let first = &streams[idx];
                        match self.backend.register_proxied_media(first, &proxy_policy) {
                            Ok((url, audio_url)) => {
                                if let Some(p) = &self.player {
                                    let _ = p.load_url_with_audio(&url, audio_url.as_deref());
                                    if !self.recording {
                                        if is_vod_room {
                                            let _ = p.set_stream_record(None);
                                        } else if let Some(buf) = self.replay_buffer.as_mut() {
                                            buf.clear();
                                            let chunk = buf.rotate_chunk();
                                            let _ = p.set_stream_record(Some(&chunk));
                                        }
                                    }
                                }
                                self.danmaku_tracker.clear();
                                self.paused = false;
                            }
                            Err(e) => {
                                self.error_banner = Some(format!("代理注册失败: {e}"));
                            }
                        }
                        self.active_stream_idx = idx;
                    } else {
                        self.active_stream_idx = 0;
                        self.show_toast(if is_vod_room {
                            "暂未找到可播放视频源"
                        } else {
                            "主播当前未开播"
                        });
                    }

                    self.current_plugin_id = Some(plugin_id);
                    self.current_room = Some(room);
                    self.current_streams = streams;
                    self.current_proxy_policy = proxy_policy;
                    self.danmaku = DanmakuEngine::new(self.danmaku.config.clone());
                    self.locked_aspect = None;
                    self.danmaku_rx = danmaku_rx;
                    self.stall_started_at = None;
                    self.auto_recover_attempts = 0;
                    self.last_auto_recover_at = None;
                    self.last_health_frame_count =
                        self.player.as_ref().map(|p| p.frame_count()).unwrap_or(0);
                }
                AsyncActionResult::StreamsRefreshed {
                    plugin_id,
                    room,
                    streams,
                    proxy_policy,
                    danmaku_rx,
                    auto_reload_player,
                } => {
                    self.refreshing_streams = false;
                    let prev_quality = self
                        .current_streams
                        .get(self.active_stream_idx)
                        .map(|s| s.quality);
                    let next_idx = prev_quality
                        .and_then(|q| {
                            streams
                                .iter()
                                .position(|s| s.quality == q && !s.requires_login && !s.url.is_empty())
                        })
                        .or_else(|| {
                            streams
                                .iter()
                                .position(|s| !s.requires_login && !s.url.is_empty())
                        })
                        .unwrap_or(0);
                    let recovered_stream = if auto_reload_player {
                        streams
                            .get(next_idx)
                            .filter(|s| !s.requires_login && !s.url.is_empty())
                            .cloned()
                    } else {
                        None
                    };
                    self.current_plugin_id = Some(plugin_id);
                    self.current_room = Some(room);
                    self.current_streams = streams;
                    self.active_stream_idx = next_idx;
                    self.current_proxy_policy = proxy_policy.clone();
                    if danmaku_rx.is_some() {
                        self.danmaku_rx = danmaku_rx;
                    }
                    if let Some(src) = recovered_stream {
                        if let Ok((url, audio_url)) =
                            self.backend.register_proxied_media(&src, &proxy_policy)
                        {
                            if let Some(p) = &self.player {
                                let _ = p.load_url_with_audio(&url, audio_url.as_deref());
                                self.last_health_frame_count = p.frame_count();
                            }
                            self.paused = false;
                            self.stall_started_at = None;
                            self.show_toast("已自动重连直播流");
                        }
                    } else if !auto_reload_player {
                        self.show_toast("账号状态已同步，清晰度列表已刷新");
                    }
                }
                AsyncActionResult::StreamsRefreshError(err) => {
                    self.refreshing_streams = false;
                    warn!(error = %err, "failed to refresh room streams after plugin reload");
                }
                AsyncActionResult::PluginSuggested {
                    entry,
                    already_installed_disabled,
                    original_input,
                } => {
                    self.loading_message = None;
                    self.error_banner = None;
                    self.pending_plugin_install = Some(PendingPluginInstall {
                        entry,
                        already_installed_disabled,
                        original_input,
                        installing: false,
                    });
                }
                AsyncActionResult::HotPluginReady {
                    plugin_name,
                    original_input,
                } => {
                    self.pending_plugin_install = None;
                    self.plugins = self.backend.list_plugins_blocking();
                    self.show_toast(format!("已启用「{plugin_name}」，正在打开直播间…"));
                    self.open_input_with_options(original_input, false);
                }
                AsyncActionResult::RoomLoadError(msg) => {
                    self.loading_message = None;
                    self.pending_plugin_install = None;
                    self.error_banner = Some(msg);
                }
                AsyncActionResult::RecentItemUpdated { key, info } => {
                    self.recent_live_status.insert(key, info);
                }
                AsyncActionResult::RecentRefreshFinished => {
                    self.is_refreshing_recent = false;
                }
                AsyncActionResult::QrStarted { plugin_id, session } => {
                    self.qr_plugin_id = Some(plugin_id);
                    self.qr_matrix = build_qr_matrix(&session.qr_url);
                    self.qr_status_text = session
                        .hint
                        .clone()
                        .or_else(|| Some("请使用对应 App 扫码登录".into()));
                    self.qr_session = Some(session);
                    self.last_qr_poll = Instant::now();
                }
                AsyncActionResult::QrError(e) => {
                    self.qr_status_text = Some(format!("二维码获取失败: {e}"));
                }
                AsyncActionResult::QrPolled {
                    state,
                    message,
                    confirmed,
                } => {
                    self.qr_status_text = Some(message);
                    if confirmed {
                        self.qr_session = None;
                        self.qr_matrix = None;
                        self.reload_plugins();
                    } else if state == "expired" {
                        self.qr_session = None;
                        self.qr_matrix = None;
                    }
                }
                AsyncActionResult::PluginsReloaded(list) => {
                    self.plugins = list;
                    self.show_toast("插件已热重载");
                    if let Some(pid) = self.selected_plugin_id.clone() {
                        if self.plugins.iter().any(|p| p.id == pid && p.capabilities.iter().any(|c| c == "hot_rooms")) {
                            self.load_hot_rooms(pid);
                        }
                    }
                }
                AsyncActionResult::RegistryLoaded(index) => {
                    self.registry_status = Some(format!(
                        "已同步「{}」（{} 个插件）",
                        index.name,
                        index.plugins.len()
                    ));
                    self.registry_index = Some(index);
                }
                AsyncActionResult::RegistryError(e) => {
                    self.registry_status = Some(format!("拉取失败: {e}"));
                    if let Some(p) = self.pending_plugin_install.as_mut() {
                        p.installing = false;
                    }
                    self.show_toast(format!("插件安装失败: {e}"));
                }
                AsyncActionResult::PluginInstalled(msg) => {
                    self.registry_status = Some(msg.clone());
                    self.show_toast(msg);
                    self.plugins = self.backend.list_plugins_blocking();
                }
                AsyncActionResult::HotRoomsLoaded { plugin_id, rooms } => {
                    if self.hot_rooms_plugin_id.as_deref() == Some(plugin_id.as_str()) {
                        self.hot_rooms = rooms;
                        self.hot_rooms_loading = false;
                        self.hot_rooms_error = None;
                    }
                }
                AsyncActionResult::HotRoomsError { plugin_id, error } => {
                    if self.hot_rooms_plugin_id.as_deref() == Some(plugin_id.as_str()) {
                        self.hot_rooms_loading = false;
                        self.hot_rooms_error = Some(error);
                    }
                }
                AsyncActionResult::HighlightAnalyzed(res) => match res {
                    Ok(analysis) => {
                        self.highlight_modal = HighlightModalState::Review(analysis);
                    }
                    Err(err) => {
                        self.highlight_modal = HighlightModalState::Error(err);
                    }
                },
                AsyncActionResult::HighlightExported(res) => match res {
                    Ok((path, clip_count)) => {
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| path.display().to_string());
                        self.show_toast(format!("已保存: {name}"));
                        self.highlight_modal = HighlightModalState::Exported { path, clip_count };
                    }
                    Err(err) => {
                        self.highlight_modal = HighlightModalState::Error(err);
                    }
                },
            }
        }

        // Poll QR login every 2s inside Settings window
        if self.mode == WindowMode::Settings {
            if let (Some(pid), Some(session)) = (self.qr_plugin_id.clone(), self.qr_session.clone())
            {
                if now.duration_since(self.last_qr_poll) >= Duration::from_secs(2) {
                    self.last_qr_poll = now;
                    let backend = self.backend.clone();
                    let tx = self.async_tx.clone();
                    std::thread::spawn(move || {
                        match backend.poll_qr_login_blocking(pid, session.session_id) {
                            Ok(res) => {
                                let mut confirmed = false;
                                let mut final_state = res.state;
                                let mut final_msg = res.message.unwrap_or_default();
                                if final_state == "confirmed" {
                                    let saved = if let (Some(domain), Some(cookie)) =
                                        (res.domain, res.cookie)
                                    {
                                        if !cookie.trim().is_empty() {
                                            match maclive_macos::save_cookie(&domain, &cookie) {
                                                Ok(()) => true,
                                                Err(e) => {
                                                    warn!(error = %e, "credential save failed");
                                                    false
                                                }
                                            }
                                        } else {
                                            false
                                        }
                                    } else {
                                        false
                                    };
                                    if saved {
                                        confirmed = true;
                                    } else {
                                        final_state = "expired".into();
                                        final_msg = "扫码确认但未获取到有效 Cookie，请重试或使用「导入 Cookie」".into();
                                    }
                                }
                                let _ = tx.send(AsyncActionResult::QrPolled {
                                    state: final_state,
                                    message: final_msg,
                                    confirmed,
                                });
                            }
                            Err(e) => {
                                let _ = tx.send(AsyncActionResult::QrError(e.to_string()));
                            }
                        }
                    });
                }
            }
        }
    }

    fn open_input(&mut self, raw_input: String) {
        self.open_input_with_options(raw_input, true);
    }

    fn open_input_with_options(&mut self, raw_input: String, allow_registry_suggest: bool) {
        let input = maclive_core::normalize_room_input(&raw_input);
        if input.is_empty() {
            return;
        }
        self.error_banner = None;
        self.pending_plugin_install = None;
        self.show_quick_open = false;
        self.text_target = TextTarget::None;
        self.quality_btn_hovered = false;
        self.quality_popover_hovered = false;
        self.quality_hover_last_active = None;
        self.touch_hud();
        self.loading_message = Some(format!("正在解析 {input}…"));

        let backend = self.backend.clone();
        let session_key = self.danmaku_session_key.clone();
        let tx = self.async_tx.clone();
        std::thread::spawn(move || {
            match backend.resolve_room_three_tier_blocking(input, allow_registry_suggest) {
                Ok(ResolveOutcome::Resolved(resolved)) => {
                    let danmaku_rx = if resolved.plugin_id == "__fallback__" {
                        None
                    } else {
                        backend
                            .start_danmaku_blocking(
                                session_key,
                                resolved.plugin_id.clone(),
                                resolved.room.room_id.clone(),
                            )
                            .ok()
                    };
                    info!(
                        plugin = %resolved.plugin_id,
                        room = %resolved.room.room_id,
                        streams = resolved.streams.len(),
                        "opened live room"
                    );
                    let _ = tx.send(AsyncActionResult::RoomLoaded {
                        plugin_id: resolved.plugin_id,
                        room: resolved.room,
                        streams: resolved.streams,
                        proxy_policy: resolved.proxy_policy,
                        danmaku_rx,
                    });
                }
                Ok(ResolveOutcome::SuggestPlugin {
                    entry,
                    already_installed_disabled,
                    original_input,
                }) => {
                    let _ = tx.send(AsyncActionResult::PluginSuggested {
                        entry,
                        already_installed_disabled,
                        original_input,
                    });
                }
                Err(e) => {
                    let _ = tx.send(AsyncActionResult::RoomLoadError(e.to_string()));
                }
            }
        });
    }

    fn confirm_hot_install_suggested_plugin(&mut self) {
        let Some(pending) = self.pending_plugin_install.as_mut() else {
            return;
        };
        if pending.installing {
            return;
        }
        pending.installing = true;
        let entry = pending.entry.clone();
        let already_disabled = pending.already_installed_disabled;
        let original_input = pending.original_input.clone();
        let backend = self.backend.clone();
        let tx = self.async_tx.clone();

        std::thread::spawn(move || {
            let res = if already_disabled {
                backend
                    .set_plugin_enabled_blocking(&entry.id, true)
                    .map(|_| entry.name.clone())
            } else {
                backend
                    .install_registry_plugin_blocking(&entry)
                    .map(|m| m.name)
            };
            match res {
                Ok(plugin_name) => {
                    let _ = tx.send(AsyncActionResult::HotPluginReady {
                        plugin_name,
                        original_input,
                    });
                }
                Err(e) => {
                    let _ = tx.send(AsyncActionResult::RegistryError(e.to_string()));
                }
            }
        });
    }

    fn refresh_current_room_streams(&mut self, auto_reload_player: bool) {
        if self.loading_message.is_some() || self.refreshing_streams {
            return;
        }
        let Some(room) = self.current_room.clone() else {
            return;
        };
        self.refreshing_streams = true;
        let input = if room.url.trim().is_empty() {
            room.room_id.clone()
        } else {
            room.url.clone()
        };
        let backend = self.backend.clone();
        let session_key = self.danmaku_session_key.clone();
        let tx = self.async_tx.clone();
        std::thread::spawn(move || {
            match backend.resolve_room_three_tier_blocking(input, false) {
                Ok(ResolveOutcome::Resolved(resolved)) => {
                    let danmaku_rx = if auto_reload_player || resolved.plugin_id == "__fallback__" {
                        None
                    } else {
                        backend
                            .start_danmaku_blocking(
                                session_key,
                                resolved.plugin_id.clone(),
                                resolved.room.room_id.clone(),
                            )
                            .ok()
                    };
                    info!(
                        plugin = %resolved.plugin_id,
                        room = %resolved.room.room_id,
                        streams = resolved.streams.len(),
                        auto_reload_player,
                        "refreshed room streams"
                    );
                    let _ = tx.send(AsyncActionResult::StreamsRefreshed {
                        plugin_id: resolved.plugin_id,
                        room: resolved.room,
                        streams: resolved.streams,
                        proxy_policy: resolved.proxy_policy,
                        danmaku_rx,
                        auto_reload_player,
                    });
                }
                Ok(ResolveOutcome::SuggestPlugin { .. }) => {
                    let _ = tx.send(AsyncActionResult::StreamsRefreshError(
                        "plugin disabled".into(),
                    ));
                }
                Err(e) => {
                    let _ = tx.send(AsyncActionResult::StreamsRefreshError(e.to_string()));
                }
            }
        });
    }

    fn switch_stream(&mut self, idx: usize, cx: &mut Context<Self>) {
        if let Some(src) = self.current_streams.get(idx) {
            if src.requires_login || src.url.is_empty() {
                let label = short_stream_label(&src.label);
                self.quality_btn_hovered = false;
                self.quality_popover_hovered = false;
                self.quality_hover_last_active = None;
                let pid = self
                    .current_plugin_id
                    .clone()
                    .filter(|id| id != "__fallback__");
                crate::open_settings_window_for_plugin(self.backend.clone(), pid, cx);
                self.show_toast(format!("「{label}」需登录后观看，已打开插件登录页"));
                return;
            }
            let is_vod_room = self.is_vod_mode();
            match self
                .backend
                .register_proxied_media(src, &self.current_proxy_policy)
            {
                Ok((url, audio_url)) => {
                    info!(
                        quality = src.quality,
                        label = %src.label,
                        protocol = ?src.protocol,
                        codec = ?src.codec,
                        has_audio = audio_url.is_some(),
                        "switching stream quality"
                    );
                    if let Some(p) = &self.player {
                        if let Err(e) = p.load_url_with_audio(&url, audio_url.as_deref()) {
                            self.show_toast(format!("切换画质失败: {e}"));
                            return;
                        }
                        if !self.recording && !is_vod_room {
                            if let Some(buf) = self.replay_buffer.as_mut() {
                                let next_chunk = buf.rotate_chunk();
                                let _ = p.set_stream_record(Some(&next_chunk));
                            }
                        }
                        self.paused = false;
                        let _ = p.set_paused(false);
                        self.last_health_frame_count = p.frame_count();
                    }
                    self.stall_started_at = None;
                    self.auto_recover_attempts = 0;
                    self.last_auto_recover_at = None;
                    self.active_stream_idx = idx;
                    self.switching_stream_until = Some(Instant::now() + Duration::from_millis(1200));
                    self.quality_btn_hovered = false;
                    self.quality_popover_hovered = false;
                    self.quality_hover_last_active = None;
                    self.show_toast(format!("已切换至 {}", short_stream_label(&src.label)));
                }
                Err(e) => {
                    self.error_banner = Some(format!("切换画质失败: {e}"));
                }
            }
        }
    }

    fn refresh_recent_status(&mut self) {
        if self.is_refreshing_recent {
            return;
        }
        self.is_refreshing_recent = true;
        let mut rx = self.backend.poll_recent_status_stream();
        let tx = self.async_tx.clone();
        std::thread::spawn(move || {
            while let Some((key, info)) = rx.blocking_recv() {
                let _ = tx.send(AsyncActionResult::RecentItemUpdated { key, info });
            }
            let _ = tx.send(AsyncActionResult::RecentRefreshFinished);
        });
    }

    fn toggle_recording(&mut self) {
        self.recording = !self.recording;
        self.rec_blink_elapsed = 0.0;
        if self.recording {
            let base_dir = self.backend.settings_snapshot().recordings_path();
            let (anchor_name, room_title) = self
                .current_room
                .as_ref()
                .map(|r| {
                    let a = if r.anchor_name.trim().is_empty() {
                        r.room_id.clone()
                    } else {
                        r.anchor_name.clone()
                    };
                    let t = if r.title.trim().is_empty() {
                        "live".to_string()
                    } else {
                        r.title.clone()
                    };
                    (a, t)
                })
                .unwrap_or_else(|| ("MacLive".into(), "live".into()));
            let (start_ymd, start_hms) = local_timestamp_ymd_hms();
            let start_path = make_recording_start_path(
                &base_dir,
                &anchor_name,
                &room_title,
                &start_ymd,
                &start_hms,
            );
            if let Some(buf) = self.replay_buffer.as_mut() {
                buf.set_paused_for_manual_rec(true);
            }
            if let Some(p) = &self.player {
                let _ = p.set_stream_record(Some(&start_path));
            }
            let start_unix_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            self.show_toast("开始录制直播");
            self.recording_session = Some(RecordingSession {
                start_path,
                base_dir,
                anchor_name,
                room_title,
                start_ymd,
                start_hms,
                start_unix_ms,
            });
        } else {
            if let Some(p) = &self.player {
                let _ = p.set_stream_record(None);
            }
            if let Some(buf) = self.replay_buffer.as_mut() {
                buf.set_paused_for_manual_rec(false);
                if self.current_room.is_some() {
                    let next_chunk = buf.rotate_chunk();
                    if let Some(p) = &self.player {
                        let _ = p.set_stream_record(Some(&next_chunk));
                    }
                }
            }
            if let Some(sess) = self.recording_session.take() {
                let (end_ymd, end_hms) = local_timestamp_ymd_hms();
                let final_path = make_recording_final_path(
                    &sess.base_dir,
                    &sess.anchor_name,
                    &sess.room_title,
                    &sess.start_ymd,
                    &sess.start_hms,
                    &end_ymd,
                    &end_hms,
                );
                let final_name = final_path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| final_path.display().to_string());
                let src_path = sess.start_path;
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(160));
                    if src_path.exists() && src_path != final_path {
                        if let Err(e) = std::fs::rename(&src_path, &final_path) {
                            warn!(error = %e, "failed to rename recorded stream with time range");
                        }
                    }
                });
                self.show_toast(format!("录制已保存: {final_name}"));
            }
        }
        self.touch_hud();
    }

    fn current_anchor_and_title(&self) -> (String, String) {
        self.current_room
            .as_ref()
            .map(|r| {
                let a = if r.anchor_name.trim().is_empty() {
                    r.room_id.clone()
                } else {
                    r.anchor_name.clone()
                };
                let t = if r.title.trim().is_empty() {
                    "live".to_string()
                } else {
                    r.title.clone()
                };
                (a, t)
            })
            .unwrap_or_else(|| ("MacLive".into(), "live".into()))
    }

    fn snapshot_highlight_chunks(&mut self) -> Vec<maclive_player::highlight::ReplayChunk> {
        // Rotate to flush the active chunk cleanly to disk before reading
        if !self.recording {
            if let Some(buf) = self.replay_buffer.as_mut() {
                let next_chunk = buf.rotate_chunk();
                if let Some(p) = &self.player {
                    let _ = p.set_stream_record(Some(&next_chunk));
                }
            }
        }
        let extra = self
            .recording_session
            .as_ref()
            .map(|s| (s.start_path.clone(), s.start_unix_ms));
        self.replay_buffer
            .as_ref()
            .map(|b| b.snapshot_chunks(extra))
            .unwrap_or_default()
    }

    fn trigger_instant_replay(&mut self, seconds: f64) {
        self.hl_btn_hovered = false;
        self.hl_popover_hovered = false;
        self.hl_hover_last_active = None;
        let chunks = self.snapshot_highlight_chunks();
        let (anchor, title) = self.current_anchor_and_title();
        let base_dir = self.backend.settings_snapshot().recordings_path();
        let out_path = make_highlight_output_path(&base_dir, &anchor, &title, "Replay");
        self.highlight_modal =
            HighlightModalState::Exporting(format!("正在保存过去 {:.0} 秒回放…", seconds));
        let tx = self.async_tx.clone();
        std::thread::spawn(move || {
            // Brief flush pause so libmpv finishes closing the rotated chunk cleanly
            std::thread::sleep(Duration::from_millis(180));
            let res = export_instant_replay(&chunks, seconds, &out_path)
                .map(|p| (p, 1usize))
                .map_err(|e| e.to_string());
            let _ = tx.send(AsyncActionResult::HighlightExported(res));
        });
    }

    fn trigger_ai_highlight_analysis(&mut self) {
        self.hl_btn_hovered = false;
        self.hl_popover_hovered = false;
        self.hl_hover_last_active = None;
        let chunks = self.snapshot_highlight_chunks();
        let tracker = self.danmaku_tracker.clone();
        self.highlight_modal = HighlightModalState::Analyzing;
        let tx = self.async_tx.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(180));
            let res = analyze_highlights(&chunks, &tracker).map_err(|e| e.to_string());
            let _ = tx.send(AsyncActionResult::HighlightAnalyzed(res));
        });
    }

    fn trigger_highlight_compilation_export(&mut self) {
        let HighlightModalState::Review(analysis) = self.highlight_modal.clone() else {
            return;
        };
        let clip_count = analysis.clips.iter().filter(|c| c.selected).count();
        if clip_count == 0 {
            self.show_toast("请至少勾选一个高光片段");
            return;
        }
        let (anchor, title) = self.current_anchor_and_title();
        let base_dir = self.backend.settings_snapshot().recordings_path();
        let out_path = make_highlight_output_path(&base_dir, &anchor, &title, "Highlight");
        self.highlight_modal = HighlightModalState::Exporting(format!(
            "正在合成 {clip_count} 段精彩时刻为 MP4…"
        ));
        let tx = self.async_tx.clone();
        std::thread::spawn(move || {
            let res = export_highlight_compilation(&analysis, &out_path)
                .map(|p| (p, clip_count))
                .map_err(|e| e.to_string());
            let _ = tx.send(AsyncActionResult::HighlightExported(res));
        });
    }

    fn adjust_volume(&mut self, delta: i32) {
        let next = (self.volume as i32 + delta).clamp(0, 100) as u32;
        self.volume = next;
        self.muted = next == 0;
        if let Some(p) = &self.player {
            let _ = p.set_volume(self.volume);
        }
        self.backend.update_settings(|s| s.volume = next);
        self.touch_hud();
    }

    fn toggle_mute(&mut self) {
        self.muted = !self.muted;
        if let Some(p) = &self.player {
            let _ = p.set_volume(if self.muted { 0 } else { self.volume });
        }
        self.touch_hud();
    }

    fn reload_plugins(&mut self) {
        let backend = self.backend.clone();
        let tx = self.async_tx.clone();
        std::thread::spawn(move || match backend.reload_plugins_blocking() {
            Ok(list) => {
                let _ = tx.send(AsyncActionResult::PluginsReloaded(list));
            }
            Err(e) => warn!(error = %e, "reload plugins failed"),
        });
    }

    fn fetch_registry(&mut self) {
        let url = self.registry_url_input.trim().to_string();
        if url.is_empty() {
            return;
        }
        self.registry_status = Some("正在检查插件更新…".into());
        let backend = self.backend.clone();
        let tx = self.async_tx.clone();
        std::thread::spawn(move || match backend.fetch_registry_blocking(&url) {
            Ok(index) => {
                let _ = tx.send(AsyncActionResult::RegistryLoaded(index));
            }
            Err(e) => {
                let _ = tx.send(AsyncActionResult::RegistryError(e.to_string()));
            }
        });
    }

    fn install_plugin_entry(&mut self, entry: RegistryPluginEntry) {
        self.registry_status = Some(format!("正在安装 {} v{}…", entry.name, entry.version));
        let backend = self.backend.clone();
        let tx = self.async_tx.clone();
        std::thread::spawn(move || match backend.install_registry_plugin_blocking(&entry) {
            Ok(m) => {
                let _ = tx.send(AsyncActionResult::PluginInstalled(format!(
                    "已热更新 {} v{}",
                    m.name, m.version
                )));
            }
            Err(e) => {
                let _ = tx.send(AsyncActionResult::RegistryError(e.to_string()));
            }
        });
    }

    fn start_plugin_qr_login(&mut self, plugin_id: String) {
        self.qr_status_text = Some("正在生成二维码…".into());
        self.qr_plugin_id = Some(plugin_id.clone());
        let backend = self.backend.clone();
        let tx = self.async_tx.clone();
        std::thread::spawn(move || {
            match backend.start_qr_login_blocking(plugin_id.clone()) {
                Ok(session) => {
                    let _ = tx.send(AsyncActionResult::QrStarted { plugin_id, session });
                }
                Err(e) => {
                    let _ = tx.send(AsyncActionResult::QrError(e.to_string()));
                }
            }
        });
    }

    fn load_hot_rooms(&mut self, plugin_id: String) {
        let supports_hot = self
            .plugins
            .iter()
            .find(|p| p.id == plugin_id)
            .map(|p| p.capabilities.iter().any(|c| c == "hot_rooms"))
            .unwrap_or(false);
        if !supports_hot {
            self.hot_rooms_plugin_id = Some(plugin_id);
            self.hot_rooms.clear();
            self.hot_rooms_loading = false;
            self.hot_rooms_error = None;
            return;
        }
        if self.hot_rooms_plugin_id.as_deref() != Some(plugin_id.as_str()) {
            self.hot_rooms.clear();
        }
        self.hot_rooms_plugin_id = Some(plugin_id.clone());
        self.hot_rooms_loading = true;
        self.hot_rooms_error = None;
        let backend = self.backend.clone();
        let tx = self.async_tx.clone();
        std::thread::spawn(move || {
            match backend.get_hot_rooms_blocking(plugin_id.clone(), 12) {
                Ok(rooms) => {
                    let _ = tx.send(AsyncActionResult::HotRoomsLoaded { plugin_id, rooms });
                }
                Err(e) => {
                    let _ = tx.send(AsyncActionResult::HotRoomsError {
                        plugin_id,
                        error: e.to_string(),
                    });
                }
            }
        });
    }

    fn toggle_plugin_enabled(&mut self, plugin_id: String, enabled: bool) {
        let backend = self.backend.clone();
        let tx = self.async_tx.clone();
        std::thread::spawn(move || match backend.set_plugin_enabled_blocking(&plugin_id, enabled) {
            Ok(list) => {
                let _ = tx.send(AsyncActionResult::PluginsReloaded(list));
            }
            Err(e) => warn!(error = %e, "toggle plugin failed"),
        });
    }

    fn uninstall_plugin(&mut self, plugin_id: String) {
        let backend = self.backend.clone();
        let tx = self.async_tx.clone();
        self.selected_plugin_id = None;
        std::thread::spawn(move || match backend.uninstall_plugin_blocking(&plugin_id) {
            Ok(list) => {
                let _ = tx.send(AsyncActionResult::PluginsReloaded(list));
            }
            Err(e) => warn!(error = %e, "uninstall plugin failed"),
        });
    }

    fn set_plugin_config_value(&mut self, plugin_id: String, key: String, val: String) {
        let backend = self.backend.clone();
        let tx = self.async_tx.clone();
        std::thread::spawn(move || match backend.set_plugin_config_blocking(&plugin_id, key, val) {
            Ok(list) => {
                let _ = tx.send(AsyncActionResult::PluginsReloaded(list));
            }
            Err(e) => warn!(error = %e, "save plugin config failed"),
        });
    }

    fn sync_danmaku_filters_from_settings(&mut self) {
        let s = self.backend.settings_snapshot();
        self.danmaku
            .update_filters(s.blocked_keywords, s.blocked_regexes, s.blocked_users);
    }

    fn active_text_buf_mut(&mut self) -> Option<&mut String> {
        match self.text_target {
            TextTarget::QuickOpen => Some(&mut self.quick_open_input),
            TextTarget::None => None,
            _ => Some(&mut self.text_draft),
        }
    }

    fn commit_text_target(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.text_target.clone();
        let val = self.text_draft.trim().to_string();
        match target {
            TextTarget::QuickOpen => {
                let q = self.quick_open_input.trim().to_string();
                if !q.is_empty() {
                    self.launch_stream(q, window, cx);
                }
            }
            TextTarget::RecordingDir => {
                self.backend.update_settings(|s| {
                    s.recording_dir = if val.is_empty() { None } else { Some(val) };
                });
                self.show_toast("录制目录已更新");
                self.text_target = TextTarget::None;
                self.text_draft.clear();
            }
            TextTarget::PluginSetting(pid, key) => {
                self.set_plugin_config_value(pid, key, val);
                self.text_target = TextTarget::None;
                self.text_draft.clear();
            }
            TextTarget::FilterKeyword => {
                if !val.is_empty() {
                    self.backend.update_settings(|s| {
                        if !s.blocked_keywords.contains(&val) {
                            s.blocked_keywords.push(val);
                        }
                    });
                    self.sync_danmaku_filters_from_settings();
                }
                self.text_draft.clear();
                self.text_target = TextTarget::None;
            }
            TextTarget::FilterRegex => {
                if !val.is_empty() {
                    self.backend.update_settings(|s| {
                        if !s.blocked_regexes.contains(&val) {
                            s.blocked_regexes.push(val);
                        }
                    });
                    self.sync_danmaku_filters_from_settings();
                }
                self.text_draft.clear();
                self.text_target = TextTarget::None;
            }
            TextTarget::FilterUser => {
                if !val.is_empty() {
                    self.backend.update_settings(|s| {
                        if !s.blocked_users.contains(&val) {
                            s.blocked_users.push(val);
                        }
                    });
                    self.sync_danmaku_filters_from_settings();
                }
                self.text_draft.clear();
                self.text_target = TextTarget::None;
            }
            TextTarget::RegistryUrl => {
                if !val.is_empty() {
                    self.registry_url_input = val.clone();
                    self.backend.update_settings(|s| {
                        s.plugin_registries = vec![val];
                    });
                    self.fetch_registry();
                }
                self.text_draft.clear();
                self.text_target = TextTarget::None;
            }
            TextTarget::ManualCookieDomain(domain) => {
                let cleaned = val
                    .replace(['\r', '\n'], " ")
                    .trim()
                    .to_string();
                let cleaned = cleaned
                    .strip_prefix("Cookie:")
                    .or_else(|| cleaned.strip_prefix("cookie:"))
                    .map(|s| s.trim().to_string())
                    .unwrap_or(cleaned);
                if !cleaned.is_empty() {
                    match maclive_macos::save_cookie(&domain, &cleaned) {
                        Ok(()) => {
                            self.show_toast(format!("已保存 {domain} 凭据"));
                            self.reload_plugins();
                        }
                        Err(e) => {
                            self.show_toast(format!("保存失败: {e}"));
                        }
                    }
                }
                self.text_draft.clear();
                self.text_target = TextTarget::None;
            }
            TextTarget::None => {}
        }
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        let key = ks.key.as_str();

        if ks.modifiers.platform
            && !ks.modifiers.shift
            && !ks.modifiers.control
            && !ks.modifiers.alt
            && key.eq_ignore_ascii_case("w")
        {
            window.remove_window();
            return;
        }

        if ks.modifiers.platform && (key.eq_ignore_ascii_case("k") || key.eq_ignore_ascii_case("o"))
        {
            if self.mode != WindowMode::Settings {
                if self.show_quick_open {
                    self.show_quick_open = false;
                    self.text_target = TextTarget::None;
                } else {
                    self.show_quick_open = true;
                    self.text_target = TextTarget::QuickOpen;
                    self.quick_open_input.clear();
                }
                cx.notify();
            }
            return;
        }
        if ks.modifiers.platform && key.eq_ignore_ascii_case("r") && self.mode == WindowMode::Launcher
        {
            self.refresh_recent_status();
            cx.notify();
            return;
        }
        if key == "escape" {
            if !matches!(self.highlight_modal, HighlightModalState::Hidden) {
                self.highlight_modal = HighlightModalState::Hidden;
            } else if self.show_clear_recent_confirm || self.pending_uninstall_plugin.is_some() {
                self.show_clear_recent_confirm = false;
                self.pending_uninstall_plugin = None;
            } else if self.show_quick_open
                || self.quality_popover_visible()
                || self.text_target != TextTarget::None
            {
                self.show_quick_open = false;
                self.quality_btn_hovered = false;
                self.quality_popover_hovered = false;
                self.quality_hover_last_active = None;
                self.text_target = TextTarget::None;
            } else if window.is_fullscreen() {
                window.toggle_fullscreen();
            }
            cx.notify();
            return;
        }

        if self.text_target != TextTarget::None {
            if ks.modifiers.platform && key.eq_ignore_ascii_case("v") {
                if let Some(clip) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    let pasted = match self.text_target {
                        TextTarget::QuickOpen | TextTarget::RegistryUrl => {
                            maclive_core::normalize_room_input(&clip)
                        }
                        _ => clip.trim().to_string(),
                    };
                    if let Some(buf) = self.active_text_buf_mut() {
                        buf.push_str(&pasted);
                    }
                    cx.notify();
                }
                return;
            }
            if key == "backspace" {
                if let Some(buf) = self.active_text_buf_mut() {
                    buf.pop();
                }
                cx.notify();
                return;
            }
            if key == "enter" {
                self.commit_text_target(window, cx);
                cx.notify();
                return;
            }
            if !ks.modifiers.platform && !ks.modifiers.control {
                if let Some(ch) = ks.key_char.as_deref() {
                    if !ch.chars().any(|c| c.is_control()) {
                        if let Some(buf) = self.active_text_buf_mut() {
                            buf.push_str(ch);
                        }
                        cx.notify();
                    }
                }
            }
            return;
        }

        if !self.show_quick_open && self.mode == WindowMode::Player {
            if key == "space" && self.current_room.is_some() {
                self.paused = !self.paused;
                if let Some(p) = &self.player {
                    let _ = p.set_paused(self.paused);
                }
                self.touch_hud();
                cx.notify();
            } else if key == "left" {
                self.seek_relative(-5.0);
                cx.notify();
            } else if key == "right" {
                self.seek_relative(5.0);
                cx.notify();
            } else if key.eq_ignore_ascii_case("f") {
                window.toggle_fullscreen();
                cx.notify();
            } else if key.eq_ignore_ascii_case("d") {
                self.danmaku_enabled = !self.danmaku_enabled;
                self.danmaku.config.enabled = self.danmaku_enabled;
                let enabled = self.danmaku_enabled;
                self.backend
                    .update_settings(|s| s.danmaku_enabled = enabled);
                self.show_toast(if enabled { "弹幕已开启" } else { "弹幕已关闭" });
                cx.notify();
            } else if key.eq_ignore_ascii_case("m") {
                self.toggle_mute();
                cx.notify();
            } else if key == "up" {
                self.adjust_volume(5);
                cx.notify();
            } else if key == "down" {
                self.adjust_volume(-5);
                cx.notify();
            }
        }
    }

    /// Fixed-size opaque 760×480 Khua-inspired Welcome / Launcher window.
    /// Zero Settings/MultiView clutter; recent watched rooms with live/offline dots & marquee long titles.
    fn render_launcher(&self, cx: &mut Context<Self>) -> impl IntoElement {
        struct RecentItem {
            platform: String,
            room_id: String,
            anchor: String,
            title: String,
            url: String,
            is_live: bool,
            is_pinned: bool,
            can_pin: bool,
        }

        let settings = self.backend.settings_snapshot();
        let mut items: Vec<RecentItem> = self
            .recent
            .iter()
            .map(|r| {
                let fresh = self
                    .recent_live_status
                    .get(&(r.platform.clone(), r.room_id.clone()));
                let is_live = fresh
                    .map(|info| info.status == LiveStatus::Live)
                    .unwrap_or(false);
                let title = fresh
                    .filter(|info| !info.title.trim().is_empty())
                    .map(|info| info.title.clone())
                    .unwrap_or_else(|| r.title.clone());
                let anchor = fresh
                    .filter(|info| !info.anchor_name.trim().is_empty())
                    .map(|info| info.anchor_name.clone())
                    .unwrap_or_else(|| r.anchor_name.clone());
                let is_pinned = settings.is_room_pinned(&r.platform, &r.room_id);
                RecentItem {
                    platform: r.platform.clone(),
                    room_id: r.room_id.clone(),
                    anchor,
                    title,
                    url: r.url.clone(),
                    is_live,
                    is_pinned,
                    can_pin: true,
                }
            })
            .collect();

        // Pinned rooms stay cleanly at the top (live first), followed by unpinned (live first)
        items.sort_by_key(|item| (!item.is_pinned, !item.is_live));

        let showing_demos = items.is_empty();
        if showing_demos {
            items.push(RecentItem {
                platform: "bilibili".into(),
                room_id: "24158116".into(),
                anchor: "B站".into(),
                title: "24158116 · 快速体验".into(),
                url: "https://live.bilibili.com/24158116".into(),
                is_live: true,
                is_pinned: false,
                can_pin: false,
            });
            items.push(RecentItem {
                platform: "twitch".into(),
                room_id: "esl_dota2".into(),
                anchor: "Twitch".into(),
                title: "esl_dota2 · 快速体验".into(),
                url: "https://www.twitch.tv/esl_dota2".into(),
                is_live: true,
                is_pinned: false,
                can_pin: false,
            });
            items.push(RecentItem {
                platform: "douyu".into(),
                room_id: "9999".into(),
                anchor: "斗鱼".into(),
                title: "9999 · 快速体验".into(),
                url: "https://www.douyu.com/9999".into(),
                is_live: true,
                is_pinned: false,
                can_pin: false,
            });
        }

        let has_recent = !self.recent.is_empty();
        let elapsed = self.marquee_elapsed;

        div()
            .size_full()
            .flex()
            .overflow_hidden()
            // Left opaque identity column (276px fixed, ultra-clean)
            .child(
                div()
                    .w(px(276.0))
                    .flex_shrink_0()
                    .h_full()
                    .bg(theme::BG_LAUNCHER_LEFT())
                    .border_r_1()
                    .border_color(theme::BORDER_HAIRLINE())
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .px_6()
                    .child(
                        div()
                            .w(px(72.0))
                            .h(px(72.0))
                            .rounded(px(18.0))
                            .bg(theme::app_icon_bg())
                            .border_1()
                            .border_color(theme::BORDER_ELEVATED())
                            .shadow(theme::shadow_popover())
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(icons::ICON_APP_LOGO, 36.0).text_color(rgb(0x64d2ff))),
                    )
                    .child(
                        div()
                            .mt(px(14.0))
                            .text_size(px(21.0))
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_color(theme::TEXT_PRIMARY())
                            .child("MacLive"),
                    )
                    .child(
                        div()
                            .mt(px(3.0))
                            .text_size(px(12.5))
                            .text_color(theme::TEXT_TERTIARY())
                            .child(concat!("Version ", env!("CARGO_PKG_VERSION"))),
                    )
                    .child(
                        div()
                            .id("launcher-open-btn")
                            .mt(px(26.0))
                            .px(px(18.0))
                            .h(px(36.0))
                            .rounded_lg()
                            .bg(theme::BG_INPUT())
                            .border_1()
                            .border_color(theme::BORDER_ELEVATED())
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(12.0))
                            .hover(|s| s.bg(theme::SURFACE_ACTIVE()))
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.show_quick_open = true;
                                v.text_target = TextTarget::QuickOpen;
                                v.quick_open_input.clear();
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme::TEXT_PRIMARY())
                                    .child("打开直播间…"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(theme::TEXT_TERTIARY())
                                    .child("⌘K"),
                            ),
                    ),
            )
            // Right opaque matte list column (min_w_0 + overflow_hidden prevents any right-edge clipping!)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .bg(theme::BG_LAUNCHER_RIGHT())
                    .px(px(24.0))
                    .pt(px(46.0))
                    .pb(px(18.0))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .pb(px(12.0))
                            .px(px(10.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme::TEXT_TERTIARY())
                                    .child(if showing_demos { "快速体验" } else { "最近观看" }),
                            )
                            .when(has_recent, |hdr| {
                                hdr.child(
                                    div()
                                        .id("launcher-refresh")
                                        .w(px(26.0))
                                        .h(px(26.0))
                                        .rounded_md()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_color(if self.is_refreshing_recent {
                                            theme::TEXT_SECONDARY()
                                        } else {
                                            theme::TEXT_TERTIARY()
                                        })
                                        .hover(|s| {
                                            s.bg(theme::SURFACE_HOVER())
                                                .text_color(theme::TEXT_PRIMARY())
                                        })
                                        .on_click(cx.listener(|v, _, _, cx| {
                                            v.refresh_recent_status();
                                            cx.notify();
                                        }))
                                        .child(if self.is_refreshing_recent {
                                            icon(icons::ICON_SPINNER, 14.5)
                                                .text_color(theme::TEXT_PRIMARY())
                                                .with_transformation(Transformation::rotate(
                                                    radians(elapsed * 5.2),
                                                ))
                                        } else {
                                            icon(icons::ICON_REFRESH, 14.0)
                                                .text_color(theme::TEXT_SECONDARY())
                                        }),
                                )
                            }),
                    )
                    .child(
                        div()
                            .id("launcher-list-scroll")
                            .flex_1()
                            .min_w_0()
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .children(items.into_iter().enumerate().map(|(idx, item)| {
                                let url = item.url.clone();
                                let pin_key = format!("{}:{}", item.platform, item.room_id);
                                let pin_key_hover = pin_key.clone();
                                let is_row_hovered =
                                    self.hovered_recent_key.as_deref() == Some(pin_key.as_str());
                                let show_pin = item.can_pin && (item.is_pinned || is_row_hovered);
                                let pin_platform = item.platform.clone();
                                let pin_room_id = item.room_id.clone();

                                // Reserve room on the right when pin icon is visible
                                let anchor_est_w = estimate_text_px(&item.anchor, 13.5).min(130.0);
                                let pin_reserve = if show_pin { 28.0 } else { 0.0 };
                                let avail_title_w =
                                    (412.0 - 24.0 - anchor_est_w - 18.0 - pin_reserve).max(140.0);
                                let title_est_w = estimate_text_px(&item.title, 13.5);
                                let needs_marquee = title_est_w > avail_title_w + 8.0;
                                let gap_px = 44.0;
                                let scroll_offset = if needs_marquee {
                                    let cycle_dist = title_est_w + gap_px;
                                    let speed = 34.0; // calm readable px/sec
                                    let pause_secs = 1.6;
                                    let period = pause_secs + cycle_dist / speed;
                                    let phase = (elapsed + idx as f32 * 0.45) % period;
                                    if phase < pause_secs {
                                        0.0
                                    } else {
                                        (phase - pause_secs) * speed
                                    }
                                } else {
                                    0.0
                                };

                                div()
                                    .id(("launcher-row", idx))
                                    .w_full()
                                    .min_w_0()
                                    .px(px(12.0))
                                    .py(px(11.0))
                                    .rounded_lg()
                                    .hover(|s| s.bg(theme::SURFACE_HOVER()))
                                    .on_hover(cx.listener(move |v, hovered: &bool, _, cx| {
                                        if *hovered {
                                            v.hovered_recent_key = Some(pin_key_hover.clone());
                                        } else if v.hovered_recent_key.as_deref()
                                            == Some(pin_key_hover.as_str())
                                        {
                                            v.hovered_recent_key = None;
                                        }
                                        cx.notify();
                                    }))
                                    .on_click(cx.listener(move |v, _, window, cx| {
                                        v.launch_stream(url.clone(), window, cx);
                                    }))
                                    .flex()
                                    .items_center()
                                    .gap(px(10.0))
                                    // Fixed left live/offline dot
                                    .child(
                                        div()
                                            .w(px(7.0))
                                            .h(px(7.0))
                                            .flex_shrink_0()
                                            .rounded_full()
                                            .bg(if item.is_live {
                                                theme::LIVE_GREEN()
                                            } else {
                                                theme::OFFLINE_DOT()
                                            }),
                                    )
                                    // Fixed anchor name
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .max_w(px(136.0))
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_size(px(13.5))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(theme::TEXT_PRIMARY())
                                            .child(item.anchor),
                                    )
                                    // Subtle divider dot
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(px(12.0))
                                            .text_color(theme::TEXT_TERTIARY())
                                            .child("·"),
                                    )
                                    // Clipped title viewport: static if short, seamless marquee scroll if long!
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .child(if needs_marquee {
                                                div()
                                                    .ml(px(-scroll_offset))
                                                    .flex()
                                                    .items_center()
                                                    .whitespace_nowrap()
                                                    .text_size(px(13.5))
                                                    .text_color(theme::TEXT_SECONDARY())
                                                    .child(item.title.clone())
                                                    .child(div().w(px(gap_px)).flex_shrink_0())
                                                    .child(item.title)
                                            } else {
                                                div()
                                                    .whitespace_nowrap()
                                                    .text_size(px(13.5))
                                                    .text_color(theme::TEXT_SECONDARY())
                                                    .child(item.title)
                                            }),
                                    )
                                    // Far-right pin toggle (always visible when pinned; revealed on hover to pin as favorite)
                                    .when(show_pin, |row| {
                                        let pinned = item.is_pinned;
                                        row.child(
                                            div()
                                                .id(("launcher-pin", idx))
                                                .flex_shrink_0()
                                                .w(px(24.0))
                                                .h(px(24.0))
                                                .rounded_md()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .hover(|s| s.bg(theme::SURFACE_ACTIVE()))
                                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                    cx.stop_propagation();
                                                })
                                                .on_click(cx.listener(move |v, _, _, cx| {
                                                    cx.stop_propagation();
                                                    v.backend.toggle_pin_room(
                                                        &pin_platform,
                                                        &pin_room_id,
                                                    );
                                                    cx.notify();
                                                }))
                                                .child(if pinned {
                                                    icon(icons::ICON_THUMB_PIN, 13.0)
                                                        .text_color(theme::ACCENT_BLUE())
                                                } else {
                                                    icon(icons::ICON_THUMB_PIN_OUTLINE, 13.0)
                                                        .text_color(theme::TEXT_TERTIARY())
                                                }),
                                        )
                                    })
                            })),
                    )
                    // Clean bottom-right Clear History link (opens warning modal)
                    .when(has_recent, |col| {
                        col.child(
                            div()
                                .pt(px(10.0))
                                .px(px(6.0))
                                .flex()
                                .justify_end()
                                .child(
                                    div()
                                        .id("launcher-clear-history")
                                        .px_2()
                                        .py(px(3.0))
                                        .rounded_md()
                                        .text_size(px(12.0))
                                        .text_color(theme::TEXT_TERTIARY())
                                        .hover(|s| {
                                            s.bg(theme::SURFACE_HOVER())
                                                .text_color(theme::TEXT_PRIMARY())
                                        })
                                        .on_click(cx.listener(|v, _, _, cx| {
                                            v.show_clear_recent_confirm = true;
                                            cx.notify();
                                        }))
                                        .child("清空历史…"),
                                ),
                        )
                    }),
            )
    }

    /// Khua-style monochrome speaker + pure-white knob 1:1 continuous draggable volume slider.
    fn render_volume_slider(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let effective_vol = if self.muted { 0 } else { self.volume.min(100) };
        let ratio = (effective_vol as f32 / 100.0).clamp(0.0, 1.0);
        let fill_w = (VOLUME_SLIDER_WIDTH * ratio).max(0.0);
        let dragging = self.drag_control == DragControl::Volume;
        let thumb_size = if dragging { 13.0 } else { 11.5 };
        let thumb_left = (fill_w - thumb_size * 0.5).clamp(0.0, VOLUME_SLIDER_WIDTH - thumb_size);
        let track_bounds = self.volume_track_bounds.clone();
        let vol_icon = if self.muted || self.volume == 0 {
            icons::ICON_VOLUME_MUTE
        } else if self.volume < 50 {
            icons::ICON_VOLUME_LOW
        } else {
            icons::ICON_VOLUME_HIGH
        };

        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(
                div()
                    .id("btn-mute")
                    .w(px(24.0))
                    .h(px(24.0))
                    .rounded_md()
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(theme::SURFACE_HOVER()))
                    .on_click(cx.listener(|v, _, _, cx| {
                        v.toggle_mute();
                        cx.notify();
                    }))
                    .child(icon(vol_icon, 16.5).text_color(if self.muted {
                        theme::TEXT_SECONDARY()
                    } else {
                        theme::TEXT_PRIMARY()
                    })),
            )
            .child(
                div()
                    .id("volume-slider-track")
                    .relative()
                    .w(px(VOLUME_SLIDER_WIDTH))
                    .h(px(22.0))
                    .flex()
                    .items_center()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|v, ev: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            v.drag_control = DragControl::Volume;
                            v.set_volume_from_x(ev.position.x, false);
                            cx.notify();
                        }),
                    )
                    .child(
                        canvas(
                            move |bounds, _window, _cx| {
                                track_bounds.set(Some(bounds));
                            },
                            |_, _, _, _| {},
                        )
                        .absolute()
                        .inset_0(),
                    )
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(3.0))
                            .rounded_full()
                            .bg(theme::SLIDER_TRACK())
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(px(fill_w))
                                    .rounded_full()
                                    .bg(theme::SLIDER_FILL()),
                            ),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(thumb_left))
                            .w(px(thumb_size))
                            .h(px(thumb_size))
                            .rounded_full()
                            .bg(rgb(0xffffff)),
                    ),
            )
    }

    /// Clean opaque hover popover for Danmaku settings: display area, opacity, font size.
    fn render_danmaku_popover(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let area = self.danmaku.config.max_area_ratio;
        let opacity = self.danmaku.config.opacity.clamp(0.20, 1.0);
        let font_size = self.danmaku.config.font_size.clamp(14.0, 32.0);

        let opacity_ratio = ((opacity - 0.20) / 0.80).clamp(0.0, 1.0);
        let opacity_fill = DM_SLIDER_WIDTH * opacity_ratio;
        let opacity_knob = (opacity_fill - 5.5).clamp(0.0, DM_SLIDER_WIDTH - 11.0);
        let op_bounds = self.dm_opacity_bounds.clone();

        let font_ratio = ((font_size - 14.0) / 18.0).clamp(0.0, 1.0);
        let font_fill = DM_SLIDER_WIDTH * font_ratio;
        let font_knob = (font_fill - 5.5).clamp(0.0, DM_SLIDER_WIDTH - 11.0);
        let font_bounds = self.dm_font_bounds.clone();

        let areas: &[(&str, f32)] = &[
            ("1/4", 0.25),
            ("半屏", 0.50),
            ("3/4", 0.75),
            ("全屏", 1.0),
        ];

        div()
            .id("dm-settings-popover")
            .absolute()
            .bottom(px(42.0))
            .right(px(164.0))
            .pb(px(14.0)) // covers across progress bar seamlessly to the Danmaku button
            .on_hover(cx.listener(|v, hovered: &bool, _, cx| {
                v.dm_popover_hovered = *hovered;
                v.dm_hover_last_active = Some(Instant::now());
                if *hovered {
                    v.touch_hud();
                }
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .w(px(252.0))
                    .p(px(14.0))
                    .rounded_xl()
                    .bg(theme::BG_POPOVER())
                    .border_1()
                    .border_color(theme::BORDER_ELEVATED())
                    .shadow(theme::shadow_popover())
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    // 1. Display Area
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme::TEXT_SECONDARY())
                                    .child("显示区域"),
                            )
                            .child(
                                div()
                                    .p(px(2.0))
                                    .rounded_lg()
                                    .bg(theme::BG_LAUNCHER_RIGHT())
                                    .flex()
                                    .gap(px(2.0))
                                    .children(areas.iter().enumerate().map(|(i, &(label, val))| {
                                        let active = (area - val).abs() < 0.08;
                                        div()
                                            .id(("dm-area", i))
                                            .flex_1()
                                            .py(px(5.0))
                                            .rounded_md()
                                            .text_size(px(11.5))
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .bg(if active {
                                                theme::SURFACE_ACTIVE()
                                            } else {
                                                rgba(0x00000000)
                                            })
                                            .text_color(if active {
                                                theme::TEXT_PRIMARY()
                                            } else {
                                                theme::TEXT_TERTIARY()
                                            })
                                            .hover(|s| {
                                                s.bg(theme::SURFACE_HOVER())
                                                    .text_color(theme::TEXT_PRIMARY())
                                            })
                                            .on_click(cx.listener(move |v, _, _, cx| {
                                                v.set_dm_area_ratio(val);
                                                cx.notify();
                                            }))
                                            .child(label)
                                    })),
                            ),
                    )
                    // 2. Opacity slider
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(52.0))
                                    .text_size(px(11.5))
                                    .text_color(theme::TEXT_SECONDARY())
                                    .child("半透明度"),
                            )
                            .child(
                                div()
                                    .id("dm-opacity-track")
                                    .relative()
                                    .w(px(DM_SLIDER_WIDTH))
                                    .h(px(20.0))
                                    .flex()
                                    .items_center()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|v, ev: &MouseDownEvent, _, cx| {
                                            cx.stop_propagation();
                                            v.drag_control = DragControl::DanmakuOpacity;
                                            v.set_dm_opacity_from_x(ev.position.x, false);
                                            cx.notify();
                                        }),
                                    )
                                    .child(
                                        canvas(
                                            move |bounds, _, _| op_bounds.set(Some(bounds)),
                                            |_, _, _, _| {},
                                        )
                                        .absolute()
                                        .inset_0(),
                                    )
                                    .child(
                                        div()
                                            .relative()
                                            .w_full()
                                            .h(px(3.0))
                                            .rounded_full()
                                            .bg(theme::SLIDER_TRACK())
                                            .overflow_hidden()
                                            .child(
                                                div()
                                                    .h_full()
                                                    .w(px(opacity_fill))
                                                    .rounded_full()
                                                    .bg(theme::SLIDER_FILL()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .absolute()
                                            .left(px(opacity_knob))
                                            .w(px(11.0))
                                            .h(px(11.0))
                                            .rounded_full()
                                            .bg(rgb(0xffffff)),
                                    ),
                            )
                            .child(
                                div()
                                    .w(px(34.0))
                                    .text_right()
                                    .text_size(px(11.5))
                                    .text_color(theme::TEXT_TERTIARY())
                                    .child(format!("{}%", (opacity * 100.0).round() as u32)),
                            ),
                    )
                    // 3. Font Size slider
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(52.0))
                                    .text_size(px(11.5))
                                    .text_color(theme::TEXT_SECONDARY())
                                    .child("字体大小"),
                            )
                            .child(
                                div()
                                    .id("dm-font-track")
                                    .relative()
                                    .w(px(DM_SLIDER_WIDTH))
                                    .h(px(20.0))
                                    .flex()
                                    .items_center()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|v, ev: &MouseDownEvent, _, cx| {
                                            cx.stop_propagation();
                                            v.drag_control = DragControl::DanmakuFontSize;
                                            v.set_dm_font_size_from_x(ev.position.x, false);
                                            cx.notify();
                                        }),
                                    )
                                    .child(
                                        canvas(
                                            move |bounds, _, _| font_bounds.set(Some(bounds)),
                                            |_, _, _, _| {},
                                        )
                                        .absolute()
                                        .inset_0(),
                                    )
                                    .child(
                                        div()
                                            .relative()
                                            .w_full()
                                            .h(px(3.0))
                                            .rounded_full()
                                            .bg(theme::SLIDER_TRACK())
                                            .overflow_hidden()
                                            .child(
                                                div()
                                                    .h_full()
                                                    .w(px(font_fill))
                                                    .rounded_full()
                                                    .bg(theme::SLIDER_FILL()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .absolute()
                                            .left(px(font_knob))
                                            .w(px(11.0))
                                            .h(px(11.0))
                                            .rounded_full()
                                            .bg(rgb(0xffffff)),
                                    ),
                            )
                            .child(
                                div()
                                    .w(px(34.0))
                                    .text_right()
                                    .text_size(px(11.5))
                                    .text_color(theme::TEXT_TERTIARY())
                                    .child(format!("{}px", font_size as u32)),
                            ),
                    ),
            )
    }

    /// Clean hover-driven Quality popover with muted login-required tiers.
    fn render_quality_popover(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .id("quality-popover-wrapper")
            .absolute()
            .bottom(px(42.0))
            .right(px(126.0))
            .pb(px(14.0)) // covers over progress bar down to the Quality pill (prevents misclick)
            .on_hover(cx.listener(|v, hovered: &bool, _, cx| {
                v.quality_popover_hovered = *hovered;
                v.quality_hover_last_active = Some(Instant::now());
                if *hovered {
                    v.touch_hud();
                }
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .id("quality-popover-scroll")
                    .w(px(176.0))
                    .max_h(px(230.0))
                    .overflow_y_scroll()
                    .p(px(6.0))
                    .rounded_xl()
                    .bg(theme::BG_POPOVER())
                    .border_1()
                    .border_color(theme::BORDER_ELEVATED())
                    .shadow(theme::shadow_popover())
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .children(self.current_streams.iter().enumerate().map(|(i, s)| {
                        let active = i == self.active_stream_idx && !s.requires_login;
                        let locked = s.requires_login || s.url.is_empty();
                        div()
                            .id(("stream-opt", i))
                            .px(px(10.0))
                            .py(px(7.0))
                            .rounded_lg()
                            .text_xs()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .bg(if active {
                                theme::SURFACE_ACTIVE()
                            } else {
                                rgba(0x00000000)
                            })
                            .hover(|st| st.bg(theme::SURFACE_HOVER()))
                            .on_click(cx.listener(move |v, _, _, cx| {
                                v.switch_stream(i, cx);
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .font_weight(if active {
                                        gpui::FontWeight::MEDIUM
                                    } else {
                                        gpui::FontWeight::NORMAL
                                    })
                                    .text_color(if locked {
                                        theme::TEXT_TERTIARY()
                                    } else if active {
                                        theme::TEXT_PRIMARY()
                                    } else {
                                        theme::TEXT_SECONDARY()
                                    })
                                    .child(short_stream_label(&s.label)),
                            )
                            .when(locked, |row| {
                                row.child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(theme::TEXT_TERTIARY())
                                        .child("需登录"),
                                )
                            })
                            .when(active, |row| {
                                row.child(
                                    icon(icons::ICON_CHECK, 12.5)
                                        .text_color(theme::ACCENT_BLUE()),
                                )
                            })
                    })),
            )
    }

    /// Ultra-clean Khua-inspired Cinema Player stage.
    fn render_player_stage(
        &mut self,
        stage_w: f32,
        stage_h: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.danmaku.set_viewport(stage_w, stage_h);
        let is_fullscreen = window.is_fullscreen();
        if let Some(p) = &self.player {
            let scale = window.scale_factor().clamp(1.0, 2.0);
            let phys_w = ((stage_w * scale).round() as usize).clamp(640, 3840);
            let phys_h = ((stage_h * scale).round() as usize).clamp(360, 2160);
            p.set_render_size(phys_w, phys_h);
            if window.is_window_active() && !is_fullscreen {
                let desired = p
                    .video_dimensions()
                    .map(|(w, h)| (w.round() as u32, h.round() as u32))
                    .unwrap_or((16, 9));
                let needs_update = match self.locked_aspect {
                    None => true,
                    Some((lw, lh)) => {
                        let old_r = lw as f64 / lh.max(1) as f64;
                        let new_r = desired.0 as f64 / desired.1.max(1) as f64;
                        (old_r - new_r).abs() > 0.02
                    }
                };
                if needs_update {
                    maclive_macos::lock_key_window_aspect_ratio(desired.0 as f64, desired.1 as f64);
                    self.locked_aspect = Some(desired);
                }
            }
        }

        let hud_alpha = self.hud_alpha;
        let show_bottom_hud = hud_alpha > 0.01;
        let show_dm_popover = show_bottom_hud && self.dm_popover_visible();
        let show_quality_popover = show_bottom_hud && self.quality_popover_visible();
        let show_hl_popover = show_bottom_hud && self.hl_popover_visible();
        let latest_pb = self.player.as_ref().and_then(|p| p.latest_frame());
        let cur_quality = self
            .current_streams
            .get(self.active_stream_idx)
            .map(|s| short_stream_label(&s.label))
            .unwrap_or_else(|| "原画".into());

        // Room title + viewer count:
        // - Windowed mode: permanently visible semi-transparent top-left header.
        // - Native macOS Fullscreen: hidden from video canvas, shown inside macOS's
        //   top-edge hover titlebar right next to the traffic lights.
        let (header_title, viewer_text) = self
            .current_room
            .as_ref()
            .map(|r| {
                let name = if r.title.is_empty() {
                    r.anchor_name.clone()
                } else if r.anchor_name.is_empty() {
                    r.title.clone()
                } else {
                    format!("{} · {}", r.anchor_name, r.title)
                };
                (name, format_viewers(r.viewer_count))
            })
            .unwrap_or_default();

        let native_title = if header_title.is_empty() {
            "MacLive".to_string()
        } else if viewer_text.is_empty() {
            header_title.clone()
        } else {
            format!("{header_title} · {viewer_text} 人观看")
        };
        if window.is_window_active()
            && self.last_applied_fullscreen_title.as_ref() != Some(&(is_fullscreen, native_title.clone()))
        {
            window.set_window_title(&native_title);
            maclive_macos::configure_key_window_title_for_fullscreen(is_fullscreen, &native_title);
            self.last_applied_fullscreen_title = Some((is_fullscreen, native_title));
        }

        // Blinking red alpha for active recording indicator
        let rec_blink_alpha = if self.recording {
            0.28 + 0.72 * (0.5 + 0.5 * (self.rec_blink_elapsed * 4.5).sin())
        } else {
            1.0
        };

        // Live DVR / VOD timeline metrics
        let tl = self.timeline;
        let is_vod = self.is_vod_mode();
        let vod_duration = tl.duration_secs.unwrap_or(0.0);
        let elapsed_secs = if is_vod {
            tl.current_secs.max(0.0)
        } else {
            (tl.current_secs - tl.cache_start_secs).max(0.0)
        };
        let behind_live = tl.behind_live_secs();
        let is_timeshifted = !is_vod && behind_live > 2.5 && tl.buffered_span() > 3.0;
        let progress_ratio = if is_vod {
            tl.vod_progress_ratio()
        } else {
            tl.progress_ratio()
        };
        let timeline_bounds = self.timeline_track_bounds.clone();
        let track_inner_w = (stage_w - 44.0 - 54.0 - 68.0 - 24.0).max(120.0);
        let progress_px = (track_inner_w * progress_ratio).clamp(0.0, track_inner_w);
        let dragging_tl = self.drag_control == DragControl::Timeline;

        div()
            .id("video-stage")
            .relative()
            .size_full()
            .bg(theme::BG_CINEMA())
            .overflow_hidden()
            .on_hover(cx.listener(|v, hovered: &bool, _, cx| {
                v.mouse_in_stage = *hovered;
                if *hovered {
                    v.mouse_left_stage_at = None;
                    v.touch_hud();
                } else {
                    v.mouse_left_stage_at = Some(Instant::now());
                    v.quality_btn_hovered = false;
                    v.quality_popover_hovered = false;
                    v.quality_hover_last_active = None;
                    v.dm_btn_hovered = false;
                    v.dm_popover_hovered = false;
                    v.dm_hover_last_active = None;
                    v.hl_btn_hovered = false;
                    v.hl_popover_hovered = false;
                    v.hl_hover_last_active = None;
                }
                cx.notify();
            }))
            .on_mouse_move(cx.listener(|v, _, _, _| {
                v.mouse_in_stage = true;
                v.mouse_left_stage_at = None;
                v.touch_hud();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, ev: &MouseDownEvent, window, cx| {
                    if ev.click_count == 2 {
                        window.toggle_fullscreen();
                        return;
                    }
                    if v.quality_popover_visible() {
                        v.quality_btn_hovered = false;
                        v.quality_popover_hovered = false;
                        v.quality_hover_last_active = None;
                        v.touch_hud();
                        cx.notify();
                    }
                }),
            )
            // 1. Edge-to-edge Metal zero-copy video surface
            .when_some(latest_pb.clone(), |stage, pb| {
                stage.child(div().absolute().inset_0().child(surface(pb).size_full()))
            })
            // 1b. Khua-style minimal luminous loading bar (centered over stage during initial load / stream switch)
            .when(
                (latest_pb.is_none()
                    || self.loading_message.is_some()
                    || self.switching_stream_until.is_some())
                    && self.error_banner.is_none(),
                |stage| {
                    let track_w = 196.0_f32;
                    let sweep_w = 88.0_f32;
                    let phase = 0.5 - 0.5 * (self.loading_elapsed * 3.1).cos();
                    let sweep_x = -20.0 + phase * (track_w - sweep_w + 40.0);
                    stage.child(
                        div()
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .relative()
                                    .w(px(track_w))
                                    .h(px(3.5))
                                    .rounded_full()
                                    .bg(rgba(0xffffff2c))
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .absolute()
                                            .top_0()
                                            .bottom_0()
                                            .left(px(sweep_x))
                                            .w(px(sweep_w))
                                            .flex()
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .h_full()
                                                    .bg(theme::loading_sweep_left()),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .h_full()
                                                    .bg(theme::loading_sweep_right()),
                                            ),
                                    ),
                            ),
                    )
                },
            )
            // 1c. Error banner (only when loading failed)
            .when_some(self.error_banner.clone(), |stage, err| {
                stage.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .px_3()
                                .py(px(6.0))
                                .rounded_full()
                                .bg(rgb(0x3a1c1b))
                                .text_xs()
                                .text_color(rgb(0xff9a94))
                                .child(err),
                        ),
                )
            })
            // 2. Danmaku overlay (with live opacity + area + font_size!)
            .when(self.danmaku_enabled, |this| {
                let dm_opacity = self.danmaku.config.opacity.clamp(0.20, 1.0);
                this.child(
                    div()
                        .absolute()
                        .inset_0()
                        .opacity(dm_opacity)
                        .overflow_hidden()
                        .children(self.danmaku.active_items().iter().map(|item| {
                            let repeat = item.repeat_count;
                            let segs = item.segments.clone();
                            div()
                                .absolute()
                                .left(px(item.x))
                                .top(px(item.y))
                                .flex()
                                .items_center()
                                .gap_1()
                                .text_size(px(self.danmaku.config.font_size))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(rgb(item.color))
                                .whitespace_nowrap()
                                .children(segs.into_iter().map(|seg| match seg {
                                    MessageSegment::Text { text } => {
                                        div().child(text).into_any_element()
                                    }
                                    MessageSegment::Emote { name, url, .. } => {
                                        if let Some(path) = self.backend.get_emote_path(&url) {
                                            img(path)
                                                .w(px(22.0))
                                                .h(px(22.0))
                                                .into_any_element()
                                        } else {
                                            div().child(format!("[{name}]")).into_any_element()
                                        }
                                    }
                                }))
                                .when(repeat > 1, |d| d.child(format!("×{repeat}")))
                        })),
                )
            })
            // 3. Semi-transparent top room title + viewer count (windowed mode only;
            //    fades out slowly after inactivity; in native Fullscreen macOS shows it in the top hover bar)
            .when(!is_fullscreen && !header_title.is_empty() && self.header_alpha > 0.01, |stage| {
                stage.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(px(44.0))
                        .pl(px(90.0))
                        .pr_5()
                        .opacity(self.header_alpha)
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .min_w_0()
                                .text_size(px(13.0))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(rgb(0xffffff))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(header_title),
                        )
                        .when(!viewer_text.is_empty(), |bar| {
                            bar.child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(12.0))
                                    .text_color(rgba(0xffffffc4))
                                    .child(format!("· {viewer_text} 人观看")),
                            )
                        }),
                )
            })
            // Subtle top-center transient toast (opaque pill)
            .when_some(self.toast.as_ref().map(|(m, _)| m.clone()), |stage, msg| {
                stage.child(
                    div()
                        .absolute()
                        .top(px(50.0))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px_3()
                                .py(px(5.0))
                                .rounded_full()
                                .bg(theme::BG_POPOVER())
                                .border_1()
                                .border_color(theme::BORDER_ELEVATED())
                                .shadow(theme::shadow_popover())
                                .text_xs()
                                .text_color(theme::TEXT_PRIMARY())
                                .child(msg),
                        ),
                )
            })
            // 4. Khua Bottom Controls (rendered BEFORE popovers so popovers always paint on top of progress bar!)
            .when(show_bottom_hud, |stage| {
                stage.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .h(px(138.0))
                        .bg(theme::bottom_vignette())
                        .opacity(hud_alpha)
                        .px(px(22.0))
                        .pb(px(16.0))
                        .flex()
                        .flex_col()
                        .justify_end()
                        .gap(px(10.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| {
                            cx.stop_propagation();
                        })
                        // Row 1: Full-width DVR Timeshift Timeline
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(12.0))
                                .child(
                                    div()
                                        .w(px(54.0))
                                        .text_size(px(12.0))
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(rgba(0xffffffe0))
                                        .child(theme::format_duration(elapsed_secs)),
                                )
                                .child(
                                    div()
                                        .id("dvr-timeline-track")
                                        .relative()
                                        .flex_1()
                                        .h(px(20.0))
                                        .flex()
                                        .items_center()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|v, ev: &MouseDownEvent, _, cx| {
                                                cx.stop_propagation();
                                                v.drag_control = DragControl::Timeline;
                                                v.seek_timeline_from_x(ev.position.x);
                                                cx.notify();
                                            }),
                                        )
                                        .child(
                                            canvas(
                                                move |bounds, _, _| {
                                                    timeline_bounds.set(Some(bounds));
                                                },
                                                |_, _, _, _| {},
                                            )
                                            .absolute()
                                            .inset_0(),
                                        )
                                        .child(
                                            div()
                                                .relative()
                                                .w_full()
                                                .h(px(if dragging_tl { 4.5 } else { 2.5 }))
                                                .rounded_full()
                                                .bg(theme::SLIDER_TRACK())
                                                .overflow_hidden()
                                                .child(
                                                    div()
                                                        .h_full()
                                                        .w(px(progress_px))
                                                        .rounded_full()
                                                        .bg(theme::timeline_fill()),
                                                ),
                                        )
                                        .when(dragging_tl || is_timeshifted || is_vod, |t| {
                                            let knob_x =
                                                (progress_px - 5.0).clamp(0.0, track_inner_w - 10.0);
                                            t.child(
                                                div()
                                                    .absolute()
                                                    .left(px(knob_x))
                                                    .w(px(10.0))
                                                    .h(px(10.0))
                                                    .rounded_full()
                                                    .bg(rgb(0xffffff)),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .id("btn-live-edge")
                                        .w(px(68.0))
                                        .flex()
                                        .items_center()
                                        .justify_end()
                                        .gap(px(5.0))
                                        .text_size(px(12.0))
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .on_click(cx.listener(move |v, _, _, cx| {
                                            if !is_vod {
                                                if let Some(p) = &v.player {
                                                    let _ = p.seek_to_live_edge();
                                                    v.timeline = p.playback_timeline();
                                                }
                                            }
                                            v.touch_hud();
                                            cx.notify();
                                        }))
                                        .when(is_vod, |r| {
                                            r.child(
                                                div()
                                                    .text_color(rgba(0xffffffc8))
                                                    .child(if vod_duration > 0.5 {
                                                        theme::format_duration(vod_duration)
                                                    } else {
                                                        "VOD".into()
                                                    }),
                                            )
                                        })
                                        .when(!is_vod && !is_timeshifted, |r| {
                                            r.child(
                                                div()
                                                    .w(px(5.5))
                                                    .h(px(5.5))
                                                    .rounded_full()
                                                    .bg(theme::LIVE_GREEN()),
                                            )
                                            .child(
                                                div()
                                                    .text_color(rgba(0xffffffd8))
                                                    .child("LIVE"),
                                            )
                                        })
                                        .when(!is_vod && is_timeshifted, |r| {
                                            r.child(
                                                div()
                                                    .text_color(rgba(0xffffffc8))
                                                    .hover(|s| s.text_color(rgb(0xffffff)))
                                                    .child(format!(
                                                        "-{}",
                                                        theme::format_duration(behind_live)
                                                    )),
                                            )
                                        }),
                                ),
                        )
                        // Row 2: Monochrome Transport + oREC + Danmaku (hover) + Quality + Volume + Fullscreen
                        .child(
                            div()
                                .w_full()
                                .h(px(30.0))
                                .flex()
                                .items_center()
                                .justify_between()
                                // Left: Play/Pause, -5s, +5s
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(16.0))
                                        .child({
                                            let t = self.play_pause_t;
                                            let tc = t.clamp(0.0, 1.0);
                                            let pause_vis = 1.0 - tc;
                                            let play_vis = tc;
                                            let pause_size =
                                                (19.0 * (0.48 + 0.52 * (1.0 - t).max(0.0)) * self.play_btn_scale)
                                                    .clamp(6.0, 22.0);
                                            let play_size =
                                                (19.0 * (0.48 + 0.52 * t.max(0.0)) * self.play_btn_scale)
                                                    .clamp(6.0, 22.0);
                                            div()
                                                .id("btn-play-pause")
                                                .relative()
                                                .w(px(28.0))
                                                .h(px(28.0))
                                                .rounded_md()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .hover(|s| s.bg(theme::SURFACE_HOVER()))
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(|v, _, _, cx| {
                                                        v.play_btn_pressed = true;
                                                        cx.notify();
                                                    }),
                                                )
                                                .on_mouse_up(
                                                    MouseButton::Left,
                                                    cx.listener(|v, _, _, cx| {
                                                        v.play_btn_pressed = false;
                                                        cx.notify();
                                                    }),
                                                )
                                                .on_hover(cx.listener(|v, hovered: &bool, _, _| {
                                                    if !*hovered {
                                                        v.play_btn_pressed = false;
                                                    }
                                                }))
                                                .on_click(cx.listener(|v, _, _, cx| {
                                                    v.play_btn_pressed = false;
                                                    v.paused = !v.paused;
                                                    if let Some(p) = &v.player {
                                                        let _ = p.set_paused(v.paused);
                                                    }
                                                    v.touch_hud();
                                                    cx.notify();
                                                }))
                                                .when(pause_vis > 0.01, |btn| {
                                                    btn.child(
                                                        div()
                                                            .absolute()
                                                            .inset_0()
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .opacity(pause_vis.powf(1.35))
                                                            .child(
                                                                icon(icons::ICON_PAUSE, pause_size)
                                                                    .with_transformation(
                                                                        Transformation::rotate(
                                                                            radians(-0.24 * tc),
                                                                        ),
                                                                    )
                                                                    .text_color(rgb(0xffffff)),
                                                            ),
                                                    )
                                                })
                                                .when(play_vis > 0.01, |btn| {
                                                    btn.child(
                                                        div()
                                                            .absolute()
                                                            .inset_0()
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .opacity(play_vis.powf(1.35))
                                                            .child(
                                                                icon(icons::ICON_PLAY, play_size)
                                                                    .with_transformation(
                                                                        Transformation::rotate(
                                                                            radians(
                                                                                0.24 * (1.0 - tc),
                                                                            ),
                                                                        ),
                                                                    )
                                                                    .text_color(rgb(0xffffff)),
                                                            ),
                                                    )
                                                })
                                        })
                                        .child(
                                            div()
                                                .id("btn-seek-back-5")
                                                .w(px(26.0))
                                                .h(px(26.0))
                                                .rounded_md()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .hover(|s| s.bg(theme::SURFACE_HOVER()))
                                                .on_click(cx.listener(|v, _, _, cx| {
                                                    v.seek_relative(-5.0);
                                                    cx.notify();
                                                }))
                                                .child(
                                                    icon(icons::ICON_REWIND_5, 19.0)
                                                        .text_color(rgba(0xffffffe8)),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .id("btn-seek-fwd-5")
                                                .w(px(26.0))
                                                .h(px(26.0))
                                                .rounded_md()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .hover(|s| s.bg(theme::SURFACE_HOVER()))
                                                .on_click(cx.listener(|v, _, _, cx| {
                                                    v.seek_relative(5.0);
                                                    cx.notify();
                                                }))
                                                .child(
                                                    icon(icons::ICON_FORWARD_5, 19.0)
                                                        .text_color(rgba(0xffffffe8)),
                                                ),
                                        ),
                                )
                                // Right: Harmonized monochrome cinema controls (oREC | Danmaku · Quality | Volume · Fullscreen)
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        // 1. Highlight feature: oREC (quiet ghost idle -> blinking red when recording)
                                        .child(
                                            div()
                                                .id("btn-rec-toggle")
                                                .h(px(26.0))
                                                .px(px(8.0))
                                                .rounded_md()
                                                .flex()
                                                .items_center()
                                                .gap(px(5.0))
                                                .opacity(rec_blink_alpha)
                                                .hover(|s| s.bg(rgba(0xffffff1a)))
                                                .on_click(cx.listener(|v, _, _, cx| {
                                                    v.toggle_recording();
                                                    cx.notify();
                                                }))
                                                .child(if self.recording {
                                                    div()
                                                        .w(px(6.5))
                                                        .h(px(6.5))
                                                        .rounded_full()
                                                        .bg(theme::REC_RED())
                                                } else {
                                                    div()
                                                        .w(px(6.5))
                                                        .h(px(6.5))
                                                        .rounded_full()
                                                        .border_1()
                                                        .border_color(rgba(0xffffff7a))
                                                })
                                                .child(
                                                    div()
                                                        .text_size(px(11.5))
                                                        .font_weight(gpui::FontWeight::MEDIUM)
                                                        .text_color(if self.recording {
                                                            theme::REC_RED()
                                                        } else {
                                                            rgba(0xffffff8c)
                                                        })
                                                        .child("REC"),
                                                ),
                                        )
                                        // 1b. AI Highlight button (click runs AI Highlight; hover reveals 60s Instant Replay + AI Montage)
                                        .when(self.current_room.is_some(), |row| {
                                            row.child(
                                                div()
                                                    .id("btn-highlight")
                                                    .h(px(26.0))
                                                    .px(px(8.0))
                                                    .rounded_md()
                                                    .bg(if show_hl_popover {
                                                        rgba(0xffffff1c)
                                                    } else {
                                                        rgba(0x00000000)
                                                    })
                                                    .hover(|s| s.bg(rgba(0xffffff1a)))
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(4.0))
                                                    .text_size(px(11.5))
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .on_hover(cx.listener(
                                                        |v, hovered: &bool, _, cx| {
                                                            v.hl_btn_hovered = *hovered;
                                                            v.hl_hover_last_active =
                                                                Some(Instant::now());
                                                            if *hovered {
                                                                v.dm_btn_hovered = false;
                                                                v.dm_popover_hovered = false;
                                                                v.dm_hover_last_active = None;
                                                                v.quality_btn_hovered = false;
                                                                v.quality_popover_hovered = false;
                                                                v.quality_hover_last_active = None;
                                                                v.touch_hud();
                                                            }
                                                            cx.notify();
                                                        },
                                                    ))
                                                    .on_click(cx.listener(|v, _, _, cx| {
                                                        v.trigger_ai_highlight_analysis();
                                                        cx.notify();
                                                    }))
                                                    .child(
                                                        icon(icons::ICON_SPARKLES, 13.0)
                                                            .text_color(rgba(0xffffffd8)),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_color(rgba(0xffffffc8))
                                                            .child("高光"),
                                                    ),
                                            )
                                        })
                                        // Subtle hairline divider
                                        .child(div().w(px(1.0)).h(px(12.0)).bg(rgba(0xffffff22)))
                                        // 2. Danmaku ghost control (SF icon + label, unified weight with REC & Quality)
                                        .child(
                                            div()
                                                .id("btn-dm-toggle")
                                                .h(px(26.0))
                                                .px(px(8.0))
                                                .rounded_md()
                                                .bg(if show_dm_popover {
                                                    rgba(0xffffff1c)
                                                } else {
                                                    rgba(0x00000000)
                                                })
                                                .hover(|s| s.bg(rgba(0xffffff1a)))
                                                .flex()
                                                .items_center()
                                                .gap(px(5.0))
                                                .text_size(px(11.5))
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .on_hover(cx.listener(|v, hovered: &bool, _, cx| {
                                                    v.dm_btn_hovered = *hovered;
                                                    v.dm_hover_last_active = Some(Instant::now());
                                                    if *hovered {
                                                        v.quality_btn_hovered = false;
                                                        v.quality_popover_hovered = false;
                                                        v.quality_hover_last_active = None;
                                                        v.hl_btn_hovered = false;
                                                        v.hl_popover_hovered = false;
                                                        v.hl_hover_last_active = None;
                                                        v.touch_hud();
                                                    }
                                                    cx.notify();
                                                }))
                                                .on_click(cx.listener(|v, _, _, cx| {
                                                    v.danmaku_enabled = !v.danmaku_enabled;
                                                    v.danmaku.config.enabled = v.danmaku_enabled;
                                                    let enabled = v.danmaku_enabled;
                                                    v.backend.update_settings(|s| {
                                                        s.danmaku_enabled = enabled
                                                    });
                                                    v.touch_hud();
                                                    cx.notify();
                                                }))
                                                .child(
                                                    icon(icons::ICON_DANMAKU, 14.0).text_color(
                                                        if self.danmaku_enabled {
                                                            rgba(0xffffffee)
                                                        } else {
                                                            rgba(0xffffff5c)
                                                        },
                                                    ),
                                                )
                                                .child(
                                                    div()
                                                        .text_color(if self.danmaku_enabled {
                                                            rgba(0xffffffea)
                                                        } else {
                                                            rgba(0xffffff5c)
                                                        })
                                                        .child("弹幕"),
                                                ),
                                        )
                                        // 3. Quality ghost dropdown (matches Danmaku/REC cleanly with subtle chevron)
                                        .when(!self.current_streams.is_empty(), |row| {
                                            row.child(
                                                div()
                                                    .id("btn-quality")
                                                    .h(px(26.0))
                                                    .px(px(8.0))
                                                    .rounded_md()
                                                    .bg(if show_quality_popover {
                                                        rgba(0xffffff1c)
                                                    } else {
                                                        rgba(0x00000000)
                                                    })
                                                    .hover(|s| s.bg(rgba(0xffffff1a)))
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(4.0))
                                                    .text_size(px(11.5))
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(rgba(0xffffffea))
                                                    .on_hover(cx.listener(
                                                        |v, hovered: &bool, _, cx| {
                                                            v.quality_btn_hovered = *hovered;
                                                            v.quality_hover_last_active =
                                                                Some(Instant::now());
                                                            if *hovered {
                                                                v.dm_btn_hovered = false;
                                                                v.dm_popover_hovered = false;
                                                                v.dm_hover_last_active = None;
                                                                v.hl_btn_hovered = false;
                                                                v.hl_popover_hovered = false;
                                                                v.hl_hover_last_active = None;
                                                                v.touch_hud();
                                                            }
                                                            cx.notify();
                                                        },
                                                    ))
                                                    .child(cur_quality)
                                                    .child(
                                                        icon(icons::ICON_CHEVRON_DOWN, 10.5)
                                                            .text_color(rgba(0xffffff75)),
                                                    ),
                                            )
                                        })
                                        // Subtle hairline divider before volume
                                        .child(div().w(px(1.0)).h(px(12.0)).bg(rgba(0xffffff22)))
                                        // 4. Volume slider
                                        .child(
                                            div()
                                                .pl(px(4.0))
                                                .child(self.render_volume_slider(cx)),
                                        )
                                        // 5. Fullscreen toggle
                                        .child(
                                            div()
                                                .id("btn-fullscreen")
                                                .ml(px(6.0))
                                                .w(px(26.0))
                                                .h(px(26.0))
                                                .rounded_md()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .hover(|s| s.bg(theme::SURFACE_HOVER()))
                                                .on_click(cx.listener(|v, _, window, cx| {
                                                    window.toggle_fullscreen();
                                                    v.touch_hud();
                                                    cx.notify();
                                                }))
                                                .child(
                                                    icon(icons::ICON_FULLSCREEN, 16.5)
                                                        .text_color(rgba(0xffffffe8)),
                                                ),
                                        ),
                                ),
                        ),
                )
            })
            // 5. Popovers mounted LAST so they ALWAYS paint cleanly ON TOP of the progress bar!
            .when(show_hl_popover, |stage| {
                stage.child(self.render_highlight_popover(cx))
            })
            .when(show_quality_popover, |stage| {
                stage.child(self.render_quality_popover(cx))
            })
            .when(show_dm_popover, |stage| {
                stage.child(self.render_danmaku_popover(cx))
            })
    }

    /// Clean opaque Spotlight-style ⌘K Quick Open modal.
    fn render_quick_open_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.quick_open_input.to_lowercase();
        let matching_recent: Vec<&RecentRoom> = self
            .recent
            .iter()
            .filter(|r| {
                query.is_empty()
                    || r.title.to_lowercase().contains(&query)
                    || r.anchor_name.to_lowercase().contains(&query)
                    || r.room_id.to_lowercase().contains(&query)
            })
            .take(6)
            .collect();

        div()
            .id("quick-open-scrim")
            .absolute()
            .inset_0()
            .bg(rgba(0x00000099))
            .flex()
            .items_start()
            .justify_center()
            .pt(px(56.0))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| {
                    v.show_quick_open = false;
                    v.text_target = TextTarget::None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("quick-open-modal")
                    .w(px(520.0))
                    .max_h(px(360.0))
                    .overflow_y_scroll()
                    .rounded_2xl()
                    .bg(theme::BG_MODAL())
                    .border_1()
                    .border_color(theme::BORDER_ELEVATED())
                    .shadow(theme::shadow_popover())
                    .p_3()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .px_3()
                            .py_2()
                            .rounded_xl()
                            .bg(theme::BG_INPUT())
                            .border_1()
                            .border_color(theme::BORDER_FOCUS())
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .text_color(if self.quick_open_input.is_empty() {
                                        theme::TEXT_TERTIARY()
                                    } else {
                                        theme::TEXT_PRIMARY()
                                    })
                                    .child(if self.quick_open_input.is_empty() {
                                        "粘贴 B站 / Twitch / YouTube / 斗鱼 链接，按 Enter 打开…"
                                            .into()
                                    } else {
                                        format!("{}|", self.quick_open_input)
                                    }),
                            )
                            .child(
                                div()
                                    .id("btn-close-quick")
                                    .px_2()
                                    .py(px(2.0))
                                    .rounded_md()
                                    .text_xs()
                                    .text_color(theme::TEXT_TERTIARY())
                                    .hover(|s| s.bg(theme::SURFACE_HOVER()))
                                    .on_click(cx.listener(|v, _, _, cx| {
                                        v.show_quick_open = false;
                                        v.text_target = TextTarget::None;
                                        cx.notify();
                                    }))
                                    .child("ESC"),
                            ),
                    )
                    .when(!matching_recent.is_empty(), |d| {
                        d.child(
                            div()
                                .px_2()
                                .pt_1()
                                .text_xs()
                                .text_color(theme::TEXT_TERTIARY())
                                .child("最近观看"),
                        )
                        .children(matching_recent.into_iter().enumerate().map(|(i, r)| {
                            let url = r.url.clone();
                            let is_live = self
                                .recent_live_status
                                .get(&(r.platform.clone(), r.room_id.clone()))
                                .map(|info| info.status == LiveStatus::Live)
                                .unwrap_or(false);
                            div()
                                .id(("q-recent", i))
                                .px_3()
                                .py_2()
                                .rounded_lg()
                                .hover(|s| s.bg(theme::SURFACE_HOVER()))
                                .flex()
                                .items_center()
                                .gap_2()
                                .text_xs()
                                .on_click(cx.listener(move |v, _, window, cx| {
                                    v.launch_stream(url.clone(), window, cx);
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .w(px(6.0))
                                        .h(px(6.0))
                                        .flex_shrink_0()
                                        .rounded_full()
                                        .bg(if is_live {
                                            theme::LIVE_GREEN()
                                        } else {
                                            theme::OFFLINE_DOT()
                                        }),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_color(theme::TEXT_PRIMARY())
                                        .child(format!("{} · {}", r.anchor_name, r.title)),
                                )
                        }))
                    }),
            )
    }

    /// Tier-2 Registry auto-discovery prompt: offers one-click hot-install (or enable) and immediate playback.
    fn render_plugin_install_prompt(
        &self,
        pending: &PendingPluginInstall,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let entry = &pending.entry;
        let perms_text = if entry.permissions.network.is_empty() {
            "仅访问该平台基础域名".to_string()
        } else {
            entry.permissions.network.join("、")
        };
        let fallback_url = pending.original_input.clone();
        let action_label = if pending.installing {
            if pending.already_installed_disabled {
                "正在启用…"
            } else {
                "正在下载并校验…"
            }
        } else if pending.already_installed_disabled {
            "启用并打开"
        } else {
            "安装并打开"
        };

        div()
            .id("plugin-install-scrim")
            .absolute()
            .inset_0()
            .bg(rgba(0x000000aa))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .w(px(440.0))
                    .p(px(20.0))
                    .rounded_2xl()
                    .bg(theme::BG_MODAL())
                    .border_1()
                    .border_color(theme::BORDER_ELEVATED())
                    .shadow(theme::shadow_popover())
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme::TEXT_PRIMARY())
                                    .child(if pending.already_installed_disabled {
                                        format!("「{}」插件当前已停用", entry.name)
                                    } else {
                                        format!("需要安装「{}」插件", entry.name)
                                    }),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::TEXT_SECONDARY())
                                    .child(format!(
                                        "v{}{} · {}",
                                        entry.version,
                                        entry
                                            .author
                                            .as_deref()
                                            .map(|a| format!(" · {a}"))
                                            .unwrap_or_default(),
                                        entry
                                            .description
                                            .as_deref()
                                            .unwrap_or("社区直播解析插件"),
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .p_3()
                            .rounded_xl()
                            .bg(theme::BG_LAUNCHER_LEFT())
                            .border_1()
                            .border_color(theme::BORDER_HAIRLINE())
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme::TEXT_TERTIARY())
                                    .child("权限声明（沙箱隔离执行）"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::TEXT_SECONDARY())
                                    .child(format!("网络白名单：{perms_text}")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .pt_1()
                            .child(
                                div()
                                    .id("btn-prompt-fallback")
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .text_xs()
                                    .text_color(theme::TEXT_TERTIARY())
                                    .hover(|s| {
                                        s.bg(theme::SURFACE_HOVER())
                                            .text_color(theme::TEXT_PRIMARY())
                                    })
                                    .on_click(cx.listener(move |v, _, _, cx| {
                                        v.open_input_with_options(fallback_url.clone(), false);
                                        cx.notify();
                                    }))
                                    .child("尝试通用解析"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .id("btn-prompt-cancel")
                                            .px_3()
                                            .py(px(6.0))
                                            .rounded_lg()
                                            .bg(theme::BG_INPUT())
                                            .text_xs()
                                            .text_color(theme::TEXT_SECONDARY())
                                            .hover(|s| {
                                                s.bg(theme::SURFACE_HOVER())
                                                    .text_color(theme::TEXT_PRIMARY())
                                            })
                                            .on_click(cx.listener(|v, _, _, cx| {
                                                v.pending_plugin_install = None;
                                                cx.notify();
                                            }))
                                            .child("取消"),
                                    )
                                    .child(
                                        div()
                                            .id("btn-prompt-install")
                                            .px_4()
                                            .py(px(6.0))
                                            .rounded_lg()
                                            .bg(theme::ACCENT_BLUE())
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(rgb(0xffffff))
                                            .on_click(cx.listener(|v, _, _, cx| {
                                                v.confirm_hot_install_suggested_plugin();
                                                cx.notify();
                                            }))
                                            .child(action_label),
                                    ),
                            ),
                    ),
            )
    }

    fn render_settings_nav_item(
        &self,
        id: &'static str,
        label: &'static str,
        icon_path: &'static str,
        tab: SettingsTab,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let active = self.settings_tab == tab;
        div()
            .id(id)
            .w_full()
            .px(px(10.0))
            .py(px(8.0))
            .rounded_lg()
            .bg(if active {
                theme::SURFACE_ACTIVE()
            } else {
                rgba(0x00000000)
            })
            .hover(|s| s.bg(theme::SURFACE_HOVER()))
            .flex()
            .items_center()
            .gap(px(9.0))
            .on_click(cx.listener(move |v, _, _, cx| {
                v.settings_tab = tab;
                v.selected_plugin_id = None;
                v.text_target = TextTarget::None;
                cx.notify();
            }))
            .child(icon(icon_path, 14.5).text_color(if active {
                theme::TEXT_PRIMARY()
            } else {
                theme::TEXT_SECONDARY()
            }))
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(if active {
                        gpui::FontWeight::MEDIUM
                    } else {
                        gpui::FontWeight::NORMAL
                    })
                    .text_color(if active {
                        theme::TEXT_PRIMARY()
                    } else {
                        theme::TEXT_SECONDARY()
                    })
                    .child(label),
            )
    }

    /// Native macOS System Settings-inspired Preferences window (General + Plugins with per-plugin detail page).
    fn render_settings_window(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .overflow_hidden()
            // Left opaque navigation sidebar (168px)
            .child(
                div()
                    .w(px(168.0))
                    .flex_shrink_0()
                    .h_full()
                    .bg(theme::BG_LAUNCHER_LEFT())
                    .border_r_1()
                    .border_color(theme::BORDER_HAIRLINE())
                    .pt(px(48.0))
                    .px(px(12.0))
                    .pb(px(16.0))
                    .flex()
                    .flex_col()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(self.render_settings_nav_item(
                                "nav-general",
                                "通用",
                                icons::ICON_SETTINGS,
                                SettingsTab::General,
                                cx,
                            ))
                            .child(self.render_settings_nav_item(
                                "nav-plugins",
                                "插件",
                                icons::ICON_GRID,
                                SettingsTab::Plugins,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .px(px(8.0))
                            .text_size(px(11.0))
                            .text_color(theme::TEXT_TERTIARY())
                            .child("MacLive 1.5"),
                    ),
            )
            // Right opaque detail pane (floating toast overlay so layout never shifts)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .bg(theme::BG_LAUNCHER_RIGHT())
                    .pt(px(28.0))
                    .px(px(24.0))
                    .pb(px(20.0))
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(
                        div()
                            .id("settings-right-scroll")
                            .flex_1()
                            .min_w_0()
                            .overflow_y_scroll()
                            .child(match self.settings_tab {
                                SettingsTab::General => {
                                    self.render_settings_general(cx).into_any_element()
                                }
                                SettingsTab::Plugins => {
                                    if let Some(pid) = self.selected_plugin_id.clone() {
                                        self.render_plugin_detail_page(&pid, cx).into_any_element()
                                    } else {
                                        self.render_settings_plugins(cx).into_any_element()
                                    }
                                }
                            }),
                    )
                    .when_some(self.toast.as_ref().map(|(m, _)| m.clone()), |pane, msg| {
                        pane.child(
                            div()
                                .absolute()
                                .bottom(px(16.0))
                                .left_0()
                                .right_0()
                                .flex()
                                .justify_center()
                                .child(
                                    div()
                                        .px_3()
                                        .py(px(6.0))
                                        .rounded_full()
                                        .bg(theme::BG_POPOVER())
                                        .border_1()
                                        .border_color(theme::BORDER_ELEVATED())
                                        .shadow(theme::shadow_popover())
                                        .text_xs()
                                        .text_color(theme::TEXT_PRIMARY())
                                        .child(msg),
                                ),
                        )
                    }),
            )
    }

    fn render_settings_general(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = self.backend.settings_snapshot();
        let rec_path = settings.recordings_path();
        let rec_path_str = rec_path.display().to_string();
        let editing_rec = self.text_target == TextTarget::RecordingDir;
        let sys_proxy = maclive_macos::detect_system_proxy();
        let dvr_choices: &[(u32, &str, &str)] = &[
            (256, "256 MB", "约 4 分钟"),
            (512, "512 MB", "约 10 分钟"),
            (1024, "1 GB", "约 20 分钟"),
            (2048, "2 GB", "约 40 分钟"),
        ];
        let is_kw = self.text_target == TextTarget::FilterKeyword;
        let is_rx = self.text_target == TextTarget::FilterRegex;
        let is_usr = self.text_target == TextTarget::FilterUser;

        div()
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(
                div()
                    .text_size(px(16.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme::TEXT_PRIMARY())
                    .child("通用"),
            )
            // 1. Recording path card
            .child(
                div()
                    .p(px(14.0))
                    .rounded_xl()
                    .bg(theme::BG_LAUNCHER_LEFT())
                    .border_1()
                    .border_color(theme::BORDER_HAIRLINE())
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme::TEXT_PRIMARY())
                                    .child("录制文件保存位置"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .id("btn-reveal-rec-dir")
                                            .px(px(9.0))
                                            .py(px(4.0))
                                            .rounded_md()
                                            .bg(theme::BG_INPUT())
                                            .text_xs()
                                            .text_color(theme::TEXT_SECONDARY())
                                            .hover(|s| {
                                                s.bg(theme::SURFACE_HOVER())
                                                    .text_color(theme::TEXT_PRIMARY())
                                            })
                                            .on_click(cx.listener(move |_, _, _, _| {
                                                let _ =
                                                    maclive_macos::open_folder_in_finder(&rec_path);
                                            }))
                                            .child("在访达中打开"),
                                    )
                                    .child(
                                        div()
                                            .id("btn-edit-rec-dir")
                                            .px(px(9.0))
                                            .py(px(4.0))
                                            .rounded_md()
                                            .bg(theme::BG_INPUT())
                                            .text_xs()
                                            .text_color(theme::TEXT_SECONDARY())
                                            .hover(|s| {
                                                s.bg(theme::SURFACE_HOVER())
                                                    .text_color(theme::TEXT_PRIMARY())
                                            })
                                            .on_click(cx.listener(|v, _, _, cx| {
                                                v.text_target = TextTarget::RecordingDir;
                                                v.text_draft = v
                                                    .backend
                                                    .settings_snapshot()
                                                    .recordings_path()
                                                    .display()
                                                    .to_string();
                                                cx.notify();
                                            }))
                                            .child("修改"),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .px(px(10.0))
                            .py(px(7.0))
                            .rounded_lg()
                            .bg(theme::BG_LAUNCHER_RIGHT())
                            .border_1()
                            .border_color(if editing_rec {
                                theme::BORDER_FOCUS()
                            } else {
                                theme::BORDER_HAIRLINE()
                            })
                            .text_xs()
                            .text_color(if editing_rec {
                                theme::TEXT_PRIMARY()
                            } else {
                                theme::TEXT_SECONDARY()
                            })
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(if editing_rec {
                                format!("{}|", self.text_draft)
                            } else {
                                rec_path_str
                            }),
                    ),
            )
            // 2. Live DVR timeshift cache card
            .child(
                div()
                    .p(px(14.0))
                    .rounded_xl()
                    .bg(theme::BG_LAUNCHER_LEFT())
                    .border_1()
                    .border_color(theme::BORDER_HAIRLINE())
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme::TEXT_PRIMARY())
                                    .child("直播回看内存缓存"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(theme::TEXT_TERTIARY())
                                    .child("下次打开直播间生效"),
                            ),
                    )
                    .child(
                        div()
                            .p(px(3.0))
                            .rounded_lg()
                            .bg(theme::BG_LAUNCHER_RIGHT())
                            .flex()
                            .gap(px(3.0))
                            .children(dvr_choices.iter().enumerate().map(
                                |(i, &(mb, label, hint))| {
                                    let active = settings.dvr_cache_mb == mb;
                                    div()
                                        .id(("dvr-opt", i))
                                        .flex_1()
                                        .py(px(6.0))
                                        .rounded_md()
                                        .bg(if active {
                                            theme::SURFACE_ACTIVE()
                                        } else {
                                            rgba(0x00000000)
                                        })
                                        .hover(|s| s.bg(theme::SURFACE_HOVER()))
                                        .flex()
                                        .flex_col()
                                        .items_center()
                                        .gap(px(1.0))
                                        .on_click(cx.listener(move |v, _, _, cx| {
                                            v.backend.update_settings(|s| s.dvr_cache_mb = mb);
                                            v.show_toast(format!("直播回看缓存已设为 {label}"));
                                            cx.notify();
                                        }))
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(if active {
                                                    theme::TEXT_PRIMARY()
                                                } else {
                                                    theme::TEXT_SECONDARY()
                                                })
                                                .child(label),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.0))
                                                .text_color(theme::TEXT_TERTIARY())
                                                .child(hint),
                                        )
                                },
                            )),
                    ),
            )
            // 3. Danmaku filter rules card
            .child(
                div()
                    .p(px(14.0))
                    .rounded_xl()
                    .bg(theme::BG_LAUNCHER_LEFT())
                    .border_1()
                    .border_color(theme::BORDER_HAIRLINE())
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme::TEXT_PRIMARY())
                                    .child("弹幕屏蔽"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .id("btn-add-kw")
                                            .px(px(8.0))
                                            .py(px(3.0))
                                            .rounded_md()
                                            .bg(theme::BG_INPUT())
                                            .text_xs()
                                            .text_color(theme::TEXT_SECONDARY())
                                            .hover(|s| {
                                                s.bg(theme::SURFACE_HOVER())
                                                    .text_color(theme::TEXT_PRIMARY())
                                            })
                                            .on_click(cx.listener(|v, _, _, cx| {
                                                v.text_target = TextTarget::FilterKeyword;
                                                v.text_draft.clear();
                                                cx.notify();
                                            }))
                                            .child("+ 关键词"),
                                    )
                                    .child(
                                        div()
                                            .id("btn-add-rx")
                                            .px(px(8.0))
                                            .py(px(3.0))
                                            .rounded_md()
                                            .bg(theme::BG_INPUT())
                                            .text_xs()
                                            .text_color(theme::TEXT_SECONDARY())
                                            .hover(|s| {
                                                s.bg(theme::SURFACE_HOVER())
                                                    .text_color(theme::TEXT_PRIMARY())
                                            })
                                            .on_click(cx.listener(|v, _, _, cx| {
                                                v.text_target = TextTarget::FilterRegex;
                                                v.text_draft.clear();
                                                cx.notify();
                                            }))
                                            .child("+ 正则"),
                                    )
                                    .child(
                                        div()
                                            .id("btn-add-usr")
                                            .px(px(8.0))
                                            .py(px(3.0))
                                            .rounded_md()
                                            .bg(theme::BG_INPUT())
                                            .text_xs()
                                            .text_color(theme::TEXT_SECONDARY())
                                            .hover(|s| {
                                                s.bg(theme::SURFACE_HOVER())
                                                    .text_color(theme::TEXT_PRIMARY())
                                            })
                                            .on_click(cx.listener(|v, _, _, cx| {
                                                v.text_target = TextTarget::FilterUser;
                                                v.text_draft.clear();
                                                cx.notify();
                                            }))
                                            .child("+ 用户"),
                                    ),
                            ),
                    )
                    .when(is_kw || is_rx || is_usr, |card| {
                        let hint = if is_kw {
                            "输入屏蔽关键词，按 Enter 添加|"
                        } else if is_rx {
                            "输入正则表达式，按 Enter 添加|"
                        } else {
                            "输入屏蔽用户名，按 Enter 添加|"
                        };
                        card.child(
                            div()
                                .px_3()
                                .py(px(6.0))
                                .rounded_lg()
                                .bg(theme::BG_INPUT())
                                .border_1()
                                .border_color(theme::BORDER_FOCUS())
                                .text_xs()
                                .child(if self.text_draft.is_empty() {
                                    hint.into()
                                } else {
                                    format!("{}|", self.text_draft)
                                }),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(6.0))
                            .when(
                                settings.blocked_keywords.is_empty()
                                    && settings.blocked_regexes.is_empty()
                                    && settings.blocked_users.is_empty(),
                                |wrap| {
                                    wrap.child(
                                        div()
                                            .text_xs()
                                            .text_color(theme::TEXT_TERTIARY())
                                            .child("暂未添加屏蔽规则"),
                                    )
                                },
                            )
                            .children(settings.blocked_keywords.iter().enumerate().map(
                                |(i, kw)| {
                                    let val = kw.clone();
                                    div()
                                        .id(("rm-kw", i))
                                        .px_2()
                                        .py(px(3.0))
                                        .rounded_md()
                                        .bg(theme::BG_INPUT())
                                        .text_xs()
                                        .text_color(theme::TEXT_SECONDARY())
                                        .hover(|s| s.bg(theme::SURFACE_HOVER()))
                                        .on_click(cx.listener(move |v, _, _, cx| {
                                            v.backend.update_settings(|s| {
                                                s.blocked_keywords.retain(|x| x != &val);
                                            });
                                            v.sync_danmaku_filters_from_settings();
                                            cx.notify();
                                        }))
                                        .child(format!("{kw}  ×"))
                                },
                            ))
                            .children(settings.blocked_regexes.iter().enumerate().map(
                                |(i, rx)| {
                                    let val = rx.clone();
                                    div()
                                        .id(("rm-rx", i))
                                        .px_2()
                                        .py(px(3.0))
                                        .rounded_md()
                                        .bg(theme::BG_INPUT())
                                        .text_xs()
                                        .text_color(theme::TEXT_SECONDARY())
                                        .hover(|s| s.bg(theme::SURFACE_HOVER()))
                                        .on_click(cx.listener(move |v, _, _, cx| {
                                            v.backend.update_settings(|s| {
                                                s.blocked_regexes.retain(|x| x != &val);
                                            });
                                            v.sync_danmaku_filters_from_settings();
                                            cx.notify();
                                        }))
                                        .child(format!("/{rx}/  ×"))
                                },
                            ))
                            .children(settings.blocked_users.iter().enumerate().map(|(i, u)| {
                                let val = u.clone();
                                div()
                                    .id(("rm-usr", i))
                                    .px_2()
                                    .py(px(3.0))
                                    .rounded_md()
                                    .bg(theme::BG_INPUT())
                                    .text_xs()
                                    .text_color(theme::TEXT_SECONDARY())
                                    .hover(|s| s.bg(theme::SURFACE_HOVER()))
                                    .on_click(cx.listener(move |v, _, _, cx| {
                                        v.backend.update_settings(|s| {
                                            s.blocked_users.retain(|x| x != &val);
                                        });
                                        v.sync_danmaku_filters_from_settings();
                                        cx.notify();
                                    }))
                                    .child(format!("@{u}  ×"))
                            })),
                    ),
            )
            // 4. Quiet automatic system proxy indicator (zero config required!)
            .child(
                div()
                    .px(px(4.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(11.5))
                    .text_color(theme::TEXT_TERTIARY())
                    .child("网络代理（自动跟随系统）")
                    .child(match sys_proxy {
                        Some(url) => format!("已启用 · {url}"),
                        None => "当前直连".into(),
                    }),
            )
    }

    fn render_settings_plugins(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let settings = self.backend.settings_snapshot();
        let installed_count = self.plugins.len();
        let is_installed_tab = self.plugins_sub_tab == PluginsSubTab::Installed;
        let editing_url = self.text_target == TextTarget::RegistryUrl;

        let installed_ids: HashMap<String, String> = self
            .plugins
            .iter()
            .map(|p| (p.id.clone(), p.version.clone()))
            .collect();

        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            // Header row: segmented Installed / Market + developer actions
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .p(px(2.0))
                            .rounded_lg()
                            .bg(theme::BG_LAUNCHER_LEFT())
                            .border_1()
                            .border_color(theme::BORDER_HAIRLINE())
                            .flex()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .id("subtab-installed")
                                    .px_3()
                                    .py(px(5.0))
                                    .rounded_md()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .bg(if is_installed_tab {
                                        theme::SURFACE_ACTIVE()
                                    } else {
                                        rgba(0x00000000)
                                    })
                                    .text_color(if is_installed_tab {
                                        theme::TEXT_PRIMARY()
                                    } else {
                                        theme::TEXT_SECONDARY()
                                    })
                                    .on_click(cx.listener(|v, _, _, cx| {
                                        v.plugins_sub_tab = PluginsSubTab::Installed;
                                        cx.notify();
                                    }))
                                    .child(format!("已安装 ({installed_count})")),
                            )
                            .child(
                                div()
                                    .id("subtab-market")
                                    .px_3()
                                    .py(px(5.0))
                                    .rounded_md()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .bg(if !is_installed_tab {
                                        theme::SURFACE_ACTIVE()
                                    } else {
                                        rgba(0x00000000)
                                    })
                                    .text_color(if !is_installed_tab {
                                        theme::TEXT_PRIMARY()
                                    } else {
                                        theme::TEXT_SECONDARY()
                                    })
                                    .on_click(cx.listener(|v, _, _, cx| {
                                        v.plugins_sub_tab = PluginsSubTab::Market;
                                        if v.registry_index.is_none() {
                                            v.fetch_registry();
                                        }
                                        cx.notify();
                                    }))
                                    .child("插件市场"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .id("btn-open-plugins-dir")
                                    .px(px(9.0))
                                    .py(px(5.0))
                                    .rounded_md()
                                    .bg(theme::BG_INPUT())
                                    .text_xs()
                                    .text_color(theme::TEXT_SECONDARY())
                                    .hover(|s| {
                                        s.bg(theme::SURFACE_HOVER())
                                            .text_color(theme::TEXT_PRIMARY())
                                    })
                                    .on_click(cx.listener(|_, _, _, _| {
                                        let dir = user_plugins_dir();
                                        let _ = maclive_macos::open_folder_in_finder(&dir);
                                    }))
                                    .child("本地插件目录"),
                            )
                            .child(
                                div()
                                    .id("btn-reload-plugins")
                                    .px(px(9.0))
                                    .py(px(5.0))
                                    .rounded_md()
                                    .bg(theme::BG_INPUT())
                                    .text_xs()
                                    .text_color(theme::TEXT_SECONDARY())
                                    .hover(|s| {
                                        s.bg(theme::SURFACE_HOVER())
                                            .text_color(theme::TEXT_PRIMARY())
                                    })
                                    .on_click(cx.listener(|v, _, _, cx| {
                                        v.reload_plugins();
                                        cx.notify();
                                    }))
                                    .child("热重载"),
                            ),
                    ),
            )
            .when(is_installed_tab, |col| {
                col.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .children(self.plugins.iter().enumerate().map(|(i, plugin)| {
                            let pid = plugin.id.clone();
                            let disabled = settings.is_plugin_disabled(&pid);
                            let has_cookie = plugin
                                .permissions
                                .cookies
                                .iter()
                                .any(|d| maclive_macos::load_cookie(d).is_some());
                            div()
                                .id(("plugin-card", i))
                                .p(px(13.0))
                                .rounded_xl()
                                .bg(theme::BG_LAUNCHER_LEFT())
                                .border_1()
                                .border_color(theme::BORDER_HAIRLINE())
                                .hover(|s| s.bg(theme::SURFACE_HOVER()))
                                .on_click(cx.listener(move |v, _, _, cx| {
                                    v.selected_plugin_id = Some(pid.clone());
                                    v.text_target = TextTarget::None;
                                    v.qr_session = None;
                                    v.qr_matrix = None;
                                    v.qr_status_text = None;
                                    v.load_hot_rooms(pid.clone());
                                    cx.notify();
                                }))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(3.0))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .text_size(px(13.0))
                                                        .font_weight(gpui::FontWeight::MEDIUM)
                                                        .text_color(if disabled {
                                                            theme::TEXT_TERTIARY()
                                                        } else {
                                                            theme::TEXT_PRIMARY()
                                                        })
                                                        .child(plugin.name.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(11.0))
                                                        .text_color(theme::TEXT_TERTIARY())
                                                        .child(format!("v{}", plugin.version)),
                                                )
                                                .when(has_cookie, |r| {
                                                    r.child(
                                                        div()
                                                            .px(px(6.0))
                                                            .py(px(1.0))
                                                            .rounded_md()
                                                            .bg(theme::BG_INPUT())
                                                            .text_size(px(10.5))
                                                            .text_color(theme::LIVE_GREEN())
                                                            .child("已登录"),
                                                    )
                                                })
                                                .when(disabled, |r| {
                                                    r.child(
                                                        div()
                                                            .px(px(6.0))
                                                            .py(px(1.0))
                                                            .rounded_md()
                                                            .bg(theme::BG_INPUT())
                                                            .text_size(px(10.5))
                                                            .text_color(theme::TEXT_TERTIARY())
                                                            .child("已停用"),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme::TEXT_SECONDARY())
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .child(
                                                    plugin
                                                        .description
                                                        .clone()
                                                        .unwrap_or_else(|| plugin.id.clone()),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(theme::TEXT_TERTIARY())
                                        .child("›"),
                                )
                        })),
                )
            })
            .when(!is_installed_tab, |col| {
                let entries = self
                    .registry_index
                    .as_ref()
                    .map(|idx| idx.plugins.clone())
                    .unwrap_or_default();
                col.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .child(
                                    div()
                                        .id("reg-url-box")
                                        .flex_1()
                                        .min_w_0()
                                        .px_3()
                                        .py(px(7.0))
                                        .rounded_lg()
                                        .bg(theme::BG_INPUT())
                                        .border_1()
                                        .border_color(if editing_url {
                                            theme::BORDER_FOCUS()
                                        } else {
                                            theme::BORDER_HAIRLINE()
                                        })
                                        .text_xs()
                                        .text_color(theme::TEXT_SECONDARY())
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .on_click(cx.listener(|v, _, _, cx| {
                                            v.text_target = TextTarget::RegistryUrl;
                                            v.text_draft = v.registry_url_input.clone();
                                            cx.notify();
                                        }))
                                        .child(if editing_url {
                                            format!("{}|", self.text_draft)
                                        } else {
                                            self.registry_url_input.clone()
                                        }),
                                )
                                .child(
                                    div()
                                        .id("btn-fetch-reg")
                                        .px_3()
                                        .py(px(7.0))
                                        .rounded_lg()
                                        .bg(theme::SURFACE_ACTIVE())
                                        .text_xs()
                                        .text_color(theme::TEXT_PRIMARY())
                                        .hover(|s| s.bg(theme::ACCENT_BLUE()))
                                        .on_click(cx.listener(|v, _, _, cx| {
                                            v.fetch_registry();
                                            cx.notify();
                                        }))
                                        .child("同步索引"),
                                ),
                        )
                        .when_some(self.registry_status.clone(), |d, st| {
                            d.child(
                                div()
                                    .text_xs()
                                    .text_color(theme::TEXT_TERTIARY())
                                    .child(st),
                            )
                        })
                        .children(entries.into_iter().enumerate().map(|(i, entry)| {
                            let existing_ver = installed_ids.get(&entry.id).cloned();
                            let same_ver = existing_ver.as_deref() == Some(entry.version.as_str());
                            let btn_text = if same_ver {
                                "重新安装"
                            } else if existing_ver.is_some() {
                                "更新"
                            } else {
                                "安装"
                            };
                            let entry_clone = entry.clone();
                            div()
                                .p(px(13.0))
                                .rounded_xl()
                                .bg(theme::BG_LAUNCHER_LEFT())
                                .border_1()
                                .border_color(theme::BORDER_HAIRLINE())
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_3()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(3.0))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .child(
                                                    div()
                                                        .text_size(px(13.0))
                                                        .font_weight(gpui::FontWeight::MEDIUM)
                                                        .text_color(theme::TEXT_PRIMARY())
                                                        .child(entry.name.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(11.0))
                                                        .text_color(theme::TEXT_TERTIARY())
                                                        .child(format!("v{}", entry.version)),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme::TEXT_SECONDARY())
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .child(entry.description.clone().unwrap_or_default()),
                                        ),
                                )
                                .child(
                                    div()
                                        .id(("reg-inst", i))
                                        .px_3()
                                        .py(px(5.0))
                                        .rounded_lg()
                                        .bg(if same_ver {
                                            theme::BG_INPUT()
                                        } else {
                                            theme::ACCENT_BLUE()
                                        })
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .text_color(if same_ver {
                                            theme::TEXT_SECONDARY()
                                        } else {
                                            rgb(0xffffff)
                                        })
                                        .hover(|s| s.bg(theme::SURFACE_ACTIVE()))
                                        .on_click(cx.listener(move |v, _, _, cx| {
                                            v.install_plugin_entry(entry_clone.clone());
                                            cx.notify();
                                        }))
                                        .child(btn_text),
                                )
                        })),
                )
            })
    }

    /// Scheme (b): Dedicated per-plugin Detail & Settings page (Login, Custom Settings, Enable/Disable, Uninstall, Permissions).
    fn render_plugin_detail_page(
        &self,
        plugin_id: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let Some(plugin) = self.plugins.iter().find(|p| p.id == plugin_id).cloned() else {
            return div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .id("btn-back-missing")
                        .text_xs()
                        .text_color(theme::ACCENT_BLUE())
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.selected_plugin_id = None;
                            cx.notify();
                        }))
                        .child("← 返回插件列表"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::TEXT_TERTIARY())
                        .child("未找到该插件"),
                )
                .into_any_element();
        };

        let settings = self.backend.settings_snapshot();
        let disabled = settings.is_plugin_disabled(&plugin.id);
        let supports_qr = plugin.capabilities.iter().any(|c| c == "login_qr");
        let has_auth = supports_qr || !plugin.permissions.cookies.is_empty();
        let plugin_cfg = settings.config_for_plugin(&plugin.id);
        let pid_toggle = plugin.id.clone();
        let pid_uninstall = plugin.id.clone();
        let name_uninstall = plugin.name.clone();
        let pid_qr = plugin.id.clone();

        div()
            .flex()
            .flex_col()
            .gap(px(14.0))
            // Back bar
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .id("btn-back-plugins")
                            .px_2()
                            .py(px(4.0))
                            .rounded_md()
                            .text_xs()
                            .text_color(theme::TEXT_SECONDARY())
                            .hover(|s| {
                                s.bg(theme::SURFACE_HOVER())
                                    .text_color(theme::TEXT_PRIMARY())
                            })
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.selected_plugin_id = None;
                                v.text_target = TextTarget::None;
                                v.qr_session = None;
                                v.qr_matrix = None;
                                v.qr_status_text = None;
                                cx.notify();
                            }))
                            .child("← 返回插件列表"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("btn-plugin-toggle-enable")
                                    .px_3()
                                    .py(px(5.0))
                                    .rounded_lg()
                                    .bg(if disabled {
                                        theme::ACCENT_BLUE()
                                    } else {
                                        theme::BG_INPUT()
                                    })
                                    .text_xs()
                                    .text_color(if disabled {
                                        rgb(0xffffff)
                                    } else {
                                        theme::TEXT_PRIMARY()
                                    })
                                    .hover(|s| s.bg(theme::SURFACE_ACTIVE()))
                                    .on_click(cx.listener(move |v, _, _, cx| {
                                        v.toggle_plugin_enabled(pid_toggle.clone(), disabled);
                                        cx.notify();
                                    }))
                                    .child(if disabled { "启用插件" } else { "停用插件" }),
                            )
                            .child(
                                div()
                                    .id("btn-plugin-uninstall")
                                    .px_3()
                                    .py(px(5.0))
                                    .rounded_lg()
                                    .bg(theme::BG_INPUT())
                                    .text_xs()
                                    .text_color(theme::REC_RED())
                                    .hover(|s| s.bg(theme::SURFACE_HOVER()))
                                    .on_click(cx.listener(move |v, _, _, cx| {
                                        v.pending_uninstall_plugin =
                                            Some((pid_uninstall.clone(), name_uninstall.clone()));
                                        cx.notify();
                                    }))
                                    .child("卸载"),
                            ),
                    ),
            )
            // Identity Header Card
            .child(
                div()
                    .p(px(14.0))
                    .rounded_xl()
                    .bg(theme::BG_LAUNCHER_LEFT())
                    .border_1()
                    .border_color(theme::BORDER_HAIRLINE())
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(15.0))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme::TEXT_PRIMARY())
                                    .child(plugin.name.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::TEXT_TERTIARY())
                                    .child(format!(
                                        "v{}{}",
                                        plugin.version,
                                        plugin
                                            .author
                                            .as_deref()
                                            .map(|a| format!(" · {a}"))
                                            .unwrap_or_default()
                                    )),
                            ),
                    )
                    .when_some(plugin.description.clone(), |c, desc| {
                        c.child(
                            div()
                                .text_xs()
                                .text_color(theme::TEXT_SECONDARY())
                                .child(desc),
                        )
                    }),
            )
            // Login / Account section (only rendered when this plugin supports auth!)
            .when(has_auth, |page| {
                let primary_domain = plugin
                    .permissions
                    .cookies
                    .first()
                    .cloned()
                    .unwrap_or_default();
                let stored_cookie = if primary_domain.is_empty() {
                    None
                } else {
                    maclive_macos::load_cookie(&primary_domain)
                };
                let is_logged_in = stored_cookie.is_some();
                let cookie_complete = match stored_cookie.as_deref() {
                    Some(c) if primary_domain.contains("douyu") => {
                        c.contains("acf_auth=") || c.contains("acf_uid=")
                    }
                    Some(c) if primary_domain.contains("bilibili") => c.contains("SESSDATA="),
                    Some(c) => !c.trim().is_empty(),
                    None => false,
                };
                let editing_cookie =
                    matches!(&self.text_target, TextTarget::ManualCookieDomain(d) if d == &primary_domain);
                let dom_set = primary_domain.clone();
                let dom_clear = primary_domain.clone();

                page.child(
                    div()
                        .p(px(14.0))
                        .rounded_xl()
                        .bg(theme::BG_LAUNCHER_LEFT())
                        .border_1()
                        .border_color(theme::BORDER_HAIRLINE())
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_size(px(13.0))
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(theme::TEXT_PRIMARY())
                                                .child("平台账号"),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(if is_logged_in && cookie_complete {
                                                    theme::LIVE_GREEN()
                                                } else if is_logged_in {
                                                    rgb(0xf5a623)
                                                } else {
                                                    theme::TEXT_TERTIARY()
                                                })
                                                .child(if is_logged_in && cookie_complete {
                                                    "已登录"
                                                } else if is_logged_in {
                                                    "凭据不完整（请重新登录）"
                                                } else {
                                                    "未登录（部分高画质受限）"
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .when(supports_qr, |btns| {
                                            btns.child(
                                                div()
                                                    .id("btn-detail-qr")
                                                    .px_3()
                                                    .py(px(5.0))
                                                    .rounded_lg()
                                                    .bg(theme::ACCENT_BLUE())
                                                    .text_xs()
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(rgb(0xffffff))
                                                    .on_click(cx.listener(move |v, _, _, cx| {
                                                        v.start_plugin_qr_login(pid_qr.clone());
                                                        cx.notify();
                                                    }))
                                                    .child("扫码登录"),
                                            )
                                        })
                                        .when(!primary_domain.is_empty(), |btns| {
                                            btns.child(
                                                div()
                                                    .id("btn-detail-cookie")
                                                    .px_3()
                                                    .py(px(5.0))
                                                    .rounded_lg()
                                                    .bg(theme::BG_INPUT())
                                                    .text_xs()
                                                    .text_color(theme::TEXT_SECONDARY())
                                                    .hover(|s| {
                                                        s.bg(theme::SURFACE_HOVER())
                                                            .text_color(theme::TEXT_PRIMARY())
                                                    })
                                                    .on_click(cx.listener(move |v, _, _, cx| {
                                                        v.text_target =
                                                            TextTarget::ManualCookieDomain(
                                                                dom_set.clone(),
                                                            );
                                                        v.text_draft.clear();
                                                        cx.notify();
                                                    }))
                                                    .child("导入 Cookie"),
                                            )
                                        })
                                        .when(is_logged_in && !primary_domain.is_empty(), |btns| {
                                            btns.child(
                                                div()
                                                    .id("btn-detail-logout")
                                                    .px_2()
                                                    .py(px(5.0))
                                                    .rounded_lg()
                                                    .bg(theme::BG_INPUT())
                                                    .text_xs()
                                                    .text_color(theme::REC_RED())
                                                    .hover(|s| s.bg(theme::SURFACE_HOVER()))
                                                    .on_click(cx.listener(move |v, _, _, cx| {
                                                        let _ =
                                                            maclive_macos::delete_cookie(&dom_clear);
                                                        v.show_toast("已退出登录");
                                                        v.reload_plugins();
                                                        cx.notify();
                                                    }))
                                                    .child("退出"),
                                            )
                                        }),
                                ),
                        )
                        .when_some(self.qr_status_text.clone(), |b, st| {
                            b.child(
                                div()
                                    .text_xs()
                                    .text_color(theme::TEXT_SECONDARY())
                                    .child(st),
                            )
                        })
                        .when_some(self.qr_matrix.clone(), |b, (side, cells)| {
                            b.child(render_qr_code_element(side, &cells))
                        })
                        .when(editing_cookie, |b| {
                            b.child(
                                div()
                                    .px_3()
                                    .py(px(7.0))
                                    .rounded_lg()
                                    .bg(theme::BG_INPUT())
                                    .border_1()
                                    .border_color(theme::BORDER_FOCUS())
                                    .text_xs()
                                    .child(if self.text_draft.is_empty() {
                                        "按 ⌘V 粘贴该平台 Cookie / OAuth 凭据，按 Enter 保存|"
                                            .into()
                                    } else {
                                        format!("已粘贴 {} 字符，按 Enter 保存|", self.text_draft.len())
                                    }),
                            )
                        }),
                )
            })
            // Dynamic Plugin-Specific Settings (from manifest.settingsSchema)
            .when(!plugin.settings_schema.is_empty(), |page| {
                page.child(
                    div()
                        .p(px(14.0))
                        .rounded_xl()
                        .bg(theme::BG_LAUNCHER_LEFT())
                        .border_1()
                        .border_color(theme::BORDER_HAIRLINE())
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(theme::TEXT_PRIMARY())
                                .child("插件选项"),
                        )
                        .children(plugin.settings_schema.iter().enumerate().map(|(i, field)| {
                            let cur_val = plugin_cfg
                                .get(&field.key)
                                .cloned()
                                .unwrap_or_else(|| field.default_value.clone());
                            let pid_f = plugin.id.clone();
                            let key_f = field.key.clone();
                            if field.kind == "select" && !field.options.is_empty() {
                                div()
                                    .id(("pset-select", i))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.0))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme::TEXT_SECONDARY())
                                                    .child(field.label.clone()),
                                            )
                                            .when_some(field.description.clone(), |d, desc| {
                                                d.child(
                                                    div()
                                                        .text_size(px(11.0))
                                                        .text_color(theme::TEXT_TERTIARY())
                                                        .child(desc),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .p(px(2.0))
                                            .rounded_lg()
                                            .bg(theme::BG_INPUT())
                                            .border_1()
                                            .border_color(theme::BORDER_HAIRLINE())
                                            .flex()
                                            .items_center()
                                            .gap(px(2.0))
                                            .children(field.options.iter().enumerate().map(|(oi, opt)| {
                                                let active = cur_val == opt.value;
                                                let pid_o = pid_f.clone();
                                                let key_o = key_f.clone();
                                                let val_o = opt.value.clone();
                                                div()
                                                    .id(("pset-sel-opt", i * 16 + oi))
                                                    .px(px(10.0))
                                                    .py(px(4.0))
                                                    .rounded_md()
                                                    .bg(if active {
                                                        theme::ACCENT_BLUE()
                                                    } else {
                                                        rgba(0x00000000)
                                                    })
                                                    .hover(|s| {
                                                        if active {
                                                            s
                                                        } else {
                                                            s.bg(theme::SURFACE_HOVER())
                                                        }
                                                    })
                                                    .text_xs()
                                                    .font_weight(if active {
                                                        gpui::FontWeight::MEDIUM
                                                    } else {
                                                        gpui::FontWeight::NORMAL
                                                    })
                                                    .text_color(if active {
                                                        rgb(0xffffff)
                                                    } else {
                                                        theme::TEXT_SECONDARY()
                                                    })
                                                    .on_click(cx.listener(move |v, _, _, cx| {
                                                        if !active {
                                                            v.set_plugin_config_value(
                                                                pid_o.clone(),
                                                                key_o.clone(),
                                                                val_o.clone(),
                                                            );
                                                            cx.notify();
                                                        }
                                                    }))
                                                    .child(opt.label.clone())
                                            })),
                                    )
                                    .into_any_element()
                            } else if field.kind == "toggle" {
                                let on = cur_val == "true" || cur_val == "1";
                                div()
                                    .id(("pset-toggle", i))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme::TEXT_SECONDARY())
                                            .child(field.label.clone()),
                                    )
                                    .child(
                                        div()
                                            .id(("pset-toggle-btn", i))
                                            .px_3()
                                            .py(px(4.0))
                                            .rounded_md()
                                            .bg(if on {
                                                theme::ACCENT_BLUE()
                                            } else {
                                                theme::BG_INPUT()
                                            })
                                            .text_xs()
                                            .text_color(rgb(0xffffff))
                                            .on_click(cx.listener(move |v, _, _, cx| {
                                                let next = if on { "false" } else { "true" };
                                                v.set_plugin_config_value(
                                                    pid_f.clone(),
                                                    key_f.clone(),
                                                    next.into(),
                                                );
                                                cx.notify();
                                            }))
                                            .child(if on { "开启" } else { "关闭" }),
                                    )
                                    .into_any_element()
                            } else {
                                let cur_val_click = cur_val.clone();
                                let editing = self.text_target
                                    == TextTarget::PluginSetting(pid_f.clone(), key_f.clone());
                                div()
                                    .id(("pset-text", i))
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(theme::TEXT_SECONDARY())
                                            .child(field.label.clone()),
                                    )
                                    .child(
                                        div()
                                            .id(("pset-text-box", i))
                                            .px_3()
                                            .py(px(6.0))
                                            .rounded_lg()
                                            .bg(theme::BG_INPUT())
                                            .border_1()
                                            .border_color(if editing {
                                                theme::BORDER_FOCUS()
                                            } else {
                                                theme::BORDER_HAIRLINE()
                                            })
                                            .text_xs()
                                            .on_click(cx.listener(move |v, _, _, cx| {
                                                v.text_target = TextTarget::PluginSetting(
                                                    pid_f.clone(),
                                                    key_f.clone(),
                                                );
                                                v.text_draft = cur_val_click.clone();
                                                cx.notify();
                                            }))
                                            .child(if editing {
                                                format!("{}|", self.text_draft)
                                            } else if cur_val.is_empty() {
                                                "点击填写…".into()
                                            } else {
                                                cur_val
                                            }),
                                    )
                                    .into_any_element()
                            }
                        })),
                )
            })
            // Hot / Trending Live Rooms card (for plugins supporting `hot_rooms`)
            .when(
                plugin.capabilities.iter().any(|c| c == "hot_rooms"),
                |page| {
                    let pid_hot = plugin.id.clone();
                    let is_this_plugin =
                        self.hot_rooms_plugin_id.as_deref() == Some(plugin.id.as_str());
                    let loading = is_this_plugin && self.hot_rooms_loading;
                    let hot_err = if is_this_plugin {
                        self.hot_rooms_error.clone()
                    } else {
                        None
                    };
                    let rooms: Vec<RoomInfo> = if is_this_plugin {
                        self.hot_rooms.clone()
                    } else {
                        Vec::new()
                    };
                    let elapsed = self.marquee_elapsed;

                    page.child(
                        div()
                            .p(px(14.0))
                            .rounded_xl()
                            .bg(theme::BG_LAUNCHER_LEFT())
                            .border_1()
                            .border_color(theme::BORDER_HAIRLINE())
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_size(px(13.0))
                                                    .font_weight(gpui::FontWeight::MEDIUM)
                                                    .text_color(theme::TEXT_PRIMARY())
                                                    .child(if rooms.iter().any(|r| r.status == LiveStatus::Replay) {
                                                        "热门直播 / 短视频"
                                                    } else {
                                                        "热门直播间"
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(theme::TEXT_TERTIARY())
                                                    .child("点击直接观看"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id("btn-hot-rooms-refresh")
                                            .w(px(24.0))
                                            .h(px(24.0))
                                            .rounded_md()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .hover(|s| s.bg(theme::SURFACE_HOVER()))
                                            .on_click(cx.listener(move |v, _, _, cx| {
                                                v.load_hot_rooms(pid_hot.clone());
                                                cx.notify();
                                            }))
                                            .child(if loading {
                                                icon(icons::ICON_SPINNER, 13.5)
                                                    .text_color(theme::TEXT_PRIMARY())
                                                    .with_transformation(Transformation::rotate(
                                                        radians(elapsed * 5.2),
                                                    ))
                                            } else {
                                                icon(icons::ICON_REFRESH, 13.0)
                                                    .text_color(theme::TEXT_SECONDARY())
                                            }),
                                    ),
                            )
                            .when(loading && rooms.is_empty(), |card| {
                                card.child(
                                    div()
                                        .py(px(10.0))
                                        .text_xs()
                                        .text_color(theme::TEXT_TERTIARY())
                                        .child("正在获取热门直播间…"),
                                )
                            })
                            .when_some(hot_err, |card, err| {
                                card.child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::REC_RED())
                                        .child(format!("加载失败：{err}")),
                                )
                            })
                            .when(!loading && rooms.is_empty() && self.hot_rooms_error.is_none(), |card| {
                                card.child(
                                    div()
                                        .py(px(6.0))
                                        .text_xs()
                                        .text_color(theme::TEXT_TERTIARY())
                                        .child("暂无热门直播间"),
                                )
                            })
                            .when(!rooms.is_empty(), |card| {
                                card.child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .children(rooms.into_iter().enumerate().map(|(i, r)| {
                                            let url = r.url.clone();
                                            let viewers = format_viewers(r.viewer_count);
                                            let cat = r.category.clone().unwrap_or_default();
                                            div()
                                                .id(("hot-room-row", i))
                                                .w_full()
                                                .min_w_0()
                                                .px(px(8.0))
                                                .py(px(7.0))
                                                .rounded_lg()
                                                .hover(|s| s.bg(theme::SURFACE_HOVER()))
                                                .on_click(cx.listener(move |v, _, _, cx| {
                                                    crate::open_player_window(
                                                        v.backend.clone(),
                                                        url.clone(),
                                                        cx,
                                                    );
                                                }))
                                                .flex()
                                                .items_center()
                                                .gap(px(8.0))
                                                .child(
                                                    div()
                                                        .w(px(6.0))
                                                        .h(px(6.0))
                                                        .flex_shrink_0()
                                                        .rounded_full()
                                                        .bg(theme::LIVE_GREEN()),
                                                )
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .max_w(px(110.0))
                                                        .overflow_hidden()
                                                        .whitespace_nowrap()
                                                        .text_xs()
                                                        .font_weight(gpui::FontWeight::MEDIUM)
                                                        .text_color(theme::TEXT_PRIMARY())
                                                        .child(r.anchor_name),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .overflow_hidden()
                                                        .whitespace_nowrap()
                                                        .text_xs()
                                                        .text_color(theme::TEXT_SECONDARY())
                                                        .child(r.title),
                                                )
                                                .when(!cat.is_empty(), |row| {
                                                    row.child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .max_w(px(68.0))
                                                            .overflow_hidden()
                                                            .whitespace_nowrap()
                                                            .px(px(6.0))
                                                            .py(px(1.5))
                                                            .rounded_md()
                                                            .bg(theme::BG_INPUT())
                                                            .text_size(px(10.5))
                                                            .text_color(theme::TEXT_TERTIARY())
                                                            .child(cat),
                                                    )
                                                })
                                                .when(!viewers.is_empty(), |row| {
                                                    row.child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .text_size(px(11.0))
                                                            .text_color(theme::TEXT_TERTIARY())
                                                            .child(viewers),
                                                    )
                                                })
                                        })),
                                )
                            }),
                    )
                },
            )
            // Security Permissions & URL Pattern transparency card
            .child(
                div()
                    .p(px(14.0))
                    .rounded_xl()
                    .bg(theme::BG_LAUNCHER_LEFT())
                    .border_1()
                    .border_color(theme::BORDER_HAIRLINE())
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme::TEXT_SECONDARY())
                            .child("安全权限与识别规则"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::TEXT_TERTIARY())
                            .child(format!(
                                "匹配规则：{}",
                                if plugin.url_patterns.is_empty() {
                                    plugin.domains.join("、")
                                } else {
                                    plugin.url_patterns.join("、")
                                }
                            )),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::TEXT_TERTIARY())
                            .child(format!(
                                "网络白名单：{}",
                                if plugin.permissions.network.is_empty() {
                                    "无".into()
                                } else {
                                    plugin.permissions.network.join("、")
                                }
                            )),
                    )
                    .when(!plugin.permissions.websocket.is_empty(), |card| {
                        card.child(
                            div()
                                .text_xs()
                                .text_color(theme::TEXT_TERTIARY())
                                .child(format!(
                                    "弹幕 WebSocket：{}",
                                    plugin.permissions.websocket.join("、")
                                )),
                        )
                    }),
            )
            .into_any_element()
    }
}

impl Render for MainAppView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vp = window.viewport_size();
        let total_w: f32 = vp.width.into();
        let total_h: f32 = vp.height.into();

        let body = match self.mode {
            WindowMode::Launcher => self.render_launcher(cx).into_any_element(),
            WindowMode::Settings => self.render_settings_window(cx).into_any_element(),
            WindowMode::Player => self
                .render_player_stage(total_w.max(480.0), total_h.max(270.0), window, cx)
                .into_any_element(),
        };

        div()
            .id("maclive-root")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|_, _: &crate::CloseActiveWindow, window, _| {
                window.remove_window();
            }))
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_mouse_move(cx.listener(|v, ev: &MouseMoveEvent, _, cx| {
                if v.drag_control == DragControl::None {
                    return;
                }
                let persist = !ev.dragging();
                match v.drag_control {
                    DragControl::Volume => v.set_volume_from_x(ev.position.x, persist),
                    DragControl::Timeline => v.seek_timeline_from_x(ev.position.x),
                    DragControl::DanmakuOpacity => v.set_dm_opacity_from_x(ev.position.x, persist),
                    DragControl::DanmakuFontSize => {
                        v.set_dm_font_size_from_x(ev.position.x, persist)
                    }
                    DragControl::None => {}
                }
                if persist {
                    v.drag_control = DragControl::None;
                }
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|v, ev: &MouseUpEvent, _, cx| {
                    if v.drag_control == DragControl::None {
                        return;
                    }
                    let control = v.drag_control;
                    v.drag_control = DragControl::None;
                    match control {
                        DragControl::Volume => v.set_volume_from_x(ev.position.x, true),
                        DragControl::Timeline => v.seek_timeline_from_x(ev.position.x),
                        DragControl::DanmakuOpacity => v.set_dm_opacity_from_x(ev.position.x, true),
                        DragControl::DanmakuFontSize => {
                            v.set_dm_font_size_from_x(ev.position.x, true)
                        }
                        DragControl::None => {}
                    }
                    cx.notify();
                }),
            )
            .relative()
            .size_full()
            .bg(theme::BG_CINEMA())
            .text_color(theme::TEXT_PRIMARY())
            .child(body)
            .when(self.show_quick_open, |root| {
                root.child(self.render_quick_open_modal(cx))
            })
            .when_some(self.pending_plugin_install.clone(), |root, pending| {
                root.child(self.render_plugin_install_prompt(&pending, cx))
            })
            .when(self.show_clear_recent_confirm, |root| {
                root.child(self.render_clear_recent_confirm_modal(cx))
            })
            .when_some(self.pending_uninstall_plugin.clone(), |root, (pid, pname)| {
                root.child(self.render_uninstall_plugin_confirm_modal(&pid, &pname, cx))
            })
            .when(!matches!(self.highlight_modal, HighlightModalState::Hidden), |root| {
                root.child(self.render_highlight_modal(cx))
            })
    }
}

impl MainAppView {
    fn render_clear_recent_confirm_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let pinned_count = self.backend.settings_snapshot().pinned_rooms.len();
        let desc = if pinned_count > 0 {
            format!("将清空所有未钉住的观看记录，已钉住的 {pinned_count} 个直播间会被保留。")
        } else {
            "将清空所有最近观看记录，此操作不可撤销。".to_string()
        };
        div()
            .id("clear-recent-backdrop")
            .absolute()
            .inset_0()
            .bg(rgba(0x00000099))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| {
                    v.show_clear_recent_confirm = false;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(340.0))
                    .p(px(20.0))
                    .rounded_2xl()
                    .bg(theme::BG_MODAL())
                    .border_1()
                    .border_color(theme::BORDER_ELEVATED())
                    .shadow(theme::shadow_popover())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .text_size(px(14.5))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme::TEXT_PRIMARY())
                            .child("确定清空历史记录？"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::TEXT_SECONDARY())
                            .child(desc),
                    )
                    .child(
                        div()
                            .pt(px(4.0))
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("btn-cancel-clear-recent")
                                    .px_3()
                                    .py(px(6.0))
                                    .rounded_lg()
                                    .bg(theme::BG_INPUT())
                                    .text_xs()
                                    .text_color(theme::TEXT_SECONDARY())
                                    .hover(|s| {
                                        s.bg(theme::SURFACE_HOVER())
                                            .text_color(theme::TEXT_PRIMARY())
                                    })
                                    .on_click(cx.listener(|v, _, _, cx| {
                                        v.show_clear_recent_confirm = false;
                                        cx.notify();
                                    }))
                                    .child("取消"),
                            )
                            .child(
                                div()
                                    .id("btn-confirm-clear-recent")
                                    .px_3()
                                    .py(px(6.0))
                                    .rounded_lg()
                                    .bg(theme::REC_RED())
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(rgb(0xffffff))
                                    .on_click(cx.listener(|v, _, _, cx| {
                                        v.backend.clear_recent();
                                        v.recent = v.backend.list_recent(20);
                                        let keep_set: std::collections::HashSet<(String, String)> =
                                            v.recent
                                                .iter()
                                                .map(|r| (r.platform.clone(), r.room_id.clone()))
                                                .collect();
                                        v.recent_live_status
                                            .retain(|k, _| keep_set.contains(k));
                                        v.show_clear_recent_confirm = false;
                                        cx.notify();
                                    }))
                                    .child("清空"),
                            ),
                    ),
            )
    }

    fn render_uninstall_plugin_confirm_modal(
        &self,
        plugin_id: &str,
        plugin_name: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let pid = plugin_id.to_string();
        div()
            .id("uninstall-plugin-backdrop")
            .absolute()
            .inset_0()
            .bg(rgba(0x00000099))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| {
                    v.pending_uninstall_plugin = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(340.0))
                    .p(px(20.0))
                    .rounded_2xl()
                    .bg(theme::BG_MODAL())
                    .border_1()
                    .border_color(theme::BORDER_ELEVATED())
                    .shadow(theme::shadow_popover())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .text_size(px(14.5))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme::TEXT_PRIMARY())
                            .child(format!("卸载「{plugin_name}」？")),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme::TEXT_SECONDARY())
                            .child("卸载后将不再解析该平台直播间，随时可在「插件市场」中重新安装。"),
                    )
                    .child(
                        div()
                            .pt(px(4.0))
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("btn-cancel-uninstall-plugin")
                                    .px_3()
                                    .py(px(6.0))
                                    .rounded_lg()
                                    .bg(theme::BG_INPUT())
                                    .text_xs()
                                    .text_color(theme::TEXT_SECONDARY())
                                    .hover(|s| {
                                        s.bg(theme::SURFACE_HOVER())
                                            .text_color(theme::TEXT_PRIMARY())
                                    })
                                    .on_click(cx.listener(|v, _, _, cx| {
                                        v.pending_uninstall_plugin = None;
                                        cx.notify();
                                    }))
                                    .child("取消"),
                            )
                            .child(
                                div()
                                    .id("btn-confirm-uninstall-plugin")
                                    .px_3()
                                    .py(px(6.0))
                                    .rounded_lg()
                                    .bg(theme::REC_RED())
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(rgb(0xffffff))
                                    .on_click(cx.listener(move |v, _, _, cx| {
                                        v.pending_uninstall_plugin = None;
                                        v.uninstall_plugin(pid.clone());
                                        v.show_toast("插件已卸载");
                                        cx.notify();
                                    }))
                                    .child("确认卸载"),
                            ),
                    ),
            )
    }
}

fn pointer_ratio(pointer_x: Pixels, bounds: Bounds<Pixels>) -> f32 {
    let origin_x: f32 = bounds.origin.x.into();
    let width: f32 = bounds.size.width.into();
    let px_x: f32 = pointer_x.into();
    ((px_x - origin_x) / width.max(1.0)).clamp(0.0, 1.0)
}

fn estimate_text_px(text: &str, font_size: f32) -> f32 {
    text.chars()
        .map(|c| {
            if c.is_ascii() {
                font_size * 0.56
            } else {
                font_size * 1.02
            }
        })
        .sum()
}

fn build_qr_matrix(data: &str) -> Option<(usize, Vec<bool>)> {
    let code = QrCode::new(data.as_bytes()).ok()?;
    let side = code.width();
    let mut cells = Vec::with_capacity(side * side);
    for y in 0..side {
        for x in 0..side {
            cells.push(code[(x, y)] == QrColor::Dark);
        }
    }
    Some((side, cells))
}

fn render_qr_code_element(side: usize, cells: &[bool]) -> impl IntoElement {
    let cell_px = if side > 35 { 3.5 } else { 4.5 };
    div()
        .p_2()
        .rounded_lg()
        .bg(rgb(0xffffff))
        .w(px(side as f32 * cell_px + 16.0))
        .flex()
        .flex_col()
        .children((0..side).map(move |y| {
            let row_slice = &cells[y * side..(y + 1) * side];
            div()
                .flex()
                .children(row_slice.iter().map(move |&dark| {
                    div()
                        .w(px(cell_px))
                        .h(px(cell_px))
                        .bg(if dark { rgb(0x000000) } else { rgb(0xffffff) })
                }))
        }))
}

impl MainAppView {
    /// Hover popover above the `✨ 高光` button: Instant 60s ShadowPlay clip + Apple Silicon AI Highlight Montage.
    fn render_highlight_popover(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let buf_secs = self
            .replay_buffer
            .as_ref()
            .map(|b| b.buffered_secs())
            .unwrap_or(0.0);
        let buf_label = if buf_secs < 2.0 {
            "正在建立回放缓冲…".to_string()
        } else {
            format!("已缓冲 {}", theme::format_duration(buf_secs))
        };

        div()
            .id("highlight-popover-wrapper")
            .absolute()
            .bottom(px(42.0))
            .right(px(238.0))
            .pb(px(14.0)) // covers across progress bar seamlessly to the Highlight button
            .on_hover(cx.listener(|v, hovered: &bool, _, cx| {
                v.hl_popover_hovered = *hovered;
                v.hl_hover_last_active = Some(Instant::now());
                if *hovered {
                    v.touch_hud();
                }
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .w(px(236.0))
                    .p(px(10.0))
                    .rounded_xl()
                    .bg(theme::BG_POPOVER())
                    .border_1()
                    .border_color(theme::BORDER_ELEVATED())
                    .shadow(theme::shadow_popover())
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .px(px(6.0))
                            .pb(px(4.0))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme::TEXT_PRIMARY())
                                    .child("精彩时刻"),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme::TEXT_TERTIARY())
                                    .child(buf_label),
                            ),
                    )
                    .child(
                        div()
                            .id("btn-hl-instant-60")
                            .px(px(10.0))
                            .py(px(8.0))
                            .rounded_lg()
                            .bg(theme::BG_INPUT())
                            .hover(|s| s.bg(theme::SURFACE_ACTIVE()))
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.trigger_instant_replay(60.0);
                                cx.notify();
                            }))
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme::TEXT_PRIMARY())
                                    .child("保存过去 60 秒"),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme::TEXT_TERTIARY())
                                    .child("瞬间回放 · 无损直出 MP4"),
                            ),
                    )
                    .child(
                        div()
                            .id("btn-hl-ai-montage")
                            .px(px(10.0))
                            .py(px(8.0))
                            .rounded_lg()
                            .bg(theme::BG_INPUT())
                            .hover(|s| s.bg(theme::SURFACE_ACTIVE()))
                            .on_click(cx.listener(|v, _, _, cx| {
                                v.trigger_ai_highlight_analysis();
                                cx.notify();
                            }))
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(
                                        icon(icons::ICON_SPARKLES, 12.0)
                                            .text_color(theme::ACCENT_BLUE()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(theme::TEXT_PRIMARY())
                                            .child("AI 分析并合成高光集锦"),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme::TEXT_TERTIARY())
                                    .child("弹幕爆发 · 音频峰值 · Apple ANE 视觉"),
                            ),
                    ),
            )
    }

    /// Modal for Apple Silicon AI Highlight analysis progress, clip review, and MP4 compilation export.
    fn render_highlight_modal(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let elapsed = self.loading_elapsed;
        let state = self.highlight_modal.clone();

        div()
            .id("highlight-modal-backdrop")
            .absolute()
            .inset_0()
            .bg(rgba(0x00000099))
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| {
                    if !matches!(
                        v.highlight_modal,
                        HighlightModalState::Analyzing | HighlightModalState::Exporting(_)
                    ) {
                        v.highlight_modal = HighlightModalState::Hidden;
                        cx.notify();
                    }
                }),
            )
            .child(
                div()
                    .w(px(460.0))
                    .p(px(20.0))
                    .rounded_2xl()
                    .bg(theme::BG_MODAL())
                    .border_1()
                    .border_color(theme::BORDER_ELEVATED())
                    .shadow(theme::shadow_popover())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .child(match state {
                        HighlightModalState::Hidden => div().into_any_element(),
                        HighlightModalState::Analyzing => div()
                            .py(px(18.0))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(12.0))
                            .child(
                                icon(icons::ICON_SPINNER, 24.0)
                                    .text_color(theme::ACCENT_BLUE())
                                    .with_transformation(Transformation::rotate(radians(
                                        elapsed * 5.4,
                                    ))),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme::TEXT_PRIMARY())
                                    .child("正在分析缓存中的精彩时刻…"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::TEXT_TERTIARY())
                                    .child("融合弹幕热度、音频峰值与 Apple Silicon Vision ANE 视觉识别"),
                            )
                            .into_any_element(),
                        HighlightModalState::Exporting(msg) => div()
                            .py(px(18.0))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(12.0))
                            .child(
                                icon(icons::ICON_SPINNER, 24.0)
                                    .text_color(theme::ACCENT_BLUE())
                                    .with_transformation(Transformation::rotate(radians(
                                        elapsed * 5.4,
                                    ))),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(theme::TEXT_PRIMARY())
                                    .child(msg),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::TEXT_TERTIARY())
                                    .child("使用硬件无损切片拼接，片刻即可完成"),
                            )
                            .into_any_element(),
                        HighlightModalState::Error(err) => div()
                            .flex()
                            .flex_col()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .text_size(px(14.5))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme::TEXT_PRIMARY())
                                    .child("无法生成精彩时刻"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme::TEXT_SECONDARY())
                                    .child(err),
                            )
                            .child(
                                div()
                                    .flex()
                                    .justify_end()
                                    .child(
                                        div()
                                            .id("btn-hl-err-close")
                                            .px_3()
                                            .py(px(6.0))
                                            .rounded_lg()
                                            .bg(theme::BG_INPUT())
                                            .text_xs()
                                            .text_color(theme::TEXT_PRIMARY())
                                            .hover(|s| s.bg(theme::SURFACE_HOVER()))
                                            .on_click(cx.listener(|v, _, _, cx| {
                                                v.highlight_modal = HighlightModalState::Hidden;
                                                cx.notify();
                                            }))
                                            .child("知道了"),
                                    ),
                            )
                            .into_any_element(),
                        HighlightModalState::Exported { path, clip_count } => {
                            let fname = path
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_else(|| path.display().to_string());
                            let folder = path
                                .parent()
                                .map(|p| p.to_path_buf())
                                .unwrap_or_else(|| self.backend.settings_snapshot().recordings_path());
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(12.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            icon(icons::ICON_CHECK, 16.0)
                                                .text_color(theme::LIVE_GREEN()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(14.5))
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .text_color(theme::TEXT_PRIMARY())
                                                .child(if clip_count > 1 {
                                                    format!("已合成 {clip_count} 段精彩集锦")
                                                } else {
                                                    "精彩片段已保存".to_string()
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .p(px(10.0))
                                        .rounded_lg()
                                        .bg(theme::BG_INPUT())
                                        .text_xs()
                                        .text_color(theme::TEXT_SECONDARY())
                                        .child(fname),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_end()
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .id("btn-hl-open-finder")
                                                .px_3()
                                                .py(px(6.0))
                                                .rounded_lg()
                                                .bg(theme::BG_INPUT())
                                                .text_xs()
                                                .text_color(theme::TEXT_PRIMARY())
                                                .hover(|s| s.bg(theme::SURFACE_HOVER()))
                                                .on_click(cx.listener(move |v, _, _, cx| {
                                                    let _ = maclive_macos::open_folder_in_finder(
                                                        &folder,
                                                    );
                                                    v.highlight_modal = HighlightModalState::Hidden;
                                                    cx.notify();
                                                }))
                                                .child("在访达中打开"),
                                        )
                                        .child(
                                            div()
                                                .id("btn-hl-done")
                                                .px_3()
                                                .py(px(6.0))
                                                .rounded_lg()
                                                .bg(theme::ACCENT_BLUE())
                                                .text_xs()
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(rgb(0xffffff))
                                                .on_click(cx.listener(|v, _, _, cx| {
                                                    v.highlight_modal = HighlightModalState::Hidden;
                                                    cx.notify();
                                                }))
                                                .child("完成"),
                                        ),
                                )
                                .into_any_element()
                        }
                        HighlightModalState::Review(analysis) => {
                            let selected_count =
                                analysis.clips.iter().filter(|c| c.selected).count();
                            let total_selected_secs: f64 = analysis
                                .clips
                                .iter()
                                .filter(|c| c.selected)
                                .map(|c| c.duration_sec())
                                .sum();
                            let summary = format!(
                                "共分析 {} 缓存 · 找到 {} 段精彩时刻{}",
                                theme::format_duration(analysis.total_duration_sec),
                                analysis.clips.len(),
                                if analysis.used_apple_vision {
                                    " · Apple Silicon ANE"
                                } else {
                                    ""
                                }
                            );

                            div()
                                .flex()
                                .flex_col()
                                .gap(px(12.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(3.0))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .child(
                                                    icon(icons::ICON_SPARKLES, 15.0)
                                                        .text_color(theme::ACCENT_BLUE()),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(15.0))
                                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                                        .text_color(theme::TEXT_PRIMARY())
                                                        .child("AI 精彩时刻"),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme::TEXT_TERTIARY())
                                                .child(summary),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("hl-clips-scroll")
                                        .max_h(px(260.0))
                                        .overflow_y_scroll()
                                        .flex()
                                        .flex_col()
                                        .gap(px(6.0))
                                        .children(analysis.clips.iter().enumerate().map(
                                            |(i, clip)| {
                                                let selected = clip.selected;
                                                let range_str = format!(
                                                    "{} – {}  ({:.0}s)",
                                                    theme::format_duration(clip.start_sec),
                                                    theme::format_duration(clip.end_sec),
                                                    clip.duration_sec()
                                                );
                                                let reasons_str = clip.reasons.join(" · ");
                                                div()
                                                    .id(("hl-clip-row", i))
                                                    .px(px(11.0))
                                                    .py(px(9.0))
                                                    .rounded_xl()
                                                    .bg(if selected {
                                                        theme::SURFACE_ACTIVE()
                                                    } else {
                                                        theme::BG_INPUT()
                                                    })
                                                    .border_1()
                                                    .border_color(if selected {
                                                        theme::ACCENT_BLUE()
                                                    } else {
                                                        theme::BORDER_HAIRLINE()
                                                    })
                                                    .on_click(cx.listener(move |v, _, _, cx| {
                                                        if let HighlightModalState::Review(
                                                            ref mut an,
                                                        ) = v.highlight_modal
                                                        {
                                                            if let Some(c) = an.clips.get_mut(i) {
                                                                c.selected = !c.selected;
                                                            }
                                                        }
                                                        cx.notify();
                                                    }))
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap(px(10.0))
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .flex()
                                                            .flex_col()
                                                            .gap(px(3.0))
                                                            .child(
                                                                div()
                                                                    .text_xs()
                                                                    .font_weight(
                                                                        gpui::FontWeight::MEDIUM,
                                                                    )
                                                                    .text_color(
                                                                        theme::TEXT_PRIMARY(),
                                                                    )
                                                                    .child(range_str),
                                                            )
                                                            .child(
                                                                div()
                                                                    .text_size(px(11.0))
                                                                    .text_color(
                                                                        theme::TEXT_SECONDARY(),
                                                                    )
                                                                    .overflow_hidden()
                                                                    .whitespace_nowrap()
                                                                    .child(reasons_str),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .w(px(18.0))
                                                            .h(px(18.0))
                                                            .rounded_md()
                                                            .bg(if selected {
                                                                theme::ACCENT_BLUE()
                                                            } else {
                                                                theme::BG_MODAL()
                                                            })
                                                            .border_1()
                                                            .border_color(if selected {
                                                                theme::ACCENT_BLUE()
                                                            } else {
                                                                theme::BORDER_ELEVATED()
                                                            })
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .when(selected, |box_el| {
                                                                box_el.child(
                                                                    icon(icons::ICON_CHECK, 11.5)
                                                                        .text_color(rgb(0xffffff)),
                                                                )
                                                            }),
                                                    )
                                            },
                                        )),
                                )
                                .child(
                                    div()
                                        .pt(px(4.0))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(theme::TEXT_TERTIARY())
                                                .child(format!(
                                                    "已选 {selected_count} 段 · 预计 {}",
                                                    theme::format_duration(total_selected_secs)
                                                )),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(8.0))
                                                .child(
                                                    div()
                                                        .id("btn-hl-cancel")
                                                        .px_3()
                                                        .py(px(6.0))
                                                        .rounded_lg()
                                                        .bg(theme::BG_INPUT())
                                                        .text_xs()
                                                        .text_color(theme::TEXT_SECONDARY())
                                                        .hover(|s| {
                                                            s.bg(theme::SURFACE_HOVER())
                                                                .text_color(theme::TEXT_PRIMARY())
                                                        })
                                                        .on_click(cx.listener(|v, _, _, cx| {
                                                            v.highlight_modal =
                                                                HighlightModalState::Hidden;
                                                            cx.notify();
                                                        }))
                                                        .child("取消"),
                                                )
                                                .child(
                                                    div()
                                                        .id("btn-hl-export")
                                                        .px_3()
                                                        .py(px(6.0))
                                                        .rounded_lg()
                                                        .bg(if selected_count > 0 {
                                                            theme::ACCENT_BLUE()
                                                        } else {
                                                            theme::BG_INPUT()
                                                        })
                                                        .text_xs()
                                                        .font_weight(gpui::FontWeight::MEDIUM)
                                                        .text_color(if selected_count > 0 {
                                                            rgb(0xffffff)
                                                        } else {
                                                            theme::TEXT_TERTIARY()
                                                        })
                                                        .on_click(cx.listener(|v, _, _, cx| {
                                                            v.trigger_highlight_compilation_export();
                                                            cx.notify();
                                                        }))
                                                        .child("合成并保存 MP4"),
                                                ),
                                        ),
                                )
                                .into_any_element()
                        }
                    }),
            )
    }
}
