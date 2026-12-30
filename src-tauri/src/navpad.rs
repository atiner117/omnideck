// OmniDeck — navpad: gamepad → virtual keyboard/mouse bridge for launched apps.
//
// The reason OmniDeck exists is "navigate everything from the couch" — but a launched
// PWA/browser only understands keyboard and mouse. This module creates a virtual
// keyboard+mouse over /dev/uinput (same mechanism as examples/virtual-pad.rs, in the
// other direction) and, WHILE A LAUNCHED APP IS IN FRONT, translates the pad:
//
//   dpad / left stick   → arrow-key pulses with console-style repeat (TV-UI navigation;
//                          Jellyfin-web, YouTube TV, etc. are fully arrow-driven)
//   right stick         → mouse pointer (squared response curve) — the primary way to
//                          navigate arbitrary web UIs, the PlayStation-browser answer
//   A (South)           → left click   (select where the pointer is — the main action)
//   B (East)            → Escape       (back in every TV-style web UI)
//   X (West)            → Enter        (activate the focused element in keyboard/spatial UIs)
//   Y (North)           → Space        (play/pause in players)
//   R2 / L2             → left / right mouse button (R2 held = press-and-hold / drag)
//   L1 / R1             → scroll wheel up / down (with repeat)
//   L3                  → on-screen keyboard (keyboard.rs), which then has the pad to itself
//                          except for the pointer
//
// Activation is the switcher's ground truth (an owned window is viewable ⇒ gamescope has
// it focused ⇒ input belongs to the app), cached briefly; when OmniDeck itself is in
// front the bridge is inert and the webview keeps its own gamepad handling. The Guide
// button never reaches here (gamepad_loop consumes it for switch/close).
//
// Input delivery is via the kernel, so it works for any X11 client under gamescope's
// Xwayland — Chromium, Firefox, mpv, Qt — with zero per-app integration.
use evdev::uinput::VirtualDeviceBuilder;
use evdev::{AttributeSet, EventType, InputEvent, Key, RelativeAxisType};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const ACTIVE_CACHE: Duration = Duration::from_millis(300);

/// Bumped by the switcher on every hide/show transition so the activation gate re-checks
/// immediately instead of trusting a ≤300 ms stale answer: a stale `true` right after
/// deck_open meant the first press injected a click into OmniDeck's own UI (which could
/// land on the deck scrim and dismiss it), and a stale `false` right after deck_show
/// dropped the first presses meant for the re-shown app.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// Called by the switcher after any hide/show so `active()` re-probes on the next event.
pub fn invalidate() {
    GENERATION.fetch_add(1, Ordering::Relaxed);
    crate::keyboard::close(); // it was for the app that was in front
}
const REPEAT_FIRST: Duration = Duration::from_millis(400);
const REPEAT_NEXT: Duration = Duration::from_millis(90);
const WHEEL_REPEAT: Duration = Duration::from_millis(120);
/// Stick deflection that engages / releases a direction (hysteresis so a stick resting
/// near the threshold doesn't machine-gun arrows).
const ENGAGE: f32 = 0.55;
const RELEASE: f32 = 0.35;
/// Right-stick pointer: deadzone and full-deflection speed in px per 8 ms tick (~1600 px/s).
const PTR_DEADZONE: f32 = 0.15;
const PTR_MAX_PER_TICK: f32 = 13.0;

const UP: usize = 0;
const DOWN: usize = 1;
const LEFT: usize = 2;
const RIGHT: usize = 3;
const DIR_KEYS: [Key; 4] = [Key::KEY_UP, Key::KEY_DOWN, Key::KEY_LEFT, Key::KEY_RIGHT];

#[derive(Default, Clone, Copy)]
struct Dir {
    dpad: bool,
    stick: bool,
    /// Next auto-repeat deadline while engaged.
    next: Option<Instant>,
}

impl Dir {
    fn engaged(&self) -> bool {
        self.dpad || self.stick
    }
}

/// Where the bridge writes: the uinput device, or a recorder in tests.
type Out = Box<dyn FnMut(&[InputEvent]) -> std::io::Result<()>>;

pub struct NavPad {
    out: Out,
    /// Tests have no gamescope to ask: is an app in front?
    #[cfg(test)]
    app_in_front: Option<bool>,
    // Activation gate (cached — an X round-trip per input event would be silly).
    cached_active: bool,
    last_check: Instant,
    seen_gen: u64, // GENERATION value the cache was computed at (see invalidate)
    logged_active: bool, // last active-state we logged, so transitions log once each
    emitted_since_active: bool, // did we deliver anything this activation? (diagnostic)
    /// Consecutive uinput emit failures; the bridge self-disables past EMIT_FAIL_LIMIT so a
    /// device that starts rejecting writes can't flood the session log at the ~8 ms loop rate.
    emit_fails: u32,
    disabled: bool,
    // Navigation state.
    dirs: [Dir; 4],
    ptr_x: f32,
    ptr_y: f32,
    // Fractional pointer remainder so slow deflections still move.
    ptr_rem: (f32, f32),
    wheel: i32, // -1, 0, +1 currently held
    wheel_next: Option<Instant>,
    /// A held key of the on-screen keyboard, and when it comes again.
    again: Option<(crate::keyboard::Press, Instant)>,
    /// Keys/buttons currently held down through the bridge (released in bulk when the
    /// app goes away mid-press, so nothing stays stuck).
    held: Vec<Key>,
}

/// `OMNIDECK_NAVPAD=0` keeps the bridge off. The kernel hands its key presses to whatever reads
/// /dev/input, so in a nested test session they land in the focused window of the desktop
/// around it, not in the app under test.
pub fn turned_off() -> bool {
    std::env::var_os("OMNIDECK_NAVPAD").is_some_and(|v| v == "0")
}

impl NavPad {
    /// Build the virtual device; None (with one log line) when /dev/uinput isn't writable —
    /// the rest of the app works fine without the bridge.
    pub fn new() -> Option<NavPad> {
        let mut keys = AttributeSet::<Key>::new();
        for k in [
            Key::KEY_UP, Key::KEY_DOWN, Key::KEY_LEFT, Key::KEY_RIGHT,
            Key::KEY_ENTER, Key::KEY_ESC, Key::KEY_SPACE,
            Key::BTN_LEFT, Key::BTN_RIGHT,
        ] {
            keys.insert(k);
        }
        let mut rel = AttributeSet::<RelativeAxisType>::new();
        rel.insert(RelativeAxisType::REL_X);
        rel.insert(RelativeAxisType::REL_Y);
        rel.insert(RelativeAxisType::REL_WHEEL);
        let dev = VirtualDeviceBuilder::new()
            .and_then(|b| b.name("OmniDeck Navigation Bridge").with_keys(&keys)?.with_relative_axes(&rel)?.build());
        match dev {
            Ok(mut dev) => {
                tracing::info!("navpad: virtual keyboard/mouse ready (/dev/uinput)");
                Some(Self::writing_to(Box::new(move |events| dev.emit(events))))
            }
            Err(e) => {
                tracing::warn!(
                    "navpad: /dev/uinput unavailable ({e}) — controller won't drive launched \
                     apps (the package's 60-omnideck-uinput.rules grants it to the user at the seat)"
                );
                None
            }
        }
    }

    fn writing_to(out: Out) -> NavPad {
        NavPad {
            out,
            #[cfg(test)]
            app_in_front: None,
            cached_active: false,
            last_check: Instant::now() - ACTIVE_CACHE,
            seen_gen: 0,
            logged_active: false,
            emitted_since_active: false,
            emit_fails: 0,
            disabled: false,
            dirs: Default::default(),
            ptr_x: 0.0,
            ptr_y: 0.0,
            ptr_rem: (0.0, 0.0),
            wheel: 0,
            wheel_next: None,
            again: None,
            held: Vec::new(),
        }
    }

    /// Is a launched app in front? Same gate policy as the switcher (session-only unless
    /// OMNIDECK_FORCE_HOTKEY), refreshed at most every ACTIVE_CACHE.
    fn active(&mut self) -> bool {
        #[cfg(test)]
        if let Some(active) = self.app_in_front {
            return active;
        }
        if self.disabled {
            return false; // uinput went bad — the whole bridge is inert (handle/tick no-op)
        }
        if !crate::switcher::session_ok() {
            return false;
        }
        let gen = GENERATION.load(Ordering::Relaxed);
        if gen != self.seen_gen || self.last_check.elapsed() >= ACTIVE_CACHE {
            self.seen_gen = gen;
            self.cached_active = crate::switcher::owned_app_focused();
            self.last_check = Instant::now();
            // Log each transition once so a session log answers "did the bridge engage?"
            // (the couch test couldn't tell whether the gate or the delivery was the issue).
            if self.cached_active != self.logged_active {
                if self.cached_active {
                    tracing::info!("navpad: ACTIVE — launched app in front, pad now drives it");
                    self.emitted_since_active = false;
                } else {
                    tracing::info!(
                        "navpad: inactive — OmniDeck in front (delivered input this activation: {})",
                        self.emitted_since_active
                    );
                }
                self.logged_active = self.cached_active;
            }
        }
        self.cached_active
    }

    fn emit(&mut self, events: &[InputEvent]) {
        // Past this many consecutive failures the device is treated as gone: disable the bridge
        // so we stop trying (and stop logging) every tick, rather than flooding the log forever.
        const EMIT_FAIL_LIMIT: u32 = 20;
        match (self.out)(events) {
            Ok(()) => {
                if self.emit_fails > 0 {
                    tracing::info!("navpad: uinput writes recovered after {} failure(s)", self.emit_fails);
                    self.emit_fails = 0;
                }
                if !self.emitted_since_active {
                    // First delivery of an activation — proves the uinput device is being read.
                    tracing::info!("navpad: delivered first input to the focused app");
                    self.emitted_since_active = true;
                }
            }
            Err(e) => {
                self.emit_fails += 1;
                if self.emit_fails == 1 {
                    // Log only the transition into failure — not every subsequent tick.
                    tracing::warn!("navpad: uinput emit failed ({e}) — will disable after repeated failures");
                }
                if self.emit_fails >= EMIT_FAIL_LIMIT {
                    self.disabled = true;
                    tracing::warn!("navpad: disabled after {EMIT_FAIL_LIMIT} consecutive emit failures — controller no longer drives launched apps this session");
                }
            }
        }
    }

    /// One key pulse (down+up). TV-style web UIs act on keydown; the immediate keyup keeps
    /// autorepeat OURS (deterministic across X/Xwayland clients) and nothing can stick.
    fn pulse(&mut self, key: Key) {
        self.emit(&[
            InputEvent::new(EventType::KEY, key.code(), 1),
            InputEvent::new(EventType::KEY, key.code(), 0),
        ]);
    }

    /// One step in a direction: an arrow key for the app, or on the on-screen keyboard.
    fn step(&mut self, dir: usize) {
        use crate::keyboard::Press;
        if crate::keyboard::is_open() {
            crate::keyboard::press([Press::Up, Press::Down, Press::Left, Press::Right][dir]);
        } else {
            self.pulse(DIR_KEYS[dir]);
        }
    }

    /// A button while the on-screen keyboard is open. The buttons are the PlayStation keyboard's.
    fn keyboard_button(&mut self, button: gilrs::Button, down: bool) {
        use crate::keyboard::{close, press, Act, Press};
        use gilrs::Button as B;
        self.again = None;
        let what = match button {
            B::South => Press::Select,
            B::North => Press::Do(Act::Char(' ')),
            B::West => Press::Do(Act::Erase),
            B::LeftTrigger => Press::Do(Act::CaretLeft),
            B::RightTrigger => Press::Do(Act::CaretRight),
            B::LeftTrigger2 => Press::Do(Act::Shift),
            B::RightTrigger2 => Press::Do(Act::Enter),
            B::RightThumb => Press::Flip,
            B::East if down => return close(),
            _ => return,
        };
        if down {
            press(what);
            if matches!(what, Press::Do(Act::Erase | Act::CaretLeft | Act::CaretRight)) {
                self.again = Some((what, Instant::now() + REPEAT_FIRST));
            }
        }
    }

    fn key_down(&mut self, key: Key) {
        self.emit(&[InputEvent::new(EventType::KEY, key.code(), 1)]);
        if !self.held.contains(&key) {
            self.held.push(key);
        }
    }

    fn key_up(&mut self, key: Key) {
        self.emit(&[InputEvent::new(EventType::KEY, key.code(), 0)]);
        self.held.retain(|&k| k != key);
    }

    fn set_dir(&mut self, dir: usize, source_stick: bool, on: bool) {
        let d = &mut self.dirs[dir];
        let was = d.engaged();
        if source_stick {
            d.stick = on;
        } else {
            d.dpad = on;
        }
        let now_engaged = self.dirs[dir].engaged();
        if now_engaged && !was {
            self.step(dir);
            self.dirs[dir].next = Some(Instant::now() + REPEAT_FIRST);
        } else if !now_engaged {
            self.dirs[dir].next = None;
        }
    }

    /// Map a stick axis to its two directions with hysteresis.
    fn stick_axis(&mut self, v: f32, neg_dir: usize, pos_dir: usize) {
        for (dir, dv) in [(neg_dir, -v), (pos_dir, v)] {
            let engaged = self.dirs[dir].stick;
            if !engaged && dv > ENGAGE {
                self.set_dir(dir, true, true);
            } else if engaged && dv < RELEASE {
                self.set_dir(dir, true, false);
            }
        }
    }

    /// Translate one gilrs event. Call AFTER the Guide handling; cheap no-op when the
    /// bridge isn't active. Returns true when the event was delivered to the app — the
    /// caller must then NOT forward it to the webview: the hidden dashboard's handler has
    /// no app-in-front gate, so a forwarded press would also activate tiles / toggle
    /// favorites / open modals behind the app the user is actually driving.
    pub fn handle(&mut self, event: &gilrs::EventType) -> bool {
        use gilrs::{Axis, Button, EventType as G};
        if !self.active() {
            return false;
        }
        match *event {
            // The pad is gone (battery, Bluetooth), so no release will come for what it held.
            G::Disconnected => self.let_go(),
            G::ButtonPressed(b, _) | G::ButtonReleased(b, _) => {
                let down = matches!(*event, G::ButtonPressed(..));
                match b {
                    Button::DPadUp => self.set_dir(UP, false, down),
                    Button::DPadDown => self.set_dir(DOWN, false, down),
                    Button::DPadLeft => self.set_dir(LEFT, false, down),
                    Button::DPadRight => self.set_dir(RIGHT, false, down),
                    Button::LeftThumb if down => {
                        self.let_go();
                        if crate::keyboard::is_open() { crate::keyboard::close() } else { crate::keyboard::open() }
                    }
                    _ if crate::keyboard::is_open() => self.keyboard_button(b, down),
                    // A/South = the primary "select": a LEFT CLICK where the pointer is —
                    // the user navigates with the right-stick pointer and expects cross/A to
                    // click (couch test 2026-07-09). Enter (for keyboard/spatial-nav apps like
                    // Jellyfin-web) is on X/West so the two never double-fire on toggles.
                    Button::South => if down { self.key_down(Key::BTN_LEFT) } else { self.key_up(Key::BTN_LEFT) },
                    Button::East => if down { self.key_down(Key::KEY_ESC) } else { self.key_up(Key::KEY_ESC) },
                    Button::West => if down { self.key_down(Key::KEY_ENTER) } else { self.key_up(Key::KEY_ENTER) },
                    Button::North => if down { self.key_down(Key::KEY_SPACE) } else { self.key_up(Key::KEY_SPACE) },
                    Button::RightTrigger2 => if down { self.key_down(Key::BTN_LEFT) } else { self.key_up(Key::BTN_LEFT) },
                    Button::LeftTrigger2 => if down { self.key_down(Key::BTN_RIGHT) } else { self.key_up(Key::BTN_RIGHT) },
                    Button::RightTrigger => {
                        self.wheel = if down { -1 } else { 0 }; // wheel: negative = scroll down
                        self.wheel_next = down.then(Instant::now);
                    }
                    Button::LeftTrigger => {
                        self.wheel = if down { 1 } else { 0 };
                        self.wheel_next = down.then(Instant::now);
                    }
                    _ => {}
                }
            }
            G::AxisChanged(axis, v, _) => match axis {
                // gilrs: +1 = stick up; screen up = UP direction / negative REL_Y.
                Axis::LeftStickX | Axis::DPadX => self.stick_axis(v, LEFT, RIGHT),
                Axis::LeftStickY | Axis::DPadY => self.stick_axis(-v, UP, DOWN),
                Axis::RightStickX => self.ptr_x = v,
                Axis::RightStickY => self.ptr_y = v,
                _ => {}
            },
            _ => {}
        }
        true
    }

    /// Forget everything the pad holds, and release the keys and buttons it holds down. The stick
    /// positions too: the way back to the middle can happen while nobody listens here, and the
    /// pointer would then run off by itself in the next app.
    fn let_go(&mut self) {
        for key in std::mem::take(&mut self.held) {
            self.emit(&[InputEvent::new(EventType::KEY, key.code(), 0)]);
        }
        self.dirs = Default::default();
        self.again = None;
        (self.wheel, self.wheel_next) = (0, None);
        (self.ptr_x, self.ptr_y, self.ptr_rem) = (0.0, 0.0, (0.0, 0.0));
    }

    /// Periodic work: auto-repeat, pointer motion, wheel repeat, and stuck-state cleanup
    /// when the app disappears mid-press. Call every gamepad-loop tick (~8 ms).
    pub fn tick(&mut self) {
        if !self.active() {
            // App went away (closed, hidden, Guide) — release everything we hold so no
            // key arrives stuck when focus lands somewhere else.
            self.let_go();
            crate::keyboard::close();
            return;
        }
        let now = Instant::now();
        if let Some((press, _)) = self.again.filter(|&(_, at)| now >= at) {
            crate::keyboard::press(press);
            self.again = Some((press, now + REPEAT_NEXT));
        }
        // Direction auto-repeat (which are due is decided first — pulse() needs &mut self).
        let due: Vec<usize> = (0..self.dirs.len())
            .filter(|&d| self.dirs[d].engaged() && self.dirs[d].next.is_some_and(|t| now >= t))
            .collect();
        for dir in due {
            self.step(dir);
            self.dirs[dir].next = Some(now + REPEAT_NEXT);
        }
        // Wheel repeat.
        if self.wheel != 0 && self.wheel_next.is_some_and(|t| now >= t) {
            let w = self.wheel;
            self.emit(&[InputEvent::new(EventType::RELATIVE, RelativeAxisType::REL_WHEEL.0, w)]);
            self.wheel_next = Some(now + WHEEL_REPEAT);
        }
        // Right-stick pointer: squared response for fine control near center.
        let speed = |v: f32| -> f32 {
            if v.abs() < PTR_DEADZONE { 0.0 } else { v.abs() * v.abs() * v.signum() * PTR_MAX_PER_TICK }
        };
        let (dx, dy) = (speed(self.ptr_x), -speed(self.ptr_y)); // gilrs +Y=up, screen +Y=down
        if dx != 0.0 || dy != 0.0 {
            let fx = dx + self.ptr_rem.0;
            let fy = dy + self.ptr_rem.1;
            let (ix, iy) = (fx.trunc() as i32, fy.trunc() as i32);
            self.ptr_rem = (fx.fract(), fy.fract());
            if ix != 0 || iy != 0 {
                self.emit(&[
                    InputEvent::new(EventType::RELATIVE, RelativeAxisType::REL_X.0, ix),
                    InputEvent::new(EventType::RELATIVE, RelativeAxisType::REL_Y.0, iy),
                ]);
            }
        } else {
            self.ptr_rem = (0.0, 0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    type Sent = Arc<Mutex<Vec<(EventType, u16, i32)>>>;

    fn bridge() -> (NavPad, Sent) {
        let sent = Sent::default();
        let log = sent.clone();
        let mut pad = NavPad::writing_to(Box::new(move |events| {
            log.lock().unwrap().extend(events.iter().map(|e| (e.event_type(), e.code(), e.value())));
            Ok(())
        }));
        pad.app_in_front = Some(true);
        (pad, sent)
    }

    /// 60 ticks of the pad loop, and what they sent.
    fn run(pad: &mut NavPad, sent: &Sent) -> Vec<(EventType, u16, i32)> {
        sent.lock().unwrap().clear();
        for _ in 0..60 { pad.tick(); }
        sent.lock().unwrap().clone()
    }

    /// Leaving an app with the right stick held: the stick goes back to the middle on Home, where
    /// the bridge does not listen. In the next app the pointer ran to the edge by itself.
    #[test]
    fn the_pointer_rests_after_an_app_was_left_with_the_stick_held() {
        let (mut pad, sent) = bridge();
        pad.ptr_x = 1.0;
        assert!(!run(&mut pad, &sent).is_empty(), "control: a held stick moves the pointer");
        pad.app_in_front = Some(false);
        pad.tick();
        pad.app_in_front = Some(true);
        assert_eq!(run(&mut pad, &sent), []);
    }

    /// With the on-screen keyboard open the pad types; the app gets nothing but the pointer.
    #[test]
    fn the_open_keyboard_has_the_pad() {
        use crate::keyboard::{is_open, Act, Press, PRESSED};
        use gilrs::Button as B;
        // gilrs makes its event codes itself, so buttons go in below `handle`.
        let (mut pad, sent) = bridge();
        PRESSED.set(Some(Vec::new()));
        for b in [B::RightThumb, B::South, B::North, B::LeftTrigger2, B::RightTrigger2, B::West] {
            pad.keyboard_button(b, true);
        }
        pad.again = pad.again.map(|(what, _)| (what, Instant::now())); // the held delete key is due
        pad.tick();
        pad.keyboard_button(B::West, false);
        pad.set_dir(DOWN, false, true);
        pad.let_go();
        run(&mut pad, &sent);
        let erase = Press::Do(Act::Erase);
        let want = [Press::Flip, Press::Select, Press::Do(Act::Char(' ')), Press::Do(Act::Shift), Press::Do(Act::Enter), erase, erase, Press::Down];
        assert_eq!(PRESSED.with_borrow(Clone::clone).unwrap(), want);
        assert_eq!(*sent.lock().unwrap(), []);
        pad.ptr_x = 1.0;
        assert!(!run(&mut pad, &sent).is_empty(), "the pointer still moves");
        pad.keyboard_button(B::East, true);
        assert!(!is_open());
        PRESSED.set(Some(Vec::new()));
        pad.app_in_front = Some(false); // the app ended
        pad.tick();
        assert!(!is_open());
    }

    /// The battery dies with a direction, the click and the stick held: no release will come, and
    /// the app got arrow presses, pointer motion and a held button until the pad was back.
    #[test]
    fn a_pad_that_disconnects_lets_go_of_everything() {
        let (mut pad, sent) = bridge();
        pad.key_down(Key::BTN_LEFT);
        pad.set_dir(DOWN, false, true);
        (pad.ptr_y, pad.wheel, pad.wheel_next) = (1.0, 1, Some(Instant::now()));
        assert!(!run(&mut pad, &sent).is_empty());
        sent.lock().unwrap().clear();
        assert!(pad.handle(&gilrs::EventType::Disconnected));
        assert_eq!(*sent.lock().unwrap(), [(EventType::KEY, Key::BTN_LEFT.code(), 0)]);
        for d in pad.dirs.iter_mut() { if let Some(t) = d.next.as_mut() { *t = Instant::now(); } }
        assert_eq!(run(&mut pad, &sent), []);
    }
}
