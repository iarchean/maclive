use anyhow::{Result, anyhow};
use core_video::pixel_buffer::CVPixelBuffer;
use libloading::Library;
use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::ptr;

type GLenum = c_uint;
type GLint = c_int;
type GLuint = c_uint;
type GLsizei = c_int;

type CGLPixelFormatObj = *mut c_void;
type CGLContextObj = *mut c_void;
type IOSurfaceRef = *mut c_void;
type CGLError = c_int;

const K_CGL_NO_ERROR: CGLError = 0;
const K_CGL_PFA_ACCELERATED: c_int = 73;
const K_CGL_PFA_ALLOW_OFFLINE_RENDERERS: c_int = 96;
const K_CGL_PFA_OPENGL_PROFILE: c_int = 99;
const K_CGL_OGLP_VERSION_3_2_CORE: c_int = 0x3200;

const GL_TEXTURE_2D: GLenum = 0x0DE1;
const GL_TEXTURE_RECTANGLE: GLenum = 0x84F5;
const GL_TEXTURE0: GLenum = 0x84C0;
const GL_RGBA8: GLenum = 0x8058;
const GL_RGBA: GLenum = 0x1908;
const GL_R8: GLenum = 0x8229;
const GL_RED: GLenum = 0x1903;
const GL_RG8: GLenum = 0x822B;
const GL_RG: GLenum = 0x8227;
const GL_UNSIGNED_BYTE: GLenum = 0x1401;
const GL_LINEAR: GLint = 0x2601;
const GL_CLAMP_TO_EDGE: GLint = 0x812F;
const GL_TEXTURE_MIN_FILTER: GLenum = 0x2801;
const GL_TEXTURE_MAG_FILTER: GLenum = 0x2800;
const GL_TEXTURE_WRAP_S: GLenum = 0x2802;
const GL_TEXTURE_WRAP_T: GLenum = 0x2803;

const GL_FRAMEBUFFER: GLenum = 0x8D40;
const GL_COLOR_ATTACHMENT0: GLenum = 0x8CE0;
const GL_FRAMEBUFFER_COMPLETE: GLenum = 0x8CD5;

const GL_VERTEX_SHADER: GLenum = 0x8B31;
const GL_FRAGMENT_SHADER: GLenum = 0x8B30;
const GL_COMPILE_STATUS: GLenum = 0x8B81;
const GL_LINK_STATUS: GLenum = 0x8B82;
const GL_TRIANGLES: GLenum = 0x0004;
const GL_BLEND: GLenum = 0x0BE2;
const GL_DEPTH_TEST: GLenum = 0x0B71;
const GL_SCISSOR_TEST: GLenum = 0x0C11;

#[link(name = "OpenGL", kind = "framework")]
unsafe extern "C" {
    fn CGLChoosePixelFormat(
        attribs: *const c_int,
        pix: *mut CGLPixelFormatObj,
        npix: *mut c_int,
    ) -> CGLError;
    fn CGLDestroyPixelFormat(pix: CGLPixelFormatObj) -> CGLError;
    fn CGLCreateContext(
        pix: CGLPixelFormatObj,
        share: CGLContextObj,
        ctx: *mut CGLContextObj,
    ) -> CGLError;
    fn CGLDestroyContext(ctx: CGLContextObj) -> CGLError;
    fn CGLSetCurrentContext(ctx: CGLContextObj) -> CGLError;
    fn CGLTexImageIOSurface2D(
        ctx: CGLContextObj,
        target: GLenum,
        internal_format: GLenum,
        width: GLsizei,
        height: GLsizei,
        format: GLenum,
        r#type: GLenum,
        io_surface: IOSurfaceRef,
        plane: GLuint,
    ) -> CGLError;

    fn glGenFramebuffers(n: GLsizei, framebuffers: *mut GLuint);
    fn glDeleteFramebuffers(n: GLsizei, framebuffers: *const GLuint);
    fn glBindFramebuffer(target: GLenum, framebuffer: GLuint);
    fn glFramebufferTexture2D(
        target: GLenum,
        attachment: GLenum,
        textarget: GLenum,
        texture: GLuint,
        level: GLint,
    );
    fn glCheckFramebufferStatus(target: GLenum) -> GLenum;

    fn glGenTextures(n: GLsizei, textures: *mut GLuint);
    fn glDeleteTextures(n: GLsizei, textures: *const GLuint);
    fn glActiveTexture(texture: GLenum);
    fn glBindTexture(target: GLenum, texture: GLuint);
    fn glTexImage2D(
        target: GLenum,
        level: GLint,
        internalformat: GLint,
        width: GLsizei,
        height: GLsizei,
        border: GLint,
        format: GLenum,
        r#type: GLenum,
        pixels: *const c_void,
    );
    fn glTexParameteri(target: GLenum, pname: GLenum, param: GLint);

    fn glGenVertexArrays(n: GLsizei, arrays: *mut GLuint);
    fn glDeleteVertexArrays(n: GLsizei, arrays: *const GLuint);
    fn glBindVertexArray(array: GLuint);

    fn glCreateShader(r#type: GLenum) -> GLuint;
    fn glShaderSource(
        shader: GLuint,
        count: GLsizei,
        string: *const *const c_char,
        length: *const GLint,
    );
    fn glCompileShader(shader: GLuint);
    fn glGetShaderiv(shader: GLuint, pname: GLenum, params: *mut GLint);
    fn glGetShaderInfoLog(
        shader: GLuint,
        buf_size: GLsizei,
        length: *mut GLsizei,
        info_log: *mut c_char,
    );
    fn glDeleteShader(shader: GLuint);

    fn glCreateProgram() -> GLuint;
    fn glAttachShader(program: GLuint, shader: GLuint);
    fn glLinkProgram(program: GLuint);
    fn glGetProgramiv(program: GLuint, pname: GLenum, params: *mut GLint);
    fn glGetProgramInfoLog(
        program: GLuint,
        buf_size: GLsizei,
        length: *mut GLsizei,
        info_log: *mut c_char,
    );
    fn glDeleteProgram(program: GLuint);
    fn glUseProgram(program: GLuint);
    fn glGetUniformLocation(program: GLuint, name: *const c_char) -> GLint;
    fn glUniform1i(location: GLint, v0: GLint);

    fn glViewport(x: GLint, y: GLint, width: GLsizei, height: GLsizei);
    fn glDisable(cap: GLenum);
    fn glDrawArrays(mode: GLenum, first: GLint, count: GLsizei);
    fn glFlush();
    #[cfg(test)]
    fn glFinish();
}

const VERT_SRC: &str = r#"#version 150 core
out vec2 v_uv;
void main() {
    vec2 pos = vec2((gl_VertexID == 1) ? 3.0 : -1.0, (gl_VertexID == 2) ? 3.0 : -1.0);
    v_uv = pos * 0.5 + 0.5;
    gl_Position = vec4(pos, 0.0, 1.0);
}
"#;

// Exact BT.601 full-range inverse of GPUI's `surface_fragment` Metal shader
const FRAG_Y_SRC: &str = r#"#version 150 core
uniform sampler2D u_tex;
in vec2 v_uv;
out float out_y;
void main() {
    vec3 rgb = texture(u_tex, v_uv).rgb;
    out_y = clamp(dot(rgb, vec3(0.299, 0.587, 0.114)), 0.0, 1.0);
}
"#;

const FRAG_UV_SRC: &str = r#"#version 150 core
uniform sampler2D u_tex;
in vec2 v_uv;
out vec2 out_uv;
void main() {
    vec3 rgb = texture(u_tex, v_uv).rgb;
    float cb = dot(rgb, vec3(-0.168736, -0.331264, 0.5)) + 0.5;
    float cr = dot(rgb, vec3(0.5, -0.418688, -0.081312)) + 0.5;
    out_uv = clamp(vec2(cb, cr), 0.0, 1.0);
}
"#;

pub struct Nv12SurfaceTarget {
    pub pixel_buffer: CVPixelBuffer,
    y_tex: GLuint,
    uv_tex: GLuint,
    y_fbo: GLuint,
    uv_fbo: GLuint,
}

impl Nv12SurfaceTarget {
    unsafe fn new(cgl_ctx: CGLContextObj, width: usize, height: usize) -> Result<Self> {
        let pixel_buffer = maclive_macos::create_nv12_full_range_pixel_buffer(width, height)?;
        let iosurface = maclive_macos::pixel_buffer_iosurface(&pixel_buffer);
        if iosurface.is_null() {
            return Err(anyhow!("CVPixelBufferGetIOSurface returned null"));
        }

        let mut texs = [0u32; 2];
        let mut fbos = [0u32; 2];
        unsafe {
            glGenTextures(2, texs.as_mut_ptr());
            glGenFramebuffers(2, fbos.as_mut_ptr());

            // Plane 0: Y (R8, W x H)
            glBindTexture(GL_TEXTURE_RECTANGLE, texs[0]);
            glTexParameteri(GL_TEXTURE_RECTANGLE, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
            glTexParameteri(GL_TEXTURE_RECTANGLE, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
            glTexParameteri(GL_TEXTURE_RECTANGLE, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
            glTexParameteri(GL_TEXTURE_RECTANGLE, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
            let err0 = CGLTexImageIOSurface2D(
                cgl_ctx,
                GL_TEXTURE_RECTANGLE,
                GL_R8,
                width as GLsizei,
                height as GLsizei,
                GL_RED,
                GL_UNSIGNED_BYTE,
                iosurface,
                0,
            );
            if err0 != K_CGL_NO_ERROR {
                glDeleteTextures(2, texs.as_ptr());
                glDeleteFramebuffers(2, fbos.as_ptr());
                return Err(anyhow!("CGLTexImageIOSurface2D(plane 0) failed: {err0}"));
            }
            glBindFramebuffer(GL_FRAMEBUFFER, fbos[0]);
            glFramebufferTexture2D(
                GL_FRAMEBUFFER,
                GL_COLOR_ATTACHMENT0,
                GL_TEXTURE_RECTANGLE,
                texs[0],
                0,
            );
            let status0 = glCheckFramebufferStatus(GL_FRAMEBUFFER);
            if status0 != GL_FRAMEBUFFER_COMPLETE {
                glBindFramebuffer(GL_FRAMEBUFFER, 0);
                glDeleteTextures(2, texs.as_ptr());
                glDeleteFramebuffers(2, fbos.as_ptr());
                return Err(anyhow!("Y-plane IOSurface FBO incomplete: 0x{status0:x}"));
            }

            // Plane 1: CbCr (RG8, W/2 x H/2)
            glBindTexture(GL_TEXTURE_RECTANGLE, texs[1]);
            glTexParameteri(GL_TEXTURE_RECTANGLE, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
            glTexParameteri(GL_TEXTURE_RECTANGLE, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
            glTexParameteri(GL_TEXTURE_RECTANGLE, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
            glTexParameteri(GL_TEXTURE_RECTANGLE, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
            let err1 = CGLTexImageIOSurface2D(
                cgl_ctx,
                GL_TEXTURE_RECTANGLE,
                GL_RG8,
                (width / 2) as GLsizei,
                (height / 2) as GLsizei,
                GL_RG,
                GL_UNSIGNED_BYTE,
                iosurface,
                1,
            );
            if err1 != K_CGL_NO_ERROR {
                glBindFramebuffer(GL_FRAMEBUFFER, 0);
                glDeleteTextures(2, texs.as_ptr());
                glDeleteFramebuffers(2, fbos.as_ptr());
                return Err(anyhow!("CGLTexImageIOSurface2D(plane 1) failed: {err1}"));
            }
            glBindFramebuffer(GL_FRAMEBUFFER, fbos[1]);
            glFramebufferTexture2D(
                GL_FRAMEBUFFER,
                GL_COLOR_ATTACHMENT0,
                GL_TEXTURE_RECTANGLE,
                texs[1],
                0,
            );
            let status1 = glCheckFramebufferStatus(GL_FRAMEBUFFER);
            glBindFramebuffer(GL_FRAMEBUFFER, 0);
            glBindTexture(GL_TEXTURE_RECTANGLE, 0);
            if status1 != GL_FRAMEBUFFER_COMPLETE {
                glDeleteTextures(2, texs.as_ptr());
                glDeleteFramebuffers(2, fbos.as_ptr());
                return Err(anyhow!("UV-plane IOSurface FBO incomplete: 0x{status1:x}"));
            }
        }

        Ok(Self {
            pixel_buffer,
            y_tex: texs[0],
            uv_tex: texs[1],
            y_fbo: fbos[0],
            uv_fbo: fbos[1],
        })
    }

    unsafe fn destroy(&mut self) {
        let fbos = [self.y_fbo, self.uv_fbo];
        let texs = [self.y_tex, self.uv_tex];
        unsafe {
            glDeleteFramebuffers(2, fbos.as_ptr());
            glDeleteTextures(2, texs.as_ptr());
        }
        self.y_fbo = 0;
        self.uv_fbo = 0;
        self.y_tex = 0;
        self.uv_tex = 0;
    }
}

/// Zero-copy macOS OpenGL/IOSurface pipeline:
/// `libmpv` renders into an offscreen RGBA8 GPU texture (`mpv_fbo`), and two tiny GPU passes
/// convert RGB -> BT.601 Full-Range NV12 directly into the `IOSurface` planes of a `CVPixelBuffer`
/// consumed by GPUI's Metal compositor (`gpui::surface()`). Zero CPU pixel copies!
pub struct GpuZeroCopyPipeline {
    cgl_ctx: CGLContextObj,
    opengl_lib: Library,
    vao: GLuint,
    prog_y: GLuint,
    prog_uv: GLuint,
    mpv_fbo: GLuint,
    mpv_tex: GLuint,
    width: usize,
    height: usize,
    targets: Vec<Nv12SurfaceTarget>,
    target_idx: usize,
}

pub unsafe extern "C" fn gl_get_proc_address(
    ctx: *mut c_void,
    name: *const c_char,
) -> *mut c_void {
    if ctx.is_null() || name.is_null() {
        return ptr::null_mut();
    }
    let lib = unsafe { &*(ctx as *const Library) };
    let Ok(cstr) = unsafe { CStr::from_ptr(name) }.to_str() else {
        return ptr::null_mut();
    };
    let mut sym = Vec::with_capacity(cstr.len() + 1);
    sym.extend_from_slice(cstr.as_bytes());
    sym.push(0);
    match unsafe { lib.get::<*mut c_void>(&sym) } {
        Ok(symbol) => *symbol,
        Err(_) => ptr::null_mut(),
    }
}

impl GpuZeroCopyPipeline {
    pub fn new(initial_width: usize, initial_height: usize) -> Result<Self> {
        let opengl_lib = unsafe {
            Library::new("/System/Library/Frameworks/OpenGL.framework/OpenGL")
                .map_err(|e| anyhow!("failed to open OpenGL.framework: {e}"))?
        };

        let attribs: [c_int; 5] = [
            K_CGL_PFA_OPENGL_PROFILE,
            K_CGL_OGLP_VERSION_3_2_CORE,
            K_CGL_PFA_ACCELERATED,
            K_CGL_PFA_ALLOW_OFFLINE_RENDERERS,
            0,
        ];
        let mut pix: CGLPixelFormatObj = ptr::null_mut();
        let mut npix: c_int = 0;
        let err = unsafe { CGLChoosePixelFormat(attribs.as_ptr(), &mut pix, &mut npix) };
        if err != K_CGL_NO_ERROR || pix.is_null() {
            return Err(anyhow!("CGLChoosePixelFormat failed: {err}"));
        }

        let mut cgl_ctx: CGLContextObj = ptr::null_mut();
        let err = unsafe { CGLCreateContext(pix, ptr::null_mut(), &mut cgl_ctx) };
        unsafe { CGLDestroyPixelFormat(pix) };
        if err != K_CGL_NO_ERROR || cgl_ctx.is_null() {
            return Err(anyhow!("CGLCreateContext failed: {err}"));
        }

        let err = unsafe { CGLSetCurrentContext(cgl_ctx) };
        if err != K_CGL_NO_ERROR {
            unsafe { CGLDestroyContext(cgl_ctx) };
            return Err(anyhow!("CGLSetCurrentContext failed: {err}"));
        }

        let mut vao = 0u32;
        let mut mpv_fbo = 0u32;
        let mut mpv_tex = 0u32;
        let prog_y;
        let prog_uv;

        unsafe {
            glGenVertexArrays(1, &mut vao);
            glGenFramebuffers(1, &mut mpv_fbo);
            glGenTextures(1, &mut mpv_tex);

            prog_y = compile_program(VERT_SRC, FRAG_Y_SRC)?;
            prog_uv = compile_program(VERT_SRC, FRAG_UV_SRC)?;

            let u_name = CString::new("u_tex").unwrap();
            glUseProgram(prog_y);
            glUniform1i(glGetUniformLocation(prog_y, u_name.as_ptr()), 0);
            glUseProgram(prog_uv);
            glUniform1i(glGetUniformLocation(prog_uv, u_name.as_ptr()), 0);
            glUseProgram(0);
        }

        let mut pipeline = Self {
            cgl_ctx,
            opengl_lib,
            vao,
            prog_y,
            prog_uv,
            mpv_fbo,
            mpv_tex,
            width: 0,
            height: 0,
            targets: Vec::new(),
            target_idx: 0,
        };

        pipeline.ensure_size(initial_width, initial_height)?;
        Ok(pipeline)
    }

    pub fn make_current(&self) {
        unsafe {
            CGLSetCurrentContext(self.cgl_ctx);
        }
    }

    pub fn proc_address_ctx(&self) -> *mut c_void {
        (&self.opengl_lib as *const Library) as *mut c_void
    }

    pub fn mpv_fbo(&self) -> c_int {
        self.mpv_fbo as c_int
    }

    pub fn dimensions(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    pub fn ensure_size(&mut self, width: usize, height: usize) -> Result<()> {
        let w = (width.clamp(320, 3840)) & !1;
        let h = (height.clamp(180, 2160)) & !1;
        if self.width == w && self.height == h && !self.targets.is_empty() {
            return Ok(());
        }

        self.make_current();
        unsafe {
            for t in &mut self.targets {
                t.destroy();
            }
            self.targets.clear();

            // Allocate intermediate RGBA8 GPU texture for mpv render target
            glBindTexture(GL_TEXTURE_2D, self.mpv_tex);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
            glTexImage2D(
                GL_TEXTURE_2D,
                0,
                GL_RGBA8 as GLint,
                w as GLsizei,
                h as GLsizei,
                0,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                ptr::null(),
            );
            glBindFramebuffer(GL_FRAMEBUFFER, self.mpv_fbo);
            glFramebufferTexture2D(
                GL_FRAMEBUFFER,
                GL_COLOR_ATTACHMENT0,
                GL_TEXTURE_2D,
                self.mpv_tex,
                0,
            );
            let status = glCheckFramebufferStatus(GL_FRAMEBUFFER);
            glBindFramebuffer(GL_FRAMEBUFFER, 0);
            glBindTexture(GL_TEXTURE_2D, 0);
            if status != GL_FRAMEBUFFER_COMPLETE {
                return Err(anyhow!("mpv intermediate FBO incomplete: 0x{status:x}"));
            }

            // Allocate triple-buffered IOSurface-backed NV12 CVPixelBuffers
            for _ in 0..3 {
                self.targets
                    .push(Nv12SurfaceTarget::new(self.cgl_ctx, w, h)?);
            }
        }

        self.width = w;
        self.height = h;
        self.target_idx = 0;
        Ok(())
    }

    /// Converts the freshly rendered `mpv_tex` (GPU) into the next triple-buffered
    /// IOSurface-backed NV12 `CVPixelBuffer` completely on the GPU, returning a retained handle.
    pub fn convert_mpv_tex_to_nv12(&mut self) -> CVPixelBuffer {
        let idx = self.target_idx % self.targets.len();
        self.target_idx = self.target_idx.wrapping_add(1);
        let target = &self.targets[idx];

        unsafe {
            glDisable(GL_BLEND);
            glDisable(GL_DEPTH_TEST);
            glDisable(GL_SCISSOR_TEST);
            glBindVertexArray(self.vao);
            glActiveTexture(GL_TEXTURE0);
            glBindTexture(GL_TEXTURE_2D, self.mpv_tex);

            // Pass 1: Y Plane (W x H)
            glBindFramebuffer(GL_FRAMEBUFFER, target.y_fbo);
            glViewport(0, 0, self.width as GLsizei, self.height as GLsizei);
            glUseProgram(self.prog_y);
            glDrawArrays(GL_TRIANGLES, 0, 3);

            // Pass 2: CbCr Plane (W/2 x H/2, hardware bilinear 2x2 downsample)
            glBindFramebuffer(GL_FRAMEBUFFER, target.uv_fbo);
            glViewport(
                0,
                0,
                (self.width / 2) as GLsizei,
                (self.height / 2) as GLsizei,
            );
            glUseProgram(self.prog_uv);
            glDrawArrays(GL_TRIANGLES, 0, 3);

            glUseProgram(0);
            glBindTexture(GL_TEXTURE_2D, 0);
            glBindVertexArray(0);
            glBindFramebuffer(GL_FRAMEBUFFER, 0);
            glFlush();
        }

        target.pixel_buffer.clone()
    }
}

impl Drop for GpuZeroCopyPipeline {
    fn drop(&mut self) {
        self.make_current();
        unsafe {
            for t in &mut self.targets {
                t.destroy();
            }
            self.targets.clear();
            glDeleteFramebuffers(1, &self.mpv_fbo);
            glDeleteTextures(1, &self.mpv_tex);
            glDeleteVertexArrays(1, &self.vao);
            glDeleteProgram(self.prog_y);
            glDeleteProgram(self.prog_uv);
            CGLSetCurrentContext(ptr::null_mut());
            CGLDestroyContext(self.cgl_ctx);
        }
    }
}

unsafe fn compile_shader(kind: GLenum, src: &str) -> Result<GLuint> {
    let shader = unsafe { glCreateShader(kind) };
    let csrc = CString::new(src)?;
    let ptr = csrc.as_ptr();
    unsafe {
        glShaderSource(shader, 1, &ptr, ptr::null());
        glCompileShader(shader);
        let mut ok: GLint = 0;
        glGetShaderiv(shader, GL_COMPILE_STATUS, &mut ok);
        if ok == 0 {
            let mut buf = [0i8; 512];
            let mut len: GLsizei = 0;
            glGetShaderInfoLog(shader, buf.len() as GLsizei, &mut len, buf.as_mut_ptr());
            let msg = CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned();
            glDeleteShader(shader);
            return Err(anyhow!("GLSL compile error: {msg}"));
        }
    }
    Ok(shader)
}

unsafe fn compile_program(vert: &str, frag: &str) -> Result<GLuint> {
    let vs = unsafe { compile_shader(GL_VERTEX_SHADER, vert)? };
    let fs = match unsafe { compile_shader(GL_FRAGMENT_SHADER, frag) } {
        Ok(s) => s,
        Err(e) => {
            unsafe { glDeleteShader(vs) };
            return Err(e);
        }
    };
    let prog = unsafe { glCreateProgram() };
    unsafe {
        glAttachShader(prog, vs);
        glAttachShader(prog, fs);
        glLinkProgram(prog);
        glDeleteShader(vs);
        glDeleteShader(fs);
        let mut ok: GLint = 0;
        glGetProgramiv(prog, GL_LINK_STATUS, &mut ok);
        if ok == 0 {
            let mut buf = [0i8; 512];
            let mut len: GLsizei = 0;
            glGetProgramInfoLog(prog, buf.len() as GLsizei, &mut len, buf.as_mut_ptr());
            let msg = CStr::from_ptr(buf.as_ptr()).to_string_lossy().into_owned();
            glDeleteProgram(prog);
            return Err(anyhow!("GLSL link error: {msg}"));
        }
    }
    Ok(prog)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_iosurface_nv12_pipeline_converts_colors_and_orientation() {
        let mut pipe = match GpuZeroCopyPipeline::new(320, 180) {
            Ok(p) => p,
            Err(e) => {
                // Allow headless CI without GPU to skip gracefully while printing reason
                eprintln!("skipping GPU test (no CGL hardware context): {e}");
                return;
            }
        };

        // Upload a 320x180 test image into mpv_tex:
        // Row 0..90 (top half in GL bottom-up? Let's verify!): pure white (255,255,255,255)
        // Row 90..180: pure black (0,0,0,255)
        let w = 320usize;
        let h = 180usize;
        let mut pixels = vec![0u8; w * h * 4];
        for y in 0..(h / 2) {
            for x in 0..w {
                let o = (y * w + x) * 4;
                pixels[o] = 255;
                pixels[o + 1] = 255;
                pixels[o + 2] = 255;
                pixels[o + 3] = 255;
            }
        }
        unsafe {
            glBindTexture(GL_TEXTURE_2D, pipe.mpv_tex);
            glTexImage2D(
                GL_TEXTURE_2D,
                0,
                GL_RGBA8 as GLint,
                w as GLsizei,
                h as GLsizei,
                0,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                pixels.as_ptr() as *const c_void,
            );
            glBindTexture(GL_TEXTURE_2D, 0);
        }

        let pb = pipe.convert_mpv_tex_to_nv12();
        unsafe { glFinish() };

        // Read back IOSurface planes from CVPixelBuffer to verify GPU output!
        unsafe {
            pb.lock_base_address(1); // read-only
            let y_ptr = pb.get_base_address_of_plane(0) as *const u8;
            let y_stride = pb.get_bytes_per_row_of_plane(0);
            let uv_ptr = pb.get_base_address_of_plane(1) as *const u8;
            let uv_stride = pb.get_bytes_per_row_of_plane(1);

            let top_y = *y_ptr.add(10 * y_stride + 160);
            let bot_y = *y_ptr.add(170 * y_stride + 160);
            let top_cb = *uv_ptr.add(5 * uv_stride + 160);
            let top_cr = *uv_ptr.add(5 * uv_stride + 161);
            pb.unlock_base_address(1);

            assert!(top_y >= 250, "expected top half white Y~255, got {top_y}");
            assert!(bot_y <= 5, "expected bottom half black Y~0, got {bot_y}");
            assert!((top_cb as i32 - 128).abs() <= 2, "expected neutral Cb~128, got {top_cb}");
            assert!((top_cr as i32 - 128).abs() <= 2, "expected neutral Cr~128, got {top_cr}");
        }
    }
}
