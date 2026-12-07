//! libmpv, loaded at run time (`dlopen`), so nothing needs its headers to build and the player says so politely when the
//! library is missing. Video is drawn with mpv's software renderer into our own memory: every format, subtitle and
//! filter mpv knows is available, and the frame lands in a Chebrium picture.

use libloading::Library;
use std::ffi::{c_char, c_double, c_int, c_void, CStr, CString};
use std::path::PathBuf;

type Handle = *mut c_void;
type RenderCtx = *mut c_void;

#[repr(C)]
struct RawEvent {
    id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct RenderParam {
    kind: c_int,
    data: *mut c_void,
}

// mpv_format / mpv_event_id / mpv_render_param_type values from client.h and render.h
const FORMAT_STRING: c_int = 1;
const FORMAT_FLAG: c_int = 3;
const FORMAT_INT64: c_int = 4;
const FORMAT_DOUBLE: c_int = 5;
const EV_SHUTDOWN: c_int = 1;
const EV_START_FILE: c_int = 6;
const EV_END_FILE: c_int = 7;
const EV_FILE_LOADED: c_int = 8;
const EV_PLAYBACK_RESTART: c_int = 21;
const P_API_TYPE: c_int = 1;
const P_SW_SIZE: c_int = 17;
const P_SW_FORMAT: c_int = 18;
const P_SW_STRIDE: c_int = 19;
const P_SW_POINTER: c_int = 20;
const UPDATE_FRAME: u64 = 1;

/// The few functions of the C API the player uses.
struct Api {
    _lib: Library,
    create: unsafe extern "C" fn() -> Handle,
    initialize: unsafe extern "C" fn(Handle) -> c_int,
    terminate_destroy: unsafe extern "C" fn(Handle),
    set_option_string: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    set_property_string: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    get_property: unsafe extern "C" fn(Handle, *const c_char, c_int, *mut c_void) -> c_int,
    set_property: unsafe extern "C" fn(Handle, *const c_char, c_int, *mut c_void) -> c_int,
    free: unsafe extern "C" fn(*mut c_void),
    command: unsafe extern "C" fn(Handle, *mut *const c_char) -> c_int,
    wait_event: unsafe extern "C" fn(Handle, c_double) -> *mut RawEvent,
    set_wakeup_callback: unsafe extern "C" fn(Handle, Option<unsafe extern "C" fn(*mut c_void)>, *mut c_void),
    error_string: unsafe extern "C" fn(c_int) -> *const c_char,
    render_create: unsafe extern "C" fn(*mut RenderCtx, Handle, *mut RenderParam) -> c_int,
    render: unsafe extern "C" fn(RenderCtx, *mut RenderParam) -> c_int,
    render_update: unsafe extern "C" fn(RenderCtx) -> u64,
    render_set_update_callback: unsafe extern "C" fn(RenderCtx, Option<unsafe extern "C" fn(*mut c_void)>, *mut c_void),
    render_free: unsafe extern "C" fn(RenderCtx),
}

/// Where libmpv may be: `MEMRIUM_LIBMPV`, the usual names, and (on NixOS) any mpv in the store.
fn candidates() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    if let Some(p) = std::env::var_os("MEMRIUM_LIBMPV") {
        v.push(p.into());
    }
    for n in ["libmpv.so.2", "libmpv.so.1", "libmpv.so"] {
        v.push(n.into());
    }
    if let Ok(dir) = std::fs::read_dir("/nix/store") {
        let mut found: Vec<PathBuf> = dir
            .flatten()
            .filter(|e| {
                let n = e.file_name().to_string_lossy().to_string();
                n.contains("-mpv-") && !n.ends_with(".drv") && ["-dev", "-doc", "-man", "-with-scripts", "-wrapped"].iter().all(|bad| !n.contains(bad))
            })
            .map(|e| e.path().join("lib/libmpv.so.2"))
            .filter(|p| p.exists())
            .collect();
        found.sort();
        v.extend(found.into_iter().rev());
    }
    v
}

fn load() -> Result<Api, String> {
    let mut last = String::from("libmpv was not found");
    for path in candidates() {
        // SAFETY: loading a shared library runs its initialisers; libmpv is a well-behaved one
        let lib = match unsafe { Library::new(&path) } {
            Ok(l) => l,
            Err(e) => {
                last = e.to_string();
                continue;
            }
        };
        macro_rules! sym {
            ($name:literal) => {
                match unsafe { lib.get(concat!($name, "\0").as_bytes()) } {
                    Ok(s) => *s,
                    Err(e) => {
                        last = format!("{}: {e}", path.display());
                        continue;
                    }
                }
            };
        }
        let api = Api {
            create: sym!("mpv_create"),
            initialize: sym!("mpv_initialize"),
            terminate_destroy: sym!("mpv_terminate_destroy"),
            set_option_string: sym!("mpv_set_option_string"),
            set_property_string: sym!("mpv_set_property_string"),
            get_property: sym!("mpv_get_property"),
            set_property: sym!("mpv_set_property"),
            free: sym!("mpv_free"),
            command: sym!("mpv_command"),
            wait_event: sym!("mpv_wait_event"),
            set_wakeup_callback: sym!("mpv_set_wakeup_callback"),
            error_string: sym!("mpv_error_string"),
            render_create: sym!("mpv_render_context_create"),
            render: sym!("mpv_render_context_render"),
            render_update: sym!("mpv_render_context_update"),
            render_set_update_callback: sym!("mpv_render_context_set_update_callback"),
            render_free: sym!("mpv_render_context_free"),
            _lib: lib,
        };
        return Ok(api);
    }
    Err(format!("libmpv is needed to play media (install mpv; {last})"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// a file is being opened
    Started,
    /// the file is open and its tracks are known
    Loaded,
    /// playback (re)started, after loading or a seek
    Restarted,
    /// the file ended (`error`: it ended because it could not be played)
    Ended { error: bool },
    Shutdown,
}

type Wake = Box<dyn Fn() + Send + Sync>;

pub struct Mpv {
    api: Api,
    h: Handle,
    ctx: RenderCtx,
    /// called from mpv's own threads; freed after mpv is gone
    wake: *mut Wake,
}

unsafe extern "C" fn wake_trampoline(data: *mut c_void) {
    // SAFETY: `data` is the `Box<Wake>` leaked in `Mpv::new`, alive until after mpv is destroyed
    let f = &*(data as *const Wake);
    f();
}

fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

impl Mpv {
    /// Start mpv with video going to our renderer. `wake` is called (from another thread) whenever there is something
    /// to look at: a new video frame, an event.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Result<Mpv, String> {
        let api = load()?;
        // SAFETY: plain C calls with valid, NUL-terminated strings; handles are checked
        unsafe {
            let h = (api.create)();
            if h.is_null() {
                return Err("mpv_create failed".into());
            }
            for (k, v) in [
                ("vo", "libmpv"),
                // a player of our own draws the controls: no mpv on-screen controller, no key bindings of its own
                ("osc", "no"),
                ("osd-level", "0"),
                ("input-default-bindings", "no"),
                ("input-vo-keyboard", "no"),
                ("config", "no"),
                ("idle", "yes"),
                ("keep-open", "yes"),
                ("force-window", "no"),
                // decode on the GPU where possible (the frame is copied back), and keep the CPU renderer as light as it goes
                ("hwdec", "auto-copy-safe"),
                ("sw-fast", "yes"),
                // the CPU scaler: fast bilinear is plenty for a window, bicubic costs a lot more
                ("sws-scaler", "fast-bilinear"),
                ("sws-fast", "yes"),
                ("vd-lavc-threads", "4"),
                ("volume-max", "130"),
                ("sub-auto", "fuzzy"),
                ("audio-display", "embedded-first"),
                ("ytdl", "yes"),
                ("cache", "yes"),
                // mpv keeps 150 MiB of the stream by default; a player on a desktop needs a fraction of it
                ("demuxer-max-bytes", "48MiB"),
                ("demuxer-max-back-bytes", "8MiB"),
                ("save-position-on-quit", "no"),
                ("screenshot-directory", "~/Pictures"),
            ] {
                (api.set_option_string)(h, cstr(k).as_ptr(), cstr(v).as_ptr());
            }
            // tests and screenshots play silently with ENDORPHIN_AO=null
            if let Ok(ao) = std::env::var("ENDORPHIN_AO") {
                (api.set_option_string)(h, cstr("ao").as_ptr(), cstr(&ao).as_ptr());
            }
            let rc = (api.initialize)(h);
            if rc < 0 {
                let e = CStr::from_ptr((api.error_string)(rc)).to_string_lossy().to_string();
                (api.terminate_destroy)(h);
                return Err(format!("mpv_initialize: {e}"));
            }
            let wake: *mut Wake = Box::into_raw(Box::new(Box::new(wake) as Wake));
            (api.set_wakeup_callback)(h, Some(wake_trampoline), wake as *mut c_void);
            let mut ctx: RenderCtx = std::ptr::null_mut();
            let mut kind = b"sw\0".to_vec();
            let mut params = [RenderParam { kind: P_API_TYPE, data: kind.as_mut_ptr() as *mut c_void }, RenderParam { kind: 0, data: std::ptr::null_mut() }];
            let rc = (api.render_create)(&mut ctx, h, params.as_mut_ptr());
            if rc < 0 || ctx.is_null() {
                let e = CStr::from_ptr((api.error_string)(rc)).to_string_lossy().to_string();
                (api.set_wakeup_callback)(h, None, std::ptr::null_mut());
                (api.terminate_destroy)(h);
                drop(Box::from_raw(wake));
                return Err(format!("mpv_render_context_create: {e}"));
            }
            (api.render_set_update_callback)(ctx, Some(wake_trampoline), wake as *mut c_void);
            Ok(Mpv { api, h, ctx, wake })
        }
    }

    /// Run a command: `command(&["loadfile", "x.mkv", "replace"])`. The error text when mpv refuses.
    pub fn command(&self, args: &[&str]) -> Result<(), String> {
        let owned: Vec<CString> = args.iter().map(|a| cstr(a)).collect();
        let mut ptrs: Vec<*const c_char> = owned.iter().map(|c| c.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        // SAFETY: a NULL-terminated array of valid C strings that outlive the call
        let rc = unsafe { (self.api.command)(self.h, ptrs.as_mut_ptr()) };
        self.check(rc)
    }

    fn check(&self, rc: c_int) -> Result<(), String> {
        if rc >= 0 {
            return Ok(());
        }
        // SAFETY: mpv_error_string returns a static string
        Err(unsafe { CStr::from_ptr((self.api.error_string)(rc)) }.to_string_lossy().to_string())
    }

    pub fn get_f64(&self, name: &str) -> Option<f64> {
        let mut v: c_double = 0.0;
        // SAFETY: the format says the data is a double and `v` is one
        let rc = unsafe { (self.api.get_property)(self.h, cstr(name).as_ptr(), FORMAT_DOUBLE, &mut v as *mut _ as *mut c_void) };
        (rc >= 0).then_some(v)
    }

    pub fn get_i64(&self, name: &str) -> Option<i64> {
        let mut v: i64 = 0;
        // SAFETY: as above, for an int64
        let rc = unsafe { (self.api.get_property)(self.h, cstr(name).as_ptr(), FORMAT_INT64, &mut v as *mut _ as *mut c_void) };
        (rc >= 0).then_some(v)
    }

    pub fn get_bool(&self, name: &str) -> Option<bool> {
        let mut v: c_int = 0;
        // SAFETY: as above, for a flag (an int)
        let rc = unsafe { (self.api.get_property)(self.h, cstr(name).as_ptr(), FORMAT_FLAG, &mut v as *mut _ as *mut c_void) };
        (rc >= 0).then_some(v != 0)
    }

    pub fn get_string(&self, name: &str) -> Option<String> {
        let mut p: *mut c_char = std::ptr::null_mut();
        // SAFETY: mpv hands back a string it allocated; it is copied and freed with mpv_free
        unsafe {
            let rc = (self.api.get_property)(self.h, cstr(name).as_ptr(), FORMAT_STRING, &mut p as *mut _ as *mut c_void);
            if rc < 0 || p.is_null() {
                return None;
            }
            let s = CStr::from_ptr(p).to_string_lossy().to_string();
            (self.api.free)(p as *mut c_void);
            Some(s)
        }
    }

    pub fn set_f64(&self, name: &str, mut v: f64) {
        // SAFETY: a double for a double property
        unsafe { (self.api.set_property)(self.h, cstr(name).as_ptr(), FORMAT_DOUBLE, &mut v as *mut _ as *mut c_void) };
    }

    pub fn set_bool(&self, name: &str, v: bool) {
        let mut f: c_int = v as c_int;
        // SAFETY: a flag for a flag property
        unsafe { (self.api.set_property)(self.h, cstr(name).as_ptr(), FORMAT_FLAG, &mut f as *mut _ as *mut c_void) };
    }

    pub fn set_str(&self, name: &str, v: &str) {
        // SAFETY: valid C strings
        unsafe { (self.api.set_property_string)(self.h, cstr(name).as_ptr(), cstr(v).as_ptr()) };
    }

    /// The events waiting (without blocking).
    pub fn events(&self) -> Vec<Event> {
        let mut out = Vec::new();
        loop {
            // SAFETY: with a zero timeout mpv returns the next event or one with id 0 (none); the pointer is valid until the next call
            let ev = unsafe { &*(self.api.wait_event)(self.h, 0.0) };
            match ev.id {
                0 => break,
                EV_SHUTDOWN => out.push(Event::Shutdown),
                EV_START_FILE => out.push(Event::Started),
                EV_FILE_LOADED => out.push(Event::Loaded),
                EV_PLAYBACK_RESTART => out.push(Event::Restarted),
                EV_END_FILE => {
                    // mpv_event_end_file { reason, error }: reason 4 is "error"
                    let reason = if ev.data.is_null() { 0 } else { unsafe { *(ev.data as *const c_int) } };
                    out.push(Event::Ended { error: reason == 4 });
                }
                _ => {}
            }
        }
        out
    }

    /// Is there a new video frame to draw?
    pub fn has_new_frame(&self) -> bool {
        // SAFETY: the render context is alive as long as self
        unsafe { (self.api.render_update)(self.ctx) & UPDATE_FRAME != 0 }
    }

    /// Render the current frame into `buf` (BGRX, `w` x `h`, tightly packed). The unused byte is set to 255.
    pub fn render(&self, w: usize, h: usize, buf: &mut [u8]) -> Result<(), String> {
        assert!(buf.len() >= w * h * 4, "buffer too small");
        let mut size: [c_int; 2] = [w as c_int, h as c_int];
        let mut format = b"bgr0\0".to_vec();
        let mut stride: usize = w * 4;
        let mut params = [
            RenderParam { kind: P_SW_SIZE, data: size.as_mut_ptr() as *mut c_void },
            RenderParam { kind: P_SW_FORMAT, data: format.as_mut_ptr() as *mut c_void },
            RenderParam { kind: P_SW_STRIDE, data: &mut stride as *mut usize as *mut c_void },
            RenderParam { kind: P_SW_POINTER, data: buf.as_mut_ptr() as *mut c_void },
            RenderParam { kind: 0, data: std::ptr::null_mut() },
        ];
        // SAFETY: the parameters describe `buf` exactly, and it is at least that big
        let rc = unsafe { (self.api.render)(self.ctx, params.as_mut_ptr()) };
        self.check(rc)?;
        for px in buf[..w * h * 4].chunks_exact_mut(4) {
            px[3] = 255;
        }
        Ok(())
    }
}

impl Drop for Mpv {
    fn drop(&mut self) {
        // SAFETY: the render context must go before the core, and the wake-up box after both
        unsafe {
            (self.api.render_set_update_callback)(self.ctx, None, std::ptr::null_mut());
            (self.api.render_free)(self.ctx);
            (self.api.set_wakeup_callback)(self.h, None, std::ptr::null_mut());
            (self.api.terminate_destroy)(self.h);
            drop(Box::from_raw(self.wake));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    /// Makes a short test clip with ffmpeg; None when ffmpeg is not there (the test is then skipped).
    fn clip() -> Option<PathBuf> {
        let path = std::env::temp_dir().join(format!("memrium_player_test_{}.mp4", std::process::id()));
        let ok = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=duration=3:size=320x180:rate=25", "-f", "lavfi", "-i", "sine=frequency=440:duration=3", "-c:v", "mpeg4", "-c:a", "aac", "-shortest"])
            .arg(&path)
            .status()
            .ok()?
            .success();
        ok.then_some(path)
    }

    #[test]
    fn plays_a_clip_and_renders_a_frame() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let w = wakes.clone();
        let mpv = match Mpv::new(move || {
            w.fetch_add(1, Ordering::SeqCst);
        }) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("skipped: {e}");
                return;
            }
        };
        let Some(path) = clip() else {
            eprintln!("skipped: no ffmpeg to make a clip");
            return;
        };
        mpv.set_bool("pause", true);
        mpv.command(&["loadfile", &path.to_string_lossy(), "replace"]).unwrap();
        let t = Instant::now();
        let (mut loaded, mut frame) = (false, false);
        let mut buf = vec![0u8; 320 * 180 * 4];
        while t.elapsed() < Duration::from_secs(10) && !(loaded && frame) {
            for e in mpv.events() {
                loaded |= e == Event::Loaded;
            }
            if mpv.has_new_frame() && loaded {
                mpv.render(320, 180, &mut buf).unwrap();
                frame = true;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(loaded, "the file never loaded");
        assert!(frame, "no video frame arrived");
        assert!(wakes.load(Ordering::SeqCst) > 0, "mpv never woke us up");
        // the test pattern is not black, and the unused byte is opaque
        assert!(buf.chunks_exact(4).any(|p| p[0] > 40 || p[1] > 40 || p[2] > 40));
        assert!(buf.chunks_exact(4).all(|p| p[3] == 255));
        assert!(mpv.get_f64("duration").is_some_and(|d| (2.5..3.5).contains(&d)));
        assert_eq!(mpv.get_bool("pause"), Some(true));
        std::fs::remove_file(path).ok();
    }
}
