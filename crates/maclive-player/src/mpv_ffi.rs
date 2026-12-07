use anyhow::{Context, Result};
use libloading::Library;
use std::ffi::{c_char, c_double, c_int, c_void};
use std::path::Path;

#[repr(C)]
pub struct MpvHandle {
    _private: [u8; 0],
}

#[repr(C)]
pub struct MpvRenderContext {
    _private: [u8; 0],
}

#[repr(C)]
pub struct MpvEvent {
    pub event_id: c_int,
    pub error: c_int,
    pub reply_userdata: u64,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct MpvRenderParam {
    pub r#type: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct MpvOpenGlInitParams {
    pub get_proc_address:
        unsafe extern "C" fn(ctx: *mut c_void, name: *const c_char) -> *mut c_void,
    pub get_proc_address_ctx: *mut c_void,
}

#[repr(C)]
pub struct MpvOpenGlFbo {
    pub fbo: c_int,
    pub w: c_int,
    pub h: c_int,
    pub internal_format: c_int,
}

pub const MPV_EVENT_SHUTDOWN: c_int = 1;
pub const MPV_FORMAT_FLAG: c_int = 3;
pub const MPV_FORMAT_DOUBLE: c_int = 5;

pub const MPV_RENDER_PARAM_INVALID: c_int = 0;
pub const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
pub const MPV_RENDER_PARAM_OPENGL_INIT_PARAMS: c_int = 2;
pub const MPV_RENDER_PARAM_OPENGL_FBO: c_int = 3;
pub const MPV_RENDER_PARAM_FLIP_Y: c_int = 4;
pub const MPV_RENDER_PARAM_SW_SIZE: c_int = 17;
pub const MPV_RENDER_PARAM_SW_FORMAT: c_int = 18;
pub const MPV_RENDER_PARAM_SW_STRIDE: c_int = 19;
pub const MPV_RENDER_PARAM_SW_POINTER: c_int = 20;

pub type RenderUpdateFn = extern "C" fn(cb_ctx: *mut c_void);

pub struct MpvApi {
    _lib: Library,
    pub create: unsafe extern "C" fn() -> *mut MpvHandle,
    pub initialize: unsafe extern "C" fn(*mut MpvHandle) -> c_int,
    pub terminate_destroy: unsafe extern "C" fn(*mut MpvHandle),
    pub set_option_string:
        unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int,
    pub set_property_string:
        unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int,
    pub get_property:
        unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int,
    pub command: unsafe extern "C" fn(*mut MpvHandle, *mut *const c_char) -> c_int,
    pub wait_event: unsafe extern "C" fn(*mut MpvHandle, c_double) -> *mut MpvEvent,
    pub error_string: unsafe extern "C" fn(c_int) -> *const c_char,
    pub render_context_create:
        unsafe extern "C" fn(*mut *mut MpvRenderContext, *mut MpvHandle, *mut MpvRenderParam) -> c_int,
    pub render_context_set_update_callback:
        unsafe extern "C" fn(*mut MpvRenderContext, Option<RenderUpdateFn>, *mut c_void),
    pub render_context_render:
        unsafe extern "C" fn(*mut MpvRenderContext, *mut MpvRenderParam) -> c_int,
    pub render_context_report_swap: unsafe extern "C" fn(*mut MpvRenderContext),
    pub render_context_free: unsafe extern "C" fn(*mut MpvRenderContext),
}

unsafe impl Send for MpvApi {}
unsafe impl Sync for MpvApi {}

impl MpvApi {
    pub fn load(path: &Path) -> Result<Self> {
        unsafe {
            let lib = Library::new(path)
                .with_context(|| format!("failed to dlopen libmpv at {}", path.display()))?;

            let create = *lib.get(b"mpv_create\0")?;
            let initialize = *lib.get(b"mpv_initialize\0")?;
            let terminate_destroy = *lib.get(b"mpv_terminate_destroy\0")?;
            let set_option_string = *lib.get(b"mpv_set_option_string\0")?;
            let set_property_string = *lib.get(b"mpv_set_property_string\0")?;
            let get_property = *lib.get(b"mpv_get_property\0")?;
            let command = *lib.get(b"mpv_command\0")?;
            let wait_event = *lib.get(b"mpv_wait_event\0")?;
            let error_string = *lib.get(b"mpv_error_string\0")?;
            let render_context_create = *lib.get(b"mpv_render_context_create\0")?;
            let render_context_set_update_callback =
                *lib.get(b"mpv_render_context_set_update_callback\0")?;
            let render_context_render = *lib.get(b"mpv_render_context_render\0")?;
            let render_context_report_swap = *lib.get(b"mpv_render_context_report_swap\0")?;
            let render_context_free = *lib.get(b"mpv_render_context_free\0")?;

            Ok(Self {
                _lib: lib,
                create,
                initialize,
                terminate_destroy,
                set_option_string,
                set_property_string,
                get_property,
                command,
                wait_event,
                error_string,
                render_context_create,
                render_context_set_update_callback,
                render_context_render,
                render_context_report_swap,
                render_context_free,
            })
        }
    }
}
