//! Stop Chromium's idle GLib work source from busy-looping the main thread (CEF spike, Linux).
//!
//! Chromium's browser UI thread is this process's main thread, so its `base::MessagePumpGlib`
//! attaches its work source to the *default* GLib context — the same context winit-gtk4 blocks on.
//! In Chromium 156 (and still 158) that source's prepare returns a 0 ms timeout whenever the pump's
//! `Run()` isn't active (`if (!state_) return 0;`). With tauri-runtime-cef's external message pump,
//! `Run()` is only active inside `cef::do_message_loop_work`, so at the top level every
//! `g_main_context_iteration(true)` turned into a zero-timeout poll: one core pinned at ~100%
//! (measured 2026-12-15 on r2d2: ~7.8k loop iterations/s under gdb; 99% -> 1% with this fix).
//!
//! Upstream Chromium `main` already returns -1 there ("Returning 0 would keep any poll on
//! |context_| from blocking"). This backports that one behaviour: we find Chromium's work source
//! (priority `G_PRIORITY_DEFAULT_IDLE`, prepare function inside libcef.so) and wrap its prepare so a
//! 0 timeout at loop depth 0 — where Chromium's `Run()` cannot be active, since the CEF pump only
//! enters it from inside a dispatch — becomes -1. Inside the pump (depth >= 1) it is untouched.
//! Delete this module once the CEF build ships a Chromium with the upstream fix.

use std::ffi::{c_char, c_int, c_uint, c_void};
use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicU32, Ordering};

type GBoolean = c_int;
type PrepareFn = unsafe extern "C" fn(*mut GSource, *mut c_int) -> GBoolean;

/// Leading fields of GLib's public `struct _GSource` (gmain.h); only `source_funcs` is touched.
#[repr(C)]
struct GSource {
    callback_data: *mut c_void,
    callback_funcs: *mut c_void,
    source_funcs: *const GSourceFuncs,
}

/// GLib's public `GSourceFuncs` (gmain.h).
#[repr(C)]
#[derive(Clone, Copy)]
struct GSourceFuncs {
    prepare: Option<PrepareFn>,
    check: *const c_void,
    dispatch: *const c_void,
    finalize: *const c_void,
    closure_callback: *const c_void,
    closure_marshal: *const c_void,
}

#[repr(C)]
struct DlInfo {
    fname: *const c_char,
    fbase: *mut c_void,
    sname: *const c_char,
    saddr: *mut c_void,
}

#[link(name = "glib-2.0")]
unsafe extern "C" {
    fn g_main_context_default() -> *mut c_void;
    fn g_main_context_find_source_by_id(context: *mut c_void, id: c_uint) -> *mut GSource;
    fn g_source_get_priority(source: *mut GSource) -> c_int;
    fn g_main_depth() -> c_int;
    fn g_timeout_add(
        interval_ms: c_uint,
        function: unsafe extern "C" fn(*mut c_void) -> GBoolean,
        data: *mut c_void,
    ) -> c_uint;
}

unsafe extern "C" {
    fn dladdr(addr: *const c_void, info: *mut DlInfo) -> c_int;
}

const G_PRIORITY_DEFAULT_IDLE: c_int = 200;
/// Source ids are small and sequential; the work source is created during CEF init (id 5 on r2d2).
const MAX_SOURCE_ID: c_uint = 50_000;
const MAX_RETRIES: u32 = 20;

// Written once on the main thread before the wrapper is installed, read only by the wrapper
// (which GLib also calls on the main thread).
static mut ORIGINAL_PREPARE: Option<PrepareFn> = None;
static mut WRAPPED_FUNCS: MaybeUninit<GSourceFuncs> = MaybeUninit::uninit();
static RETRIES: AtomicU32 = AtomicU32::new(0);

unsafe extern "C" fn prepare(source: *mut GSource, timeout: *mut c_int) -> GBoolean {
    // SAFETY: ORIGINAL_PREPARE is set before this wrapper is reachable and never changes after.
    let ready = unsafe { (ORIGINAL_PREPARE.expect("wrapper installed without original"))(source, timeout) };
    // SAFETY: GLib passes a valid out-pointer (or null, which we check).
    if ready == 0 && !timeout.is_null() && unsafe { *timeout } == 0 && unsafe { g_main_depth() } == 0 {
        unsafe { *timeout = -1 };
    }
    ready
}

/// Find Chromium's work source on the default context and wrap its prepare. Main thread only.
fn try_install() -> bool {
    // SAFETY: all calls run on the main thread that owns the default context; sources returned by
    // `find_source_by_id` are live for the duration of this call, and `source_funcs` points at a
    // static GSourceFuncs in libcef that outlives the process's use of it.
    unsafe {
        let context = g_main_context_default();
        for id in 1..MAX_SOURCE_ID {
            let source = g_main_context_find_source_by_id(context, id);
            if source.is_null() || g_source_get_priority(source) != G_PRIORITY_DEFAULT_IDLE {
                continue;
            }
            let funcs = (*source).source_funcs;
            let Some(original) = funcs.as_ref().and_then(|f| f.prepare) else {
                continue;
            };
            let mut info: DlInfo = std::mem::zeroed();
            if dladdr(original as *const c_void, &mut info) == 0 || info.fname.is_null() {
                continue;
            }
            if !std::ffi::CStr::from_ptr(info.fname).to_bytes().ends_with(b"libcef.so") {
                continue;
            }
            ORIGINAL_PREPARE = Some(original);
            let mut wrapped = *funcs;
            wrapped.prepare = Some(prepare);
            (&raw mut WRAPPED_FUNCS).write(MaybeUninit::new(wrapped));
            // MaybeUninit<T> is repr(transparent), so the cast points at the initialized funcs.
            (*source).source_funcs = (&raw const WRAPPED_FUNCS).cast::<GSourceFuncs>();
            tracing::info!(source_id = id, "cef: wrapped Chromium's GLib work source (idle-spin fix)");
            return true;
        }
    }
    false
}

unsafe extern "C" fn retry(_: *mut c_void) -> GBoolean {
    let tries = RETRIES.fetch_add(1, Ordering::Relaxed) + 1;
    if try_install() {
        return 0; // G_SOURCE_REMOVE
    }
    if tries >= MAX_RETRIES {
        tracing::warn!("cef: Chromium's GLib work source not found; main thread may idle-spin");
        return 0;
    }
    1 // G_SOURCE_CONTINUE
}

/// Install the fix now if CEF's pump already exists, else retry every 500 ms for ~10 s.
/// `OMNIDECK_CEF_NO_PUMPFIX=1` skips it (to compare CPU against the unpatched behaviour).
pub fn install() {
    if std::env::var_os("OMNIDECK_CEF_NO_PUMPFIX").is_some() {
        tracing::warn!("cef: OMNIDECK_CEF_NO_PUMPFIX set — leaving Chromium's idle spin in place");
        return;
    }
    if !try_install() {
        // SAFETY: called on the main thread; the callback only touches main-thread state.
        unsafe { g_timeout_add(500, retry, std::ptr::null_mut()) };
    }
}
