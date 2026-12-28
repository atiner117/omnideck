// The way back into a Windows game (Wine, Proton) on gamescope 3.17.3 and later.
//
// With Direct3D 9 a game in exclusive fullscreen minimises itself when it loses the screen, and once
// more on the way back: Wine tells it that it is active before its window is restored, and Direct3D
// then asks for "minimised" again. (With Direct3D 11 it only leaves fullscreen.) gamescope 3.17.3 obeys if any other window can take over, so Home was in
// front again after 50 ms, and nobody got back into the game. If no other window can, gamescope
// refuses and makes Wine restore the window.
//
// So all other windows, Home and the game's own launcher included, stand aside until the game is
// really back: they get the mark of a disabled window, which gamescope never prefers. It reads
// the mark from a property that Wine sets on its windows (`_WINE_HWND_STYLE`).

use std::time::Duration;

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt, MapState, PropMode, Window, WindowClass};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use crate::switcher::{gamescope_focused_window, with_x11, wm_instance};

/// The Win32 style bit of a disabled window.
const WS_DISABLED: u32 = 0x0800_0000;
/// `WM_STATE` and the initial state in `WM_HINTS` of a minimised window (ICCCM 4.1).
const ICONIC: u32 = 3;
/// How often the game's window is looked at, how often in a row it must be fine, and when to give up.
const TICK: Duration = Duration::from_millis(50);
const CALM: u32 = 5;
const TICKS: u32 = 30;

/// The windows that stand aside for `game`, with the style Wine had given them. Dropping it lets
/// them back in, so it must not be dropped inside `with_x11`.
#[derive(Default)]
pub(crate) struct Aside {
    game: Window,
    others: Vec<(Window, Option<u32>)>,
}

impl Aside {
    /// `game` is about to be in front, `mapped` are the windows that get mapped with it. Does
    /// nothing unless `game` is a Windows program's window.
    pub(crate) fn make_room(&mut self, conn: &RustConnection, root: Window, game: Window, mapped: &[Window]) {
        if !is_windows_program(conn, game) { return; }
        let Some(style) = atom(conn, b"_WINE_HWND_STYLE") else { return };
        let Ok(Ok(tree)) = conn.query_tree(root).map(|c| c.reply()) else { return };
        self.game = game;
        for win in tree.children {
            if win == game || !(mapped.contains(&win) || is_shown(conn, win)) { continue; }
            let own = number(conn, win, style, 0);
            self.others.push((win, own));
            let marked = own.unwrap_or(0) | WS_DISABLED;
            let _ = conn.change_property32(PropMode::REPLACE, win, style, AtomEnum::CARDINAL, &[marked]);
        }
        let _ = conn.flush();
    }

    /// Wait until the game has been in front and not minimised for a moment. Wine answers within
    /// 200 ms; a game that needs longer than `TICKS` gets no more help. Nothing to wait for when
    /// the game ends meanwhile, or when an app that was just started comes up.
    pub(crate) fn until_settled(self) {
        if self.others.is_empty() { return; }
        let mut calm = 0;
        for _ in 0..TICKS {
            std::thread::sleep(TICK);
            let look = with_x11(|conn, root| {
                let front = gamescope_focused_window(conn, root);
                let new = front.is_some_and(|w| w != self.game && !self.others.iter().any(|&(o, _)| o == w));
                if new || !is_shown(conn, self.game) { return None; }
                Some(front == Some(self.game) && !is_minimised(conn, self.game))
            }).flatten();
            let Some(fine) = look else { return };
            calm = if fine { calm + 1 } else { 0 };
            if calm == CALM { return; }
        }
        tracing::info!("switcher: the Windows program did not restore its window in time");
    }
}

impl Drop for Aside {
    fn drop(&mut self) {
        if self.others.is_empty() { return; }
        with_x11(|conn, _| {
            let Some(style) = atom(conn, b"_WINE_HWND_STYLE") else { return };
            for &(win, own) in &self.others {
                // Changed by Wine meanwhile: then it is right as it is.
                if number(conn, win, style, 0) != Some(own.unwrap_or(0) | WS_DISABLED) { continue; }
                let _ = match own {
                    Some(own) => conn.change_property32(PropMode::REPLACE, win, style, AtomEnum::CARDINAL, &[own]),
                    None => conn.delete_property(win, style),
                };
            }
            let _ = conn.flush();
        });
    }
}

/// Give a Windows game that Home covers a moment to minimise itself. Its window must not be
/// unmapped before that: Wine maps a window again to minimise it, so the game would come back.
pub(crate) fn wait_until_minimised(game: Window) {
    for _ in 0..8 {
        let wait = with_x11(|conn, _| is_windows_program(conn, game) && !is_minimised(conn, game));
        if wait != Some(true) { return; }
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// Is `win` a window of Wine or Proton?
pub(crate) fn is_windows_program(conn: &RustConnection, win: Window) -> bool {
    let styled = atom(conn, b"_WINE_HWND_STYLE").and_then(|p| number(conn, win, p, 0)).is_some();
    styled || is_exe(wm_instance(conn, win).as_deref())
}

/// Wine names a window after its program. Proton names it after the Steam game, but sets the style.
fn is_exe(instance: Option<&str>) -> bool {
    instance.is_some_and(|name| name.to_ascii_lowercase().ends_with(".exe"))
}

/// Wine says in `WM_HINTS` what its own window is, whatever the window manager wrote in `WM_STATE`.
fn is_minimised(conn: &RustConnection, win: Window) -> bool {
    let state = atom(conn, b"WM_STATE").and_then(|p| number(conn, win, p, 0));
    state == Some(ICONIC) || number(conn, win, AtomEnum::WM_HINTS.into(), 2) == Some(ICONIC)
}

fn is_shown(conn: &RustConnection, win: Window) -> bool {
    conn.get_window_attributes(win).ok().and_then(|c| c.reply().ok())
        .is_some_and(|a| a.map_state == MapState::VIEWABLE && a.class == WindowClass::INPUT_OUTPUT)
}

fn atom(conn: &RustConnection, name: &[u8]) -> Option<Atom> {
    Some(conn.intern_atom(false, name).ok()?.reply().ok()?.atom)
}

fn number(conn: &RustConnection, win: Window, prop: Atom, index: u32) -> Option<u32> {
    conn.get_property(false, win, prop, AtomEnum::ANY, index, 1).ok()?.reply().ok()?.value32()?.next()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_windows_program_is_known_by_its_name() {
        assert!(super::is_exe(Some("game.exe")));
        assert!(super::is_exe(Some("Launcher.EXE")));
        for other in [None, Some(""), Some("firefox"), Some("steam_app_570"), Some("exe")] {
            assert!(!super::is_exe(other), "{other:?}");
        }
    }
}
