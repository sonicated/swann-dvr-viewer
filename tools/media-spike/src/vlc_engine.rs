//! Engine "vlc": libVLC 3 loaded at run time from the installed VLC, decoding
//! RTSP itself and handing frames to us through video callbacks (RV32).
//! Credentials go in as media options in-process, not in the URL.

use std::ffi::{c_char, c_int, c_uint, c_void, CString};
use std::sync::{Arc, OnceLock};

use crate::{Rgba, StreamSpec, Tile};

type Inst = c_void;
type Media = c_void;
type Player = c_void;
type LockCb = unsafe extern "C" fn(*mut c_void, *mut *mut c_void) -> *mut c_void;
type UnlockCb = unsafe extern "C" fn(*mut c_void, *mut c_void, *const *mut c_void);
type DisplayCb = unsafe extern "C" fn(*mut c_void, *mut c_void);
type SetupCb = unsafe extern "C" fn(
    *mut *mut c_void,
    *mut c_char,
    *mut c_uint,
    *mut c_uint,
    *mut c_uint,
    *mut c_uint,
) -> c_uint;
type CleanupCb = unsafe extern "C" fn(*mut c_void);

struct Api {
    _lib: libloading::Library,
    new: unsafe extern "C" fn(c_int, *const *const c_char) -> *mut Inst,
    release: unsafe extern "C" fn(*mut Inst),
    media_new_location: unsafe extern "C" fn(*mut Inst, *const c_char) -> *mut Media,
    media_add_option: unsafe extern "C" fn(*mut Media, *const c_char),
    media_release: unsafe extern "C" fn(*mut Media),
    player_new_from_media: unsafe extern "C" fn(*mut Media) -> *mut Player,
    player_play: unsafe extern "C" fn(*mut Player) -> c_int,
    player_stop: unsafe extern "C" fn(*mut Player),
    player_release: unsafe extern "C" fn(*mut Player),
    set_callbacks:
        unsafe extern "C" fn(*mut Player, LockCb, Option<UnlockCb>, DisplayCb, *mut c_void),
    set_format_callbacks: unsafe extern "C" fn(*mut Player, SetupCb, Option<CleanupCb>),
}

#[cfg(windows)]
const LIBVLC: &str = r"C:\Program Files\VideoLAN\VLC\libvlc.dll";
#[cfg(not(windows))]
const LIBVLC: &str = "libvlc.so.5";

fn api() -> Result<&'static Api, String> {
    static API: OnceLock<Result<Api, String>> = OnceLock::new();
    API.get_or_init(|| unsafe { load() })
        .as_ref()
        .map_err(Clone::clone)
}

unsafe fn load() -> Result<Api, String> {
    #[cfg(windows)]
    let lib: libloading::Library = libloading::os::windows::Library::load_with_flags(
        LIBVLC,
        libloading::os::windows::LOAD_WITH_ALTERED_SEARCH_PATH,
    )
    .map_err(|e| format!("load libvlc: {e}"))?
    .into();
    #[cfg(not(windows))]
    let lib = libloading::Library::new(LIBVLC).map_err(|e| format!("load libvlc: {e}"))?;
    macro_rules! sym {
        ($name:literal) => {
            *lib.get($name)
                .map_err(|e| format!("symbol {}: {e}", String::from_utf8_lossy($name)))?
        };
    }
    Ok(Api {
        new: sym!(b"libvlc_new"),
        release: sym!(b"libvlc_release"),
        media_new_location: sym!(b"libvlc_media_new_location"),
        media_add_option: sym!(b"libvlc_media_add_option"),
        media_release: sym!(b"libvlc_media_release"),
        player_new_from_media: sym!(b"libvlc_media_player_new_from_media"),
        player_play: sym!(b"libvlc_media_player_play"),
        player_stop: sym!(b"libvlc_media_player_stop"),
        player_release: sym!(b"libvlc_media_player_release"),
        set_callbacks: sym!(b"libvlc_video_set_callbacks"),
        set_format_callbacks: sym!(b"libvlc_video_set_format_callbacks"),
        _lib: lib,
    })
}

/// Per-player state touched only by VLC's video output thread.
struct Ctx {
    tile: Arc<Tile>,
    width: usize,
    height: usize,
    buf: Vec<u8>,
}

unsafe extern "C" fn setup(
    opaque: *mut *mut c_void,
    chroma: *mut c_char,
    width: *mut c_uint,
    height: *mut c_uint,
    pitches: *mut c_uint,
    lines: *mut c_uint,
) -> c_uint {
    let ctx = &mut *(*opaque as *mut Ctx);
    std::ptr::copy_nonoverlapping(b"RV32".as_ptr() as *const c_char, chroma, 4);
    ctx.width = *width as usize;
    ctx.height = *height as usize;
    ctx.buf = vec![0; ctx.width * ctx.height * 4];
    *pitches = (ctx.width * 4) as c_uint;
    *lines = ctx.height as c_uint;
    1
}

unsafe extern "C" fn lock(opaque: *mut c_void, planes: *mut *mut c_void) -> *mut c_void {
    let ctx = &mut *(opaque as *mut Ctx);
    *planes = ctx.buf.as_mut_ptr() as *mut c_void;
    std::ptr::null_mut()
}

unsafe extern "C" fn display(opaque: *mut c_void, _picture: *mut c_void) {
    let ctx = &mut *(opaque as *mut Ctx);
    // Diagnostics: `received` counts display callbacks (libVLC 3 repeats the
    // last picture about every 80 ms when nothing new arrives).
    ctx.tile
        .received
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    // RV32 is B, G, R, X in memory; egui wants R, G, B, A.
    let mut data = ctx.buf.clone();
    for px in data.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
        px[3] = 255;
    }
    ctx.tile.publish(
        Rgba {
            width: ctx.width,
            height: ctx.height,
            data,
        },
        None,
    );
}

struct Handles {
    inst: *mut Inst,
    player: *mut Player,
    ctx: *mut Ctx,
}
// The raw handles are only used from the stop closure after VLC is stopped.
unsafe impl Send for Handles {}

pub fn start(spec: StreamSpec, tile: Arc<Tile>) -> Box<dyn FnOnce() + Send> {
    match unsafe { open(spec, tile.clone()) } {
        Ok(h) => Box::new(move || unsafe {
            let h = h; // capture the whole Send wrapper, not its raw fields
            let a = api().expect("loaded");
            (a.player_stop)(h.player);
            (a.player_release)(h.player);
            (a.release)(h.inst);
            drop(Box::from_raw(h.ctx));
        }),
        Err(e) => {
            tile.fail(e);
            Box::new(|| {})
        }
    }
}

unsafe fn open(spec: StreamSpec, tile: Arc<Tile>) -> Result<Handles, String> {
    let a = api()?;
    let mut args: Vec<CString> = ["--quiet", "--no-audio", "--no-video-title-show"]
        .iter()
        .map(|s| CString::new(*s).expect("static arg"))
        .collect();
    if let Some(log) = &spec.vlc_log {
        // Diagnostics only. The URL holds no credentials; the log stays in
        // the temp directory and must not be shared unreviewed.
        for s in [
            "--file-logging".to_string(),
            format!("--logfile={}", log.display()),
            "--log-verbose=2".to_string(),
        ] {
            args.push(CString::new(s).map_err(|_| "bad log path".to_string())?);
        }
        args.retain(|s| s.as_bytes() != b"--quiet");
    }
    let argv: Vec<*const c_char> = args.iter().map(|s| s.as_ptr()).collect();
    let inst = (a.new)(argv.len() as c_int, argv.as_ptr());
    if inst.is_null() {
        return Err("libvlc_new failed".into());
    }
    let url = CString::new(spec.url()).map_err(|e| e.to_string())?;
    let media = (a.media_new_location)(inst, url.as_ptr());
    if media.is_null() {
        (a.release)(inst);
        return Err("media_new_location failed".into());
    }
    let mut opts = vec![
        // At 300 ms libVLC judges every picture of the 4 fps sub stream
        // about 1.2 s late and drops it, freezing on the first one.
        ":network-caching=1500".to_string(),
        ":rtsp-tcp".to_string(),
        format!(":rtsp-user={}", spec.user),
        format!(":rtsp-pwd={}", spec.password),
    ];
    opts.extend(spec.vlc_opts.iter().cloned());
    for o in opts {
        let c = CString::new(o).map_err(|_| "bad option".to_string())?;
        (a.media_add_option)(media, c.as_ptr());
    }
    let player = (a.player_new_from_media)(media);
    (a.media_release)(media);
    if player.is_null() {
        (a.release)(inst);
        return Err("player_new_from_media failed".into());
    }
    let ctx = Box::into_raw(Box::new(Ctx {
        tile,
        width: 0,
        height: 0,
        buf: Vec::new(),
    }));
    (a.set_callbacks)(player, lock, None, display, ctx as *mut c_void);
    (a.set_format_callbacks)(player, setup, None);
    if (a.player_play)(player) != 0 {
        return Err("play failed".into());
    }
    Ok(Handles { inst, player, ctx })
}
