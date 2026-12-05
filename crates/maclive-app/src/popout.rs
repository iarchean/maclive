use crate::backend::{AppBackend, make_recording_path};
use crate::icons::{self, icon};
use crate::theme::{self, short_stream_label};
use gpui::prelude::*;
use gpui::{
    Bounds, Context, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Window, canvas, div, img, px, rgb, rgba, surface,
};
use maclive_core::{DanmakuEvent, MessageSegment, ProxyPolicy, RoomInfo, StreamSource};
use maclive_danmaku::{DanmakuConfig, DanmakuEngine};
use maclive_player::MpvPlayer;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

const POPOUT_SLIDER_WIDTH: f32 = 68.0;

pub struct PopoutPlayerView {
    backend: AppBackend,
    session_key: String,
    player: Arc<MpvPlayer>,
    danmaku: DanmakuEngine,
    danmaku_rx: Option<mpsc::UnboundedReceiver<DanmakuEvent>>,
    room: RoomInfo,
    streams: Vec<StreamSource>,
    active_stream_idx: usize,
    proxy_policy: ProxyPolicy,
    active_proxy_url: Option<String>,
    show_quality_menu: bool,
    show_more_menu: bool,
    paused: bool,
    volume: u32,
    muted: bool,
    dragging_volume: bool,
    volume_track_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    recording: bool,
    floating_pip: bool,
    danmaku_enabled: bool,
    hud_last_active: Instant,
    hud_alpha: f32,
    last_tick: Instant,
}

impl PopoutPlayerView {
    pub fn new(
        backend: AppBackend,
        session_key: String,
        plugin_id: String,
        room: RoomInfo,
        streams: Vec<StreamSource>,
        proxy_policy: ProxyPolicy,
        cx: &mut Context<Self>,
    ) -> Self {
        let player = Arc::new(MpvPlayer::new(960, 540).expect("failed to init libmpv"));
        let settings = backend.settings_snapshot();
        let volume = settings.volume.min(100);
        let _ = player.set_volume(volume);

        let mut active_proxy_url = None;
        if let Some(first) = streams.first() {
            if let Ok(url) = backend.register_proxied_stream(first, &proxy_policy) {
                let _ = player.load_url(&url);
                active_proxy_url = Some(url);
            }
        }

        let danmaku_rx = backend
            .start_danmaku_blocking(session_key.clone(), plugin_id, room.room_id.clone())
            .ok();

        cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(16))
                .await;
            let alive = this
                .update(cx, |view, cx| {
                    let now = Instant::now();
                    let dt = now.duration_since(view.last_tick).as_secs_f32();
                    view.last_tick = now;
                    let target = if view.hud_should_be_visible() {
                        1.0
                    } else {
                        0.0
                    };
                    let speed = if target > view.hud_alpha { 18.0 } else { 7.5 };
                    view.hud_alpha = theme::ease_toward(view.hud_alpha, target, dt, speed);

                    if let Some(rx) = view.danmaku_rx.as_mut() {
                        while let Ok(ev) = rx.try_recv() {
                            view.danmaku.push(ev);
                        }
                    }
                    view.danmaku.tick(dt);
                    cx.notify();
                })
                .is_ok();
            if !alive {
                break;
            }
        })
        .detach();

        let mut dm_cfg = DanmakuConfig::default();
        dm_cfg.enabled = settings.danmaku_enabled;
        dm_cfg.font_size = settings.danmaku_font_size;
        dm_cfg.blocked_keywords = settings.blocked_keywords;
        dm_cfg.blocked_regexes = settings.blocked_regexes;
        dm_cfg.blocked_users = settings.blocked_users;

        Self {
            backend,
            session_key,
            player,
            danmaku: DanmakuEngine::new(dm_cfg),
            danmaku_rx,
            room,
            streams,
            active_stream_idx: 0,
            proxy_policy,
            active_proxy_url,
            show_quality_menu: false,
            show_more_menu: false,
            paused: false,
            volume,
            muted: volume == 0,
            dragging_volume: false,
            volume_track_bounds: Rc::new(Cell::new(None)),
            recording: false,
            floating_pip: false,
            danmaku_enabled: settings.danmaku_enabled,
            hud_last_active: Instant::now(),
            hud_alpha: 1.0,
            last_tick: Instant::now(),
        }
    }

    fn switch_stream(&mut self, idx: usize) {
        if let Some(src) = self.streams.get(idx) {
            if let Ok(url) = self.backend.register_proxied_stream(src, &self.proxy_policy) {
                let _ = self.player.load_url(&url);
                self.active_proxy_url = Some(url);
                self.active_stream_idx = idx;
                self.show_quality_menu = false;
            }
        }
    }

    fn set_volume_from_x(&mut self, pointer_x: Pixels) {
        let Some(bounds) = self.volume_track_bounds.get() else {
            return;
        };
        let origin_x: f32 = bounds.origin.x.into();
        let width: f32 = bounds.size.width.into();
        let px_x: f32 = pointer_x.into();
        let ratio = ((px_x - origin_x) / width.max(1.0)).clamp(0.0, 1.0);
        let next = (ratio * 100.0).round() as u32;
        self.volume = next;
        self.muted = next == 0;
        let _ = self.player.set_volume(next);
        self.hud_last_active = Instant::now();
    }

    fn hud_should_be_visible(&self) -> bool {
        self.paused
            || self.recording
            || self.dragging_volume
            || self.show_quality_menu
            || self.show_more_menu
            || self.hud_last_active.elapsed().as_secs_f32() < 2.6
    }
}

impl Drop for PopoutPlayerView {
    fn drop(&mut self) {
        self.backend.stop_danmaku(self.session_key.clone());
    }
}

impl Render for PopoutPlayerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vp = window.viewport_size();
        let w: f32 = vp.width.into();
        let h: f32 = vp.height.into();
        self.danmaku.set_viewport(w, h);
        self.player
            .set_render_size((w as usize).max(480), (h as usize).max(270));

        let hud_alpha = self.hud_alpha;
        let show_hud = hud_alpha > 0.01;
        let pill_bottom = 16.0 - (1.0 - hud_alpha) * 6.0;
        let latest_pb = self.player.latest_frame();
        let cur_label = self
            .streams
            .get(self.active_stream_idx)
            .map(|s| short_stream_label(&s.label))
            .unwrap_or_else(|| "画质".into());

        let effective_vol = if self.muted { 0 } else { self.volume.min(100) };
        let vol_ratio = (effective_vol as f32 / 100.0).clamp(0.0, 1.0);
        let fill_w = (POPOUT_SLIDER_WIDTH * vol_ratio).max(0.0);
        let thumb_size = if self.dragging_volume { 10.5 } else { 8.5 };
        let thumb_left = (fill_w - thumb_size * 0.5).clamp(0.0, POPOUT_SLIDER_WIDTH - thumb_size);
        let track_bounds = self.volume_track_bounds.clone();
        let vol_icon = if self.muted || self.volume == 0 {
            icons::ICON_VOLUME_MUTE
        } else if self.volume < 50 {
            icons::ICON_VOLUME_LOW
        } else {
            icons::ICON_VOLUME_HIGH
        };

        div()
            .id("popout-stage")
            .relative()
            .size_full()
            .bg(theme::BG_CINEMA())
            .text_color(theme::TEXT_PRIMARY())
            .overflow_hidden()
            .on_mouse_move(cx.listener(|v, ev: &MouseMoveEvent, _, cx| {
                v.hud_last_active = Instant::now();
                if v.dragging_volume {
                    if ev.dragging() {
                        v.set_volume_from_x(ev.position.x);
                    } else {
                        v.dragging_volume = false;
                        v.set_volume_from_x(ev.position.x);
                    }
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|v, ev: &MouseUpEvent, _, cx| {
                    if v.dragging_volume {
                        v.dragging_volume = false;
                        v.set_volume_from_x(ev.position.x);
                        cx.notify();
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, _, _, cx| {
                    if v.show_quality_menu || v.show_more_menu {
                        v.show_quality_menu = false;
                        v.show_more_menu = false;
                        cx.notify();
                    }
                }),
            )
            .child(if let Some(pb) = latest_pb {
                div().absolute().inset_0().child(surface(pb).size_full())
            } else {
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(theme::TEXT_SECONDARY())
                    .child("正在缓冲…")
            })
            .when(self.danmaku_enabled, |this| {
                this.child(
                    div()
                        .absolute()
                        .inset_0()
                        .overflow_hidden()
                        .children(self.danmaku.active_items().iter().map(|item| {
                            let repeat = item.repeat_count;
                            let segs = item.segments.clone();
                            div()
                                .absolute()
                                .left(px(item.x))
                                .top(px(item.y))
                                .px_2()
                                .py(px(1.0))
                                .rounded_md()
                                .bg(rgba(0x00000044))
                                .flex()
                                .items_center()
                                .gap_1()
                                .text_size(px(self.danmaku.config.font_size))
                                .font_weight(gpui::FontWeight::MEDIUM)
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
            // Soft Top Vignette Header
            .when(show_hud, |stage| {
                stage.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(px(72.0))
                        .bg(theme::top_vignette())
                        .opacity(hud_alpha)
                        .child(
                            div()
                                .h(px(44.0))
                                .pl(px(76.0))
                                .pr_3()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::MEDIUM)
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(format!(
                                            "{} · {}",
                                            self.room.anchor_name, self.room.title
                                        )),
                                )
                                .when(self.recording, |bar| {
                                    bar.child(
                                        div()
                                            .px_2()
                                            .py(px(2.0))
                                            .rounded_full()
                                            .bg(rgba(0xff453a30))
                                            .text_xs()
                                            .text_color(theme::REC_RED())
                                            .child("● REC"),
                                    )
                                }),
                        ),
                )
            })
            // Soft Bottom Vignette
            .when(show_hud, |stage| {
                stage.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .h(px(96.0))
                        .bg(theme::bottom_vignette())
                        .opacity(hud_alpha),
                )
            })
            .when(self.show_quality_menu, |stage| {
                stage.child(
                    div()
                        .absolute()
                        .bottom(px(66.0))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .id("popout-q-scroll")
                                .w(px(252.0))
                                .max_h(px(200.0))
                                .overflow_y_scroll()
                                .p_2()
                                .rounded_2xl()
                                .bg(theme::BG_GLASS_POPOVER())
                                .border_1()
                                .border_color(theme::BORDER_GLASS_SPECULAR())
                                .shadow(theme::shadow_glass_popover())
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .children(self.streams.iter().enumerate().map(|(i, s)| {
                                    let active = i == self.active_stream_idx;
                                    div()
                                        .id(("popout-q", i))
                                        .px_3()
                                        .py(px(6.0))
                                        .rounded_lg()
                                        .text_xs()
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .bg(if active {
                                            theme::SURFACE_ACTIVE()
                                        } else {
                                            rgba(0x00000000)
                                        })
                                        .hover(|st| st.bg(theme::SURFACE_HOVER()))
                                        .on_click(cx.listener(move |view, _, _, cx| {
                                            view.switch_stream(i);
                                            cx.notify();
                                        }))
                                        .child(s.label.clone())
                                        .when(active, |r| {
                                            r.child(
                                                icon(icons::ICON_CHECK, 12.5)
                                                    .text_color(theme::ACCENT_BLUE()),
                                            )
                                        })
                                })),
                        ),
                )
            })
            .when(self.show_more_menu, |stage| {
                stage.child(
                    div()
                        .absolute()
                        .bottom(px(66.0))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .w(px(192.0))
                                .p(px(6.0))
                                .rounded_2xl()
                                .bg(theme::BG_GLASS_POPOVER())
                                .border_1()
                                .border_color(theme::BORDER_GLASS_SPECULAR())
                                .shadow(theme::shadow_glass_popover())
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .child(
                                    div()
                                        .id("popout-rec")
                                        .px_3()
                                        .py(px(6.0))
                                        .rounded_lg()
                                        .text_xs()
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .text_color(if self.recording {
                                            theme::REC_RED()
                                        } else {
                                            theme::TEXT_PRIMARY()
                                        })
                                        .hover(|s| s.bg(theme::SURFACE_HOVER()))
                                        .on_click(cx.listener(|v, _, _, cx| {
                                            v.show_more_menu = false;
                                            v.recording = !v.recording;
                                            if v.recording {
                                                let dir =
                                                    v.backend.settings_snapshot().recordings_path();
                                                let out = make_recording_path(
                                                    &dir,
                                                    &v.room.platform,
                                                    &v.room.room_id,
                                                );
                                                let _ = v.player.set_stream_record(Some(&out));
                                            } else {
                                                let _ = v.player.set_stream_record(None);
                                            }
                                            cx.notify();
                                        }))
                                        .child(icon(icons::ICON_RECORD, 13.0).text_color(
                                            if self.recording {
                                                theme::REC_RED()
                                            } else {
                                                theme::TEXT_SECONDARY()
                                            },
                                        ))
                                        .child(if self.recording {
                                            "停止录制"
                                        } else {
                                            "录制直播"
                                        }),
                                )
                                .child(
                                    div()
                                        .id("popout-iina")
                                        .px_3()
                                        .py(px(6.0))
                                        .rounded_lg()
                                        .text_xs()
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .hover(|s| s.bg(theme::SURFACE_HOVER()))
                                        .on_click(cx.listener(|v, _, _, _| {
                                            v.show_more_menu = false;
                                            if let Some(u) = v.active_proxy_url.as_deref() {
                                                let _ = maclive_macos::open_in_iina(u);
                                            }
                                        }))
                                        .child(
                                            icon(icons::ICON_EXTERNAL, 13.0)
                                                .text_color(theme::TEXT_SECONDARY()),
                                        )
                                        .child("在 IINA 中打开"),
                                ),
                        ),
                )
            })
            // Floating Liquid Glass Control Pill
            .when(show_hud, |stage| {
                stage.child(
                    div()
                        .absolute()
                        .bottom(px(pill_bottom))
                        .left_0()
                        .right_0()
                        .opacity(hud_alpha)
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px_3()
                                .py(px(6.0))
                                .rounded_full()
                                .bg(theme::BG_GLASS_POPOVER())
                                .border_1()
                                .border_color(theme::BORDER_GLASS_SPECULAR())
                                .shadow(theme::shadow_glass_popover())
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation();
                                })
                                .child(
                                    div()
                                        .id("popout-pause")
                                        .w(px(26.0))
                                        .h(px(26.0))
                                        .rounded_full()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(theme::SURFACE_HOVER()))
                                        .on_click(cx.listener(|v, _, _, cx| {
                                            v.paused = !v.paused;
                                            let _ = v.player.set_paused(v.paused);
                                            v.hud_last_active = Instant::now();
                                            cx.notify();
                                        }))
                                        .child(
                                            icon(
                                                if self.paused {
                                                    icons::ICON_PLAY
                                                } else {
                                                    icons::ICON_PAUSE
                                                },
                                                13.5,
                                            )
                                            .text_color(theme::TEXT_PRIMARY()),
                                        ),
                                )
                                // Volume mute + 1:1 draggable slider
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .child(
                                            div()
                                                .id("popout-mute")
                                                .w(px(24.0))
                                                .h(px(24.0))
                                                .rounded_full()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .cursor_pointer()
                                                .hover(|s| s.bg(theme::SURFACE_HOVER()))
                                                .on_click(cx.listener(|v, _, _, cx| {
                                                    v.muted = !v.muted;
                                                    let _ = v.player.set_volume(if v.muted {
                                                        0
                                                    } else {
                                                        v.volume
                                                    });
                                                    v.hud_last_active = Instant::now();
                                                    cx.notify();
                                                }))
                                                .child(icon(vol_icon, 13.5).text_color(
                                                    if self.muted {
                                                        theme::TEXT_TERTIARY()
                                                    } else {
                                                        theme::TEXT_PRIMARY()
                                                    },
                                                )),
                                        )
                                        .child(
                                            div()
                                                .id("popout-vol-track")
                                                .relative()
                                                .w(px(POPOUT_SLIDER_WIDTH))
                                                .h(px(20.0))
                                                .flex()
                                                .items_center()
                                                .cursor_pointer()
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(|v, ev: &MouseDownEvent, _, cx| {
                                                        v.dragging_volume = true;
                                                        v.set_volume_from_x(ev.position.x);
                                                        cx.notify();
                                                    }),
                                                )
                                                .child(
                                                    canvas(
                                                        move |bounds, _, _| {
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
                                                        .h(px(if self.dragging_volume {
                                                            4.5
                                                        } else {
                                                            3.0
                                                        }))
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
                                        ),
                                )
                                .child(div().w(px(1.0)).h(px(13.0)).bg(theme::BORDER_HAIRLINE()))
                                .child(
                                    div()
                                        .id("popout-quality")
                                        .px_2()
                                        .py_1()
                                        .rounded_full()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .text_xs()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(theme::SURFACE_HOVER()))
                                        .on_click(cx.listener(|v, _, _, cx| {
                                            v.show_more_menu = false;
                                            v.show_quality_menu = !v.show_quality_menu;
                                            v.hud_last_active = Instant::now();
                                            cx.notify();
                                        }))
                                        .child(cur_label)
                                        .child(
                                            icon(icons::ICON_CHEVRON_DOWN, 11.0)
                                                .text_color(theme::TEXT_SECONDARY()),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("popout-dm")
                                        .px_2()
                                        .py_1()
                                        .rounded_full()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .text_xs()
                                        .text_color(if self.danmaku_enabled {
                                            theme::TEXT_PRIMARY()
                                        } else {
                                            theme::TEXT_TERTIARY()
                                        })
                                        .cursor_pointer()
                                        .hover(|s| s.bg(theme::SURFACE_HOVER()))
                                        .on_click(cx.listener(|v, _, _, cx| {
                                            v.danmaku_enabled = !v.danmaku_enabled;
                                            v.danmaku.config.enabled = v.danmaku_enabled;
                                            cx.notify();
                                        }))
                                        .child(icon(icons::ICON_DANMAKU, 13.5).text_color(
                                            if self.danmaku_enabled {
                                                theme::ACCENT_BLUE()
                                            } else {
                                                theme::TEXT_TERTIARY()
                                            },
                                        ))
                                        .child("弹幕"),
                                )
                                .child(
                                    div()
                                        .id("popout-pip")
                                        .w(px(26.0))
                                        .h(px(26.0))
                                        .rounded_full()
                                        .bg(if self.floating_pip {
                                            theme::SURFACE_ACTIVE()
                                        } else {
                                            rgba(0x00000000)
                                        })
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(theme::SURFACE_HOVER()))
                                        .on_click(cx.listener(|v, _, _, cx| {
                                            v.floating_pip = !v.floating_pip;
                                            maclive_macos::set_key_window_floating(
                                                v.floating_pip,
                                                v.floating_pip,
                                            );
                                            cx.notify();
                                        }))
                                        .child(icon(icons::ICON_PIN, 13.5).text_color(
                                            if self.floating_pip {
                                                theme::ACCENT_BLUE()
                                            } else {
                                                theme::TEXT_SECONDARY()
                                            },
                                        )),
                                )
                                .child(
                                    div()
                                        .id("popout-more")
                                        .w(px(26.0))
                                        .h(px(26.0))
                                        .rounded_full()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(theme::SURFACE_HOVER()))
                                        .on_click(cx.listener(|v, _, _, cx| {
                                            v.show_quality_menu = false;
                                            v.show_more_menu = !v.show_more_menu;
                                            v.hud_last_active = Instant::now();
                                            cx.notify();
                                        }))
                                        .child(
                                            icon(icons::ICON_MORE, 14.0)
                                                .text_color(theme::TEXT_PRIMARY()),
                                        ),
                                ),
                        ),
                )
            })
    }
}
