// OmniDeck — an on-screen keyboard over a launched app, driven by the pad (navpad.rs).
//
// gamescope draws a window that carries GAMESCOPE_EXTERNAL_OVERLAY (the slot MangoHud uses) over
// the app and never gives it the focus, so the field in the app keeps its cursor. The slot is
// drawn unscaled from the top left corner of the screen: the window has to be as large as the
// screen and clear everywhere but on the keyboard.
//
// The page draws the pictures (fonts and colors are there), two per layer: every key plain, and
// every key lit. From then on the page is not involved, it is hidden and WebKit slows it down:
// a move only copies two keys from one picture or the other. What is typed is always what can be
// seen: nothing before the first picture is there, and the old layer until the new one is.
//
// Text goes in through XTEST, to whatever has the focus. A character that is not on a key of its
// own is put on an unused keycode first. That is most of them: a Shift pressed through XTEST does
// not reach Chromium under gamescope (`xdotool key shift+t` types "t" there too).
use serde::Serialize;
use std::sync::{Mutex, OnceLock};
use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::shape::{ConnectionExt as _, SK, SO};
use x11rb::protocol::xproto::*;
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

const COLUMNS: u16 = 10;
const ROWS: u16 = 5;

/// What the pad does while the keyboard is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Up,
    Down,
    Left,
    Right,
    /// The key under the highlight.
    Select,
    Do(Act),
    /// To the other half of the screen: it covers what is being typed.
    Flip,
}

/// What a key does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Char(char),
    Erase,
    Enter,
    CaretLeft,
    CaretRight,
    Shift,
    Symbols,
}

/// One key, for the page to draw.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct KeyCap {
    pub label: String,
    /// The pad button that does the same from anywhere, by its place ("north", "l2"), or "".
    pub pad: String,
    pub row: u16,
    pub col: u16,
    /// Width in columns.
    pub span: u16,
}

/// The picture the page should draw (event `keyboard-draw`).
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct KeyboardPicture {
    pub layer: u16,
    pub width: u16,
    pub height: u16,
    pub columns: u16,
    pub rows: u16,
    pub keys: Vec<KeyCap>,
}

/// Lower case, upper case, symbols.
const LAYERS: [[&str; 4]; 3] = [
    ["1234567890", "qwertyuiop", "asdfghjkl@", "zxcvbnm.-_"],
    ["1234567890", "QWERTYUIOP", "ASDFGHJKL@", "ZXCVBNM.-_"],
    ["!\"#$%&'()*", "+,-./:;<=>", "?@[\\]^_`{|", "}~€£§°äöüß"],
];

fn keys(layer: usize) -> Vec<(KeyCap, Act)> {
    let cap = |label: &str, pad: &str, row, col, span| KeyCap { label: label.into(), pad: pad.into(), row, col, span };
    let mut out = Vec::new();
    for (row, chars) in (0..).zip(LAYERS[layer]) {
        for (col, c) in (0..).zip(chars.chars()) {
            out.push((cap(&c.to_string(), "", row, col, 1), Act::Char(c)));
        }
    }
    let symbols = layer == 2;
    out.extend([
        (cap(if layer == 1 { "abc" } else { "ABC" }, "l2", 4, 0, 1), Act::Shift),
        (cap(if symbols { "abc" } else { "!?#" }, "", 4, 1, 1), Act::Symbols),
        (cap("←", "l1", 4, 2, 1), Act::CaretLeft),
        (cap("Space", "north", 4, 3, 4), Act::Char(' ')),
        (cap("→", "r1", 4, 7, 1), Act::CaretRight),
        (cap("Delete", "west", 4, 8, 1), Act::Erase),
        (cap("Enter", "r2", 4, 9, 1), Act::Enter),
    ]);
    out
}

/// Where the highlight is. `col` is the column it came from, so that going down over the wide
/// space bar and up again ends on the same key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cursor {
    layer: usize,
    row: u16,
    col: u16,
}

impl Cursor {
    const START: Cursor = Cursor { layer: 0, row: 1, col: 4 };

    fn key(&self) -> (KeyCap, Act) {
        let hit = |k: &KeyCap| k.row == self.row && (k.col..k.col + k.span).contains(&self.col);
        keys(self.layer).into_iter().find(|(k, _)| hit(k)).expect("the keys cover the whole grid")
    }

    fn moved(mut self, press: Press) -> Cursor {
        let (key, _) = self.key();
        match press {
            Press::Up => self.row = (self.row + ROWS - 1) % ROWS,
            Press::Down => self.row = (self.row + 1) % ROWS,
            Press::Left => self.col = (key.col + COLUMNS - 1) % COLUMNS,
            Press::Right => self.col = (key.col + key.span) % COLUMNS,
            Press::Select | Press::Do(_) | Press::Flip => {}
        }
        self
    }

    /// The layer after a key was used. One capital, then lower case again.
    fn after(mut self, act: Act) -> Cursor {
        self.layer = match (act, self.layer) {
            (Act::Shift, 1) | (Act::Symbols, 2) => 0,
            (Act::Shift, _) => 1,
            (Act::Symbols, _) => 2,
            (Act::Char(c), 1) if c.is_alphabetic() => 0,
            (_, layer) => layer,
        };
        self
    }
}

/// Where the keyboard is on a screen of `w` x `h`: centered, clear of the edge a TV may cut off.
/// Whole pixels per key, so a key's place needs no rounding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Place {
    x: i16,
    /// In the lower half, where it opens, and in the upper half.
    low: i16,
    high: i16,
    w: u16,
    h: u16,
}

impl Place {
    fn on(w: u16, h: u16) -> Place {
        let key_w = (u32::from(w) * 70 / 100 / u32::from(COLUMNS)) as u16;
        let key_h = (u32::from(h) * 42 / 100 / u32::from(ROWS)) as u16;
        let (kw, kh) = (key_w * COLUMNS, key_h * ROWS);
        Place { x: ((w - kw) / 2) as i16, low: (h - kh - h / 20) as i16, high: (h / 20) as i16, w: kw, h: kh }
    }

    /// Which half to open in. The field was most likely clicked with the pointer, which is still
    /// on it: then not over it.
    fn away_from(&self, pointer_y: i16) -> i16 {
        if pointer_y >= self.low { self.high } else { self.low }
    }
}

/// A decoded picture, as the X server wants it (blue first, color multiplied by alpha).
struct Pixels(Vec<u8>);

fn decode(data_url: &str, w: u16, h: u16) -> Result<Pixels, String> {
    use base64::Engine as _;
    let raw = data_url.strip_prefix("data:image/png;base64,").ok_or("not a PNG data URL")?;
    let png = base64::engine::general_purpose::STANDARD.decode(raw).map_err(|e| e.to_string())?;
    let img = image::load_from_memory_with_format(&png, image::ImageFormat::Png).map_err(|e| e.to_string())?.into_rgba8();
    if img.dimensions() != (w.into(), h.into()) {
        return Err(format!("picture is {:?}, expected {w}x{h}", img.dimensions()));
    }
    let mut px = img.into_raw();
    for p in px.chunks_mut(4) {
        let a = u16::from(p[3]);
        let by_alpha = |c: u8| (u16::from(c) * a / 255) as u8;
        (p[0], p[1], p[2]) = (by_alpha(p[2]), by_alpha(p[1]), by_alpha(p[0]));
    }
    Ok(Pixels(px))
}

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// The keyboard's own X connection, with the window while it is shown.
struct Panel {
    conn: RustConnection,
    root: Window,
    place: Place,
    y: i16,
    screen: (u16, u16),
    /// None until the first picture is there.
    win: Option<(Window, Pixmap, Gcontext)>,
    opened: std::time::Instant,
    /// Plain and lit, per layer.
    pictures: [Option<[Pixels; 2]>; 3],
    cursor: Cursor,
    /// The layer to change to as soon as its picture is there.
    next_layer: Option<usize>,
    typist: Typist,
}

impl Panel {
    fn new() -> Res<Panel> {
        let (conn, screen_num) = x11rb::connect(None)?;
        let root = conn.setup().roots[screen_num].root;
        // Not the size in the setup: gamescope changes the root's size after the server started.
        let size = conn.get_geometry(root)?.reply()?;
        let place = Place::on(size.width, size.height);
        let y = place.away_from(conn.query_pointer(root)?.reply()?.root_y);
        let typist = Typist::new(&conn)?;
        let (opened, screen) = (std::time::Instant::now(), (size.width, size.height));
        let pictures = [None, None, None];
        Ok(Panel { conn, root, place, y, screen, win: None, opened, pictures, cursor: Cursor::START, next_layer: None, typist })
    }

    fn wanted(&self, layer: usize) -> KeyboardPicture {
        let keys = keys(layer).into_iter().map(|(cap, _)| cap).collect();
        KeyboardPicture { layer: layer as u16, width: self.place.w, height: self.place.h, columns: COLUMNS, rows: ROWS, keys }
    }

    /// Copy part of a picture to the screen. It goes to the window's background first, which the
    /// server then shows by itself: also when the window is only mapped a moment later.
    fn put(&self, picture: &Pixels, x: u16, y: u16, w: u16, h: u16) -> Res<()> {
        let Some((win, pixmap, gc)) = self.win else { return Ok(()) };
        let line = usize::from(w) * 4;
        let at_once = ((self.conn.maximum_request_bytes().min(1 << 20) - 64) / line).clamp(1, 512) as u16;
        for top in (0..h).step_by(at_once.into()) {
            let lines = at_once.min(h - top);
            let mut part = Vec::with_capacity(line * usize::from(lines));
            for l in y + top..y + top + lines {
                let start = (usize::from(l) * usize::from(self.place.w) + usize::from(x)) * 4;
                part.extend_from_slice(&picture.0[start..start + line]);
            }
            let to = (self.place.x + x as i16, self.y + (y + top) as i16);
            self.conn.put_image(ImageFormat::Z_PIXMAP, pixmap, gc, w, lines, to.0, to.1, 0, 32, &part)?;
        }
        self.conn.clear_area(false, win, self.place.x + x as i16, self.y + y as i16, w, h)?;
        Ok(())
    }

    fn put_key(&self, cursor: Cursor, lit: bool) -> Res<()> {
        let Some(pictures) = &self.pictures[cursor.layer] else { return Ok(()) };
        let (kw, kh) = (self.place.w / COLUMNS, self.place.h / ROWS);
        let (key, _) = cursor.key();
        self.put(&pictures[usize::from(lit)], key.col * kw, key.row * kh, key.span * kw, kh)
    }

    /// Draw the current layer, on a new window if there is none.
    fn show(&mut self) -> Res<()> {
        let Some(pictures) = &self.pictures[self.cursor.layer] else { return Ok(()) };
        let new = self.win.is_none();
        if new {
            self.win = Some(self.create()?);
        }
        self.put(&pictures[0], 0, 0, self.place.w, self.place.h)?;
        self.put_key(self.cursor, true)?;
        if let Some((win, ..)) = self.win.filter(|_| new) {
            self.conn.map_window(win)?;
        }
        self.conn.flush()?;
        Ok(())
    }

    fn create(&self) -> Res<(Window, Pixmap, Gcontext)> {
        let conn = &self.conn;
        let screen = conn.setup().roots.iter().find(|s| s.root == self.root).ok_or("no screen")?;
        let depth = screen.allowed_depths.iter().find(|d| d.depth == 32).ok_or("no window can be see-through here")?;
        let visual = depth.visuals.iter().find(|v| v.class == VisualClass::TRUE_COLOR).ok_or("no true color")?.visual_id;
        let (w, h) = self.screen;
        let (win, pixmap, gc, colors) = (conn.generate_id()?, conn.generate_id()?, conn.generate_id()?, conn.generate_id()?);
        conn.create_pixmap(32, pixmap, self.root, w, h)?;
        conn.create_gc(gc, pixmap, &CreateGCAux::new().foreground(0))?;
        conn.poly_fill_rectangle(pixmap, gc, &[Rectangle { x: 0, y: 0, width: w, height: h }])?;
        conn.create_colormap(ColormapAlloc::NONE, colors, self.root, visual)?;
        let look = CreateWindowAux::new().background_pixmap(pixmap).border_pixel(0).colormap(colors);
        conn.create_window(32, win, self.root, 0, 0, w, h, 0, WindowClass::INPUT_OUTPUT, visual, &look)?;
        let slot = conn.intern_atom(false, b"GAMESCOPE_EXTERNAL_OVERLAY")?.reply()?.atom;
        conn.change_property32(PropMode::REPLACE, win, slot, AtomEnum::CARDINAL, &[1])?;
        conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_NAME, AtomEnum::STRING, b"omnideck keyboard")?;
        // The pointer goes through it to the app.
        conn.shape_rectangles(SO::SET, SK::INPUT, ClipOrdering::UNSORTED, win, 0, 0, &[])?;
        Ok((win, pixmap, gc))
    }

    fn hide(&mut self) {
        if let Some((win, pixmap, gc)) = self.win.take() {
            let _ = self.conn.destroy_window(win);
            let _ = self.conn.free_pixmap(pixmap);
            let _ = self.conn.free_gc(gc);
        }
        self.typist.clear(&self.conn);
    }

    /// To the other half of the screen.
    fn flip(&mut self) -> Res<()> {
        let Some((win, pixmap, gc)) = self.win else { return Ok(()) };
        let Place { x, w: width, h: height, .. } = self.place;
        self.conn.poly_fill_rectangle(pixmap, gc, &[Rectangle { x, y: self.y, width, height }])?;
        self.conn.clear_area(false, win, x, self.y, width, height)?;
        self.y = if self.y == self.place.low { self.place.high } else { self.place.low };
        self.show()
    }

    /// The page drew `layer`: show it if it is waited for.
    fn drawn(&mut self, layer: usize, pictures: [Pixels; 2]) -> Res<()> {
        self.pictures[layer] = Some(pictures);
        let wanted = self.next_layer.take_if(|l| *l == layer);
        if let Some(layer) = wanted {
            self.cursor.layer = layer;
        }
        if wanted.is_some() || self.win.is_none() { self.show() } else { Ok(()) }
    }

    fn press(&mut self, press: Press) -> Res<()> {
        if self.win.is_none() {
            return Ok(()); // nobody can see what this would type
        }
        if press == Press::Flip {
            return self.flip();
        }
        let before = self.cursor;
        let act = match press {
            Press::Select => Some(before.key().1),
            Press::Do(act) => Some(act),
            _ => None,
        };
        self.cursor = before.moved(press);
        if let Some(act) = act {
            self.typist.act(&self.conn, self.root, act)?;
            self.cursor = self.cursor.after(act);
        }
        if self.pictures[self.cursor.layer].is_none() {
            // The page is still drawing it.
            self.next_layer = Some(self.cursor.layer);
            self.cursor.layer = before.layer;
        }
        if self.cursor.layer != before.layer {
            self.next_layer = None;
            self.show()?;
        } else if self.cursor != before {
            self.put_key(before, false)?;
            self.put_key(self.cursor, true)?;
            self.conn.flush()?;
        }
        Ok(())
    }
}

/// Presses keys on the X server.
struct Typist {
    first: Keycode,
    per: usize,
    map: Vec<Keysym>,
    /// Keycodes with nothing on them, what we put there (0: nothing yet), and which is next.
    spare: Vec<(Keycode, Keysym)>,
    next: usize,
}

const XK_BACKSPACE: Keysym = 0xff08;
const XK_RETURN: Keysym = 0xff0d;
const XK_LEFT: Keysym = 0xff51;
const XK_RIGHT: Keysym = 0xff53;

/// The keysym of a character: Latin-1 is its own, everything else is Unicode with a mark.
fn keysym(c: char) -> Keysym {
    let c = c as u32;
    if c < 0x100 { c } else { 0x0100_0000 | c }
}

impl Typist {
    fn new(conn: &RustConnection) -> Res<Typist> {
        let (first, last) = (conn.setup().min_keycode, conn.setup().max_keycode);
        let reply = conn.get_keyboard_mapping(first, last - first + 1)?.reply()?;
        let per = usize::from(reply.keysyms_per_keycode);
        let empty = |(i, keys): (usize, &[Keysym])| keys.iter().all(|&k| k == 0).then_some((first + i as u8, 0));
        let spare = reply.keysyms.chunks(per).enumerate().filter_map(empty).collect();
        Ok(Typist { first, per, map: reply.keysyms, spare, next: 0 })
    }

    /// The key that gives `sym` without a modifier.
    fn find(&self, sym: Keysym) -> Option<Keycode> {
        let at = self.map.chunks(self.per).position(|keys| keys.first() == Some(&sym))?;
        Some(self.first + at as u8)
    }

    fn act(&mut self, conn: &RustConnection, root: Window, act: Act) -> Res<()> {
        let sym = match act {
            Act::Char(c) => keysym(c),
            Act::Erase => XK_BACKSPACE,
            Act::Enter => XK_RETURN,
            Act::CaretLeft => XK_LEFT,
            Act::CaretRight => XK_RIGHT,
            Act::Shift | Act::Symbols => return Ok(()),
        };
        let known = self.find(sym).or_else(|| self.spare.iter().find(|&&(_, on)| on == sym).map(|&(code, _)| code));
        let code = match known {
            Some(code) => code,
            None => {
                let at = self.next % self.spare.len().max(1);
                self.next = at + 1;
                let (code, on) = self.spare.get_mut(at).ok_or("no unused keycode")?;
                *on = sym;
                conn.change_keyboard_mapping(1, *code, 2, &[sym, sym])?;
                conn.sync()?;
                // The app has to hear about the new key before it is pressed.
                std::thread::sleep(std::time::Duration::from_millis(12));
                *code
            }
        };
        for event in [KEY_PRESS_EVENT, KEY_RELEASE_EVENT] {
            conn.xtest_fake_input(event, code, 0, root, 0, 0, 0)?;
        }
        conn.flush()?;
        Ok(())
    }

    /// Give back the keycodes that were borrowed. Waits for the server: a connection that ends
    /// right after the requests takes them with it, and the next keyboard would find none.
    fn clear(&mut self, conn: &RustConnection) {
        for (code, on) in self.spare.iter_mut().filter(|(_, on)| *on != 0) {
            *on = 0;
            let _ = conn.change_keyboard_mapping(1, *code, 1, &[0]);
        }
        let _ = conn.sync();
    }
}

static APP: OnceLock<tauri::AppHandle> = OnceLock::new();
static PANEL: Mutex<Option<Panel>> = Mutex::new(None);

pub fn init(app: tauri::AppHandle) {
    let _ = APP.set(app);
}

fn panel() -> std::sync::MutexGuard<'static, Option<Panel>> {
    crate::sync::lock_or_recover(&PANEL, "keyboard.PANEL")
}

pub fn is_open() -> bool {
    #[cfg(test)]
    if PRESSED.with_borrow(Option::is_some) {
        return true;
    }
    panel().is_some()
}

#[cfg(test)]
thread_local! {
    /// For the tests of navpad.rs: a keyboard that is open and notes what it is told.
    pub static PRESSED: std::cell::RefCell<Option<Vec<Press>>> = const { std::cell::RefCell::new(None) };
}

/// Ask the page for the pictures of a layer; `keyboard_pictures` is its answer.
fn ask(p: &Panel, layer: usize) {
    use tauri::Emitter;
    if let Some(app) = APP.get() {
        let _ = app.emit("keyboard-draw", p.wanted(layer));
    }
}

pub fn open() {
    if crate::switcher::cloud_game_in_front() {
        return;
    }
    let mut open = panel();
    if open.is_some() {
        return;
    }
    match Panel::new() {
        Ok(p) => {
            ask(&p, p.cursor.layer);
            *open = Some(p);
        }
        Err(e) => tracing::warn!("keyboard: {e}"),
    }
}

/// How long the page may take for the first picture. It hangs or is being loaded again after that,
/// and the pad would drive a keyboard that nobody sees.
const FIRST_PICTURE: std::time::Duration = std::time::Duration::from_secs(2);

/// Called all the time by the pad thread.
pub fn tick() {
    let mut open = panel();
    if open.as_ref().is_some_and(|p| p.win.is_none() && p.opened.elapsed() > FIRST_PICTURE) {
        tracing::warn!("keyboard: closed: the page did not draw it");
        *open = None;
    }
}

pub fn close() {
    #[cfg(test)]
    PRESSED.set(None);
    if let Some(mut p) = panel().take() {
        p.hide();
    }
}

pub fn press(press: Press) {
    #[cfg(test)]
    PRESSED.with_borrow_mut(|p| p.iter_mut().for_each(|p| p.push(press)));
    let mut open = panel();
    let Some(p) = open.as_mut() else { return };
    // The X server is gone, or never let us type: better no keyboard than a dead one.
    if let Err(e) = p.press(press) {
        tracing::warn!("keyboard: closed: {e}");
        p.hide();
        *open = None;
    }
}

/// The page drew a layer (PNG data URLs, every key plain and every key lit).
#[tauri::command(async)]
pub fn keyboard_pictures(layer: usize, plain: String, lit: String) -> Result<(), String> {
    let (w, h) = panel().as_ref().map(|p| (p.place.w, p.place.h)).ok_or("the keyboard was closed meanwhile")?;
    if layer >= LAYERS.len() {
        return Err("no such layer".into());
    }
    let pictures = [decode(&plain, w, h)?, decode(&lit, w, h)?];
    let mut open = panel();
    // Closed and opened again while these were read, maybe on a screen of another size.
    let Some(p) = open.as_mut().filter(|p| (p.place.w, p.place.h) == (w, h)) else { return Ok(()) };
    p.drawn(layer, pictures).map_err(|e| e.to_string())?;
    // The other layers right after, so that the first capital does not have to wait.
    if let Some(missing) = p.pictures.iter().position(Option::is_none) {
        ask(p, missing);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every place in the grid is one key, on every layer.
    #[test]
    fn the_keys_cover_the_grid_without_overlap() {
        for layer in 0..LAYERS.len() {
            let mut seen = std::collections::HashSet::new();
            for (k, _) in keys(layer) {
                for col in k.col..k.col + k.span {
                    assert!(col < COLUMNS && k.row < ROWS && seen.insert((k.row, col)), "layer {layer}: {k:?}");
                }
            }
            assert_eq!(seen.len(), usize::from(COLUMNS * ROWS), "layer {layer}");
        }
    }

    #[test]
    fn moving_wraps_and_remembers_the_column_across_the_space_bar() {
        let label = |c: Cursor| c.key().0.label;
        let go = |c: Cursor, presses: &[Press]| presses.iter().fold(c, |c, &p| c.moved(p));
        use Press::*;
        assert_eq!(label(Cursor::START), "t");
        assert_eq!(label(go(Cursor::START, &[Down, Down, Down])), "Space");
        assert_eq!(label(go(Cursor::START, &[Down, Down, Down, Up])), "b");
        assert_eq!(label(go(Cursor::START, &[Down, Down, Down, Left])), "←");
        assert_eq!(label(go(Cursor::START, &[Down, Down, Down, Right])), "→");
        assert_eq!(label(go(Cursor::START, &[Up, Up])), "Space");
        assert_eq!(label(go(Cursor::START, &[Left, Left, Left, Left, Left])), "p");
    }

    #[test]
    fn shift_is_for_one_letter() {
        let upper = Cursor::START.after(Act::Shift);
        assert_eq!(upper.key().1, Act::Char('T'));
        assert_eq!(upper.after(Act::Erase).layer, 1);
        assert_eq!(upper.after(Act::Char('7')).layer, 1);
        assert_eq!(upper.after(Act::Char('T')).layer, 0);
        assert_eq!(upper.after(Act::Shift).layer, 0);
        assert_eq!(upper.after(Act::Symbols).after(Act::Char('?')).layer, 2);
        assert_eq!(upper.after(Act::Symbols).after(Act::Symbols).layer, 0);
    }

    #[test]
    fn it_fits_on_every_screen() {
        for (w, h) in [(1280, 720), (1280, 800), (1920, 1080), (3440, 1440), (3840, 2160)] {
            let p = Place::on(w, h);
            assert!(p.x > 0 && p.x as u16 + p.w < w, "{w}x{h}");
            assert!(p.low as u16 > h / 2 && p.low as u16 + p.h < h - h / 25, "{w}x{h}");
            assert!(p.high as u16 > h / 25 && p.high as u16 + p.h < h / 2, "{w}x{h}");
        }
    }

    #[test]
    fn it_opens_in_the_half_without_the_pointer() {
        let p = Place::on(1920, 1080);
        assert_eq!([10, 540, 1000].map(|y| p.away_from(y)), [p.low, p.low, p.high]);
    }

    #[test]
    fn pictures_are_checked_and_turned_into_x_pixels() {
        let png = |w, h| {
            use base64::Engine as _;
            let mut out = std::io::Cursor::new(Vec::new());
            image::RgbaImage::from_pixel(w, h, image::Rgba([255, 100, 0, 128])).write_to(&mut out, image::ImageFormat::Png).unwrap();
            format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(out.into_inner()))
        };
        assert_eq!(decode(&png(2, 1), 2, 1).unwrap().0, [0, 50, 128, 128, 0, 50, 128, 128]);
        assert!(decode(&png(2, 2), 2, 1).is_err());
        assert!(decode("data:image/png;base64,AAAA", 2, 1).is_err());
        assert!(decode("https://example.org/x.png", 2, 1).is_err());
    }
}
