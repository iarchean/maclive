pub mod gpu_gl;
pub mod highlight;
pub mod mpv_ffi;
pub mod proxy;

use anyhow::{Result, anyhow};
use core_video::pixel_buffer::{CVPixelBuffer, kCVPixelBufferLock_ReadOnly};
use gpu_gl::{GpuZeroCopyPipeline, gl_get_proc_address};
use mpv_ffi::{MpvApi, MpvHandle, MpvOpenGlFbo, MpvOpenGlInitParams, MpvRenderContext};
use parking_lot::Mutex;
use std::ffi::{CStr, CString, c_int, c_void};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tracing::{debug, info, warn};

pub const COLOR_GRID_W: usize = 32;
pub const COLOR_GRID_H: usize = 18;

/// Downsampled 32×18 live video RGB grid sampled directly from NV12 IOSurface memory
/// (~10µs per sample on Apple Silicon unified memory) for real-time inverted danmaku color.
#[derive(Clone, Debug)]
pub struct FrameColorGrid {
    pub rgb: Vec<[u8; 3]>,
}

impl FrameColorGrid {
    /// Samples average background RGB behind a normalized rect (`0.0..=1.0`) and returns
    /// a high-contrast luminance-aware inverted RGB triplet (`[r, g, b]`).
    pub fn adaptive_inverted_rgb(&self, x0_norm: f32, x1_norm: f32, y_norm: f32) -> [f32; 3] {
        if self.rgb.len() < COLOR_GRID_W * COLOR_GRID_H {
            return [255.0, 255.0, 255.0];
        }
        let gx0 = ((x0_norm.clamp(0.0, 0.999) * COLOR_GRID_W as f32).floor() as usize)
            .min(COLOR_GRID_W - 1);
        let gx1 = ((x1_norm.clamp(0.0, 0.999) * COLOR_GRID_W as f32).ceil() as usize)
            .clamp(gx0 + 1, COLOR_GRID_W);
        let gy = ((y_norm.clamp(0.0, 0.999) * COLOR_GRID_H as f32).floor() as usize)
            .min(COLOR_GRID_H - 1);

        let mut sum_r = 0.0f32;
        let mut sum_g = 0.0f32;
        let mut sum_b = 0.0f32;
        let mut count = 0.0f32;
        for gx in gx0..gx1 {
            let [r, g, b] = self.rgb[gy * COLOR_GRID_W + gx];
            sum_r += r as f32;
            sum_g += g as f32;
            sum_b += b as f32;
            count += 1.0;
        }
        let bg_r = sum_r / count.max(1.0);
        let bg_g = sum_g / count.max(1.0);
        let bg_b = sum_b / count.max(1.0);

        compute_adaptive_inverted_rgb(bg_r, bg_g, bg_b)
    }
}

/// Computes a true complementary inverted color with a strict perceptual contrast floor
/// so danmaku stays razor-sharp even over mid-gray (`#808080`) scenes.
pub fn compute_adaptive_inverted_rgb(bg_r: f32, bg_g: f32, bg_b: f32) -> [f32; 3] {
    let bg_luma = 0.299 * bg_r + 0.587 * bg_g + 0.114 * bg_b;

    // True RGB complement
    let inv_r = 255.0 - bg_r;
    let inv_g = 255.0 - bg_g;
    let inv_b = 255.0 - bg_b;
    let inv_luma = 255.0 - bg_luma;

    // Enforce high perceptual contrast: bright inverted light over dark/mid-dark,
    // deep inverted ink over bright/mid-bright scenes.
    let target_luma = if bg_luma < 138.0 {
        inv_luma.max(230.0)
    } else {
        inv_luma.min(26.0)
    };

    // Preserve ~45% of the complementary chroma hue while locking luminance to target_luma
    let chroma_keep = 0.45;
    let dr = (inv_r - inv_luma) * chroma_keep;
    let dg = (inv_g - inv_luma) * chroma_keep;
    let db = (inv_b - inv_luma) * chroma_keep;

    [
        (target_luma + dr).clamp(0.0, 255.0),
        (target_luma + dg).clamp(0.0, 255.0),
        (target_luma + db).clamp(0.0, 255.0),
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderMode {
    GpuZeroCopy,
    SoftwareFallback,
}

impl RenderMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            RenderMode::GpuZeroCopy => "gpu-zerocopy (VideoToolbox + CGL/IOSurface -> Metal)",
            RenderMode::SoftwareFallback => "sw-fallback (videotoolbox-copy + CPU NV12)",
        }
    }
}

/// Discovers an available `libmpv` dylib on macOS.
pub fn find_libmpv_path() -> Result<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Ok(env_path) = std::env::var("MACLIVE_LIBMPV_PATH") {
        candidates.push(PathBuf::from(env_path));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(macos_dir) = exe.parent() {
            candidates.push(macos_dir.join("../Frameworks/libmpv.2.dylib"));
            candidates.push(macos_dir.join("../Frameworks/libmpv.dylib"));
        }
    }
    candidates.extend([
        PathBuf::from("/opt/homebrew/lib/libmpv.2.dylib"),
        PathBuf::from("/opt/homebrew/lib/libmpv.dylib"),
        PathBuf::from("/usr/local/lib/libmpv.2.dylib"),
        PathBuf::from("/usr/local/lib/libmpv.dylib"),
        PathBuf::from("/Applications/IINA.app/Contents/Frameworks/libmpv.2.dylib"),
        PathBuf::from("/Applications/IINA.app/Contents/Frameworks/libmpv.dylib"),
    ]);

    for p in &candidates {
        if p.exists() {
            return Ok(p.clone());
        }
    }

    Err(anyhow!(
        "libmpv dylib not found. Install via `brew install mpv` or install IINA.app. Checked: {:?}",
        candidates
    ))
}

#[derive(Clone)]
struct SendPixelBuffer(CVPixelBuffer);

// SAFETY: CVPixelBuffer is CFRetain/CFRelease thread-safe; we only mutate pixel bytes/IOSurface
// on the dedicated render thread before publishing an immutable retained handle to the UI thread.
unsafe impl Send for SendPixelBuffer {}
unsafe impl Sync for SendPixelBuffer {}

struct SharedFrameState {
    latest_frame: Mutex<Option<SendPixelBuffer>>,
    color_grid: Mutex<Option<FrameColorGrid>>,
    frame_seq: AtomicU64,
    dirty: AtomicBool,
    stop: AtomicBool,
    width: AtomicU64,
    height: AtomicU64,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct PlaybackHealth {
    pub eof_reached: bool,
    pub paused_for_cache: bool,
    pub core_idle: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct PlaybackTimeline {
    pub current_secs: f64,
    pub cache_start_secs: f64,
    pub cache_end_secs: f64,
    pub duration_secs: Option<f64>,
}

impl PlaybackTimeline {
    pub fn buffered_span(&self) -> f64 {
        (self.cache_end_secs - self.cache_start_secs).max(0.0)
    }

    pub fn behind_live_secs(&self) -> f64 {
        (self.cache_end_secs - self.current_secs).max(0.0)
    }

    pub fn progress_ratio(&self) -> f32 {
        let span = self.buffered_span();
        if span < 0.5 {
            1.0
        } else {
            ((self.current_secs - self.cache_start_secs) / span).clamp(0.0, 1.0) as f32
        }
    }

    pub fn vod_progress_ratio(&self) -> f32 {
        match self.duration_secs {
            Some(dur) if dur > 0.5 => (self.current_secs / dur).clamp(0.0, 1.0) as f32,
            _ => self.progress_ratio(),
        }
    }
}

pub struct MpvPlayer {
    api: Arc<MpvApi>,
    handle: *mut MpvHandle,
    shared: Arc<SharedFrameState>,
    render_thread: Option<JoinHandle<()>>,
    libmpv_path: PathBuf,
    render_mode: RenderMode,
    stream_origin_secs: Mutex<Option<f64>>,
}

unsafe impl Send for MpvPlayer {}
unsafe impl Sync for MpvPlayer {}

extern "C" fn on_mpv_render_update(cb_ctx: *mut c_void) {
    if cb_ctx.is_null() {
        return;
    }
    let shared = unsafe { &*(cb_ctx as *const SharedFrameState) };
    shared.dirty.store(true, Ordering::Release);
}

impl MpvPlayer {
    pub fn new(initial_width: usize, initial_height: usize) -> Result<Self> {
        Self::new_with_cache(initial_width, initial_height, 512)
    }

    pub fn new_with_cache(
        initial_width: usize,
        initial_height: usize,
        dvr_cache_mb: u32,
    ) -> Result<Self> {
        let libmpv_path = find_libmpv_path()?;
        info!(path = %libmpv_path.display(), "loading libmpv");
        let api = Arc::new(MpvApi::load(&libmpv_path)?);

        let handle = unsafe { (api.create)() };
        if handle.is_null() {
            return Err(anyhow!("mpv_create returned null"));
        }

        let force_sw = std::env::var("MACLIVE_RENDER_MODE")
            .map(|v| v.eq_ignore_ascii_case("sw"))
            .unwrap_or(false);

        set_option(&api, handle, "vo", "libmpv")?;
        set_option(
            &api,
            handle,
            "hwdec",
            if force_sw {
                "videotoolbox-copy"
            } else {
                "videotoolbox"
            },
        )?;
        let back_mb = dvr_cache_mb.clamp(64, 4096);
        let forward_mb = (back_mb / 2).clamp(64, 512);
        set_option(&api, handle, "keep-open", "yes")?;
        set_option(&api, handle, "cache", "yes")?;
        set_option(&api, handle, "force-seekable", "yes")?;
        set_option(&api, handle, "demuxer-max-bytes", &format!("{forward_mb}MiB"))?;
        set_option(&api, handle, "demuxer-max-back-bytes", &format!("{back_mb}MiB"))?;
        set_option(&api, handle, "cache-secs", "3600")?;
        set_option(&api, handle, "audio-client-name", "MacLive")?;
        set_option(&api, handle, "ytdl", "no")?;
        set_option(&api, handle, "msg-level", "all=warn")?;

        let rc = unsafe { (api.initialize)(handle) };
        if rc < 0 {
            unsafe { (api.terminate_destroy)(handle) };
            return Err(anyhow!("mpv_initialize failed: code {rc}"));
        }

        let shared = Arc::new(SharedFrameState {
            latest_frame: Mutex::new(None),
            color_grid: Mutex::new(None),
            frame_seq: AtomicU64::new(0),
            dirty: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            width: AtomicU64::new(initial_width.max(320) as u64),
            height: AtomicU64::new(initial_height.max(180) as u64),
        });

        let (init_tx, init_rx) = std::sync::mpsc::channel::<Result<RenderMode>>();
        let api_thread = api.clone();
        let shared_thread = shared.clone();
        let handle_addr = handle as usize;

        let render_thread = thread::Builder::new()
            .name("maclive-mpv-render".into())
            .spawn(move || {
                let handle = handle_addr as *mut MpvHandle;
                let init_w = shared_thread.width.load(Ordering::Relaxed) as usize;
                let init_h = shared_thread.height.load(Ordering::Relaxed) as usize;

                // 1. Try true GPU zero-copy path first (unless forced to SW via MACLIVE_RENDER_MODE=sw)
                if !force_sw {
                    match try_init_gpu_context(&api_thread, handle, init_w, init_h) {
                        Ok((mut gpu_pipe, render_ctx)) => {
                            let cb_ptr = Arc::as_ptr(&shared_thread) as *mut c_void;
                            unsafe {
                                (api_thread.render_context_set_update_callback)(
                                    render_ctx,
                                    Some(on_mpv_render_update),
                                    cb_ptr,
                                );
                            }
                            let _ = init_tx.send(Ok(RenderMode::GpuZeroCopy));
                            run_gpu_render_loop(
                                &api_thread,
                                handle,
                                render_ctx,
                                &mut gpu_pipe,
                                &shared_thread,
                            );
                            unsafe {
                                (api_thread.render_context_set_update_callback)(
                                    render_ctx,
                                    None,
                                    ptr::null_mut(),
                                );
                                (api_thread.render_context_free)(render_ctx);
                            }
                            return;
                        }
                        Err(e) => {
                            warn!(error = %e, "GPU zero-copy init failed, falling back to SW render");
                            let _ = set_property(&api_thread, handle, "hwdec", "videotoolbox-copy");
                        }
                    }
                }

                // 2. Proven Software fallback path (videotoolbox-copy -> BGRA -> NV12 CVPixelBuffer)
                match try_init_sw_context(&api_thread, handle) {
                    Ok(render_ctx) => {
                        let cb_ptr = Arc::as_ptr(&shared_thread) as *mut c_void;
                        unsafe {
                            (api_thread.render_context_set_update_callback)(
                                render_ctx,
                                Some(on_mpv_render_update),
                                cb_ptr,
                            );
                        }
                        let _ = init_tx.send(Ok(RenderMode::SoftwareFallback));
                        run_sw_render_loop(&api_thread, handle, render_ctx, &shared_thread);
                        unsafe {
                            (api_thread.render_context_set_update_callback)(
                                render_ctx,
                                None,
                                ptr::null_mut(),
                            );
                            (api_thread.render_context_free)(render_ctx);
                        }
                    }
                    Err(e) => {
                        let _ = init_tx.send(Err(e));
                    }
                }
            })?;

        let render_mode = match init_rx.recv() {
            Ok(Ok(mode)) => mode,
            Ok(Err(e)) => {
                shared.stop.store(true, Ordering::Release);
                let _ = render_thread.join();
                unsafe { (api.terminate_destroy)(handle) };
                return Err(e);
            }
            Err(_) => {
                shared.stop.store(true, Ordering::Release);
                let _ = render_thread.join();
                unsafe { (api.terminate_destroy)(handle) };
                return Err(anyhow!("mpv render thread terminated before init"));
            }
        };

        info!(mode = render_mode.as_str(), "mpv render pipeline ready");

        Ok(Self {
            api,
            handle,
            shared,
            render_thread: Some(render_thread),
            libmpv_path,
            render_mode,
            stream_origin_secs: Mutex::new(None),
        })
    }

    pub fn libmpv_path(&self) -> &Path {
        &self.libmpv_path
    }

    pub fn render_mode(&self) -> RenderMode {
        self.render_mode
    }

    pub fn load_url(&self, url: &str) -> Result<()> {
        self.load_url_with_audio(url, None)
    }

    pub fn load_url_with_audio(&self, url: &str, audio_url: Option<&str>) -> Result<()> {
        info!(url = %url, has_audio = audio_url.is_some(), "mpv loadfile");
        *self.stream_origin_secs.lock() = None;
        // IMPORTANT: Never use `set_property("audio-files", url)` because mpv splits string
        // path-list properties on `:` on macOS/Unix (corrupting `http://127.0.0.1:PORT/...`).
        // `change-list` passes each URL as an atomic list element without delimiter splitting.
        let _ = self.command(&["change-list", "audio-files", "clr", ""]);
        if let Some(audio) = audio_url.filter(|u| !u.trim().is_empty()) {
            let _ = self.command(&["change-list", "audio-files", "append", audio]);
        }
        self.command(&["loadfile", url, "replace"])
    }

    pub fn seek_relative(&self, seconds: f64) -> Result<()> {
        let arg = format!("{seconds:.2}");
        self.command(&["seek", &arg, "relative"])
    }

    pub fn seek_absolute(&self, seconds: f64) -> Result<()> {
        let arg = format!("{:.2}", seconds.max(0.0));
        self.command(&["seek", &arg, "absolute"])
    }

    pub fn seek_to_live_edge(&self) -> Result<()> {
        let tl = self.playback_timeline();
        let target = (tl.cache_end_secs - 0.4).max(tl.cache_start_secs);
        self.seek_absolute(target)
    }

    pub fn playback_timeline(&self) -> PlaybackTimeline {
        let current = get_property_f64(&self.api, self.handle, "time-pos").unwrap_or(0.0);
        let cache_time = get_property_f64(&self.api, self.handle, "demuxer-cache-time")
            .unwrap_or(current);
        let cache_end = cache_time.max(current);

        let range_start =
            get_property_f64(&self.api, self.handle, "demuxer-cache-state/seekable-ranges/0/start");
        let cache_start = if let Some(s) = range_start {
            s.min(current)
        } else {
            let mut origin = self.stream_origin_secs.lock();
            if origin.is_none() && current > 0.0 {
                *origin = Some(current);
            }
            origin.unwrap_or(0.0).min(current)
        };

        let duration_secs = get_property_f64(&self.api, self.handle, "duration")
            .filter(|d| d.is_finite() && *d > 0.5);

        PlaybackTimeline {
            current_secs: current,
            cache_start_secs: cache_start,
            cache_end_secs: cache_end,
            duration_secs,
        }
    }

    pub fn set_paused(&self, paused: bool) -> Result<()> {
        set_property(
            &self.api,
            self.handle,
            "pause",
            if paused { "yes" } else { "no" },
        )
    }

    pub fn set_volume(&self, vol: u32) -> Result<()> {
        set_property(
            &self.api,
            self.handle,
            "volume",
            &vol.clamp(0, 130).to_string(),
        )
    }

    pub fn set_stream_record(&self, output_path: Option<&Path>) -> Result<()> {
        let val = output_path
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        set_property(&self.api, self.handle, "stream-record", &val)
    }

    pub fn set_render_size(&self, width: usize, height: usize) {
        self.shared
            .width
            .store(width.max(320) as u64, Ordering::Relaxed);
        self.shared
            .height
            .store(height.max(180) as u64, Ordering::Relaxed);
        self.shared.dirty.store(true, Ordering::Release);
    }

    pub fn latest_frame(&self) -> Option<CVPixelBuffer> {
        self.shared.latest_frame.lock().as_ref().map(|f| f.0.clone())
    }

    pub fn latest_color_grid(&self) -> Option<FrameColorGrid> {
        self.shared.color_grid.lock().clone()
    }

    /// Returns the decoded display aspect dimensions `(width, height)` once video starts playing.
    pub fn video_dimensions(&self) -> Option<(f64, f64)> {
        let w = get_property_f64(&self.api, self.handle, "dwidth")?;
        let h = get_property_f64(&self.api, self.handle, "dheight")?;
        if w >= 64.0 && h >= 64.0 {
            Some((w, h))
        } else {
            None
        }
    }

    pub fn frame_count(&self) -> u64 {
        self.shared.frame_seq.load(Ordering::Acquire)
    }

    pub fn playback_health(&self) -> PlaybackHealth {
        PlaybackHealth {
            eof_reached: get_property_bool(&self.api, self.handle, "eof-reached").unwrap_or(false),
            paused_for_cache: get_property_bool(&self.api, self.handle, "paused-for-cache")
                .unwrap_or(false),
            core_idle: get_property_bool(&self.api, self.handle, "core-idle").unwrap_or(false),
        }
    }

    fn command(&self, args: &[&str]) -> Result<()> {
        let c_strings: Vec<CString> = args
            .iter()
            .map(|s| CString::new(*s))
            .collect::<std::result::Result<_, _>>()?;
        let mut ptrs: Vec<*const i8> = c_strings.iter().map(|s| s.as_ptr()).collect();
        ptrs.push(ptr::null());
        let rc = unsafe { (self.api.command)(self.handle, ptrs.as_mut_ptr()) };
        if rc < 0 {
            return Err(anyhow!("mpv_command({args:?}) failed with code {rc}"));
        }
        Ok(())
    }
}

impl Drop for MpvPlayer {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        if let Some(join) = self.render_thread.take() {
            let _ = join.join();
        }
        if !self.handle.is_null() {
            unsafe {
                (self.api.terminate_destroy)(self.handle);
            }
            self.handle = ptr::null_mut();
        }
    }
}

fn try_init_gpu_context(
    api: &MpvApi,
    handle: *mut MpvHandle,
    init_w: usize,
    init_h: usize,
) -> Result<(GpuZeroCopyPipeline, *mut MpvRenderContext)> {
    let gpu_pipe = GpuZeroCopyPipeline::new(init_w, init_h)?;
    gpu_pipe.make_current();

    let api_type = CString::new("opengl")?;
    let mut gl_init = MpvOpenGlInitParams {
        get_proc_address: gl_get_proc_address,
        get_proc_address_ctx: gpu_pipe.proc_address_ctx(),
    };
    let mut params = [
        mpv_ffi::MpvRenderParam {
            r#type: mpv_ffi::MPV_RENDER_PARAM_API_TYPE,
            data: api_type.as_ptr() as *mut c_void,
        },
        mpv_ffi::MpvRenderParam {
            r#type: mpv_ffi::MPV_RENDER_PARAM_OPENGL_INIT_PARAMS,
            data: (&mut gl_init as *mut MpvOpenGlInitParams) as *mut c_void,
        },
        mpv_ffi::MpvRenderParam {
            r#type: mpv_ffi::MPV_RENDER_PARAM_INVALID,
            data: ptr::null_mut(),
        },
    ];
    let mut render_ctx: *mut MpvRenderContext = ptr::null_mut();
    let rc = unsafe { (api.render_context_create)(&mut render_ctx, handle, params.as_mut_ptr()) };
    if rc < 0 || render_ctx.is_null() {
        return Err(anyhow!("mpv_render_context_create(opengl) failed: code {rc}"));
    }
    Ok((gpu_pipe, render_ctx))
}

fn try_init_sw_context(api: &MpvApi, handle: *mut MpvHandle) -> Result<*mut MpvRenderContext> {
    let api_type = CString::new("sw")?;
    let mut params = [
        mpv_ffi::MpvRenderParam {
            r#type: mpv_ffi::MPV_RENDER_PARAM_API_TYPE,
            data: api_type.as_ptr() as *mut c_void,
        },
        mpv_ffi::MpvRenderParam {
            r#type: mpv_ffi::MPV_RENDER_PARAM_INVALID,
            data: ptr::null_mut(),
        },
    ];
    let mut render_ctx: *mut MpvRenderContext = ptr::null_mut();
    let rc = unsafe { (api.render_context_create)(&mut render_ctx, handle, params.as_mut_ptr()) };
    if rc < 0 || render_ctx.is_null() {
        return Err(anyhow!("mpv_render_context_create(sw) failed: code {rc}"));
    }
    Ok(render_ctx)
}

fn drain_mpv_events(api: &MpvApi, handle: *mut MpvHandle, shared: &SharedFrameState) {
    loop {
        let ev = unsafe { (api.wait_event)(handle, 0.0) };
        if ev.is_null() {
            break;
        }
        let event_id = unsafe { (*ev).event_id };
        if event_id == 0 {
            break;
        }
        if event_id == mpv_ffi::MPV_EVENT_SHUTDOWN {
            shared.stop.store(true, Ordering::Release);
            break;
        }
    }
}

fn run_gpu_render_loop(
    api: &MpvApi,
    handle: *mut MpvHandle,
    render_ctx: *mut MpvRenderContext,
    gpu_pipe: &mut GpuZeroCopyPipeline,
    shared: &SharedFrameState,
) {
    gpu_pipe.make_current();
    let mut last_grid_sample = Instant::now() - Duration::from_secs(1);

    while !shared.stop.load(Ordering::Acquire) {
        drain_mpv_events(api, handle, shared);

        if !shared.dirty.swap(false, Ordering::AcqRel) {
            thread::sleep(std::time::Duration::from_millis(3));
            continue;
        }

        let target_w = shared.width.load(Ordering::Relaxed) as usize;
        let target_h = shared.height.load(Ordering::Relaxed) as usize;
        if let Err(e) = gpu_pipe.ensure_size(target_w, target_h) {
            warn!(error = %e, "gpu_pipe.ensure_size failed");
            continue;
        }
        let (w, h) = gpu_pipe.dimensions();

        let mut fbo = MpvOpenGlFbo {
            fbo: gpu_pipe.mpv_fbo(),
            w: w as c_int,
            h: h as c_int,
            internal_format: 0x8058, // GL_RGBA8
        };
        // FLIP_Y = 0 keeps mpv's FBO row order aligned with our IOSurface/Metal top-down display.
        let mut flip_y: c_int = 0;
        let mut render_params = [
            mpv_ffi::MpvRenderParam {
                r#type: mpv_ffi::MPV_RENDER_PARAM_OPENGL_FBO,
                data: (&mut fbo as *mut MpvOpenGlFbo) as *mut c_void,
            },
            mpv_ffi::MpvRenderParam {
                r#type: mpv_ffi::MPV_RENDER_PARAM_FLIP_Y,
                data: (&mut flip_y as *mut c_int) as *mut c_void,
            },
            mpv_ffi::MpvRenderParam {
                r#type: mpv_ffi::MPV_RENDER_PARAM_INVALID,
                data: ptr::null_mut(),
            },
        ];

        let r = unsafe { (api.render_context_render)(render_ctx, render_params.as_mut_ptr()) };
        if r >= 0 {
            let pb = gpu_pipe.convert_mpv_tex_to_nv12();
            if last_grid_sample.elapsed() >= Duration::from_millis(80) {
                last_grid_sample = Instant::now();
                if let Some(grid) = sample_nv12_color_grid(&pb) {
                    *shared.color_grid.lock() = Some(grid);
                }
            }
            *shared.latest_frame.lock() = Some(SendPixelBuffer(pb));
            shared.frame_seq.fetch_add(1, Ordering::Release);
            unsafe { (api.render_context_report_swap)(render_ctx) };
        } else {
            debug!(code = r, "mpv_render_context_render(opengl) returned error");
        }
    }
}

fn run_sw_render_loop(
    api: &MpvApi,
    handle: *mut MpvHandle,
    render_ctx: *mut MpvRenderContext,
    shared: &SharedFrameState,
) {
    let fmt = CString::new("bgra").unwrap();
    let mut pool: Vec<CVPixelBuffer> = Vec::new();
    let mut pool_dims = (0usize, 0usize);
    let mut pool_idx = 0usize;
    let mut bgra_scratch: Vec<u8> = Vec::new();
    let mut last_grid_sample = Instant::now() - Duration::from_secs(1);

    while !shared.stop.load(Ordering::Acquire) {
        drain_mpv_events(api, handle, shared);

        if !shared.dirty.swap(false, Ordering::AcqRel) {
            thread::sleep(std::time::Duration::from_millis(4));
            continue;
        }

        let w = (shared.width.load(Ordering::Relaxed) as usize).clamp(320, 3840) & !1;
        let h = (shared.height.load(Ordering::Relaxed) as usize).clamp(180, 2160) & !1;

        if pool_dims != (w, h) || pool.is_empty() {
            pool.clear();
            for _ in 0..3 {
                match maclive_macos::create_nv12_full_range_pixel_buffer(w, h) {
                    Ok(pb) => pool.push(pb),
                    Err(e) => {
                        warn!(error = %e, "failed to allocate NV12 CVPixelBuffer");
                        break;
                    }
                }
            }
            bgra_scratch.resize(w * h * 4, 0);
            pool_dims = (w, h);
            pool_idx = 0;
        }

        if pool.is_empty() {
            continue;
        }

        let pb = pool[pool_idx % pool.len()].clone();
        pool_idx = pool_idx.wrapping_add(1);

        let r = unsafe {
            let mut size_arr: [c_int; 2] = [w as c_int, h as c_int];
            let mut stride_val: usize = w * 4;

            let mut render_params = [
                mpv_ffi::MpvRenderParam {
                    r#type: mpv_ffi::MPV_RENDER_PARAM_SW_SIZE,
                    data: size_arr.as_mut_ptr() as *mut c_void,
                },
                mpv_ffi::MpvRenderParam {
                    r#type: mpv_ffi::MPV_RENDER_PARAM_SW_FORMAT,
                    data: fmt.as_ptr() as *mut c_void,
                },
                mpv_ffi::MpvRenderParam {
                    r#type: mpv_ffi::MPV_RENDER_PARAM_SW_STRIDE,
                    data: (&mut stride_val as *mut usize) as *mut c_void,
                },
                mpv_ffi::MpvRenderParam {
                    r#type: mpv_ffi::MPV_RENDER_PARAM_SW_POINTER,
                    data: bgra_scratch.as_mut_ptr() as *mut c_void,
                },
                mpv_ffi::MpvRenderParam {
                    r#type: mpv_ffi::MPV_RENDER_PARAM_INVALID,
                    data: ptr::null_mut(),
                },
            ];

            (api.render_context_render)(render_ctx, render_params.as_mut_ptr())
        };

        if r >= 0 {
            unsafe {
                pb.lock_base_address(0);
                let y_ptr = pb.get_base_address_of_plane(0) as *mut u8;
                let y_stride = pb.get_bytes_per_row_of_plane(0);
                let uv_ptr = pb.get_base_address_of_plane(1) as *mut u8;
                let uv_stride = pb.get_bytes_per_row_of_plane(1);

                if !y_ptr.is_null() && !uv_ptr.is_null() {
                    let y_plane = std::slice::from_raw_parts_mut(y_ptr, y_stride * h);
                    let uv_plane = std::slice::from_raw_parts_mut(uv_ptr, uv_stride * (h / 2));
                    bgra_to_nv12_full_range(
                        &bgra_scratch,
                        w,
                        h,
                        y_plane,
                        y_stride,
                        uv_plane,
                        uv_stride,
                    );
                }
                pb.unlock_base_address(0);

                if last_grid_sample.elapsed() >= Duration::from_millis(80) {
                    last_grid_sample = Instant::now();
                    if let Some(grid) = sample_nv12_color_grid(&pb) {
                        *shared.color_grid.lock() = Some(grid);
                    }
                }
                *shared.latest_frame.lock() = Some(SendPixelBuffer(pb));
                shared.frame_seq.fetch_add(1, Ordering::Release);
                (api.render_context_report_swap)(render_ctx);
            }
        } else {
            debug!(code = r, "mpv_render_context_render(sw) returned error");
        }
    }
}

fn set_option(api: &MpvApi, handle: *mut MpvHandle, name: &str, val: &str) -> Result<()> {
    let cname = CString::new(name)?;
    let cval = CString::new(val)?;
    let rc = unsafe { (api.set_option_string)(handle, cname.as_ptr(), cval.as_ptr()) };
    if rc < 0 {
        let err_str = unsafe {
            let p = (api.error_string)(rc);
            if p.is_null() {
                format!("code {rc}")
            } else {
                CStr::from_ptr(p).to_string_lossy().into_owned()
            }
        };
        return Err(anyhow!("mpv set_option({name}={val}) failed: {err_str}"));
    }
    Ok(())
}

fn set_property(api: &MpvApi, handle: *mut MpvHandle, name: &str, val: &str) -> Result<()> {
    let cname = CString::new(name)?;
    let cval = CString::new(val)?;
    let rc = unsafe { (api.set_property_string)(handle, cname.as_ptr(), cval.as_ptr()) };
    if rc < 0 {
        return Err(anyhow!("mpv set_property({name}={val}) failed: code {rc}"));
    }
    Ok(())
}

fn get_property_bool(api: &MpvApi, handle: *mut MpvHandle, name: &str) -> Option<bool> {
    let k = CString::new(name).ok()?;
    let mut val: c_int = 0;
    let rc = unsafe {
        (api.get_property)(
            handle,
            k.as_ptr(),
            mpv_ffi::MPV_FORMAT_FLAG,
            (&mut val as *mut c_int) as *mut c_void,
        )
    };
    if rc >= 0 {
        Some(val != 0)
    } else {
        None
    }
}

fn get_property_f64(api: &MpvApi, handle: *mut MpvHandle, name: &str) -> Option<f64> {
    let k = CString::new(name).ok()?;
    let mut val: f64 = 0.0;
    let rc = unsafe {
        (api.get_property)(
            handle,
            k.as_ptr(),
            mpv_ffi::MPV_FORMAT_DOUBLE,
            (&mut val as *mut f64) as *mut c_void,
        )
    };
    if rc >= 0 && val.is_finite() {
        Some(val)
    } else {
        None
    }
}

/// Samples a lightweight 32×18 RGB grid from an NV12 full-range (`420f`) `CVPixelBuffer`.
fn sample_nv12_color_grid(pb: &CVPixelBuffer) -> Option<FrameColorGrid> {
    let w = pb.get_width();
    let h = pb.get_height();
    if w < 2 || h < 2 {
        return None;
    }

    unsafe {
        if pb.lock_base_address(kCVPixelBufferLock_ReadOnly) != 0 {
            return None;
        }
        let y_ptr = pb.get_base_address_of_plane(0) as *const u8;
        let uv_ptr = pb.get_base_address_of_plane(1) as *const u8;
        let y_stride = pb.get_bytes_per_row_of_plane(0);
        let uv_stride = pb.get_bytes_per_row_of_plane(1);

        let result = if !y_ptr.is_null() && !uv_ptr.is_null() && y_stride >= w && uv_stride >= w {
            let mut rgb = Vec::with_capacity(COLOR_GRID_W * COLOR_GRID_H);
            for gy in 0..COLOR_GRID_H {
                let py = ((gy * h + h / 2) / COLOR_GRID_H).min(h - 1);
                let uv_row = uv_ptr.add((py / 2) * uv_stride);
                let y_row = y_ptr.add(py * y_stride);
                for gx in 0..COLOR_GRID_W {
                    let px = ((gx * w + w / 2) / COLOR_GRID_W).min(w - 1);
                    let y = *y_row.add(px) as f32;
                    let uv_col = px & !1;
                    let cb = *uv_row.add(uv_col) as f32 - 128.0;
                    let cr = *uv_row.add(uv_col + 1) as f32 - 128.0;

                    // Full-range BT.601 YCbCr -> RGB
                    let r = (y + 1.402 * cr).clamp(0.0, 255.0) as u8;
                    let g = (y - 0.344136 * cb - 0.714136 * cr).clamp(0.0, 255.0) as u8;
                    let b = (y + 1.772 * cb).clamp(0.0, 255.0) as u8;
                    rgb.push([r, g, b]);
                }
            }
            Some(FrameColorGrid { rgb })
        } else {
            None
        };

        let _ = pb.unlock_base_address(kCVPixelBufferLock_ReadOnly);
        result
    }
}

/// Software fallback: converts BGRA8888 to BT.601 full-range NV12 (`420f`).
fn bgra_to_nv12_full_range(
    bgra: &[u8],
    width: usize,
    height: usize,
    y_plane: &mut [u8],
    y_stride: usize,
    uv_plane: &mut [u8],
    uv_stride: usize,
) {
    let row_bytes = width * 4;
    for row in (0..height).step_by(2) {
        let src0 = &bgra[row * row_bytes..(row + 1) * row_bytes];
        let src1 = &bgra[(row + 1) * row_bytes..(row + 2) * row_bytes];
        let (y0_row, y1_row) =
            y_plane[row * y_stride..(row + 2) * y_stride].split_at_mut(y_stride);
        let y0 = &mut y0_row[..width];
        let y1 = &mut y1_row[..width];
        let uv = &mut uv_plane[(row / 2) * uv_stride..(row / 2) * uv_stride + width];

        for pair in 0..(width / 2) {
            let x0 = pair * 2;
            let o0 = x0 * 4;
            let o1 = o0 + 4;

            let b00 = src0[o0] as i32;
            let g00 = src0[o0 + 1] as i32;
            let r00 = src0[o0 + 2] as i32;

            let b01 = src0[o1] as i32;
            let g01 = src0[o1 + 1] as i32;
            let r01 = src0[o1 + 2] as i32;

            let b10 = src1[o0] as i32;
            let g10 = src1[o0 + 1] as i32;
            let r10 = src1[o0 + 2] as i32;

            let b11 = src1[o1] as i32;
            let g11 = src1[o1 + 1] as i32;
            let r11 = src1[o1 + 2] as i32;

            y0[x0] = ((77 * r00 + 150 * g00 + 29 * b00 + 128) >> 8).clamp(0, 255) as u8;
            y0[x0 + 1] = ((77 * r01 + 150 * g01 + 29 * b01 + 128) >> 8).clamp(0, 255) as u8;
            y1[x0] = ((77 * r10 + 150 * g10 + 29 * b10 + 128) >> 8).clamp(0, 255) as u8;
            y1[x0 + 1] = ((77 * r11 + 150 * g11 + 29 * b11 + 128) >> 8).clamp(0, 255) as u8;

            let r_avg = (r00 + r01 + r10 + r11 + 2) >> 2;
            let g_avg = (g00 + g01 + g10 + g11 + 2) >> 2;
            let b_avg = (b00 + b01 + b10 + b11 + 2) >> 2;

            let cb = 128 + ((-43 * r_avg - 85 * g_avg + 128 * b_avg + 128) >> 8);
            let cr = 128 + ((128 * r_avg - 107 * g_avg - 21 * b_avg + 128) >> 8);
            uv[x0] = cb.clamp(0, 255) as u8;
            uv[x0 + 1] = cr.clamp(0, 255) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bgra_to_nv12_white_and_black() {
        let bgra = [255u8; 2 * 2 * 4];
        let mut y = [0u8; 4];
        let mut uv = [0u8; 2];
        bgra_to_nv12_full_range(&bgra, 2, 2, &mut y, 2, &mut uv, 2);
        assert_eq!(y, [255, 255, 255, 255]);
        assert!((uv[0] as i32 - 128).abs() <= 1);
        assert!((uv[1] as i32 - 128).abs() <= 1);
    }

    #[test]
    fn adaptive_inverted_danmaku_maintains_high_contrast_everywhere() {
        let luma = |c: [f32; 3]| 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
        // Dark background -> crisp bright text
        let on_black = compute_adaptive_inverted_rgb(0.0, 0.0, 0.0);
        assert!(luma(on_black) >= 225.0);
        // Bright white background -> deep dark ink text
        let on_white = compute_adaptive_inverted_rgb(255.0, 255.0, 255.0);
        assert!(luma(on_white) <= 30.0);
        // Mid-gray background -> never gray-on-gray!
        let on_gray = compute_adaptive_inverted_rgb(128.0, 128.0, 128.0);
        assert!((luma(on_gray) - 128.0).abs() >= 90.0);
    }

    #[tokio::test]
    #[ignore]
    async fn live_diag_bilibili_4k_playback() {
        let cookie = maclive_macos::load_cookie("bilibili.com").unwrap_or_default();
        let ua = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

        let client = reqwest::Client::builder().user_agent(ua).build().unwrap();
        let view: serde_json::Value = client
            .get("https://api.bilibili.com/x/web-interface/view?bvid=BV1R1e4zKEh1")
            .header("Referer", "https://www.bilibili.com/")
            .header("Cookie", &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let cid = view["data"]["cid"].as_u64().unwrap();
        let play: serde_json::Value = client
            .get(format!("https://api.bilibili.com/x/player/playurl?bvid=BV1R1e4zKEh1&cid={cid}&qn=120&fnval=4048&fourk=1"))
            .header("Referer", "https://www.bilibili.com/")
            .header("Cookie", &cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let videos = play["data"]["dash"]["video"].as_array().unwrap();
        let audios = play["data"]["dash"]["audio"].as_array().unwrap();
        let audio_url = audios[0]["baseUrl"].as_str().unwrap().to_string();

        let proxy = proxy::StreamProxy::start().await.unwrap();
        let mut hdrs = std::collections::HashMap::new();
        hdrs.insert("Referer".into(), "https://www.bilibili.com/video/BV1R1e4zKEh1".into());
        hdrs.insert("Origin".into(), "https://www.bilibili.com".into());
        hdrs.insert("User-Agent".into(), ua.into());
        if !cookie.is_empty() {
            hdrs.insert("Cookie".into(), cookie.clone());
        }

        let player = MpvPlayer::new(1280, 720).unwrap();
        let _ = set_property(&player.api, player.handle, "ao", "null");

        for (label, target_id, target_codec) in [
            ("4K AVC (120/7)", 120u64, 7u64),
            ("4K HEVC (120/12)", 120u64, 12u64),
            ("4K HDR HEVC (125/12)", 125u64, 12u64),
        ] {
            let Some(v) = videos.iter().find(|v| {
                v["id"].as_u64() == Some(target_id) && v["codecid"].as_u64() == Some(target_codec)
            }) else {
                println!("SKIP {label}: not found");
                continue;
            };
            let v_url = v["baseUrl"].as_str().unwrap().to_string();
            let pv = proxy
                .register_stream(v_url, hdrs.clone(), &maclive_core::ProxyPolicy::InheritSystem)
                .unwrap();
            let pa = proxy
                .register_stream(audio_url.clone(), hdrs.clone(), &maclive_core::ProxyPolicy::InheritSystem)
                .unwrap();
            let f0 = player.frame_count();
            player.load_url_with_audio(&pv, Some(&pa)).unwrap();
            tokio::time::sleep(Duration::from_secs(4)).await;
            let f1 = player.frame_count();
            let dims = player.video_dimensions();
            let tl = player.playback_timeline();
            let aid = get_property_f64(&player.api, player.handle, "aid");
            let vid = get_property_f64(&player.api, player.handle, "vid");
            let drops = get_property_f64(&player.api, player.handle, "frame-drop-count");
            let fps = get_property_f64(&player.api, player.handle, "estimated-vf-fps");
            println!(
                "RESULT {label}: frames={} dims={:?} tl={:?} vid={:?} aid={:?} fps={:?} drops={:?}",
                f1.saturating_sub(f0),
                dims,
                tl,
                vid,
                aid,
                fps,
                drops
            );
        }
    }

    #[tokio::test]
    #[ignore]
    async fn live_diag_youtube_live_playback() {
        let ua_web = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
        let ua_and = "com.google.android.youtube/20.10.38 (Linux; U; Android 14) gzip";
        let vid = "wnPUOvn2kZI";

        let mut b = reqwest::Client::builder().user_agent(ua_web);
        if let Some(sp) = maclive_macos::detect_system_proxy() {
            println!("System proxy detected: {sp}");
            if let Ok(p) = reqwest::Proxy::all(&sp) {
                b = b.proxy(p);
            }
        }
        let client = b.build().unwrap();
        let html = client
            .get(format!("https://www.youtube.com/watch?v={vid}"))
            .header("Accept-Language", "en-US,en;q=0.9")
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        let extract = |marker: &str| -> Option<String> {
            let start = html.find(marker)? + marker.len();
            let end = html[start..].find('"')?;
            Some(html[start..start + end].to_string())
        };
        let key = extract("\"INNERTUBE_API_KEY\":\"").unwrap();
        let vis = extract("\"VISITOR_DATA\":\"").unwrap_or_default();

        let pjson: serde_json::Value = client
            .post(format!("https://www.youtube.com/youtubei/v1/player?key={key}&prettyPrint=false"))
            .header("User-Agent", ua_and)
            .header("X-YouTube-Client-Name", "3")
            .header("X-YouTube-Client-Version", "20.10.38")
            .header("X-Goog-Visitor-Id", &vis)
            .json(&serde_json::json!({
                "videoId": vid,
                "context": { "client": {
                    "clientName": "ANDROID",
                    "clientVersion": "20.10.38",
                    "androidSdkVersion": 34,
                    "osName": "Android",
                    "osVersion": "14",
                    "hl": "en",
                    "gl": "US",
                    "visitorData": vis
                }},
                "contentCheckOk": true,
                "racyCheckOk": true
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let master_url = pjson["streamingData"]["hlsManifestUrl"].as_str().unwrap().to_string();
        let master = client
            .get(&master_url)
            .header("User-Agent", ua_and)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        let variant_url = master
            .lines()
            .map(str::trim)
            .filter(|l| l.starts_with("http"))
            .last()
            .unwrap()
            .to_string();
        println!("Playing ANDROID variant: {}", &variant_url[..variant_url.len().min(160)]);

        let proxy = proxy::StreamProxy::start().await.unwrap();
        let mut hdrs = std::collections::HashMap::new();
        hdrs.insert("User-Agent".into(), ua_and.into());
        let local_url = proxy
            .register_stream(variant_url, hdrs, &maclive_core::ProxyPolicy::InheritSystem)
            .unwrap();

        let player = MpvPlayer::new(1280, 720).unwrap();
        let _ = set_property(&player.api, player.handle, "ao", "null");
        player.load_url(&local_url).unwrap();

        let mut last_frames = 0u64;
        for step in 1..=12 {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let f = player.frame_count();
            let tl = player.playback_timeline();
            let eof = get_property_bool(&player.api, player.handle, "eof-reached");
            let idle = get_property_bool(&player.api, player.handle, "core-idle");
            let pfc = get_property_bool(&player.api, player.handle, "paused-for-cache");
            let fps = get_property_f64(&player.api, player.handle, "estimated-vf-fps");
            println!(
                "t={:3}s df={:4} pos={:.1}s cache_end={:.1}s eof={:?} idle={:?} pfc={:?} fps={:?}",
                step * 5,
                f.saturating_sub(last_frames),
                tl.current_secs,
                tl.cache_end_secs,
                eof,
                idle,
                pfc,
                fps
            );
            last_frames = f;
        }
    }
}
