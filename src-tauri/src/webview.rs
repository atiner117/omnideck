// OmniDeck — bring the page back when its process dies or hangs.
//
// WebKit draws the page in a process of its own. When that crashes, runs out of memory or gets
// stuck in the graphics driver, the window keeps its last picture and nothing on it works. Guide
// neither, because the page decides what a press does: whoever is in an app then stays there.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{Listener, Manager};
use webkit2gtk::WebViewExt;

/// A page that does not answer a Guide press for this long is stuck. Long, because the check must
/// never hit one that is only busy: reading a big library after the start takes a second or two.
const STUCK: Duration = Duration::from_secs(8);

/// The page is gone and its next load is still to come. Whoever takes this loads it.
static GONE: AtomicBool = AtomicBool::new(false);

pub fn watch(app: &tauri::AppHandle) {
    let Some(win) = app.get_webview_window("main") else { return };
    let watched = win.with_webview(|webview| {
        let crashes = std::cell::Cell::new((0, Instant::now()));
        webview.inner().connect_web_process_terminated(move |view, why| {
            let (before, last) = crashes.get();
            let count = if last.elapsed() < Duration::from_secs(60) { before + 1 } else { 1 };
            crashes.set((count, Instant::now()));
            let wait = pause_before_reload(count);
            tracing::error!("webview: the page's process is gone ({why:?}); loading the page again in {wait:?}");
            GONE.store(true, Ordering::SeqCst);
            let view = view.clone();
            webkit2gtk::glib::timeout_add_local_once(wait, move || if GONE.swap(false, Ordering::SeqCst) { view.reload() });
        });
    });
    if let Err(e) = watched {
        tracing::warn!("webview: cannot watch the page's process: {e}");
    }
    for press in ["guide-tap", "guide-hold"] {
        let app = app.clone();
        app.clone().listen(press, move |_| check(&app));
    }
}

/// The first reload at once. A page that dies again and again must not keep the machine busy. A
/// Guide press does not wait for this (`check`).
fn pause_before_reload(crashes: u32) -> Duration {
    Duration::from_secs(match crashes {
        0 | 1 => 0,
        2 | 3 => 2,
        _ => 30,
    })
}

/// Does the page still answer? If not, end its process: `watch` then loads it again.
fn check(app: &tauri::AppHandle) {
    /// The last question, true once it was answered.
    static ASKED: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);
    let Some(win) = app.get_webview_window("main") else { return };
    // Somebody is waiting for it now, maybe in an app without another way out. The next press works.
    if GONE.swap(false, Ordering::SeqCst) {
        let _ = win.with_webview(|webview| webview.inner().reload());
        return;
    }
    let answered = Arc::new(AtomicBool::new(false));
    {
        let mut asked = crate::sync::lock_or_recover(&ASKED, "webview.ASKED");
        if asked.as_ref().is_some_and(|a| !a.load(Ordering::SeqCst)) { return; } // still waiting for one
        *asked = Some(answered.clone());
    }
    // Not while it loads: what is asked that early never comes back (wry drops the callback), and
    // a page that was fine was ended right after the start.
    let loading = answered.clone();
    let _ = win.with_webview(move |webview| if webview.inner().is_loading() { loading.store(true, Ordering::SeqCst) });
    let answer = answered.clone();
    // An error is an answer too: then the process is gone, and that is already taken care of.
    if win.eval_with_callback("1", move |_| answer.store(true, Ordering::SeqCst)).is_err() {
        answered.store(true, Ordering::SeqCst);
    }
    std::thread::spawn(move || {
        std::thread::sleep(STUCK);
        if !answered.swap(true, Ordering::SeqCst) {
            tracing::error!("webview: the page has not answered for {STUCK:?}; ending its process");
            let _ = win.with_webview(|webview| webview.inner().terminate_web_process());
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_page_that_keeps_dying_is_loaded_less_often() {
        let waits: Vec<u64> = (1..=5).map(|n| super::pause_before_reload(n).as_secs()).collect();
        assert_eq!(waits, [0, 2, 2, 30, 30]);
    }
}
